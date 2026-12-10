//! What a Kat writes into a document: structured content with claims (SP2a Task 9). Trust core.
//!
//! The grammar has no field for a page, cell, file, link or image: a Kat names a claim only by
//! its text, its kind and the citation ids `cite` returned, and the code that renders the file
//! decides where each claim goes. `uncited_claims` reads every figure and date a Kat wrote
//! outside a claim straight from this content, so no renderer decides what is recorded.
use std::{collections::HashSet, ops::Range};

use katwork_thai::{
    DateValue, Normalized, NumberRole, TooLong, find_dates, find_numbers, fix_sara_am_order,
    match_key, normalize_th,
};
use serde::{Deserialize, Serialize};
use unicode_properties::{GeneralCategory, GeneralCategoryGroup, UnicodeGeneralCategory};
use unicode_segmentation::UnicodeSegmentation;

use super::{DocError, deadline, pdf_layer::StrayMarks};
use crate::{
    evidence::{
        claim::{ClaimKind, Derive, MAX_CLAIM_CHARS, NewClaim},
        scan_ctx,
    },
    ids::CitationId,
};

/// Top-level blocks of one document.
pub const MAX_BLOCKS: usize = 2_000;
/// Characters (code points) of all the text of one document or workbook: titles, text runs,
/// claims, list items, cells, sheet names and number strings, each counted once.
pub const MAX_CHARS: usize = 200_000;
/// Inlines, list items and table cells of one document. Empty ones cost no characters, so the
/// character cap alone does not bound them.
pub const MAX_PIECES: usize = 20_000;
/// Citations one claim may name.
pub const MAX_CITE: usize = 8;
/// Columns of one table (Word's own limit).
pub const MAX_TABLE_COLUMNS: usize = 63;
/// Sheets of one workbook.
pub const MAX_SHEETS: usize = 16;
/// Cells of one workbook, `null` cells included.
pub const MAX_CELLS: usize = 50_000;
/// Excel's grid.
pub const MAX_ROWS: usize = 1_048_576;
pub const MAX_COLUMNS: usize = 16_384;
/// Excel's longest cell string.
pub const MAX_CELL_CHARS: usize = 32_767;
/// Excel's longest sheet name.
pub const MAX_SHEET_NAME_CHARS: usize = 31;
/// The longest `{"number": ..}` string.
pub const MAX_NUMBER_CHARS: usize = 64;
/// A number with more significant digits than this is written as text: an `f64` holds it no
/// more.
pub const MAX_NUMBER_DIGITS: usize = 15;
// The figure scan refuses a text over `MAX_SCAN_CODE_POINTS`; no content can reach it, so
// `uncited_claims` never fails on checked content and the `TooLong` mappings of the renderers
// and of `scan_uncited` are a defence only.
const _: () = assert!(MAX_CHARS <= katwork_thai::MAX_SCAN_CODE_POINTS);
/// Code points of context kept on each side of an uncited figure.
pub const UNCITED_CONTEXT: usize = 32;

/// A document: an optional title and its blocks.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DocContent {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub blocks: Vec<ContentBlock>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum ContentBlock {
    Heading {
        /// 1 to 3.
        level: u8,
        text: Vec<Inline>,
    },
    Paragraph {
        text: Vec<Inline>,
    },
    List {
        ordered: bool,
        items: Vec<Vec<Inline>>,
    },
    Table {
        header: Vec<Vec<Inline>>,
        rows: Vec<Vec<Vec<Inline>>>,
    },
}

/// A run of text, or a claim.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Inline {
    Text(String),
    Claim(ClaimInline),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClaimInline {
    pub claim: ClaimSpec,
}

/// A claim as a Kat names it. There is no field for where it is: the renderer decides that.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClaimSpec {
    /// 1 to 500 code points.
    pub text: String,
    pub kind: ClaimKind,
    /// 1 to 8 distinct citation ids of the Kat's job.
    pub cite: Vec<CitationId>,
    /// Only on a `number` claim.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub derive: Option<Derive>,
}

/// One sheet of a workbook.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SheetSpec {
    /// 1 to 31 characters, none of `[ ] : * ? / \`, no leading or trailing apostrophe, unique
    /// in the workbook ignoring case, and not `History`.
    pub name: String,
    pub rows: Vec<Vec<CellSpec>>,
}

/// `null`, a string, `{"number": "<decimal>"}` or `{"claim": ClaimSpec}`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum CellSpec {
    Empty,
    Text(String),
    Number(NumberCell),
    Claim(ClaimInline),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NumberCell {
    /// `-?(0|[1-9][0-9]*)(\.[0-9]+)?`
    pub number: String,
}

/// A writer's validated input.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WrittenContent {
    Doc(DocContent),
    Sheets(Vec<SheetSpec>),
}

/// A claim at the place a writer put it. `location` is `bookmark:kw-claim-<n>` (a cited DOCX
/// claim), `cell:<Sheet>!<A1>` (an XLSX claim, cited or not), `page:<n>` (a cited PDF claim),
/// `block:<n>` (an uncited figure of a DOCX or PDF: `n` the 1-based index of its top-level
/// block, 0 for the title) or `sheet:<Sheet>` (an uncited figure in a sheet's name).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlacedClaim {
    pub ordinal: u32,
    pub kind: ClaimKind,
    pub text: String,
    pub location: String,
    pub cite: Vec<CitationId>,
    pub derive: Option<Derive>,
    pub cited: bool,
}

impl PlacedClaim {
    pub fn to_new_claim(&self) -> NewClaim {
        NewClaim {
            ordinal: self.ordinal,
            kind: self.kind,
            text: self.text.clone(),
            location: self.location.clone(),
            cited: self.cited,
            derive: self.derive.clone(),
            cite: self.cite.clone(),
        }
    }
}

/// A figure or date written outside every claim. `after_claims` counts the claims before it in
/// document order, so cited and uncited claims number in one sequence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UncitedFigure {
    pub after_claims: u32,
    pub claim: PlacedClaim,
}

/// Why content was refused: the rule's name, never content.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct ContentError(pub &'static str);

/// Text as it may be written into a file and recorded: XML 1.0 refuses C0 controls (other than
/// tab, line feed and carriage return), U+FFFE and U+FFFF, and Postgres refuses NUL, so each
/// becomes U+FFFD; a carriage return is dropped, and a line feed or tab becomes one space,
/// since every inline is one run of one line. Zero-width characters stay: Thai text uses them.
pub fn clean_text(text: &str) -> String {
    text.chars()
        .filter(|&c| c != '\r' && c != '\u{7F}')
        .map(|c| match c {
            // Gaps a reader sees inside a figure ("1 000") that the scanner would not read as
            // one: figure, thin and narrow no-break spaces, the Hangul fillers, blank Braille.
            '\n' | '\t' | '\u{2007}' | '\u{2009}' | '\u{202F}' | '\u{3164}' | '\u{FFA0}'
            | '\u{2800}' => ' ',
            '\u{0}'..='\u{1F}' | '\u{FFFE}' | '\u{FFFF}' => '\u{FFFD}',
            c => c,
        })
        .collect()
}

/// A character that reorders the text around it, refused in a writer's content (code
/// `bidi_control`): the bidi embeddings, overrides, isolates and marks, which `match_key`
/// drops (a claim `\u{202E}12\u{202C}` would match "12" while a reader sees "21"), and every
/// letter of bidi class R or AL (Hebrew, Arabic and the other right-to-left scripts), beside
/// which a sign or digit moves onto a claim (a Hebrew maqaf `־` reads as a hyphen). Thai and
/// English need none of them.
pub fn is_bidi_control(c: char) -> bool {
    use unicode_bidi::BidiClass;
    is_control(c) || matches!(unicode_bidi::bidi_class(c), BidiClass::R | BidiClass::AL)
}

/// The bidi embeddings, overrides, isolates and marks.
fn is_control(c: char) -> bool {
    matches!(
        c,
        '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{200E}' | '\u{200F}' | '\u{061C}'
    )
}

/// A tone mark typed after SARA AM goes in front of it here, once, so the claim text, the scan
/// and the drawn text are one string. Text where that move would disagree with the match key
/// (`กำ่` then another mark) is left as typed, and refused.
fn put_marks_in_order(text: &mut String) -> Result<(), ContentError> {
    if let std::borrow::Cow::Owned(fixed) = fix_sara_am_order(text) {
        *text = fixed;
    }
    if tone_after_sara_am(text) {
        return Err(ContentError("thai_mark_order"));
    }
    // The PDF writer drops U+2060 first and so reorders (or refuses) a SARA AM that a joiner
    // kept apart from its tone. The text here keeps its joiners, so a SARA AM that would need
    // that is refused rather than written in an order the PDF would not draw.
    if text.contains(WORD_JOINER) {
        let bare: String = text.chars().filter(|&c| c != WORD_JOINER).collect();
        if matches!(fix_sara_am_order(&bare), std::borrow::Cow::Owned(_))
            || tone_after_sara_am(&bare)
        {
            return Err(ContentError("thai_mark_order"));
        }
    }
    Ok(())
}

/// Whether a tone mark still follows a SARA AM that follows a consonant.
fn tone_after_sara_am(text: &str) -> bool {
    let chars: Vec<char> = text.chars().collect();
    chars.windows(3).any(|w| {
        ('\u{0E01}'..='\u{0E2E}').contains(&w[0])
            && w[1] == '\u{0E33}'
            && ('\u{0E48}'..='\u{0E4B}').contains(&w[2])
    })
}

/// Counts what content costs against its caps.
struct Budget {
    chars: usize,
    pieces: usize,
}

impl Budget {
    fn text(&mut self, text: &mut String) -> Result<(), ContentError> {
        if text.chars().any(is_bidi_control) {
            return Err(ContentError("bidi_control"));
        }
        *text = clean_text(text);
        put_marks_in_order(text)?;
        self.chars = self.chars.saturating_add(text.chars().count());
        if self.chars > MAX_CHARS {
            return Err(ContentError("content_too_long"));
        }
        Ok(())
    }

    fn piece(&mut self) -> Result<(), ContentError> {
        self.pieces_of(1)
    }

    fn pieces_of(&mut self, count: usize) -> Result<(), ContentError> {
        self.pieces = self.pieces.saturating_add(count);
        if self.pieces > MAX_PIECES {
            return Err(ContentError("content_too_many_pieces"));
        }
        Ok(())
    }
}

/// Cleans a claim's text and checks it: 1 to 500 code points with something a person can read,
/// 1 to 8 distinct citations, and `derive` only on a `number` claim, indexing `cite`.
fn check_claim(claim: &mut ClaimSpec, budget: &mut Budget) -> Result<(), ContentError> {
    budget.text(&mut claim.text)?;
    let chars = claim.text.chars().count();
    if chars == 0 || chars > MAX_CLAIM_CHARS || match_key(&claim.text).text.is_empty() {
        return Err(ContentError("claim_text"));
    }
    if claim.cite.is_empty() || claim.cite.len() > MAX_CITE {
        return Err(ContentError("claim_cite"));
    }
    let mut seen = HashSet::with_capacity(claim.cite.len());
    if !claim.cite.iter().all(|id| seen.insert(*id)) {
        return Err(ContentError("claim_cite_repeated"));
    }
    if let Some(derive) = &claim.derive
        && (claim.kind != ClaimKind::Number || !derive.indices_in(claim.cite.len()))
    {
        return Err(ContentError("claim_derive"));
    }
    Ok(())
}

fn check_inlines(inlines: &mut [Inline], budget: &mut Budget) -> Result<(), ContentError> {
    for inline in inlines {
        budget.piece()?;
        match inline {
            Inline::Text(text) => budget.text(text)?,
            Inline::Claim(ClaimInline { claim }) => check_claim(claim, budget)?,
        }
    }
    Ok(())
}

/// Cleans a document's text and checks it against the grammar's caps.
pub fn check_doc(content: &mut DocContent) -> Result<(), ContentError> {
    if content.blocks.len() > MAX_BLOCKS {
        return Err(ContentError("content_too_many_blocks"));
    }
    let mut budget = Budget {
        chars: 0,
        pieces: 0,
    };
    if let Some(title) = &mut content.title {
        budget.text(title)?;
    }
    for block in &mut content.blocks {
        match block {
            ContentBlock::Heading { level, text } => {
                if !(1..=3).contains(level) {
                    return Err(ContentError("heading_level"));
                }
                check_inlines(text, &mut budget)?;
            }
            ContentBlock::Paragraph { text } => check_inlines(text, &mut budget)?,
            ContentBlock::List { items, .. } => {
                for item in items {
                    budget.piece()?;
                    check_inlines(item, &mut budget)?;
                }
            }
            ContentBlock::Table { header, rows } => {
                if header.len() > MAX_TABLE_COLUMNS
                    || rows.iter().any(|row| row.len() > MAX_TABLE_COLUMNS)
                {
                    return Err(ContentError("table_too_wide"));
                }
                // The renderer pads every row to the widest one, so the grid it draws, not the
                // cells given, is what costs.
                let width = rows
                    .iter()
                    .map(Vec::len)
                    .chain([header.len()])
                    .max()
                    .unwrap_or(0);
                let drawn_rows = rows.len() + usize::from(!header.is_empty());
                budget.pieces_of(width.saturating_mul(drawn_rows))?;
                for cell in header.iter_mut().chain(rows.iter_mut().flatten()) {
                    check_inlines(cell, &mut budget)?;
                }
            }
        }
    }
    Ok(())
}

/// Whether `name` is a sheet name Excel accepts (case-insensitive uniqueness is checked by the
/// caller).
fn sheet_name_ok(name: &str) -> bool {
    let chars = name.chars().count();
    (1..=MAX_SHEET_NAME_CHARS).contains(&chars)
        && clean_text(name) == name
        && !name.contains(['[', ']', ':', '*', '?', '/', '\\'])
        && !name.starts_with('\'')
        && !name.ends_with('\'')
        && !name.eq_ignore_ascii_case("history")
}

/// `-?(0|[1-9][0-9]*)(\.[0-9]+)?`, at most `MAX_NUMBER_CHARS` long.
pub fn number_ok(text: &str) -> bool {
    if text.len() > MAX_NUMBER_CHARS {
        return false;
    }
    let digits = text.strip_prefix('-').unwrap_or(text);
    let (int, frac) = match digits.split_once('.') {
        Some((int, frac)) => (int, Some(frac)),
        None => (digits, None),
    };
    let int_ok = int == "0"
        || (!int.is_empty() && !int.starts_with('0') && int.bytes().all(|b| b.is_ascii_digit()));
    int_ok && frac.is_none_or(|f| !f.is_empty() && f.bytes().all(|b| b.is_ascii_digit()))
}

/// The significant digits of a number string `number_ok` accepted: its digits without leading
/// zeros and without trailing zeros.
pub fn significant_digits(text: &str) -> usize {
    let digits: String = text.chars().filter(char::is_ascii_digit).collect();
    digits.trim_start_matches('0').trim_end_matches('0').len()
}

/// Cleans a workbook's text and checks it: 1 to 16 sheets with names Excel accepts, the grid,
/// at most 50,000 cells and 200,000 characters, and number cells of the decimal grammar.
pub fn check_sheets(sheets: &mut [SheetSpec]) -> Result<(), ContentError> {
    if sheets.is_empty() || sheets.len() > MAX_SHEETS {
        return Err(ContentError("sheet_count"));
    }
    let mut budget = Budget {
        chars: 0,
        pieces: 0,
    };
    let mut names = HashSet::with_capacity(sheets.len());
    let mut cells = 0usize;
    for sheet in sheets {
        if sheet.name.chars().any(is_bidi_control) {
            return Err(ContentError("bidi_control"));
        }
        put_marks_in_order(&mut sheet.name)?;
        if !sheet_name_ok(&sheet.name) || !names.insert(sheet.name.to_lowercase()) {
            return Err(ContentError("sheet_name"));
        }
        budget.chars += sheet.name.chars().count();
        if sheet.rows.len() > MAX_ROWS {
            return Err(ContentError("sheet_too_many_rows"));
        }
        for row in &mut sheet.rows {
            if row.len() > MAX_COLUMNS {
                return Err(ContentError("sheet_too_many_columns"));
            }
            cells += row.len();
            if cells > MAX_CELLS {
                return Err(ContentError("sheet_too_many_cells"));
            }
            for cell in row {
                match cell {
                    CellSpec::Empty => {}
                    CellSpec::Text(text) => {
                        budget.text(text)?;
                        if text.chars().count() > MAX_CELL_CHARS {
                            return Err(ContentError("cell_too_long"));
                        }
                    }
                    CellSpec::Number(NumberCell { number }) => {
                        if !number_ok(number) {
                            return Err(ContentError("cell_number"));
                        }
                        budget.text(number)?;
                    }
                    CellSpec::Claim(ClaimInline { claim }) => check_claim(claim, &mut budget)?,
                }
            }
        }
    }
    Ok(())
}

/// The claims of `content` in document order: blocks, then within a block its inlines, list
/// items and table cells (header first) in order; in a workbook, sheets, then rows, then cells.
pub fn claim_specs(content: &WrittenContent) -> Vec<&ClaimSpec> {
    let mut out = Vec::new();
    match content {
        WrittenContent::Doc(doc) => {
            for block in &doc.blocks {
                for inlines in block_runs(block) {
                    out.extend(inlines.iter().filter_map(|inline| match inline {
                        Inline::Claim(ClaimInline { claim }) => Some(claim),
                        Inline::Text(_) => None,
                    }));
                }
            }
        }
        WrittenContent::Sheets(sheets) => {
            for cell in sheets.iter().flat_map(|s| s.rows.iter().flatten()) {
                if let CellSpec::Claim(ClaimInline { claim }) = cell {
                    out.push(claim);
                }
            }
        }
    }
    out
}

/// The location of each claim cell of a workbook, in the order of `claim_specs`.
pub fn claim_cells(sheets: &[SheetSpec]) -> Vec<String> {
    let mut out = Vec::new();
    for sheet in sheets {
        for (r, row) in sheet.rows.iter().enumerate() {
            for (c, cell) in row.iter().enumerate() {
                if matches!(cell, CellSpec::Claim(_)) {
                    out.push(cell_location(&sheet.name, r, c));
                }
            }
        }
    }
    out
}

/// A block's sequences of inlines, in document order: its text, each list item, or each table
/// cell (the header row first).
pub fn block_runs(block: &ContentBlock) -> Vec<&[Inline]> {
    match block {
        ContentBlock::Heading { text, .. } | ContentBlock::Paragraph { text } => vec![text],
        ContentBlock::List { items, .. } => items.iter().map(Vec::as_slice).collect(),
        ContentBlock::Table { header, rows } => header
            .iter()
            .chain(rows.iter().flatten())
            .map(Vec::as_slice)
            .collect(),
    }
}

/// U+2060: the PDF writer drops it before its checks, so every Thai check reads past it.
const WORD_JOINER: char = '\u{2060}';

fn is_mark(c: char) -> bool {
    super::pdf_layer::is_thai_mark(c)
}

fn stray_start(text: &str, at: impl FnOnce() -> String) -> Result<(), String> {
    match text.chars().find(|&c| c != WORD_JOINER) {
        Some(c) if is_mark(c) || c == '\u{0E33}' => {
            Err(format!("stray_thai_mark U+{:04X} {}", c as u32, at()))
        }
        _ => Ok(()),
    }
}

fn inline_text(inline: &Inline) -> &str {
    match inline {
        Inline::Text(text) => text,
        Inline::Claim(c) => &c.claim.text,
    }
}

/// Refuses a text or claim inline that starts with a Thai mark or SARA AM, which has no consonant under it
/// in that inline: `stray_thai_mark U+XXXX <place>` (`block:<n>`, 0 for the title). No inline is
/// reordered or joined across. Run after `check_doc`.
pub fn stray_start_in_doc(content: &DocContent) -> Result<(), String> {
    if let Some(title) = &content.title {
        stray_start(title, || "block:0".into())?;
    }
    for (n, block) in content.blocks.iter().enumerate() {
        for run in block_runs(block) {
            for inline in run {
                stray_start(inline_text(inline), || format!("block:{}", n + 1))?;
            }
        }
    }
    Ok(())
}

/// `stray_start_in_doc` for a workbook (`cell:<Sheet>!<A1>`). Run after `check_sheets`.
pub fn stray_start_in_sheets(sheets: &[SheetSpec]) -> Result<(), String> {
    for sheet in sheets {
        stray_start(&sheet.name, || format!("sheet:{}", sheet.name))?;
        for (r, row) in sheet.rows.iter().enumerate() {
            for (c, cell) in row.iter().enumerate() {
                let text = match cell {
                    CellSpec::Text(text) => text,
                    CellSpec::Claim(inline) => &inline.claim.text,
                    CellSpec::Empty | CellSpec::Number(_) => continue,
                };
                stray_start(text, || cell_location(&sheet.name, r, c))?;
            }
        }
    }
    Ok(())
}

/// The first Thai mark with no consonant base in a run, given as its texts and whether each is
/// a cited claim. The one rule of the PDF, DOCX and XLSX writers: the run is read as one line, and
/// a cited claim is followed by its footnote marker `[n]`, so a mark right after it stands on `]`.
pub(crate) fn first_stray_in_run<'a>(
    parts: impl IntoIterator<Item = (&'a str, bool)>,
) -> Option<char> {
    let mut marks = StrayMarks::default();
    for (text, cited) in parts {
        if let Some(c) = text
            .chars()
            .filter(|&c| c != WORD_JOINER)
            .find_map(|c| marks.push(c))
        {
            return Some(c);
        }
        if cited {
            marks.push(']');
        }
    }
    None
}

fn stray_in_run(run: &[Inline], at: impl FnOnce() -> String) -> Result<(), String> {
    let parts = run.iter().map(|inline| match inline {
        Inline::Text(text) => (text.as_str(), false),
        Inline::Claim(c) => (c.claim.text.as_str(), !c.claim.cite.is_empty()),
    });
    match first_stray_in_run(parts) {
        Some(c) => Err(format!("stray_thai_mark U+{:04X} {}", c as u32, at())),
        None => Ok(()),
    }
}

fn stray_in_text(text: &str, at: impl FnOnce() -> String) -> Result<(), String> {
    match first_stray_in_run([(text, false)]) {
        Some(c) => Err(format!("stray_thai_mark U+{:04X} {}", c as u32, at())),
        None => Ok(()),
    }
}

/// Refuses a Thai mark with no consonant base in a run (a paragraph, list item or cell, its
/// inlines joined), by the rule the PDF writer applies: `stray_thai_mark U+XXXX <place>`
/// (`block:<n>`, 0 for the title). Run after `check_doc`, before `stray_start_in_doc`.
pub fn stray_mark_in_doc(content: &DocContent) -> Result<(), String> {
    if let Some(title) = &content.title {
        stray_in_text(title, || "block:0".into())?;
    }
    for (n, block) in content.blocks.iter().enumerate() {
        for run in block_runs(block) {
            stray_in_run(run, || format!("block:{}", n + 1))?;
        }
    }
    Ok(())
}

/// `stray_mark_in_doc` for a workbook: the place is `cell:<Sheet>!<A1>` or `sheet:<Sheet>`.
/// Run after `check_sheets`, before `stray_start_in_sheets`.
pub fn stray_mark_in_sheets(sheets: &[SheetSpec]) -> Result<(), String> {
    for sheet in sheets {
        stray_in_text(&sheet.name, || format!("sheet:{}", sheet.name))?;
        for (r, row) in sheet.rows.iter().enumerate() {
            for (c, cell) in row.iter().enumerate() {
                let text = match cell {
                    CellSpec::Text(text) => text,
                    CellSpec::Claim(inline) => &inline.claim.text,
                    CellSpec::Empty | CellSpec::Number(_) => continue,
                };
                stray_in_text(text, || cell_location(&sheet.name, r, c))?;
            }
        }
    }
    Ok(())
}

/// The first Thai mark written twice on one base (`ก้้`, `กิ่ิ`, `ก่ำ่`), if any. SARA AM's
/// nikhahit stands on the same base, so it does not end the row of marks.
fn doubled_mark(text: &str) -> Option<char> {
    let mut seen = 0u32;
    for c in text.chars() {
        if c == '\u{0E33}' || c == WORD_JOINER {
            continue;
        }
        if !is_mark(c) {
            seen = 0;
            continue;
        }
        let bit = 1u32 << (c as u32 - 0x0E31);
        if seen & bit != 0 {
            return Some(c);
        }
        seen |= bit;
    }
    None
}

fn doubled_at(text: &str, at: impl FnOnce() -> String) -> Result<(), String> {
    match doubled_mark(text) {
        Some(c) => Err(format!("doubled_thai_mark U+{:04X} {}", c as u32, at())),
        None => Ok(()),
    }
}

/// Refuses a Thai mark written twice on one base in a run (a paragraph, list item or cell, its
/// inlines joined): `doubled_thai_mark U+XXXX` and where (`block:<n>`, 0 for the title). Run
/// after `check_doc` and the two stray checks.
pub fn doubled_mark_in_doc(content: &DocContent) -> Result<(), String> {
    if let Some(title) = &content.title {
        doubled_at(title, || "block:0".into())?;
    }
    for (n, block) in content.blocks.iter().enumerate() {
        for run in block_runs(block) {
            let joined: String = run.iter().map(inline_text).collect();
            doubled_at(&joined, || format!("block:{}", n + 1))?;
        }
    }
    Ok(())
}

/// `doubled_mark_in_doc` for a workbook: the place is `cell:<Sheet>!<A1>` or `sheet:<Sheet>`.
/// Run after `check_sheets` and the two stray checks.
pub fn doubled_mark_in_sheets(sheets: &[SheetSpec]) -> Result<(), String> {
    for sheet in sheets {
        doubled_at(&sheet.name, || format!("sheet:{}", sheet.name))?;
        for (r, row) in sheet.rows.iter().enumerate() {
            for (c, cell) in row.iter().enumerate() {
                let text = match cell {
                    CellSpec::Text(text) => text,
                    CellSpec::Claim(inline) => &inline.claim.text,
                    CellSpec::Empty | CellSpec::Number(_) => continue,
                };
                doubled_at(text, || cell_location(&sheet.name, r, c))?;
            }
        }
    }
    Ok(())
}

/// The Thai mark checks of the DOCX writer, in the order the PDF writer runs them: a mark with
/// no consonant base in a run, then an inline that starts with a mark or SARA AM, then a doubled
/// mark. Run after `check_doc`.
pub fn thai_mark_checks_in_doc(content: &DocContent) -> Result<(), String> {
    stray_mark_in_doc(content)?;
    stray_start_in_doc(content)?;
    doubled_mark_in_doc(content)
}

/// `thai_mark_checks_in_doc` for a workbook. Run after `check_sheets`.
pub fn thai_mark_checks_in_sheets(sheets: &[SheetSpec]) -> Result<(), String> {
    stray_mark_in_sheets(sheets)?;
    stray_start_in_sheets(sheets)?;
    doubled_mark_in_sheets(sheets)
}

/// The A1 name of a 0-based row and column (`(1, 1)` is `B2`).
pub fn a1(row: usize, col: usize) -> String {
    let mut letters = Vec::new();
    let mut n = col + 1;
    while n > 0 {
        let rem = (n - 1) % 26;
        letters.push(b'A' + rem as u8);
        n = (n - 1) / 26;
    }
    letters.reverse();
    format!(
        "{}{}",
        String::from_utf8(letters).expect("ASCII letters"),
        row + 1
    )
}

/// The location of a cell of sheet `name`.
pub fn cell_location(name: &str, row: usize, col: usize) -> String {
    format!("cell:{name}!{}", a1(row, col))
}

#[cfg(test)]
thread_local! {
    /// How many runs `figures` has scanned on this thread: the CPU work a bounded scan did.
    static FIGURE_RUNS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

struct Walk {
    after: u32,
    out: Vec<UncitedFigure>,
}

impl Walk {
    /// Every `Quantity` number and every date in `run`, in order of their start, each with up
    /// to `UNCITED_CONTEXT` code points of the run on each side.
    fn scan(&mut self, run: &str, location: &str) -> Result<(), TooLong> {
        for (_, _, kind, text) in figures(run)? {
            self.push(kind, text, location);
        }
        Ok(())
    }

    fn push(&mut self, kind: ClaimKind, text: String, location: &str) {
        self.out.push(UncitedFigure {
            after_claims: self.after,
            claim: PlacedClaim {
                ordinal: 0,
                kind,
                text,
                location: location.to_owned(),
                cite: vec![],
                derive: None,
                cited: false,
            },
        });
    }

    /// A paragraph's (heading's, item's, cell's) inlines. The adjacent `Text` inlines between
    /// two claims are joined into one run, so a figure split across inlines is still found.
    /// Then the whole sequence is scanned with the claims' texts in place: a figure whose span
    /// crosses a claim's boundary is what a reader sees (an ordinal or a sign before a claim, a
    /// scale word after it) and no claim says, so it is recorded as uncited too, whatever role
    /// the scanner gives it. Figures are recorded in document order of their start.
    fn inlines(&mut self, inlines: &[Inline], location: &str) -> Result<(), TooLong> {
        let mut joined = String::new();
        let mut joined_len = 0usize;
        // Each claim's code-point range in `joined`, and each text run with its start there.
        let mut claims: Vec<(u32, u32)> = Vec::new();
        let mut runs: Vec<(String, u32)> = Vec::new();
        let mut run = String::new();
        let mut run_start = 0u32;
        for inline in inlines {
            match inline {
                Inline::Text(text) => {
                    run.push_str(text);
                    joined.push_str(text);
                    joined_len += text.chars().count();
                }
                Inline::Claim(ClaimInline { claim }) => {
                    runs.push((std::mem::take(&mut run), run_start));
                    let start = joined_len as u32;
                    joined.push_str(&claim.text);
                    joined_len += claim.text.chars().count();
                    claims.push((start, joined_len as u32));
                    run_start = joined_len as u32;
                }
            }
        }
        runs.push((run, run_start));
        let mut found: Vec<(u32, u32, ClaimKind, String)> = Vec::new();
        for (run, offset) in &runs {
            for (start, end, kind, text) in figures(run)? {
                found.push((start + offset, end + offset, kind, text));
            }
        }
        if !claims.is_empty() {
            // `claims` is in order and its ranges do not overlap, so both their starts and
            // their ends ascend: a figure crosses a boundary when the first start, or the first
            // end, past its own start lies before its end.
            let crosses = |start: u32, end: u32| {
                let next_start = claims.partition_point(|&(cs, _)| cs <= start);
                let next_end = claims.partition_point(|&(_, ce)| ce <= start);
                claims.get(next_start).is_some_and(|&(cs, _)| cs < end)
                    || claims.get(next_end).is_some_and(|&(_, ce)| ce < end)
            };
            let crossing: Vec<(u32, u32, ClaimKind)> = spans(&joined, |_, _| true)?
                .into_iter()
                .filter(|&(start, end, _)| crosses(start, end))
                .collect();
            // Windows only for the figures kept.
            if !crossing.is_empty() {
                let bounds = Bounds::new(&joined);
                found.extend(crossing.into_iter().map(|(start, end, kind)| {
                    (start, end, kind, window(&joined, &bounds, start, end))
                }));
            }
        }
        found.sort_by_key(|f| (f.0, f.1));
        let first = self.after;
        for (start, _, kind, text) in found {
            // The claims of this sequence that end before the figure starts.
            let before = claims.partition_point(|&(_, ce)| ce <= start) as u32;
            self.after = first + before;
            self.push(kind, text, location);
        }
        self.after = first + claims.len() as u32;
        Ok(())
    }
}

const THAI_POSITION_MARKERS: &[&str] = &["วาระที่", "ครั้งที่", "ลำดับที่", "ข้อ"];
const ASCII_POSITION_MARKERS: &[&str] = &["no.", "#", "item", "agenda", "section", "page"];

fn marker_format(c: char) -> bool {
    c.general_category() == GeneralCategory::Format
}

fn marker_separator(c: char) -> bool {
    c.is_whitespace() || marker_format(c)
}

fn word_character(c: char) -> bool {
    c.is_alphanumeric()
        || c.general_category_group() == GeneralCategoryGroup::Mark
        || c.general_category() == GeneralCategory::ConnectorPunctuation
}

/// The text before a case-insensitive ASCII marker at a word edge.
fn before_ascii_marker<'a>(text: &'a str, marker: &str) -> Option<&'a str> {
    let (left, tail) = text.split_at_checked(text.len().checked_sub(marker.len())?)?;
    (tail.eq_ignore_ascii_case(marker)
        && !left
            .trim_end_matches(marker_format)
            .ends_with(word_character))
    .then_some(left)
}

fn currency_symbol(c: char) -> bool {
    c.general_category() == GeneralCategory::CurrencySymbol
}

fn currency_word(word: &str) -> bool {
    matches!(
        word,
        "usd"
            | "thb"
            | "eur"
            | "gbp"
            | "jpy"
            | "cny"
            | "cad"
            | "aud"
            | "sgd"
            | "hkd"
            | "chf"
            | "dollar"
            | "dollars"
            | "baht"
            | "euro"
            | "euros"
            | "pound"
            | "pounds"
            | "yen"
            | "yuan"
            | "rupee"
            | "rupees"
            | "ringgit"
    )
}

/// Code points `currency_after` reads past an ordinal; longer than any currency word.
const CURRENCY_LOOKAHEAD: usize = 32;

#[cfg(test)]
thread_local!(static LOOKAHEAD_INSPECTED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) });

fn currency_after(after: &str) -> bool {
    let after = after.trim_start_matches(|c| marker_separator(c) || c == '(');
    let after = ["u.s.", "u.k.", "e.u."]
        .iter()
        .find_map(|prefix| after.strip_prefix(prefix))
        .map_or(after, |tail| tail.trim_start_matches(marker_separator));
    // Bounded look-ahead: `u.s. dollars` fits, and each ordinal costs O(1), not the clause.
    let window = after
        .char_indices()
        .nth(CURRENCY_LOOKAHEAD)
        .map_or(after, |(end, _)| &after[..end]);
    #[cfg(test)]
    LOOKAHEAD_INSPECTED.with(|count| count.set(count.get() + window.chars().count()));
    let word = window
        .split(|c| !word_character(c))
        .next()
        .unwrap_or_default();
    after.starts_with(currency_symbol)
        || ["บาท", "ดอลลาร์", "ยูโร"]
            .iter()
            .any(|word| after.starts_with(word))
        || currency_word(word)
}

/// Match each clause on the scanner's normalization, keeping its source offsets.
struct OrdinalClause {
    source_start: u32,
    normalized: Normalized,
    offsets: Vec<usize>,
    price_lead: Option<usize>,
}

impl OrdinalClause {
    fn new(raw: &str, source_start: u32) -> Self {
        let normalized = normalize_th(raw);
        let text = &normalized.text;
        let offsets = text
            .char_indices()
            .map(|(at, _)| at)
            .chain([text.len()])
            .collect();
        let price_lead = text.split_word_bound_indices().find_map(|(at, word)| {
            (matches!(word, "price" | "rate" | "fee" | "ราคา")
                || currency_word(word)
                || word.starts_with(currency_symbol))
            .then_some(at)
        });
        Self {
            source_start,
            normalized,
            offsets,
            price_lead,
        }
    }

    fn names_position(&self, number: Range<u32>) -> bool {
        let text = &self.normalized.text;
        let byte_at =
            |source| self.offsets[self.normalized.normalized_cut(source - self.source_start)];
        let before = &text[..byte_at(number.start)];
        let after = &text[byte_at(number.end)..];
        let end = before.trim_end_matches(marker_separator);

        for &marker in THAI_POSITION_MARKERS {
            if let Some(left) = end.strip_suffix(marker) {
                let left = left.trim_end_matches(marker_separator);
                if ["ตาม", "ดู", "อ้างอิง", "อ่านต่อ"]
                    .iter()
                    .any(|cue| left.ends_with(cue))
                {
                    return true;
                }
                let amount_lead = ["ต่อ", "แต่ละ", "ราย", "จำนวน", "ราคา", "ราคาที่"]
                    .iter()
                    .any(|cue| left.ends_with(cue))
                    || left.ends_with(currency_symbol);
                return !amount_lead && !currency_after(after);
            }
        }

        let separated = before[end.len()..].chars().any(char::is_whitespace);
        ASCII_POSITION_MARKERS.iter().any(|marker| {
            if !separated && *marker != "no." {
                return false;
            }
            let Some(left) = before_ascii_marker(end, marker) else {
                return false;
            };
            let left = left.trim_end_matches(marker_separator);
            if [
                "see",
                "refer to",
                "as per",
                "according to",
                "on",
                "in",
                "under",
            ]
            .iter()
            .any(|cue| before_ascii_marker(left, cue).is_some())
            {
                return true;
            }
            let amount_lead = self.price_lead.is_some_and(|at| at < left.len())
                || before_ascii_marker(left, "per").is_some()
                || left.ends_with(currency_symbol);
            !amount_lead && !currency_after(after)
        })
    }
}

/// A dot inside a whole pricing or currency abbreviation.
fn abbreviation_dot(text: &str, at: usize) -> bool {
    ["incl.", "excl.", "u.s.", "u.k.", "e.u."]
        .iter()
        .any(|abbrev| {
            abbrev.match_indices('.').any(|(dot, _)| {
                let Some(start) = at.checked_sub(dot) else {
                    return false;
                };
                let end = start + abbrev.len();
                text.get(start..end)
                    .is_some_and(|word| word.eq_ignore_ascii_case(abbrev))
                    && !text[..start]
                        .trim_end_matches(marker_format)
                        .ends_with(word_character)
                    && !text[end..]
                        .trim_start_matches(marker_format)
                        .starts_with(word_character)
            })
        })
}

/// Byte ends of clauses. Decimal points and recognized abbreviations stay inside the clause.
fn clause_ends(run: &str) -> impl Iterator<Item = usize> + '_ {
    run.match_indices(['.', ';', '!', '?', '\n', '\r', '。', '！', '？'])
        .filter_map(move |(at, stop)| {
            let end = at + stop.len();
            if stop == "." {
                let (left, right) = (&run[..at], &run[end..]);
                let digit = |c| katwork_thai::fold_digit(c).is_some();
                let decimal = left.ends_with(digit) && right.starts_with(digit);
                let number_label = before_ascii_marker(left, "no").is_some()
                    && right
                        .trim_start_matches(|c: char| {
                            marker_format(c) || (c.is_whitespace() && !matches!(c, '\r' | '\n'))
                        })
                        .starts_with(digit);
                if decimal || number_label || abbreviation_dot(run, at) {
                    return None;
                }
            }
            Some(end)
        })
        .chain(std::iter::once(run.len()))
}

/// The figures of `run`: every number whose role `keep` accepts and every date, in order of
/// their start, each as its code-point range and kind.
fn spans(
    run: &str,
    mut keep: impl FnMut(NumberRole, Range<u32>) -> bool,
) -> Result<Vec<(u32, u32, ClaimKind)>, TooLong> {
    if run.is_empty() {
        return Ok(Vec::new());
    }
    let ctx = scan_ctx();
    let mut found: Vec<(u32, u32, ClaimKind)> = find_numbers(run, &ctx)?
        .into_iter()
        .filter(|f| keep(f.value.role, f.start..f.end))
        .map(|f| (f.start, f.end, ClaimKind::Number))
        .chain(
            find_dates(run, &ctx)?
                .into_iter()
                .map(|f| (f.start, f.end, ClaimKind::Date)),
        )
        .collect();
    found.sort_by_key(|&(start, end, _)| (start, end));
    let numerals = unfolded_numerals(run, &found);
    found.extend(
        numerals
            .into_iter()
            .map(|(start, end)| (start, end, ClaimKind::Number)),
    );
    found.sort_by_key(|&(start, end, _)| (start, end));
    Ok(found)
}

/// The most letters a span of the scanner may hold and still be one unbreakable figure
/// (`1920x1080x2160`, `ID12345678`): a longer stretch of letters with a digit in it is a word
/// that happens to hold a number (`abcdefghij5klmnopqrst`), and breaks like any other word.
const FIGURE_SPAN_LETTERS: usize = 4;
/// The most letters in one stretch touching a figure that belong to it (`USD1,234,567.89`,
/// `5kg`): a unit or a currency code. A longer stretch is a word.
const FIGURE_UNIT_LETTERS: usize = 3;

/// The units and currency codes that stay with the figure before them across a space (`12 kg`,
/// `5 %`, `1,000 THB`), written as here: any other word after a figure (`12 and 13`) is prose and
/// may start the next line.
pub(crate) const FIGURE_UNITS: [&str; 49] = [
    "%", "\u{2030}", "\u{00B0}", "kg", "g", "mg", "km", "m", "cm", "mm", "l", "ml", "L", "mL", "t",
    "h", "min", "s", "ms", "kW", "kWh", "MW", "GW", "GB", "MB", "TB", "MHz", "M", "bn", "K", "B",
    "pp", "bps", "USD", "THB", "EUR", "JPY", "GBP", "CNY", "SGD", "HKD", "AUD", "CHF", "MYR",
    "KRW", "INR", "VND", "IDR", "PHP",
];
/// The characters `unit_len` looks at: the longest unit and the one after it.
pub(crate) const UNIT_WINDOW: usize = 4;

/// The length in characters of the listed unit that `after` starts with, 0 for none. A unit of
/// letters must not run into a longer word (`12 mins`, `12 kgs`). Looks at `UNIT_WINDOW` characters.
pub(crate) fn unit_len(after: &[char]) -> usize {
    let after = &after[..after.len().min(UNIT_WINDOW)];
    FIGURE_UNITS
        .iter()
        .filter_map(|unit| {
            let n = unit.chars().count();
            let hit = after.len() >= n && unit.chars().zip(after).all(|(u, &c)| u == c);
            let word = unit.ends_with(|c: char| c.is_alphabetic());
            (hit && !(word && after.get(n).is_some_and(|c| c.is_alphabetic()))).then_some(n)
        })
        .max()
        .unwrap_or(0)
}

/// Whether `c` stays with the figure after it where a line breaks: a sign, a comparison sign
/// or a currency symbol (`+5`, `<5`, `$5`).
fn leads_figure(c: char) -> bool {
    matches!(
        c,
        '+' | '\u{00B1}'
            | '\u{2213}'
            | '<'
            | '>'
            | '~'
            | '\u{2264}'
            | '\u{2265}'
            | '\u{2248}'
            | '\u{2260}'
    ) || is_currency(c)
}

/// The figures of `chars` as the template keeps them whole, as code-point ranges, merged where
/// they overlap or touch: each span of the scanner (a date is one) with the stretch of up to
/// `FIGURE_UNIT_LETTERS` letters that touches it, and a listed unit after a no-break space
/// (`12\u{A0}kg`, `12\u{A0}%`). A span with more than `FIGURE_SPAN_LETTERS` letters in it that is no
/// date is a word that holds numbers (`Total1,234.50`, `123456789012kilograms`, a hash): each run
/// of non-letters with a numeral in it stays whole, with no letters joined to it, and only the
/// letters may break.
fn figure_atoms(found: &[(u32, u32, ClaimKind)], chars: &[char]) -> Vec<(usize, usize)> {
    let letters = |range: &[char]| range.iter().filter(|c| c.is_alphabetic()).count();
    // Each core with whether the letters touching it may join it.
    let mut cores: Vec<(usize, usize, bool)> = Vec::with_capacity(found.len());
    for &(start, stop, kind) in found {
        let (start, stop) = (start as usize, stop as usize);
        if kind == ClaimKind::Date || letters(&chars[start..stop]) <= FIGURE_SPAN_LETTERS {
            cores.push((start, stop, true));
            continue;
        }
        let mut at = start;
        while at < stop {
            if chars[at].is_alphabetic() {
                at += 1;
                continue;
            }
            let end = chars[at..stop]
                .iter()
                .position(|c| c.is_alphabetic())
                .map_or(stop, |n| at + n);
            if chars[at..end].iter().any(|c| c.is_numeric()) {
                cores.push((at, end, false));
            }
            at = end;
        }
    }
    let mut atoms: Vec<(usize, usize)> = cores
        .into_iter()
        .map(|(mut start, mut stop, unit)| {
            let before = chars[..start]
                .iter()
                .rev()
                .take_while(|c| c.is_alphabetic())
                .count();
            if unit && before <= FIGURE_UNIT_LETTERS {
                start -= before;
            }
            let after = chars[stop..]
                .iter()
                .take_while(|c| c.is_alphabetic())
                .count();
            if unit && after <= FIGURE_UNIT_LETTERS {
                stop += after;
            }
            // `12\u{A0}kg`: the no-break space and a listed unit.
            if chars.get(stop) == Some(&'\u{A0}') {
                let unit = unit_len(&chars[stop + 1..]);
                if unit > 0 {
                    stop += 1 + unit;
                }
            }
            // `12.5mg/kg`, `12.5\u{A0}mg/kg`: a slash and a listed unit that ends there (not
            // `/USD200` or `/B2`, which start the next figure or a word) belong to the figure.
            if chars.get(stop) == Some(&'/') {
                let unit = unit_len(&chars[stop + 1..]);
                // A superscript digit after the unit is its power (`m/s²`), not the start of the
                // next figure; every other numeral still is one.
                let next = chars.get(stop + 1 + unit);
                if unit > 0
                    && !next.is_some_and(|&c| {
                        c.is_numeric()
                            && !matches!(
                                c,
                                '\u{00B2}' | '\u{00B3}' | '\u{00B9}' | '\u{2070}' | '\u{2074}'
                                    ..='\u{2079}'
                            )
                    })
                {
                    stop += 1 + unit;
                }
            }
            (start, stop)
        })
        .collect();
    atoms.sort_unstable();
    let mut merged: Vec<(usize, usize)> = Vec::with_capacity(atoms.len());
    for (start, stop) in atoms {
        match merged.last_mut() {
            Some(last) if start <= last.1 => last.1 = last.1.max(stop),
            _ => merged.push((start, stop)),
        }
    }
    merged
}

/// Where a renderer may break a line in `run`, a token of a table cell that holds a numeral: the
/// code-point offsets before which a break is allowed. Never inside a figure the scanner finds
/// (with the unit letters touching it), nor between a leading sign, comparison sign or currency
/// symbol and its figure, nor beside a comma (a comma is a digit separator the scanner may split
/// a long figure at, `-1012,456.890,2`). Between two figures one break goes after the gap's own
/// dash, arrow, slash or semicolon, before a sign that leads the next figure (`+`, `\u{00B1}`,
/// `<`, `\u{2264}`, `\u{2248}`, a currency symbol) and after a currency symbol that is the
/// previous figure's unit. A stretch of letters outside a figure breaks at every character, like
/// any word. Empty when the scan is too long.
pub(crate) fn figure_breaks(run: &str, ranges: bool) -> Vec<u32> {
    // The parts of a date are inside the date's own span, not figures of their own.
    let Ok(found) = spans(run, |role, _| role != NumberRole::DatePart) else {
        return Vec::new();
    };
    let chars: Vec<char> = run.chars().collect();
    let atoms = figure_atoms(&found, &chars);
    let mut breaks: Vec<u32> = Vec::new();
    if atoms.is_empty() {
        breaks.extend(1..chars.len() as u32);
        return breaks;
    }
    // The stretches outside the figures: before the first, between two, after the last.
    for (i, region) in std::iter::once(0)
        .chain(atoms.iter().map(|&(_, stop)| stop))
        .zip(atoms.iter().map(|&(start, _)| start).chain([chars.len()]))
        .enumerate()
    {
        let (from, to) = region;
        let gap = &chars[from..to];
        if gap.is_empty() {
            continue;
        }
        let (first, last) = (i == 0, i == atoms.len());
        let letters = gap.iter().any(|c| c.is_alphabetic());
        // The currency symbols right after the figure before are its unit, the signs and
        // currency symbols right before the figure after belong to it.
        let unit = if first {
            0
        } else {
            gap.iter().take_while(|&&c| is_currency(c)).count()
        };
        let leads = if last {
            0
        } else {
            let mut leads = gap
                .iter()
                .rev()
                .take_while(|&&c| leads_figure(c))
                .count()
                .min(gap.len() - unit);
            // `5~10`: a tilde touching the figure before it is a range, not "about" the next.
            if !first && leads == gap.len() - unit && gap.get(unit) == Some(&'~') {
                leads -= 1;
            }
            leads
        };
        let end = gap.len() - leads;
        if !letters {
            // Between two figures: one break. Before the first or after the last: none.
            if !first && !last && !gap.contains(&',') {
                breaks.push((from + end) as u32);
            }
            continue;
        }
        for at in unit..=end {
            let beside_comma = (at > 0 && gap[at - 1] == ',') || gap.get(at) == Some(&',');
            // A break before the gap's first character is a break after the figure before it; one
            // after its last is a break before the figure after it. Neither exists at the ends.
            let outside = (first && at == 0) || (last && at == gap.len());
            if !beside_comma && !outside {
                breaks.push((from + at) as u32);
            }
        }
    }
    if ranges {
        breaks.extend(range_breaks(&found, &chars));
    }
    breaks.sort_unstable();
    breaks.dedup();
    breaks
}

/// The longest date span `range_breaks` looks into (shortcut: a longer one is never split, which
/// bounds the rescans; raise it when a real date range is longer).
const RANGE_SPAN_MAX: usize = 64;

/// The break after the en or em dash of each date range in `found` (`1/2/2569\u{2013}31/12/2569`),
/// where each side of the dash is one whole date. The scanner reads a range as a single date span,
/// so nothing else splits it, and a cell too narrow for the whole range was refused. A span whose
/// second part holds no date (`FY2024\u{2013}26`) stays whole. The dash ends the first piece (a line
/// breaks after a dash); the slash and hyphen of a date are no break.
fn range_breaks(found: &[(u32, u32, ClaimKind)], chars: &[char]) -> Vec<u32> {
    date_ranges(found, chars)
        .into_iter()
        .map(|(_, _, after)| after as u32)
        .collect()
}

/// Each date range in `found` as its span and the offset after its dash: both sides of the dash
/// one whole date, which a stretch longer than `RANGE_SPAN_MAX` never is.
fn date_ranges(found: &[(u32, u32, ClaimKind)], chars: &[char]) -> Vec<(usize, usize, usize)> {
    let ctx = scan_ctx();
    let one_date = |part: &[char]| {
        let text: String = part.iter().collect();
        find_dates(&text, &ctx).is_ok_and(
            |dates| matches!(dates.as_slice(), [d] if d.start == 0 && d.end as usize == part.len()),
        )
    };
    let mut out = Vec::new();
    for &(start, stop, _) in found.iter().filter(|f| f.2 == ClaimKind::Date) {
        let (start, stop) = (start as usize, stop as usize);
        if stop - start > RANGE_SPAN_MAX {
            continue;
        }
        for at in start + 1..stop.saturating_sub(1) {
            if matches!(chars[at], '\u{2013}' | '\u{2014}')
                && one_date(&chars[start..at])
                && one_date(&chars[at + 1..stop])
            {
                out.push((start, stop, at + 1));
            }
        }
    }
    out
}

/// The date ranges of `text` with a Thai month name (`1 \u{0E21}.\u{0E04}. 2569\u{2013}31
/// \u{0E18}.\u{0E04}. 2569`) that can be tied (#280): each as its code-point span and the offset
/// after its dash and the spaces that follow it. The run of a table cell ends at each letter and
/// each space, so `figure_breaks` never reads such a range whole. A range is a span with one dash
/// between two single dates (spaces around the dash allowed), or a bare first day and a date
/// (`1\u{2013}31 \u{0E21}.\u{0E04}. 2569`); a chain of dates, a span in a URL and a pair of years
/// with an era (`\u{0E1E}.\u{0E28}. 2567\u{2013}\u{0E1E}.\u{0E28}. 2569`) are none. Empty when the scan is too long.
pub(crate) fn month_date_ranges(text: &str) -> Vec<(usize, usize, usize)> {
    if !text.contains(['\u{2013}', '\u{2014}']) {
        return Vec::new();
    }
    let Ok(found) = spans(text, |_, _| false) else {
        return Vec::new();
    };
    let chars: Vec<char> = text.chars().collect();
    let ctx = scan_ctx();
    let dash = |c: char| matches!(c, '\u{2013}' | '\u{2014}');
    // One date that names a day or a month: no year alone, no era, no range inside it.
    let date = |part: &[char]| {
        let text: String = part.iter().collect();
        find_dates(&text, &ctx).is_ok_and(|dates| {
            matches!(dates.as_slice(), [d] if d.start == 0
                && d.end as usize == part.len()
                && matches!(d.value, DateValue::Day { .. } | DateValue::Month { .. }))
        })
    };
    let bare_day = |part: &[char]| {
        (1..=2).contains(&part.len()) && part.iter().all(|&c| katwork_thai::fold_digit(c).is_some())
    };
    // A span that a letter, a digit or a mark of an address (`/`, `\`, `.`, `_`, `-`, `:`, `=`)
    // touches is part of a word, a host, a path or a file name, not a date of a table: only
    // spaces, brackets, quotes and sentence punctuation may be next to it.
    let apart = |at: usize| {
        at >= chars.len() || {
            let c = chars[at];
            c.is_whitespace()
                || matches!(
                    c,
                    '(' | ')'
                        | '['
                        | ']'
                        | '{'
                        | '}'
                        | ','
                        | ';'
                        | '!'
                        | '?'
                        | '"'
                        | '\''
                        | '\u{201C}'
                        | '\u{201D}'
                        | '\u{2018}'
                        | '\u{2019}'
                        | '\u{00AB}'
                        | '\u{00BB}'
                )
        }
    };
    // The scanner reads `a~b` and `a ถึง b` as one date hit, so an endpoint that holds such a
    // connector is a range itself: a chain.
    let joined = |part: &[char]| {
        let text: String = part.iter().collect();
        text.contains(['~', '\u{2192}', '-'])
            // `1ม.ค.69/2ม.ค.69` is read as one interval: two dates, not one endpoint.
            || text
                .split('/')
                .filter(|piece| find_dates(piece, &ctx).is_ok_and(|dates| !dates.is_empty()))
                .count()
                > 1
            || [
                "\u{0E16}\u{0E36}\u{0E07}",
                "\u{0E08}\u{0E19}\u{0E01}\u{0E23}\u{0E30}\u{0E17}\u{0E31}\u{0E48}\u{0E07}",
            ]
            .iter()
            .any(|word| text.contains(word))
            || text
                .split(|c: char| !c.is_alphabetic() || ('\u{0E01}'..='\u{0E7F}').contains(&c))
                .any(|word| {
                    ["to", "through", "thru", "till", "until", "up"]
                        .iter()
                        .any(|w| word.eq_ignore_ascii_case(w))
                })
    };
    if !found.iter().any(|f| f.2 == ClaimKind::Date) {
        return Vec::new();
    }
    // The facts about the cell that every range and every enclosing bracket pair asks for, worked
    // out once, so a cell nested thousands deep costs time and memory linear in its length.
    let n = chars.len();
    let space = |i: usize| chars[i].is_whitespace();
    let mut token_start = vec![0usize; n];
    let mut token_end = vec![0usize; n];
    for i in 0..n {
        token_start[i] = if space(i) {
            i
        } else if i > 0 && !space(i - 1) {
            token_start[i - 1]
        } else {
            i
        };
    }
    for i in (0..n).rev() {
        token_end[i] = if space(i) {
            i
        } else if i + 1 < n && !space(i + 1) {
            token_end[i + 1]
        } else {
            i + 1
        };
    }
    // Prefix counts: marks of an address, `www.`, question marks and a `.` before a letter.
    let (mut mark, mut www, mut ques, mut dot) = (
        vec![0usize; n + 1],
        vec![0usize; n + 1],
        vec![0usize; n + 1],
        vec![0usize; n + 1],
    );
    let mut last_kept = vec![usize::MAX; n];
    for i in 0..n {
        mark[i + 1] = mark[i] + usize::from(matches!(chars[i], '/' | '\\' | '@' | '='));
        www[i + 1] = www[i] + usize::from(chars[i..].starts_with(&['w', 'w', 'w', '.']));
        ques[i + 1] = ques[i] + usize::from(chars[i] == '?');
        dot[i + 1] = dot[i]
            + usize::from(chars[i] == '.' && chars.get(i + 1).is_some_and(|c| c.is_alphanumeric()));
        last_kept[i] = if matches!(chars[i], '?' | ')' | ']' | '}') {
            if i > 0 { last_kept[i - 1] } else { usize::MAX }
        } else {
            i
        };
    }
    // A token's piece `[a, b)` holds a mark of an address (`/`, `\`, `@`, `=`, `www.`).
    let address =
        |(a, b): (usize, usize)| mark[b] - mark[a] > 0 || (b >= a + 4 && www[b - 3] - www[a] > 0);
    // A `?` ends a sentence only at the end of its own token, before any closing brackets.
    let query_before = |(a, b): (usize, usize)| ques[b] - ques[a] > 0;
    let query_after = |(a, b): (usize, usize)| {
        b > a && last_kept[b - 1] != usize::MAX && last_kept[b - 1] >= a && {
            let kept = last_kept[b - 1] + 1;
            ques[kept] - ques[a] > 0
        }
    };
    // A file extension in the piece: a `.` and then a letter or digit.
    let extension = |(a, b): (usize, usize)| b > a && dot[b - 1] - dot[a] > 0;
    // The piece of the token that ends at `end`, and the piece that starts at `from`.
    let before = |end: usize| {
        (
            if end == 0 || space(end - 1) {
                end
            } else {
                token_start[end - 1]
            },
            end,
        )
    };
    let after = |from: usize| {
        (
            from,
            if from >= n || space(from) {
                from
            } else {
                token_end[from]
            },
        )
    };
    // Matching brackets of the whole cell text: each pair, its parent pair and the innermost pair
    // around every position. A pair is bad when its opening or closing token says "address".
    let mut pairs: Vec<(usize, usize)> = Vec::new();
    let (mut opener_pair, mut closer_pair) = (vec![usize::MAX; n], vec![usize::MAX; n]);
    let mut openers: Vec<usize> = Vec::new();
    for (i, &c) in chars.iter().enumerate() {
        if matches!(c, '(' | '[' | '{') {
            openers.push(i);
        } else if matches!(c, ')' | ']' | '}')
            && let Some(open) = openers.pop()
        {
            opener_pair[open] = pairs.len();
            closer_pair[i] = pairs.len();
            pairs.push((open, i));
        }
    }
    let mut parent = vec![usize::MAX; pairs.len()];
    let mut cover = vec![usize::MAX; n];
    let mut stack: Vec<usize> = Vec::new();
    for i in 0..n {
        cover[i] = stack.last().copied().unwrap_or(usize::MAX);
        if opener_pair[i] != usize::MAX {
            parent[opener_pair[i]] = cover[i];
            stack.push(opener_pair[i]);
        } else if closer_pair[i] != usize::MAX {
            stack.pop();
        }
    }
    // Inner pairs close first, so a parent has the larger id: a pair is bad when it or any pair
    // around it is.
    let mut bad = vec![false; pairs.len()];
    for id in (0..pairs.len()).rev() {
        let (open, close) = pairs[id];
        let (opening, closing) = (before(open + 1), after(close));
        bad[id] = address(opening)
            || address(closing)
            || query_before(opening)
            || query_after(closing)
            || extension(closing)
            || (parent[id] != usize::MAX && bad[parent[id]]);
    }
    let mut out = Vec::new();
    for &(start, stop, _) in found.iter().filter(|f| f.2 == ClaimKind::Date) {
        let (start, stop) = (start as usize, stop as usize);
        if stop - start > RANGE_SPAN_MAX || !(start == 0 || apart(start - 1)) || !apart(stop) {
            continue;
        }
        // Brackets and a `?` next to the range do not hide an address: the whole token it is in
        // (up to the spaces around it) is a file name, a path or an address when it holds a mark
        // of one, or a file extension after the closing bracket. The spaces inside a bracketed
        // span do not end the token: its bracket opens a token (`docs/(`) and closes one (`).pdf`).
        // Every enclosing bracket pair of the whole cell text counts; the pairs that close inside
        // the range (at most RANGE_SPAN_MAX of them) do not enclose it.
        let (own_before, own_after) = (before(start), after(stop));
        let mut pair = cover[start];
        while pair != usize::MAX && pairs[pair].1 < stop {
            pair = parent[pair];
        }
        let hidden = address(own_before)
            || address(own_after)
            || query_before(own_before)
            || query_after(own_after)
            || if pair == usize::MAX {
                extension(own_after)
            } else {
                bad[pair]
            };
        if hidden {
            continue;
        }
        let dashes: Vec<usize> = (start + 1..stop.saturating_sub(1))
            .filter(|&at| dash(chars[at]))
            .collect();
        let &[at] = dashes.as_slice() else {
            continue;
        };
        let left_end = (start..at)
            .rev()
            .find(|&i| !chars[i].is_whitespace())
            .map_or(start, |i| i + 1);
        let right_start = (at + 1..stop)
            .find(|&i| !chars[i].is_whitespace())
            .unwrap_or(stop);
        let (left, right) = (&chars[start..left_end], &chars[right_start..stop]);
        let has_letter = chars[start..stop].iter().any(|&c| {
            ('\u{0E01}'..='\u{0E7F}').contains(&c) && !('\u{0E50}'..='\u{0E59}').contains(&c)
        });
        if has_letter
            && !joined(left)
            && !joined(right)
            && date(right)
            && (date(left) || bare_day(left))
        {
            out.push((start, stop, right_start));
        }
    }
    out
}

fn is_currency(c: char) -> bool {
    use unicode_properties::{GeneralCategory, UnicodeGeneralCategory};
    c.general_category() == GeneralCategory::CurrencySymbol
}

/// Runs of numerals the scanners do not read, outside every figure they found: digits that
/// `fold_digit` does not map (math, superscript and other scripts' digits), fractions such as
/// `½`, circled and Roman numerals, and digits carrying a combining mark (`5\u{301}000`). A
/// reader sees a figure in each, so each is recorded whole.
fn unfolded_numerals(run: &str, found: &[(u32, u32, ClaimKind)]) -> Vec<(u32, u32)> {
    use unicode_properties::{GeneralCategory, UnicodeGeneralCategory};
    let mut out = Vec::new();
    let mut start: Option<(u32, bool)> = None;
    let mut at = 0u32;
    for c in run.chars() {
        let mark = matches!(
            c.general_category(),
            GeneralCategory::NonspacingMark | GeneralCategory::EnclosingMark
        );
        if c.is_numeric() || (mark && start.is_some()) {
            let odd = mark || katwork_thai::fold_digit(c).is_none();
            start = Some(match start {
                Some((s, seen)) => (s, seen || odd),
                None => (at, odd),
            });
        } else if let Some((s, odd)) = start.take()
            && odd
        {
            out.push((s, at));
        }
        at += 1;
    }
    if let Some((s, true)) = start {
        out.push((s, at));
    }
    // Drop a run inside a figure already found. Both lists ascend by start: walk them together,
    // keeping the furthest end of the figures that start at or before the run.
    let mut next = 0;
    let mut furthest = 0u32;
    out.retain(|&(s, e)| {
        while next < found.len() && found[next].0 <= s {
            furthest = furthest.max(found[next].1);
            next += 1;
        }
        e > furthest
    });
    out
}

/// `spans`, each with its text: up to `UNCITED_CONTEXT` code points of the run on each side.
fn figures(run: &str) -> Result<Vec<(u32, u32, ClaimKind, String)>, TooLong> {
    #[cfg(test)]
    FIGURE_RUNS.set(FIGURE_RUNS.get() + 1);
    let mut ends = clause_ends(run);
    let (mut start, mut end, mut clause) = (0, 0, None);
    let mut offsets = None;
    let found = spans(run, |role, number| match role {
        NumberRole::Quantity | NumberRole::Code | NumberRole::Time => true,
        NumberRole::DatePart => false,
        NumberRole::Ordinal => {
            let offsets = offsets.get_or_insert_with(|| {
                run.char_indices()
                    .map(|(at, _)| at)
                    .chain([run.len()])
                    .collect::<Vec<_>>()
            });
            let position = offsets[number.start as usize];
            // Numbers arrive in source order. Normalize each clause at most once.
            if position >= end {
                start = end;
                for next in ends.by_ref() {
                    end = next;
                    if position < end {
                        break;
                    }
                    start = end;
                }
                let source_start = offsets.partition_point(|&at| at < start) as u32;
                clause = Some(OrdinalClause::new(&run[start..end], source_start));
            }
            !clause
                .as_ref()
                .is_some_and(|clause| clause.names_position(number))
        }
    })?;
    if found.is_empty() {
        return Ok(Vec::new());
    }
    let bounds = Bounds::new(run);
    Ok(found
        .into_iter()
        .map(|(start, end, kind)| (start, end, kind, window(run, &bounds, start, end)))
        .collect())
}

/// The grapheme-cluster boundaries of a run: each in code points and in bytes, from 0 to the
/// run's length.
struct Bounds {
    points: Vec<usize>,
    bytes: Vec<usize>,
}

impl Bounds {
    fn new(text: &str) -> Bounds {
        let mut bounds = Bounds {
            points: Vec::new(),
            bytes: Vec::new(),
        };
        let mut at = 0;
        for (byte, grapheme) in text.grapheme_indices(true) {
            bounds.points.push(at);
            bounds.bytes.push(byte);
            at += grapheme.chars().count();
        }
        bounds.points.push(at);
        bounds.bytes.push(text.len());
        bounds
    }
}

/// Code points `start..end` of `run` with up to `UNCITED_CONTEXT` code points on each side, cut
/// at grapheme boundaries, trimmed, and at most `MAX_CLAIM_CHARS` long. Logarithmic in the run's
/// length, so a run of many figures costs no more than its scan.
fn window(run: &str, bounds: &Bounds, start: u32, end: u32) -> String {
    let (start, end) = (start as usize, end as usize);
    let points = &bounds.points;
    // The first boundary at most `UNCITED_CONTEXT` before `start`, and the last at most that
    // far after `end`; a figure's own ends are boundaries.
    let from = points
        .partition_point(|&b| b + UNCITED_CONTEXT < start)
        .min(points.partition_point(|&b| b < start));
    let to = points
        .partition_point(|&b| b <= end + UNCITED_CONTEXT)
        .saturating_sub(1)
        .max(points.partition_point(|&b| b < end));
    let to = to.min(points.len() - 1);
    let text = &run[bounds.bytes[from]..bounds.bytes[to]];
    text.trim().chars().take(MAX_CLAIM_CHARS).collect()
}

/// Every figure and date a Kat wrote outside a claim, as uncited claims, in document order:
/// the title (`block:0`); the `Text` inlines of headings, paragraphs, list items and table cells
/// (`block:<n>`); a sheet's name (`sheet:<Name>`), each non-claim string cell, and every
/// `{"number"}` cell, recorded whole as its decimal string (`cell:<Sheet>!<A1>`). A pure
/// function of the content: what a renderer drew never changes what is recorded.
pub fn uncited_claims(content: &WrittenContent) -> Result<Vec<UncitedFigure>, TooLong> {
    walk_content(content, |_| Ok(()))
}

/// Why `uncited_claims_within` stopped.
#[derive(Debug)]
pub enum ScanStop {
    /// More figures than the budget.
    Cap,
    /// The text is over `MAX_SCAN_CODE_POINTS`.
    TooLong,
    /// The pool's deadline, cancel token or memory budget (`deadline::check`).
    Doc(DocError),
}

impl From<TooLong> for ScanStop {
    fn from(_: TooLong) -> Self {
        Self::TooLong
    }
}

/// `uncited_claims`, stopping as soon as more than `budget` figures are found. It checks before
/// each block (each sheet row) and once at the end, so it reads at most one block past the
/// budget, and it polls the pool's deadline at the same places. Under the budget its output is
/// `uncited_claims`'s.
pub fn uncited_claims_within(
    content: &WrittenContent,
    budget: usize,
) -> Result<Vec<UncitedFigure>, ScanStop> {
    walk_content(content, |found| {
        deadline::check().map_err(ScanStop::Doc)?;
        if found > budget {
            return Err(ScanStop::Cap);
        }
        Ok(())
    })
}

/// The scan behind both: `step(figures so far)` runs before each block and once at the end.
fn walk_content<E: From<TooLong>>(
    content: &WrittenContent,
    mut step: impl FnMut(usize) -> Result<(), E>,
) -> Result<Vec<UncitedFigure>, E> {
    let mut walk = Walk {
        after: 0,
        out: Vec::new(),
    };
    match content {
        WrittenContent::Doc(doc) => {
            if let Some(title) = &doc.title {
                walk.scan(title, "block:0")?;
            }
            for (index, block) in doc.blocks.iter().enumerate() {
                step(walk.out.len())?;
                let location = format!("block:{}", index + 1);
                for inlines in block_runs(block) {
                    walk.inlines(inlines, &location)?;
                }
            }
        }
        WrittenContent::Sheets(sheets) => {
            for sheet in sheets {
                walk.scan(&sheet.name, &format!("sheet:{}", sheet.name))?;
                for (r, row) in sheet.rows.iter().enumerate() {
                    step(walk.out.len())?;
                    for (c, cell) in row.iter().enumerate() {
                        match cell {
                            CellSpec::Empty => {}
                            CellSpec::Text(text) => {
                                walk.scan(text, &cell_location(&sheet.name, r, c))?;
                            }
                            CellSpec::Number(NumberCell { number }) => walk.push(
                                ClaimKind::Number,
                                number.clone(),
                                &cell_location(&sheet.name, r, c),
                            ),
                            CellSpec::Claim(_) => walk.after += 1,
                        }
                    }
                }
            }
        }
    }
    step(walk.out.len())?;
    Ok(walk.out)
}

/// The final ordinal of each of `claims` cited claims, numbered in one sequence with `uncited`
/// in document order, from 1.
pub fn cited_ordinals(claims: usize, uncited: &[UncitedFigure]) -> Vec<u32> {
    let mut before = 0usize;
    (0..claims)
        .map(|k| {
            while before < uncited.len() && uncited[before].after_claims as usize <= k {
                before += 1;
            }
            (k + 1 + before) as u32
        })
        .collect()
}

/// The uncited figures with their final ordinals.
pub fn number_uncited(uncited: Vec<UncitedFigure>) -> Vec<PlacedClaim> {
    uncited
        .into_iter()
        .enumerate()
        .map(|(j, figure)| PlacedClaim {
            ordinal: (j + 1) as u32 + figure.after_claims,
            ..figure.claim
        })
        .collect()
}

#[cfg(test)]
mod tests;

//! PDF reports through Typst, with a Thai profile (SP2a Task 32).
//!
//! `render_pdf_report` turns a Kat's `DocContent` into an A4 PDF/A-2b file with KatWork's own
//! template (`report.typ`) and World (`typst_world`): the content reaches Typst as data, never
//! as markup, so a Kat's text is always literal. It then reads the PDF back with the PDF
//! reader to find the page each cited claim is on. Trust core: the witness `OwnPdf` lets
//! read-back accept Typst's `/ActualText` Thai blocks for exactly the bytes exported here.
use std::collections::{BTreeMap, BTreeSet, HashMap};

use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use typst::foundations::{Datetime, Dict, Label};
use typst::introspection::{Location, MetadataElem, Tag};
use typst::layout::{Frame, FrameItem, Transform};
use typst::model::TableCell;
use typst::utils::PicoStr;
use typst::visualize::Geometry;
use typst_layout::PagedDocument;
use typst_pdf::{PdfOptions, PdfStandard, PdfStandards, Timestamp};

use super::pdf_layer::StrayMarks;
use super::{
    Block, DocError, DocLimits, Locator, MediaKind, PageInfo, Rendered,
    content::{
        ClaimSpec, ContentBlock, DocContent, Inline, PlacedClaim, UNIT_WINDOW, WrittenContent,
        block_runs, cited_ordinals, claim_specs, clean_text, first_stray_in_run, is_bidi_control,
        uncited_claims, unit_len,
    },
    deadline,
    tools::PdfPages,
    typst_world::{self, DeadlineStop, ReportWorld},
};
use crate::{evidence::citation::CitationRow, ids::CitationId};

/// Proof that a PDF's bytes are the ones `render_pdf_report` exported from KatWork's own
/// template and bundled fonts. Only this module can make one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnPdf {
    sha256: [u8; 32],
}

impl OwnPdf {
    fn of(bytes: &[u8]) -> OwnPdf {
        OwnPdf {
            sha256: Sha256::digest(bytes).into(),
        }
    }

    /// Whether `bytes` are exactly the bytes this witness was made for.
    pub(crate) fn vouches_for(&self, bytes: &[u8]) -> bool {
        self.sha256 == <[u8; 32]>::from(Sha256::digest(bytes))
    }
}

/// A witness for tests of read-back inside this crate.
#[cfg(test)]
pub(crate) fn own_pdf_for_test(bytes: &[u8]) -> OwnPdf {
    OwnPdf::of(bytes)
}

/// Citation references one report may hold: each is a footnote, and Typst lays footnotes out in
/// up to five passes.
pub const MAX_FOOTNOTES: usize = 2_000;

// Generous: the estimate is a lower bound of the real page count (test
// `page_estimate_never_exceeds_the_real_page_count`), so it refuses only content far past the
// cap.
const CHARS_PER_PAGE: usize = 4_000;
const ROWS_PER_PAGE: usize = 60;
const FOOTNOTES_PER_PAGE: usize = 60;
/// The most characters in one run of figures in a table cell. A run that long fills far more than
/// a row can hold, and the PDF writer fails on one of tens of thousands (`1–` repeated): it is
/// refused as `overflow` before the render, as a figure too wide for its cell is after it.
const MAX_CELL_FIGURE_CHARS: usize = 4_000;

/// A lower bound of the pages `content` lays out to, from its characters, table rows and
/// footnotes (floor division, so it never passes the real count).
pub fn page_estimate(content: &DocContent) -> usize {
    let mut chars = content.title.as_ref().map_or(0, |t| t.chars().count());
    let mut rows = 0usize;
    let mut footnotes = 0usize;
    for block in &content.blocks {
        if let ContentBlock::Table { header, rows: body } = block {
            rows += body.len() + usize::from(!header.is_empty());
        }
        for inlines in block_runs(block) {
            for inline in inlines {
                match inline {
                    Inline::Text(text) => chars += text.chars().count(),
                    Inline::Claim(c) => {
                        chars += c.claim.text.chars().count();
                        footnotes += c.claim.cite.len();
                    }
                }
            }
        }
    }
    chars / CHARS_PER_PAGE + rows / ROWS_PER_PAGE + footnotes / FOOTNOTES_PER_PAGE
}

/// Removes the word joiner (U+2060) from every text of `content`. The template adds its own where
/// it keeps a sign with its digits, the fonts have no glyph for it, and the scanner and `match_key`
/// read a figure through it, so a joiner a Kat (or a PDF it copied from) wrote is dropped rather
/// than refused. Run by the tool before `check_doc`, so what is recorded is what is drawn.
pub fn strip_word_joiners(content: &mut DocContent) {
    fn strip(text: &mut String) {
        if text.contains('\u{2060}') {
            text.retain(|c| c != '\u{2060}');
        }
    }
    fn inlines(inlines: &mut [Inline]) {
        for inline in inlines {
            match inline {
                Inline::Text(text) => strip(text),
                Inline::Claim(c) => strip(&mut c.claim.text),
            }
        }
    }
    content.title.iter_mut().for_each(strip);
    for block in &mut content.blocks {
        match block {
            ContentBlock::Heading { text, .. } | ContentBlock::Paragraph { text } => inlines(text),
            ContentBlock::List { items, .. } => items.iter_mut().for_each(|i| inlines(i)),
            ContentBlock::Table { header, rows } => header
                .iter_mut()
                .chain(rows.iter_mut().flatten())
                .for_each(|cell| inlines(cell)),
        }
    }
}

/// Refuses content the bundled fonts cannot show: the first character no font has a glyph for
/// is the error, `unsupported_character U+XXXX`, never the text itself. A Thai mark with no
/// consonant under it (`stray_thai_mark U+XXXX`, by the rule `check_page` applies to the text
/// layer) is refused too: it makes the page's text layer suspect, and a claim after it on a
/// block Typst writes with `/ActualText` then cannot be read back, which failed as `Internal`.
/// Run by the tool after `check_doc`.
pub fn check_pdf_content(content: &DocContent) -> Result<(), String> {
    // Every run with its place: the title is `block:0`, a block is `block:<n>` from 1.
    let mut runs: Vec<(usize, Vec<(&str, bool)>)> = Vec::new();
    if let Some(title) = &content.title {
        runs.push((0, vec![(title.as_str(), false)]));
    }
    for (n, block) in content.blocks.iter().enumerate() {
        for run in block_runs(block) {
            let parts = run.iter().map(|inline| match inline {
                Inline::Text(text) => (text.as_str(), false),
                Inline::Claim(c) => (c.claim.text.as_str(), !c.claim.cite.is_empty()),
            });
            runs.push((n + 1, parts.collect()));
        }
    }
    for (at, run) in &runs {
        for (text, _) in run {
            // A soft hyphen is in the fonts but Typst may draw it as a hyphen at a line break,
            // which would put a hyphen inside a cited figure.
            if let Some(c) = text
                .chars()
                .find(|&c| c == '\u{00AD}' || !typst_world::covers(c))
            {
                return Err(format!(
                    "unsupported_character U+{:04X} block:{at}",
                    c as u32
                ));
            }
        }
    }
    // The text layer's rule reads a line, so a mark is checked against the whole of its run (a
    // paragraph, a list item or a cell), whose inlines the reader joins. A cited claim is
    // followed by its footnote marker `[n]`, so a mark right after it stands on `]`.
    for (at, run) in &runs {
        if let Some(c) = first_stray_in_run(run.iter().copied()) {
            return Err(format!("stray_thai_mark U+{:04X} block:{at}", c as u32));
        }
    }
    Ok(())
}

/// Whether `c` ends a run for `soften`: white space (but not a no-break space), a zero-width
/// space (already a break) and Thai script, whose words the line breaker already finds.
fn ends_run(c: char) -> bool {
    (c.is_whitespace() && c != '\u{00A0}')
        || c == '\u{200B}'
        || ('\u{0E00}'..='\u{0E7F}').contains(&c)
}

/// `text` with a zero-width space between the characters of every run of more than `fit` of
/// them outside Thai script and white space, so a long link or a long word breaks onto the next
/// line at any character. Typst only breaks at a space or where Unicode allows, and an
/// unbreakable run wider than its line runs off the page, where the reader hides it. The
/// zero-width space is invisible to `match_key`, so a claim still reads back whole.
fn soften(text: &str, fit: usize) -> String {
    soften_runs(text, fit, false, Draw::Old)
}

/// `text` with a zero-width space before a Thai syllable (a consonant or a leading vowel) or a
/// number, at least `fit` characters after the last break, inside a stretch of `fit` or more
/// characters that the line breaker cannot break. Never after a leading vowel (which belongs to
/// the consonant after it), never before a mark, and never inside a number shorter than `fit`.
/// The stretches are Typst's own (`LineSegmenter::new_lstm`, as `typst-layout` calls it), so a
/// name of real Thai words wraps only between words; a long file name with no break
/// (`ก่ก่ก่…`) would otherwise run off the page and be refused. A break opportunity is taken only
/// when the line is full, so words it can break are unchanged. A number of `fit - 1` digits or
/// more gets a break before it (after Thai or Latin), so it moves to a line of its own.
fn thai_breaks(text: &str, fit: usize) -> String {
    use icu_segmenter::{LineSegmenter, LineSegmenterBorrowed, options::LineBreakOptions};
    static SEGMENTER: std::sync::LazyLock<LineSegmenterBorrowed<'static>> =
        std::sync::LazyLock::new(|| LineSegmenter::new_lstm(LineBreakOptions::default()));
    let mut out = String::with_capacity(text.len());
    let mut start = 0;
    for end in SEGMENTER.segment_str(text) {
        let stretch = &text[start..end];
        if stretch.chars().count() >= fit {
            cut_thai(stretch, fit, &mut out);
        } else {
            out.push_str(stretch);
        }
        start = end;
    }
    out
}

/// `thai_breaks` for one stretch the line breaker cannot break, counted from its start.
fn cut_thai(stretch: &str, fit: usize, out: &mut String) {
    let thai = |c: char| ('\u{0E00}'..='\u{0E7F}').contains(&c);
    let digit = |c: char| ('\u{0E50}'..='\u{0E59}').contains(&c);
    let chars: Vec<char> = stretch.chars().collect();
    // Characters since the last break, and Thai digits in a row up to the current character.
    let (mut since, mut run) = (0usize, 0usize);
    let mut before: Option<char> = None;
    for (i, &c) in chars.iter().enumerate() {
        if !thai(c) {
            since = 0;
            run = 0;
        } else {
            // A syllable starts at a consonant or a leading vowel; a number starts at its first
            // digit and breaks inside only when it is itself as long as a line.
            let starts = ('\u{0E01}'..='\u{0E2E}').contains(&c)
                || ('\u{0E40}'..='\u{0E44}').contains(&c)
                || (digit(c) && (run == 0 || run >= fit));
            let leading = before.is_some_and(|b| ('\u{0E40}'..='\u{0E44}').contains(&b));
            // The first digit of a number about as long as a line: it will not fit beside what
            // is on the line before it (a year does, and is left there). Not at the start of the
            // stretch, where there is nothing to break from, and not after an ASCII digit, which
            // is one number with it.
            let long = digit(c)
                && before.is_some_and(|b| !b.is_ascii_digit())
                && chars[i..].iter().take_while(|&&d| digit(d)).count() >= fit - 1;
            if starts && !leading && (since >= fit || long) {
                out.push('\u{200B}');
                since = 0;
                run = 0;
            }
            since += 1;
            run = if digit(c) { run + 1 } else { 0 };
        }
        before = Some(c);
        out.push(c);
    }
}

/// Main's `thai_breaks`, which `render_pdf_report` falls back to when a draw with the word-aware
/// breaks overflows (they change where Typst finds its own boundaries, so main's draw is the last
/// fallback). `text` with a zero-width space before a Thai syllable (a consonant or a leading
/// vowel) or a number, at least `fit` characters after the last break in a run of Thai script. Never after a
/// leading vowel (which belongs to the consonant after it), never before a mark, and never inside
/// a number shorter than `fit`. The line breaker finds the breaks of real Thai words; a long file
/// name with none (`ก่ก่ก่…`) would otherwise run off the page and be refused. A break
/// opportunity is taken only when the line is full, so words it can break are unchanged.
fn thai_breaks_whole(text: &str, fit: usize) -> String {
    let thai = |c: char| ('\u{0E00}'..='\u{0E7F}').contains(&c);
    let digit = |c: char| ('\u{0E50}'..='\u{0E59}').contains(&c);
    let mut out = String::with_capacity(text.len());
    // Characters since the last break, and Thai digits in a row up to the current character.
    let (mut since, mut run) = (0usize, 0usize);
    let mut before: Option<char> = None;
    for c in text.chars() {
        if !thai(c) {
            since = 0;
            run = 0;
        } else {
            // A syllable starts at a consonant or a leading vowel; a number starts at its first
            // digit and breaks inside only when it is itself as long as a line.
            let starts = ('\u{0E01}'..='\u{0E2E}').contains(&c)
                || ('\u{0E40}'..='\u{0E44}').contains(&c)
                || (digit(c) && (run == 0 || run >= fit));
            let leading = before.is_some_and(|b| ('\u{0E40}'..='\u{0E44}').contains(&b));
            if starts && since >= fit && before.is_some_and(thai) && !leading {
                out.push('\u{200B}');
                since = 0;
                run = 0;
            }
            since += 1;
            run = if digit(c) { run + 1 } else { 0 };
        }
        before = Some(c);
        out.push(c);
    }
    out
}

/// Whether `c` may be part of a figure: the characters `uncited_claims` reads as one, and the
/// set the template reserves a column's width for (`figure_runs`). A numeral of any script
/// (Thai digits, superscripts, fractions), the ASCII signs and separators, a combining mark, a
/// private-use code point, the spaces that group digits, and any other non-ASCII punctuation or
/// symbol: U+2212 and the other minus signs, curly quotes, the middle dot, Arabic separators and
/// U+FFFD. Wider than the scanner's own rule on purpose (it takes dashes and arrows too): a
/// column reserved for too much only costs width. A test holds it to the scanner.
pub(crate) fn is_figure_char(c: char) -> bool {
    use unicode_properties::{GeneralCategory as G, UnicodeGeneralCategory};
    if c.is_ascii() {
        return c.is_ascii_digit() || ",.+%$'`-".contains(c);
    }
    c.is_numeric()
        || matches!(c, '\u{2007}'..='\u{200A}' | '\u{202F}')
        || matches!(
            c.general_category(),
            G::NonspacingMark
                | G::SpacingMark
                | G::EnclosingMark
                | G::PrivateUse
                | G::ConnectorPunctuation
                | G::DashPunctuation
                | G::OpenPunctuation
                | G::ClosePunctuation
                | G::InitialPunctuation
                | G::FinalPunctuation
                | G::OtherPunctuation
                | G::MathSymbol
                | G::CurrencySymbol
                | G::ModifierSymbol
                | G::OtherSymbol
        )
}

/// Whether `run` (grapheme clusters) is a figure: figure characters only, with a numeral.
fn is_figure(run: &[&str]) -> bool {
    run.iter().any(|c| c.chars().any(|c| c.is_numeric()))
        && run.iter().all(|c| c.chars().all(is_figure_char))
}

/// The figures of `text`, as the template draws them: each maximal run of figure characters
/// that holds a numeral. The template gives a figure's column that width, so a figure is never
/// split (the column is as wide as it) or drawn over the next cell.
fn figure_runs(text: &str) -> Vec<String> {
    use unicode_segmentation::UnicodeSegmentation;
    let mut runs = Vec::new();
    let mut run: Vec<&str> = Vec::new();
    let text = text.replace('\u{2060}', "");
    for cluster in text.graphemes(true).chain(std::iter::once(" ")) {
        if cluster.chars().all(is_figure_char) {
            run.push(cluster);
        } else {
            if is_figure(&run) {
                runs.push(run.concat());
            }
            run.clear();
        }
    }
    runs
}

/// `text` without the zero-width spaces and joiners (U+200B to U+200D) between two figure
/// characters, however many in a row: a place Typst may break a figure at, and one the scanner
/// reads the figure through.
fn drop_joined_zero_widths(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let zero = |c: &char| matches!(c, '\u{200B}'..='\u{200D}');
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < chars.len() {
        if !zero(&chars[i]) {
            out.push(chars[i]);
            i += 1;
            continue;
        }
        let end = i + chars[i..].iter().take_while(|c| zero(c)).count();
        let figure = |at: Option<&char>| at.copied().is_some_and(is_figure_char);
        if !(i > 0 && figure(chars.get(i - 1)) && figure(chars.get(end))) {
            out.extend(&chars[i..end]);
        }
        i = end;
    }
    out
}

/// What the last draw of this thread learned, for `render_pdf_report`'s decision to draw again:
/// why it failed, if a split cited row can cause that, and what its scan found. Thread-local
/// state of one synchronous render: set by `draw` and `render_once`, read by `render_pdf_report`
/// on the same thread, never held across an `await` or a thread hop (the renderer runs on one
/// pool thread from start to end).
#[derive(Default)]
struct Retry {
    cause: Option<Cause>,
    /// The scan of the draw: `None` when the draw failed before it ran, which is not a row
    /// without tags.
    seen: Option<Seen>,
}

/// A failure a table row broken across a page can cause.
#[derive(Clone, Copy)]
enum Cause {
    /// The PDF export failed (an error of the writer, or a panic in it). A split cited row is
    /// the cause only if the scan found one the writer cannot tag, so a report with none (a
    /// glyph PDF/A cannot hold) is not drawn again.
    Export,
    /// The claim that did not read back is in this `(group, row)` of a table.
    Claim((usize, usize)),
}

struct Seen {
    /// The `(group, row)` of each table row the scan found split across pages.
    split: BTreeSet<(usize, usize)>,
    /// The `(group, row)` of each table row with a tagged cell.
    tagged: BTreeSet<(usize, usize)>,
}

thread_local! {
    static RETRY: std::cell::RefCell<Retry> = const {
        std::cell::RefCell::new(Retry { cause: None, seen: None })
    };
}

// Characters `join_figure_units` examined for a unit: a test bounds the work of one call.
#[cfg(test)]
thread_local! {
    static UNIT_SCAN_STEPS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
thread_local! {
    // Hooks that act only on the tied draw (the draw given widths to tie to): each makes it fail
    // inside as a compile error would, time out, or panic; `NARROW_TIE` sends every measured
    // width over 150 pt halved (halving a figure column too makes Typst's own overflow check
    // refuse the tied draw before the line guard is reached), so that the tied layout is worse
    // than main's.
    static FAIL_TIED_DRAW: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static TIMEOUT_TIED_DRAW: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static PANIC_TIED_DRAW: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static NARROW_TIE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    // The rows kept whole that each tied draw on this thread was given.
    static TIED_KEEP: std::cell::RefCell<Vec<BTreeSet<(usize, usize)>>> = const { std::cell::RefCell::new(Vec::new()) };
}

// Compiles `draw` has made on this thread: a test counts the layouts a report cost.
#[cfg(test)]
thread_local! {
    static DRAWS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// The table rows each retry of `render_pdf_report` on this thread kept whole, in order.
    static KEPT: std::cell::RefCell<Vec<BTreeSet<(usize, usize)>>> = const { std::cell::RefCell::new(Vec::new()) };
    /// Runs when a retry (or the last resort) is about to render: a test ends the deadline or
    /// cancels the job at that point.
    static AT_RETRY: std::cell::RefCell<Option<Box<dyn Fn()>>> = const { std::cell::RefCell::new(None) };
    /// Runs once the first render has failed with an error a retry may follow, before the rows are
    /// scanned for it: a test holds the job there.
    static AT_FIRST_ERROR: std::cell::RefCell<Option<Box<dyn Fn()>>> = const { std::cell::RefCell::new(None) };
    /// The documents `draw` compiled on this thread, in order (a test reads what was exported).
    static DRAWN: std::cell::RefCell<Vec<PagedDocument>> = const { std::cell::RefCell::new(Vec::new()) };
    /// The documents `draw` handed to the PDF export on this thread, in order.
    static EXPORTED: std::cell::RefCell<Vec<PagedDocument>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// `text` with the space between a figure and a listed unit after it (`FIGURE_UNITS`: `12 kg`)
/// made a no-break space, so the unit is never left alone at the start of the next line.
fn join_figure_units(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    for (i, &c) in chars.iter().enumerate() {
        // Only a space after a numeral looks ahead, and by a unit's length at most.
        let joins = c == ' ' && i > 0 && chars[i - 1].is_numeric() && {
            let window = &chars[i + 1..(i + 1 + UNIT_WINDOW).min(chars.len())];
            #[cfg(test)]
            UNIT_SCAN_STEPS.with(|steps| steps.set(steps.get() + window.len()));
            unit_len(window) > 0
        };
        out.push(if joins { '\u{A0}' } else { c });
    }
    out
}

/// Which text of a table cell a draw of its table uses (`soften_runs`, `cell_figures`): `Old` is
/// what every draw used before #275, the only one a retry uses; `New` is the first draw of a
/// table without room (#275): a date range may break after its dash and a Thai digit belongs to
/// its figure; `Tied` is `New` and also each date range with a Thai month name, as two dates
/// that never break inside (#280), which the template draws only where their widths fit.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Draw {
    Old,
    New,
    Tied,
}

/// `soften`, but with `keep_figures` a figure is never given a break, however long: a table
/// cell must not split a number into two. A figure wider than the page then runs off it, and
/// the overflow check after the export refuses the report. `draw` says which text of the cell.
fn soften_runs(text: &str, fit: usize, keep_figures: bool, draw: Draw) -> String {
    if !keep_figures {
        return soften_clusters(text, fit, false, Draw::Old);
    }
    cell_segments(text, draw)
        .into_iter()
        .map(|segment| match segment {
            Segment::Plain(plain) => soften_clusters(&plain, fit, true, draw),
            Segment::Range(first, second) => format!("{first}\u{200B}{second}"),
        })
        .collect()
}

/// A stretch of the text of a table cell: text the break rules read run by run, or a date range
/// with a Thai month name in it, as its two dates (the first ends with the dash).
enum Segment {
    Plain(String),
    Range(String, String),
}

/// The stretches of a table cell. A zero-width character inside a figure is a place Typst may
/// break it, and the scanner reads the figure through it (`1<ZWSP>234`): in a cell it is dropped,
/// which `match_key` ignores. With `Draw::Tied` each date range written with a Thai month name
/// (`1 \u{0E21}.\u{0E04}. 2569\u{2013}31 \u{0E18}.\u{0E04}. 2569`) is a stretch of its own: its spaces are no-break spaces, so each date
/// stays on one line.
fn cell_segments(text: &str, draw: Draw) -> Vec<Segment> {
    let joined = join_figure_units(&drop_joined_zero_widths(text));
    let ranges = if draw == Draw::Tied {
        super::content::month_date_ranges(&joined)
    } else {
        Vec::new()
    };
    if ranges.is_empty() {
        return vec![Segment::Plain(joined)];
    }
    let chars: Vec<char> = joined.chars().collect();
    let tie = |part: &[char]| -> String {
        part.iter()
            .map(|&c| if c.is_whitespace() { '\u{A0}' } else { c })
            .collect()
    };
    let mut out = Vec::new();
    let mut from = 0;
    let limits: Vec<usize> = ranges
        .iter()
        .map(|r| r.0)
        .skip(1)
        .chain([chars.len()])
        .collect();
    for ((start, stop, after), limit) in ranges.into_iter().zip(limits) {
        // What touches the range (a bracket, a quote, a comma) goes with its date.
        let mut start = start;
        while start > from && !chars[start - 1].is_whitespace() {
            start -= 1;
        }
        let mut stop = stop;
        while stop < limit && !chars[stop].is_whitespace() {
            stop += 1;
        }
        if start > from {
            out.push(Segment::Plain(chars[from..start].iter().collect()));
        }
        // The spaces after the dash stay ordinary spaces, where the line breaks.
        let dash = (start..after)
            .rev()
            .find(|&i| !chars[i].is_whitespace())
            .map_or(start, |i| i + 1);
        out.push(Segment::Range(
            tie(&chars[start..dash]) + &chars[dash..after].iter().collect::<String>(),
            tie(&chars[after..stop]),
        ));
        from = stop;
    }
    if from < chars.len() {
        out.push(Segment::Plain(chars[from..].iter().collect()));
    }
    out
}

/// `soften_runs` over text that `cell_segments` has already prepared.
fn soften_clusters(text: &str, fit: usize, keep_figures: bool, draw: Draw) -> String {
    use unicode_segmentation::UnicodeSegmentation;
    let new = draw != Draw::Old;
    let mut out = String::with_capacity(text.len());
    let mut run: Vec<&str> = Vec::new();
    let flush = |run: &mut Vec<&str>, out: &mut String| {
        if run.len() > fit && keep_figures && run.iter().any(|c| c.chars().any(|c| c.is_numeric()))
        {
            // A figure stays whole, with the letters of its unit, but a long run of figures the
            // scanner reads as separate ones (`12.5%–15.0%–17.5%`) may break where one ends and the
            // next starts, never inside one (`1920×1080`, `12.5±0.3`, `USD1,234.50`), and a word
            // with a digit in it breaks at every character. Typst may also break after a dash, so a word joiner
            // (U+2060, which `match_key` drops) ties a leading sign to its digits: `–2,000` is
            // never left as `–` at the end of one line and `2,000` on the next.
            let breaks = super::content::figure_breaks(&run.concat(), new);
            let mut at = 0u32;
            let mut next = breaks.iter().peekable();
            // Only a piece after a break needs it: the first has nothing before it to be pulled onto.
            let mut before_digits = false;
            for (i, cluster) in run.iter().enumerate() {
                // A break inside a cluster goes before the cluster, not inside it.
                let mut split = false;
                while next.next_if(|&&start| start <= at).is_some() {
                    split = true;
                }
                if split {
                    out.push('\u{200B}');
                    before_digits = true;
                } else if before_digits && i > 0 {
                    out.push('\u{2060}');
                }
                out.push_str(cluster);
                before_digits &= !cluster.chars().any(|c| c.is_numeric());
                at += cluster.chars().count() as u32;
            }
        } else {
            let join = if run.len() > fit { "\u{200B}" } else { "" };
            out.push_str(&run.join(join));
        }
        run.clear();
    };
    for cluster in text.graphemes(true) {
        // In a cell a Thai digit belongs to its figure (`๑/๒/๒๕๖๙–๓๑/๑๒/๒๕๖๙`), not to Thai text.
        let digit = keep_figures
            && new
            && cluster
                .chars()
                .all(|c| ('\u{0E50}'..='\u{0E59}').contains(&c));
        if !digit && cluster.chars().next().is_some_and(ends_run) {
            flush(&mut run, &mut out);
            out.push_str(cluster);
        } else {
            run.push(cluster);
        }
    }
    flush(&mut run, &mut out);
    out
}

/// A citation's `display` as the footnote shows it: cleaned, with every right-to-left or bidi
/// control character, and every character the fonts lack, replaced by `?` (not U+FFFD: more
/// than 1% of it on a page makes its text layer suspect).
fn display_text(display: &str) -> String {
    // A mark with no consonant under it makes the page's text layer suspect, and a file name is
    // not the Kat's to change: the footnote shows `?` for it, as for a character no font has.
    let mut marks = StrayMarks::default();
    let mut out = String::with_capacity(display.len());
    for c in clean_text(display).chars() {
        let c = if is_bidi_control(c) || !typst_world::covers(c) {
            '?'
        } else {
            c
        };
        out.push(if marks.push(c).is_some() { '?' } else { c });
    }
    out
}

/// Clears Typst's process-wide memoization cache after every render, failed ones included, so a
/// long-lived server does not grow.
struct EvictOnDrop;

impl Drop for EvictOnDrop {
    fn drop(&mut self) {
        comemo::evict(0);
    }
}

/// The wall clock in UTC, as the PDF/A creation date (the standard requires one).
fn now_utc() -> Option<Timestamp> {
    use chrono::{Datelike, Timelike};
    let now = chrono::Utc::now();
    let date = Datetime::from_ymd_hms(
        now.year(),
        now.month() as u8,
        now.day() as u8,
        now.hour() as u8,
        now.minute() as u8,
        now.second() as u8,
    )?;
    Some(Timestamp::new_utc(date))
}

/// Runs of more than this many characters (outside Thai script) in running text may break at
/// any character: about half a line of 11 pt Latin text.
const BODY_FIT: usize = 40;
/// The same for the title and headings, which are set larger.
const HEADING_FIT: usize = 30;
/// Text width of an A4 page less its 2.5 cm margins, in points.
const TEXT_WIDTH_PT: f64 = 453.0;
const BODY_PT: f64 = 11.0;
/// The page margin of `report.typ` (2.5 cm), in points.
const PAGE_MARGIN_PT: f32 = 70.9;
/// A table with more columns than this at `BODY_PT` shrinks its font, down to `TABLE_FLOOR_PT`.
const FULL_SIZE_COLUMNS: f64 = 6.0;
const TABLE_FLOOR_PT: f64 = 7.0;
/// Columns one table may hold at the floor size: a wider one is split into side-by-side column
/// groups drawn one under the other, each cell once.
const MAX_GROUP_COLUMNS: usize = 9;
const CELL_INSET_PT: f64 = 2.0;
/// Average glyph width of a wide-ish Latin character, in ems.
const GLYPH_EMS: f64 = 1.0;

fn inlines_value(inlines: &[Inline], fit: usize, keep_figures: bool, draw: Draw) -> Value {
    inlines
        .iter()
        .map(|inline| match inline {
            Inline::Text(text) => json!(soften_runs(text, fit, keep_figures, draw)),
            Inline::Claim(c) => {
                json!({"claim": {"text": soften_runs(&c.claim.text, fit, keep_figures, draw), "cite": c.claim.cite}})
            }
        })
        .collect()
}

/// The tokens of `softened` text, each as its pieces: the runs outside white space and Thai
/// script (but for the Thai digits, the baht sign and the other figure characters), cut at the zero-width spaces
/// `soften_runs` put in them, with the word joiners removed.
fn tokens(softened: &str) -> impl Iterator<Item = Vec<String>> + '_ {
    softened
        .split(|c: char| ends_run(c) && c != '\u{200B}' && !is_figure_char(c))
        .map(|token| {
            token
                .split('\u{200B}')
                .map(|piece| piece.replace('\u{2060}', ""))
                .filter(|piece| !piece.is_empty())
                .collect::<Vec<_>>()
        })
        .filter(|pieces| !pieces.is_empty())
}

/// The figures of a table cell as the template draws them (after `soften_runs`): each token that
/// holds a numeral as its pieces, the places it may break at removed, with whether it is cited
/// (a cited one is followed by a footnote mark). The template gives a column the width of its
/// widest piece, or of its widest whole token where the table has room for that. `new` is
/// `soften_runs`'s: the pieces of the first draw of a table without room, else those of every
/// other draw.
fn cell_figures(inlines: &[Inline], fit: usize, draw: Draw) -> Value {
    inlines
        .iter()
        .flat_map(|inline| {
            let (text, cited) = match inline {
                Inline::Text(text) => (text, false),
                Inline::Claim(c) => (&c.claim.text, !c.claim.cite.is_empty()),
            };
            cell_segments(text, draw)
                .into_iter()
                .flat_map(move |segment| match segment {
                    // A date range with spaces or Thai letters: its two dates, each whole.
                    Segment::Range(first, second) => vec![json!([[first, second], cited])],
                    Segment::Plain(plain) => tokens(&soften_clusters(&plain, fit, true, draw))
                        // A word with a digit in it, cut at every character, reserves no width: it breaks.
                        .filter(|pieces| {
                            pieces.iter().any(|p| p.chars().any(char::is_numeric))
                                && (pieces.len() == 1
                                    || pieces.iter().any(|p| p.chars().count() > 1))
                        })
                        .map(move |pieces| json!([pieces, cited]))
                        .collect::<Vec<_>>(),
                })
                .collect::<Vec<_>>()
        })
        .collect()
}

fn claims_in(inlines: &[Inline]) -> usize {
    inlines
        .iter()
        .filter(|inline| matches!(inline, Inline::Claim(_)))
        .count()
}

/// The most cells of all the tables of a report that are offered a tied draw (shortcut: the extra
/// draw of a larger report costs a full draw; measured on #285, 2,500 x 8 cells took 2.3 times;
/// raise when measured).
const TIE_REPORT_CELLS_MAX: usize = 4_000;

/// Whether the report is drawn once more with its Thai month-name date ranges tied (#280): it
/// holds at most `TIE_REPORT_CELLS_MAX` table cells, and a table cell holds such a range.
fn offers_tie(content: &DocContent) -> bool {
    let tables = || {
        content.blocks.iter().filter_map(|block| match block {
            ContentBlock::Table { header, rows } => {
                Some(std::iter::once(header).chain(rows.iter()))
            }
            _ => None,
        })
    };
    // The cap first: a table over it costs no scan.
    let cells: usize = tables().flatten().map(|row| row.len()).sum();
    cells <= TIE_REPORT_CELLS_MAX
        && tables().flatten().flatten().any(|cell| {
            cell.iter().any(|inline| {
                let text = match inline {
                    Inline::Text(text) => text,
                    Inline::Claim(c) => &c.claim.text,
                };
                !super::content::month_date_ranges(&join_figure_units(&drop_joined_zero_widths(
                    text,
                )))
                .is_empty()
            })
        })
}

/// The `(group, row)` each table claim is drawn in, by claim index.
type Places = HashMap<usize, (usize, usize)>;

/// The blocks as the template reads them, the claims' indexes (in `claim_specs` order) in the
/// order the template draws them (a table too wide for its page is split into column groups, so
/// its cells are drawn group by group, not row by row), and the `(group, row)` each table claim
/// is drawn in (by claim index; a claim outside a table has none).
fn lay_out(content: &DocContent) -> (Vec<Value>, Vec<usize>, Places) {
    let tie = offers_tie(content);
    let mut blocks = Vec::with_capacity(content.blocks.len());
    let mut order = Vec::new();
    let mut places = HashMap::new();
    let mut next = 0usize;
    for (index, block) in content.blocks.iter().enumerate() {
        match block {
            ContentBlock::Heading { level, text } => {
                blocks.push(json!({"type": "heading", "level": level, "text": inlines_value(text, HEADING_FIT, false, Draw::Old)}));
            }
            ContentBlock::Paragraph { text } => {
                blocks.push(
                    json!({"type": "paragraph", "text": inlines_value(text, BODY_FIT, false, Draw::Old)}),
                );
            }
            ContentBlock::List { ordered, items } => {
                let items: Vec<Value> = items
                    .iter()
                    .map(|i| inlines_value(i, BODY_FIT, false, Draw::Old))
                    .collect();
                blocks.push(json!({"type": "list", "ordered": ordered, "items": items}));
            }
            ContentBlock::Table { header, rows } => {
                let grid: Vec<&Vec<Vec<Inline>>> = std::iter::once(header)
                    .filter(|h| !h.is_empty())
                    .chain(rows.iter())
                    .collect();
                let width = grid.iter().map(|row| row.len()).max().unwrap_or(0);
                // The first claim index of each cell, in row-major (`claim_specs`) order.
                let mut starts: Vec<Vec<usize>> = Vec::with_capacity(grid.len());
                for row in &grid {
                    let mut at = Vec::with_capacity(row.len());
                    for cell in row.iter() {
                        at.push(next);
                        next += claims_in(cell);
                    }
                    starts.push(at);
                }
                if width == 0 {
                    continue;
                }
                let size =
                    (BODY_PT * FULL_SIZE_COLUMNS / width as f64).clamp(TABLE_FLOOR_PT, BODY_PT);
                let groups = width.div_ceil(MAX_GROUP_COLUMNS);
                let per_group = width.div_ceil(groups);
                let fit = ((TEXT_WIDTH_PT / per_group as f64 - 2.0 * CELL_INSET_PT)
                    / (GLYPH_EMS * size))
                    .floor()
                    .max(1.0) as usize;
                for first in (0..width).step_by(per_group) {
                    // Each pushed table has its own group id, its index in the blocks: the
                    // renderer retries a group, not a whole `ContentBlock`.
                    let group = blocks.len();
                    let last = (first + per_group).min(width);
                    let mut shown = Vec::with_capacity(grid.len());
                    let mut figures = Vec::with_capacity(grid.len());
                    let mut shown_new = Vec::with_capacity(grid.len());
                    let mut figures_new = Vec::with_capacity(grid.len());
                    let mut shown_tied = Vec::with_capacity(grid.len());
                    let mut figures_tied = Vec::with_capacity(grid.len());
                    let mut any_tied = false;
                    for (r, row) in grid.iter().enumerate() {
                        let mut cells = Vec::with_capacity(last - first);
                        let mut cell_figs = Vec::with_capacity(last - first);
                        let mut cells_new = Vec::with_capacity(last - first);
                        let mut cell_new = Vec::with_capacity(last - first);
                        let mut cells_tied = Vec::with_capacity(last - first);
                        let mut cell_tied = Vec::with_capacity(last - first);
                        for c in first..last {
                            match row.get(c).zip(starts[r].get(c)) {
                                Some((cell, &at)) => {
                                    cells.push(inlines_value(cell, fit, true, Draw::Old));
                                    cell_figs.push(cell_figures(cell, fit, Draw::Old));
                                    cells_new.push(inlines_value(cell, fit, true, Draw::New));
                                    cell_new.push(cell_figures(cell, fit, Draw::New));
                                    // A tied cell is one whose dates are tied: null for any other.
                                    let tied = tie.then(|| {
                                        (
                                            inlines_value(cell, fit, true, Draw::Tied),
                                            cell_figures(cell, fit, Draw::Tied),
                                        )
                                    });
                                    match tied.filter(|(text, figs)| {
                                        cells_new.last() != Some(text)
                                            || cell_new.last() != Some(figs)
                                    }) {
                                        Some((text, figs)) => {
                                            any_tied = true;
                                            cells_tied.push(text);
                                            cell_tied.push(figs);
                                        }
                                        None => {
                                            cells_tied.push(Value::Null);
                                            cell_tied.push(Value::Null);
                                        }
                                    }
                                    order.extend(at..at + claims_in(cell));
                                    places.extend(
                                        (at..at + claims_in(cell)).map(|k| (k, (group, r))),
                                    );
                                }
                                None => {
                                    cells.push(json!([]));
                                    cell_figs.push(json!([]));
                                    cells_new.push(json!([]));
                                    cell_new.push(json!([]));
                                    cells_tied.push(Value::Null);
                                    cell_tied.push(Value::Null);
                                }
                            }
                        }
                        shown_tied.push(Value::Array(cells_tied));
                        figures_tied.push(Value::Array(cell_tied));
                        shown.push(Value::Array(cells));
                        figures.push(Value::Array(cell_figs));
                        shown_new.push(Value::Array(cells_new));
                        figures_new.push(Value::Array(cell_new));
                    }
                    blocks.push(json!({
                        "type": "table",
                        "block": index,
                        "group": group,
                        "size": size,
                        "head": !header.is_empty(),
                        "rows": shown,
                        "figures": figures,
                        "rows_new": shown_new,
                        "figures_new": figures_new,
                        "rows_tied": any_tied.then_some(shown_tied),
                        "figures_tied": any_tied.then_some(figures_tied),
                    }));
                }
                continue;
            }
        }
        // Not a table: its claims are drawn in their own order.
        let count: usize = block_runs(block).iter().map(|run| claims_in(run)).sum();
        order.extend(next..next + count);
        next += count;
    }
    (blocks, order, places)
}

/// The JSON the template reads: the title (always present, `null` when none), the laid-out
/// blocks and, for each cited id in first-use order, its footnote text; and the claims'
/// indexes in the order they are drawn.
fn data(
    content: &DocContent,
    sources: &[CitationRow],
    fixed: &[usize],
    need: &BTreeMap<usize, Vec<f64>>,
) -> Result<(Vec<u8>, Vec<usize>), DocError> {
    data_with(
        content,
        sources,
        fixed,
        need,
        false,
        &BTreeSet::new(),
        &BTreeMap::new(),
    )
}

/// `data`, with `whole` the footnote names are cut as main did (`thai_breaks_whole`), `keep` the
/// `(group, row)` of the table rows the template never breaks across a page, and `tie` the widths
/// main's draw gave the columns of each group, for the draw that ties dates (#280).
fn data_with(
    content: &DocContent,
    sources: &[CitationRow],
    fixed: &[usize],
    need: &BTreeMap<usize, Vec<f64>>,
    whole: bool,
    keep: &BTreeSet<(usize, usize)>,
    tie: &BTreeMap<usize, Vec<f64>>,
) -> Result<(Vec<u8>, Vec<usize>), DocError> {
    let by_id: HashMap<CitationId, &CitationRow> =
        sources.iter().map(|row| (row.id, row)).collect();
    let written = WrittenContent::Doc(content.clone());
    let mut listed: Vec<Value> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for id in claim_specs(&written).iter().flat_map(|spec| &spec.cite) {
        if seen.insert(*id) {
            let row = by_id.get(id).ok_or(DocError::Internal)?;
            let display = footnote_name(row, whole);
            listed.push(json!({"citation_id": id, "display": display}));
        }
    }
    let (blocks, order, _) = lay_out(content);
    let mut kept: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    for (group, row) in keep {
        kept.entry(group.to_string()).or_default().push(*row);
    }
    let title = content.title.as_deref().map(|t| soften(t, HEADING_FIT));
    #[cfg(test)]
    let halved: BTreeMap<usize, Vec<f64>>;
    #[cfg(test)]
    let tie = if NARROW_TIE.with(|narrow| narrow.get()) {
        halved = tie
            .iter()
            .map(|(group, widths)| {
                (
                    *group,
                    widths
                        .iter()
                        .map(|w| if *w > 150.0 { w / 2.0 } else { *w })
                        .collect(),
                )
            })
            .collect();
        &halved
    } else {
        tie
    };
    let bytes = serde_json::to_vec(
        &json!({"title": title, "blocks": blocks, "sources": listed, "fixed": fixed, "need": need, "keep": kept, "tie": tie}),
    )
    .map_err(|_| DocError::Internal)?;
    Ok((bytes, order))
}

/// A footnote's name as drawn: softened, then given its fallback breaks.
fn footnote_name(row: &CitationRow, whole: bool) -> String {
    let softened = soften(&display_text(&row.display), BODY_FIT);
    if whole {
        thai_breaks_whole(&softened, BODY_FIT)
    } else {
        thai_breaks(&softened, BODY_FIT)
    }
}

/// `data`'s JSON, for tests that build a World of their own.
#[doc(hidden)]
pub fn report_data(content: &DocContent, sources: &[CitationRow]) -> Result<Vec<u8>, DocError> {
    data(content, sources, &[], &BTreeMap::new()).map(|(bytes, _)| bytes)
}

/// Refuses a table cell that holds a run of figures, or a piece the template cannot break (a
/// figure with its unit letters, a date), longer than `MAX_CELL_FIGURE_CHARS`. The renderer drops
/// a zero-width character between figure characters first, so runs joined by one are measured
/// as one.
fn check_cell_figures(content: &DocContent) -> Result<(), DocError> {
    for block in &content.blocks {
        let ContentBlock::Table { header, rows } = block else {
            continue;
        };
        for cell in std::iter::once(header).chain(rows).flatten() {
            let text: String = cell
                .iter()
                .map(|inline| match inline {
                    Inline::Text(text) => text.as_str(),
                    Inline::Claim(c) => c.claim.text.as_str(),
                })
                .collect();
            let text = drop_joined_zero_widths(&text);
            if figure_runs(&text)
                .iter()
                .any(|run| run.chars().count() > MAX_CELL_FIGURE_CHARS)
                || tokens(&soften_runs(&text, 1, true, Draw::Old))
                    .flatten()
                    .any(|piece| piece.chars().count() > MAX_CELL_FIGURE_CHARS)
            {
                return Err(DocError::TooComplex("overflow"));
            }
        }
    }
    Ok(())
}

/// What follows the compile. The refusal comes first: a report over the limit is
/// `file_too_complex` on a slow host too, not `doc_timeout`.
fn after_compile(pages: usize, limits: &DocLimits) -> Result<(), DocError> {
    if pages > limits.max_output_pages as usize {
        return Err(DocError::TooComplex("pages"));
    }
    deadline::check()
}

/// Whether two text lines on one page overlap: their boxes share more than half the smaller
/// height vertically and more than a point horizontally. A backstop behind the rule check of
/// `scan` and the template, which gives a figure's column its width. Boxes
/// that merely touch do not count.
fn lines_overlap(blocks: &[Block]) -> bool {
    use std::cmp::{Ordering, Reverse};
    use std::collections::{BTreeMap, BinaryHeap};
    /// An `f32` in the total order, to key a map and a heap.
    #[derive(Clone, Copy, PartialEq)]
    struct Key(f32);
    impl Eq for Key {}
    impl PartialOrd for Key {
        fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
            Some(self.cmp(other))
        }
    }
    impl Ord for Key {
        fn cmp(&self, other: &Self) -> Ordering {
            self.0.total_cmp(&other.0)
        }
    }
    #[cfg(test)]
    OVERLAP_COMPARISONS.set(0);
    let mut lines: Vec<&super::LineBox> = blocks.iter().flat_map(|b| &b.lines).collect();
    lines.sort_by(|a, b| a.page.cmp(&b.page).then(a.rect[0].total_cmp(&b.rect[0])));
    // The boxes to the left that still reach the current one, on the current page: by the
    // bottom edge, so the ones at the current height are found without a look at the rest, and
    // by the right edge, so the ones that no longer reach it leave in order.
    let mut by_bottom: BTreeMap<(Key, usize), &super::LineBox> = BTreeMap::new();
    let mut by_right: BinaryHeap<Reverse<(Key, Key, usize)>> = BinaryHeap::new();
    let (mut page, mut tallest) = (None, 0.0f32);
    for (id, line) in lines.into_iter().enumerate() {
        if page != Some(line.page) {
            (page, tallest) = (Some(line.page), 0.0);
            by_bottom.clear();
            by_right.clear();
        }
        while let Some(&Reverse((right, bottom, old))) = by_right.peek() {
            if right.0 > line.rect[0] + 1.0 {
                break;
            }
            by_right.pop();
            by_bottom.remove(&(bottom, old));
        }
        // A box that shares more than half the smaller height starts above this one's top and
        // no further below its bottom than the tallest box is high.
        let from = (Key(line.rect[1] - tallest), 0);
        let to = (Key(line.rect[3]), usize::MAX);
        let overlaps = by_bottom.range(from..=to).any(|(_, a)| {
            #[cfg(test)]
            OVERLAP_COMPARISONS.set(OVERLAP_COMPARISONS.get() + 1);
            let shared = a.rect[3].min(line.rect[3]) - a.rect[1].max(line.rect[1]);
            let smaller = (a.rect[3] - a.rect[1]).min(line.rect[3] - line.rect[1]);
            shared > smaller / 2.0
        });
        if overlaps {
            return true;
        }
        tallest = tallest.max(line.rect[3] - line.rect[1]);
        by_bottom.insert((Key(line.rect[1]), id), line);
        by_right.push(Reverse((Key(line.rect[2]), Key(line.rect[1]), id)));
    }
    false
}

#[cfg(test)]
thread_local! {
    /// Pairs of boxes the last `lines_overlap` compared (a test bounds the work of many lines).
    static OVERLAP_COMPARISONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// What the compiled document shows of its tables: whether the ink of a line of text crosses a
/// vertical table rule, the column groups it was drawn in (`crossed`), those the old widths would
/// lay out differently (`differs`) and, per crossed group, the width each column needs to hold
/// its widest crossing line (`need`, indexed by column, 0 where nothing crossed) and, per group,
/// the width each column needs to keep a line that only just fit (`keep`, indexed the same way).
#[derive(Default)]
struct Scan {
    crossed: Vec<usize>,
    differs: Vec<usize>,
    need: BTreeMap<usize, Vec<f64>>,
    keep: BTreeMap<usize, Vec<f64>>,
    crossings: bool,
    /// The `(group, row)` of every table row with a cell that a page splits.
    split_rows: BTreeSet<(usize, usize)>,
    /// The `(group, row)` of every table row with a cell that has a tag. A row Typst breaks
    /// across a page so that the PDF writer cannot tag it has none: its cells are in two pieces
    /// that no start tag opens.
    tagged_rows: BTreeSet<(usize, usize)>,
    /// The width of each column of each group, from the first page that holds its rules (#280).
    columns: BTreeMap<usize, Vec<f64>>,
}

impl Scan {
    /// What to draw again after `refused`: the groups to give the old widths, and the groups to
    /// give the widths their crossing lines were measured to need. Both are empty when no table
    /// could be drawn any other way.
    ///
    /// A crossed group with figures and room is in `differs`: it gets the old widths. A crossed
    /// group with none (`differs` is false for it: it is `auto` in both layouts, or has no room
    /// to widen) gets `need` and `keep`, per column the larger of the two: on the retry a
    /// neighbour whose line only just fit (its ink is in the inset) must keep its width, or the
    /// widened column takes its room. If those together are wider than the page it gets `need`
    /// alone, and if that is too wide, nothing.
    fn fallback(&self, refused: &DocError) -> (Vec<usize>, BTreeMap<usize, Vec<f64>>) {
        match refused {
            DocError::TooComplex("overflow") if !self.crossed.is_empty() => {
                let fixed = self
                    .crossed
                    .iter()
                    .copied()
                    .filter(|group| self.differs.contains(group))
                    .collect();
                let need = self
                    .crossed
                    .iter()
                    .filter(|group| !self.differs.contains(group))
                    .filter_map(|group| {
                        let need = self.need.get(group)?;
                        let keep = self.keep.get(group).map_or(&[][..], Vec::as_slice);
                        let at = |widths: &[f64], j: usize| widths.get(j).copied().unwrap_or(0.0);
                        let merged: Vec<f64> = (0..need.len().max(keep.len()))
                            .map(|j| at(need, j).max(at(keep, j)))
                            .collect();
                        [merged, need.clone()]
                            .into_iter()
                            .find(|widths| widths.iter().sum::<f64>() <= TEXT_WIDTH_PT)
                            .map(|widths| (*group, widths))
                    })
                    .collect();
                (fixed, need)
            }
            // shortcut: every table whose widths can change, as which one saves pages is unknown
            // without drawing each; a per-table height measure is #245. Also the backstops of the
            // read-back, which find no crossing.
            _ => (self.differs.clone(), BTreeMap::new()),
        }
    }
}

/// Whether the ink of a line, from `ink.0` to `ink.1`, touches a vertical rule at `rule` whose
/// stroke is `2 * half` wide. No tolerance: legitimate text keeps the cell inset from the rule,
/// and a tolerance would miss a rule at the point where two runs of one line meet (a script, font
/// or weight change, a footnote mark; `lines` joins those runs).
fn crosses(ink: (f64, f64), rule: f64, half: f64) -> bool {
    ink.0 <= rule + half && rule - half <= ink.1
}

/// Whether the ink of a line, from `ink.0` to `ink.1`, is not strictly inside the two strokes of
/// the cell that drew it: it touches or passes the left border `left`, or the right border
/// `right` when there is one. Each border is `(x, half stroke width)`. Touching counts, as in
/// `crosses`.
fn leaves(ink: (f64, f64), left: (f64, f64), right: Option<(f64, f64)>) -> bool {
    ink.0 <= left.0 + left.1 || right.is_some_and(|right| right.0 - right.1 <= ink.1)
}

/// The borders of the cell whose left edge is at `left`, for a line of `group` on `baseline`: the
/// left one is the rule within 0.01 pt of `left` (half width 0 when there is none), the right one
/// the nearest rule right of it. `rules` is sorted by x; only a rule whose span covers the
/// baseline counts.
fn borders(
    rules: &[(f64, f64, f64, f64, Option<usize>)],
    left: f64,
    group: Option<usize>,
    baseline: f64,
) -> ((f64, f64), Option<(f64, f64)>) {
    let covers = |rule: &&(f64, f64, f64, f64, Option<usize>)| {
        rule.4 == group && rule.1 <= baseline && baseline <= rule.2
    };
    let first = rules.partition_point(|rule| rule.0 < left - 0.01);
    let own = rules[first..]
        .iter()
        .take_while(|rule| rule.0 <= left + 0.01)
        .find(covers)
        .map_or((left, 0.0), |rule| (rule.0, rule.3));
    let after = rules.partition_point(|rule| rule.0 <= left + 0.01);
    let right = rules[after..]
        .iter()
        .find(covers)
        .map(|rule| (rule.0, rule.3));
    (own, right)
}

/// One text run of a page: where its advance starts and ends, the ink of its glyphs (`None` for
/// a run of spaces, which draws nothing), its baseline, its font size, its column group and the
/// table cell that drew it: the cell's number and the page x of its left edge (`None` outside a
/// table cell).
struct Run {
    x0: f64,
    x1: f64,
    ink: Option<(f64, f64)>,
    baseline: f64,
    size: f64,
    group: Option<usize>,
    cell: Option<(usize, f64)>,
}

/// Runs of one cell whose advances meet, joined: how Typst draws one line of text that changed
/// font, script or weight, or took a footnote mark. Runs of different cells never join.
struct Line {
    x0: f64,
    ink: Option<(f64, f64)>,
    baseline: f64,
    group: Option<usize>,
    cell: Option<(usize, f64)>,
}

/// Joins the runs of one cell whose advances abut (`<= 0.01` pt apart) and whose baselines are at
/// most one font size apart (a footnote mark sits on a raised baseline). A run of the next cell
/// that starts where this one's spaces end is another line. The ink of a line is the union
/// of its runs' ink; a run of spaces joins and adds none, so trailing spaces never count.
fn lines(runs: &mut [Run]) -> Vec<Line> {
    runs.sort_by(|a, b| a.x0.total_cmp(&b.x0));
    let bin = |x: f64| (x / 0.01).round() as i64;
    // The open lines, by the bin of the advance end of their last run: a run joins in O(1).
    let mut open: std::collections::HashMap<i64, Vec<usize>> = std::collections::HashMap::new();
    // Each line with the advance end, baseline and size of its last run.
    let mut out: Vec<(Line, f64, f64, f64)> = Vec::new();
    for run in runs.iter() {
        let near = (bin(run.x0) - 1..=bin(run.x0) + 1).find_map(|k| {
            open.get(&k)?.iter().copied().find(|&i| {
                let (_, end, baseline, size) = out[i];
                (run.x0 - end).abs() <= 0.01
                    && (run.baseline - baseline).abs() <= run.size.max(size)
                    && out[i].0.cell.map(|c| c.0) == run.cell.map(|c| c.0)
            })
        });
        let at = match near {
            Some(i) => {
                if let Some(list) = open.get_mut(&bin(out[i].1)) {
                    list.retain(|&j| j != i);
                }
                let (line, end, baseline, size) = &mut out[i];
                line.ink = match (line.ink, run.ink) {
                    (Some(a), Some(b)) => Some((a.0.min(b.0), a.1.max(b.1))),
                    (a, b) => a.or(b),
                };
                (*end, *baseline, *size) = (run.x1, run.baseline, run.size);
                i
            }
            None => {
                out.push((
                    Line {
                        x0: run.x0,
                        ink: run.ink,
                        baseline: run.baseline,
                        group: run.group,
                        cell: run.cell,
                    },
                    run.x1,
                    run.baseline,
                    run.size,
                ));
                out.len() - 1
            }
        };
        open.entry(bin(out[at].1)).or_default().push(at);
    }
    out.into_iter().map(|(line, ..)| line).collect()
}

/// The vertical rules `(x, y0, y1, half stroke width, group)` and text runs of one page, in the
/// page's own coordinates, with the group of the last `kw-table` marker before each.
///
/// A run is tied to its table cell by the cell's own tags: the grid layouter puts a `TableCell`
/// start tag first in the cell's frame and its end tag last, so the items between them are the
/// cell's. A cell split across pages has both tags, empty, on its first page, and each page's
/// piece of it is a group whose `parent` is the cell. `cells` numbers the cells seen, over all
/// pages.
struct Walk {
    rules: Vec<(f64, f64, f64, f64, Option<usize>)>,
    runs: Vec<Run>,
    current: Option<usize>,
    differs: Vec<usize>,
    label: Label,
    cells: HashMap<Location, usize>,
    cell: Option<(usize, f64)>,
    cell_at: Option<Location>,
    /// This page's index, and what the pages so far showed of each cell (`Splits`).
    page: usize,
    splits: Splits,
}

/// Per cell (numbered as `Walk::cells`): its table group and row, and the pages it has a piece
/// on. A cell on two pages is split, and so is its row.
#[derive(Default)]
struct Splits {
    place: HashMap<usize, (Option<usize>, Option<usize>)>,
    pages: HashMap<usize, std::collections::BTreeSet<usize>>,
}

impl Walk {
    fn frame(&mut self, frame: &Frame, ts: Transform) {
        for (pos, item) in frame.items() {
            match item {
                FrameItem::Group(group) => {
                    let inner = ts
                        .pre_concat(Transform::translate(pos.x, pos.y))
                        .pre_concat(group.transform);
                    // A group that is a piece of a cell sits at the cell's left edge. Any other
                    // group (a footnote entry, a placed item) keeps the cell it is in.
                    let saved = self.cell;
                    if let Some(id) = group
                        .parent
                        .as_ref()
                        .and_then(|parent| self.cells.get(&parent.location))
                    {
                        self.cell = Some((*id, pos.transform(ts).x.to_pt()));
                        self.splits.pages.entry(*id).or_default().insert(self.page);
                    }
                    self.frame(&group.frame, inner);
                    self.cell = saved;
                }
                FrameItem::Shape(shape, _) => {
                    if let Geometry::Line(line) = &shape.geometry
                        && line.x.to_pt() == 0.0
                    {
                        let at = pos.transform(ts);
                        let y0 = at.y.to_pt();
                        let y1 = y0 + line.y.to_pt() * ts.sy.get();
                        let half = shape
                            .stroke
                            .as_ref()
                            .map_or(0.0, |stroke| stroke.thickness.to_pt() / 2.0);
                        self.rules
                            .push((at.x.to_pt(), y0.min(y1), y0.max(y1), half, self.current));
                    }
                }
                FrameItem::Text(text) => {
                    let at = pos.transform(ts);
                    let (x0, sx) = (at.x.to_pt(), ts.sx.get());
                    let bbox = text.bbox();
                    let grown = text
                        .stroke
                        .as_ref()
                        .map_or(0.0, |stroke| stroke.thickness.to_pt() / 2.0);
                    // A run with no glyph outline has an empty box (`min` is +inf).
                    let ink = bbox.min.x.to_pt().is_finite().then(|| {
                        let (a, b) = (x0 + bbox.min.x.to_pt() * sx, x0 + bbox.max.x.to_pt() * sx);
                        (a.min(b) - grown, a.max(b) + grown)
                    });
                    self.runs.push(Run {
                        x0,
                        x1: x0 + text.width().to_pt() * sx,
                        ink,
                        baseline: at.y.to_pt(),
                        size: text.size.to_pt(),
                        group: self.current,
                        cell: self.cell,
                    });
                }
                FrameItem::Tag(Tag::Start(content, _))
                    if content.to_packed::<TableCell>().is_some() =>
                {
                    if let Some(location) = content.location() {
                        let next = self.cells.len();
                        let id = *self.cells.entry(location).or_insert(next);
                        self.cell = Some((id, pos.transform(ts).x.to_pt()));
                        self.cell_at = Some(location);
                        let row = content
                            .get_by_name("y")
                            .ok()
                            .and_then(|y| y.cast::<usize>().ok());
                        self.splits.place.insert(id, (self.current, row));
                        self.splits.pages.entry(id).or_default().insert(self.page);
                    }
                }
                // Match the location: the footnote marks inside a cell have tags of their own.
                FrameItem::Tag(Tag::End(location, ..)) if self.cell_at == Some(*location) => {
                    self.cell = None;
                    self.cell_at = None;
                }
                FrameItem::Tag(Tag::Start(content, _)) if content.label() == Some(self.label) => {
                    let meta = content
                        .to_packed::<MetadataElem>()
                        .and_then(|meta| meta.value.clone().cast::<Dict>().ok());
                    let field = |name: &str| meta.as_ref().and_then(|d| d.get(name).ok().cloned());
                    self.current = field("group")
                        .and_then(|group| group.cast::<i64>().ok())
                        .and_then(|group| usize::try_from(group).ok());
                    let differs = field("differs").and_then(|d| d.cast::<bool>().ok());
                    if let (Some(group), Some(true)) = (self.current, differs)
                        && !self.differs.contains(&group)
                    {
                        self.differs.push(group);
                    }
                }
                _ => {}
            }
        }
    }
}

/// Records in `need` the width the column of a crossing line must have to hold its ink: from the
/// left border of the line's cell, or the nearest rule of `group` at or left of the line's start
/// when it has none (the column's left border is a rule, so the first column is index 0) to the end of its ink, plus the right inset and half a
/// point. The column's index is that rule's place among the group's distinct rules on the page.
fn measure(
    need: &mut BTreeMap<usize, Vec<f64>>,
    rules: &[(f64, f64, f64, f64, Option<usize>)],
    line: &Line,
    ink: (f64, f64),
    group: usize,
) {
    let mut xs: Vec<f64> = Vec::new();
    for rule in rules.iter().filter(|rule| rule.4 == Some(group)) {
        if xs.last().is_none_or(|last| rule.0 - last > 0.01) {
            xs.push(rule.0);
        }
    }
    // The cell's own left edge, when the line has one: an earlier run of the cell may have pushed
    // the line's start past a rule that is not the cell's.
    let left = line.cell.map_or_else(
        || {
            rules
                .iter()
                .filter(|rule| {
                    rule.4 == Some(group)
                        && rule.0 <= line.x0
                        && rule.1 <= line.baseline
                        && line.baseline <= rule.2
                })
                .map(|rule| rule.0)
                .fold(f64::NAN, f64::max)
        },
        |cell| cell.1,
    );
    let Some(column) = xs.iter().position(|x| (x - left).abs() <= 0.01) else {
        return;
    };
    let widths = need.entry(group).or_default();
    if widths.len() <= column {
        widths.resize(column + 1, 0.0);
    }
    widths[column] = widths[column].max(ink.1 - left + CELL_INSET_PT + 0.5);
}

/// The width of each column of each group in `rules` (sorted by x) that is not in `known`: the
/// differences between the group's distinct rules, 0.01 pt apart at least (#280).
fn column_widths(
    rules: &[(f64, f64, f64, f64, Option<usize>)],
    known: &BTreeMap<usize, Vec<f64>>,
) -> BTreeMap<usize, Vec<f64>> {
    let mut xs: BTreeMap<usize, Vec<f64>> = BTreeMap::new();
    for &(x, _, _, _, group) in rules {
        if let Some(group) = group.filter(|g| !known.contains_key(g)) {
            let xs = xs.entry(group).or_default();
            if xs.last().is_none_or(|last| x - last > 0.01) {
                xs.push(x);
            }
        }
    }
    xs.into_iter()
        .map(|(group, xs)| (group, xs.windows(2).map(|w| w[1] - w[0]).collect()))
        .collect()
}

/// Finds the lines of text whose ink crosses a vertical table rule on their page, or leaves the
/// strokes of the cell that drew it (against the borders of that cell: a figure pushed right by
/// leading spaces has its advance in its cell and its ink in the next), or ends past
/// the right margin: a Thai word the line breaker cannot break, or a figure wider than its
/// column, is drawn over the next cell. Ink, not advance: the box of the glyphs Typst draws, so
/// the spaces after a figure and the side bearing of a letter at the cell's edge do not count,
/// and a symbol whose ink overhangs its advance does. A line outside any table past the margin
/// is given to the last table seen (shortcut: a needless redraw at most, and the second draw
/// refuses it again).
/// No `deadline::check` here: `after_compile` refuses a report over the page cap as `pages`
/// before it checks the deadline, on a slow host too, and the walk is linear.
fn scan(document: &PagedDocument) -> Scan {
    let mut seen = Scan::default();
    let mut current = None;
    let mut cells = HashMap::new();
    let mut splits = Splits::default();
    for (page_at, page) in document.pages().iter().enumerate() {
        let mut walk = Walk {
            rules: Vec::new(),
            runs: Vec::new(),
            current,
            differs: std::mem::take(&mut seen.differs),
            label: Label::new(PicoStr::intern("kw-table")).expect("a label"),
            cells: std::mem::take(&mut cells),
            cell: None,
            cell_at: None,
            page: page_at,
            splits: std::mem::take(&mut splits),
        };
        walk.frame(&page.frame, Transform::identity());
        current = walk.current;
        splits = std::mem::take(&mut walk.splits);
        cells = std::mem::take(&mut walk.cells);
        seen.differs = std::mem::take(&mut walk.differs);
        let right = page.frame.width().to_pt() - f64::from(PAGE_MARGIN_PT) + 2.0;
        walk.rules.sort_by(|a, b| a.0.total_cmp(&b.0));
        let found = column_widths(&walk.rules, &seen.columns);
        seen.columns.extend(found);
        let widest = walk.rules.iter().map(|rule| rule.3).fold(0.0, f64::max);
        for line in lines(&mut walk.runs) {
            let Some(ink) = line.ink else { continue };
            let first = walk.rules.partition_point(|rule| rule.0 < ink.0 - widest);
            let hit = walk.rules[first..]
                .iter()
                .take_while(|rule| rule.0 <= ink.1 + widest)
                .any(|&(x, y0, y1, half, _)| {
                    crosses(ink, x, half) && y0 <= line.baseline && line.baseline <= y1
                });
            let (outside, past) = line.cell.map_or((false, None), |(_, left)| {
                let (own, far) = borders(&walk.rules, left, line.group, line.baseline);
                (leaves(ink, own, far), far)
            });
            if hit || outside || ink.1 > right {
                seen.crossings = true;
                if let Some(group) = line.group {
                    if !seen.crossed.contains(&group) {
                        seen.crossed.push(group);
                    }
                    measure(&mut seen.need, &walk.rules, &line, ink, group);
                }
            } else if let (Some(group), Some(far)) = (line.group, past)
                && ink.1 > far.0 - CELL_INSET_PT + 0.01
            {
                // Typst could not fit this line inside its cell's content edge: a column that
                // fits naturally ends its ink at or before it.
                measure(&mut seen.keep, &walk.rules, &line, ink, group);
            }
        }
    }
    seen.tagged_rows = splits
        .place
        .values()
        .filter_map(|&(group, row)| group.zip(row))
        .collect();
    for (cell, pages) in &splits.pages {
        if pages.len() > 1
            && let Some(&(Some(group), Some(row))) = splits.place.get(cell)
        {
            seen.split_rows.insert((group, row));
        }
    }
    seen
}

/// Test hook of the tied draw, keyed by the `max_input_bytes` a test gives its pool (a hook of a
/// thread would not reach a pool thread): a registered key signals its channel when the tied draw
/// is entered, then holds the draw until the pool's deadline or a cancel stops it.
#[cfg(test)]
static TIED_ENTERED: std::sync::Mutex<Vec<(u64, tokio::sync::mpsc::UnboundedSender<()>)>> =
    std::sync::Mutex::new(Vec::new());

#[cfg(test)]
fn hold_tied_draw(limits: &DocLimits) -> Result<(), DocError> {
    let entered = TIED_ENTERED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .iter()
        .find(|(key, _)| *key == limits.max_input_bytes)
        .map(|(_, tx)| tx.clone());
    if let Some(tx) = entered {
        let _ = tx.send(());
        loop {
            deadline::check()?;
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }
    Ok(())
}

/// The kind of a typst-pdf export error for the log: its internal-error text up to the source
/// location, which names no content, else `other`.
fn export_kind(message: Option<&str>) -> &str {
    match message {
        Some(m) if m.starts_with("internal error") => {
            m.split(" (occurred at").next().unwrap_or("internal error")
        }
        _ => "other",
    }
}

/// One compile and export of `content`. The compiled document is checked first: a line of text whose ink
/// crosses a vertical table rule is `overflow` (`seen` keeps what `scan` found). The PDF is then
/// read back and checked for text off the page or lines on top of each other, which stay as
/// backstops. `fixed` lists the groups whose tables the template gives every figure column only
/// its widest piece; `need` the widths it gives the columns of the groups listed (`Scan::need`). Returns the PDF, what the reader found in it and the order the claims are drawn in.
#[expect(
    clippy::too_many_arguments,
    reason = "`tie` is the eighth: the draw parameters stay separate so that #295 merges cleanly"
)]
fn draw(
    content: &DocContent,
    sources: &[CitationRow],
    limits: &DocLimits,
    fixed: &[usize],
    need: &BTreeMap<usize, Vec<f64>>,
    seen: &mut Scan,
    (whole, keep): (bool, &BTreeSet<(usize, usize)>),
    tie: &BTreeMap<usize, Vec<f64>>,
) -> Result<(Vec<u8>, super::Extracted, Vec<usize>), DocError> {
    #[cfg(test)]
    DRAWS.with(|draws| draws.set(draws.get() + 1));
    #[cfg(test)]
    if !tie.is_empty() {
        TIED_KEEP.with(|kept| kept.borrow_mut().push(keep.clone()));
        hold_tied_draw(limits)?;
        if FAIL_TIED_DRAW.with(|hook| hook.get()) {
            return Err(DocError::Internal);
        }
        if TIMEOUT_TIED_DRAW.with(|hook| hook.get()) {
            return Err(DocError::Timeout);
        }
        if PANIC_TIED_DRAW.with(|hook| hook.get()) {
            panic!("a tied draw that panics");
        }
    }
    RETRY.with(|retry| *retry.borrow_mut() = Retry::default());
    let (data, order) = data_with(content, sources, fixed, need, whole, keep, tie)?;
    let world = ReportWorld::new(data);
    let _evict = EvictOnDrop;
    let compiled = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        typst::compile::<PagedDocument>(&world)
    })) {
        Ok(compiled) => compiled,
        Err(payload) => match world.failed() {
            Some(error) if payload.is::<DeadlineStop>() => return Err(error),
            _ => std::panic::resume_unwind(payload),
        },
    };
    // Warnings are dropped: they can quote content.
    let document = compiled.output.map_err(|_| DocError::Internal)?;
    #[cfg(test)]
    DRAWN.with(|drawn| drawn.borrow_mut().push(document.clone()));
    *seen = scan(&document);
    RETRY.with(|retry| {
        retry.borrow_mut().seen = Some(Seen {
            split: seen.split_rows.clone(),
            tagged: seen.tagged_rows.clone(),
        });
    });
    after_compile(document.pages().len(), limits)?;
    if seen.crossings {
        return Err(DocError::TooComplex("overflow"));
    }
    let options = PdfOptions {
        timestamp: now_utc(),
        standards: PdfStandards::new(&[PdfStandard::A_2b]).map_err(|_| DocError::Internal)?,
        ..PdfOptions::default()
    };
    #[cfg(test)]
    EXPORTED.with(|exported| exported.borrow_mut().push(document.clone()));
    let exported = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        typst_pdf::pdf(&document, &options)
    }));
    let bytes = match exported {
        Ok(Ok(bytes)) => bytes,
        // typst-pdf cannot tag a footnoted row that a page breaks, and panics for some layouts:
        // both are the writer's failure, kept apart from the others that end as `Internal`.
        Ok(Err(errors)) => {
            let message = errors.first().map(|e| e.message.as_str());
            let kind = export_kind(message);
            tracing::warn!(kind, "pdf_export_failed");
            RETRY.with(|retry| retry.borrow_mut().cause = Some(Cause::Export));
            return Err(DocError::Internal);
        }
        Err(payload) => {
            if payload.is::<DeadlineStop>() {
                std::panic::resume_unwind(payload);
            }
            tracing::warn!("pdf_export_panicked");
            RETRY.with(|retry| retry.borrow_mut().cause = Some(Cause::Export));
            return Err(DocError::Internal);
        }
    };
    if bytes.len() as u64 > limits.max_input_bytes {
        return Err(DocError::TooLarge("output"));
    }
    let extracted = super::extract(MediaKind::Pdf, &bytes, limits)?;
    // Text that still runs off the page (a Thai run the line breaker cannot break) is refused:
    // the reader hides it, and a report never leaves text out.
    let overflows = |page: &PageInfo, block: &Block| {
        block.hidden.is_some()
            || block.lines.iter().any(|line| {
                line.page == page.page && line.rect[2] > page.media_box[2] - PAGE_MARGIN_PT + 2.0
            })
    };
    if extracted.blocks.iter().any(|block| {
        extracted
            .pages
            .iter()
            .find(|page| matches!(block.locator, Locator::PdfPage { page: n } if n == page.page))
            .is_none_or(|page| overflows(page, block))
    }) {
        return Err(DocError::TooComplex("overflow"));
    }
    if lines_overlap(&extracted.blocks) {
        return Err(DocError::TooComplex("overflow"));
    }
    Ok((bytes, extracted, order))
}

/// Renders `content` as an A4 PDF/A-2b report, with each citation a footnote after its claim.
/// In order: refuses more than `MAX_FOOTNOTES` citation references and an estimate far past
/// `limits.max_output_pages`; compiles (the World's font hook is the deadline's backstop);
/// refuses more than `limits.max_output_pages` pages before exporting; exports PDF/A-2b and
/// refuses a file over `limits.max_input_bytes`; reads the PDF back with the PDF reader and puts
/// each cited claim on the first page, from the previous claim's, that holds its text and
/// footnote markers. The result carries the `OwnPdf` witness for those bytes.
pub fn render_pdf_report(
    content: &DocContent,
    sources: &[CitationRow],
    limits: &DocLimits,
) -> Result<Rendered, DocError> {
    let written = WrittenContent::Doc(content.clone());
    let specs = claim_specs(&written);
    let uncited = uncited_claims(&written).map_err(|_| DocError::TooComplex("text"))?;
    let ordinals = cited_ordinals(specs.len(), &uncited);
    let footnotes: usize = specs.iter().map(|s| s.cite.len()).sum();
    if footnotes > MAX_FOOTNOTES {
        return Err(DocError::TooComplex("footnotes"));
    }
    if page_estimate(content) > limits.max_output_pages as usize * 3 / 2 {
        return Err(DocError::TooComplex("pages"));
    }
    check_cell_figures(content)?;
    TIED_BASE.with(|base| *base.borrow_mut() = None);
    let main = render_baseline(content, sources, limits, &specs, &ordinals);
    tie_dates(content, sources, limits, (&specs, &ordinals), main)
}

/// Dates tied (#280): one more draw with the widths and kept rows of the last draw of the
/// baseline, kept only where it is no worse than the baseline's (its text lines and its pages),
/// or where the baseline is a refused layout. The baseline stays the last fallback: a tied error, timeout
/// or panic gives it back, and a cancel stays a cancel. Until the tied draw ends, the baseline
/// (its render, or its error) is what a deadline answers with.
fn tie_dates(
    content: &DocContent,
    sources: &[CitationRow],
    limits: &DocLimits,
    (specs, ordinals): (&[&ClaimSpec], &[u32]),
    main: Result<Rendered, DocError>,
) -> Result<Rendered, DocError> {
    // An error the tied widths can cure is a layout the baseline refused. The others (a deadline,
    // a cancel, a failure the cited-row recovery found no row for) are the baseline's answer, and
    // no extra draw is made for them.
    let tieable = matches!(
        main,
        Ok(_) | Err(DocError::TooComplex(_) | DocError::TooLarge(_))
    );
    let base = TIED_BASE.with(|base| base.borrow_mut().take());
    let Some(base) = base.filter(|_| tieable && offers_tie(content)) else {
        return main;
    };
    match &main {
        Ok(rendered) => deadline::offer(rendered.clone()),
        Err(error) => deadline::offer_error(*error),
    }
    let (_, _, places) = lay_out(content);
    let tied = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let (bytes, extracted, order) = draw(
            content,
            sources,
            limits,
            &base.fixed,
            &base.need,
            &mut Scan::default(),
            (base.whole, &base.keep),
            &base.columns,
        )?;
        let claims = place_claims(&extracted, &order, specs, ordinals, &places)?;
        Ok::<_, DocError>((
            bytes,
            (text_lines(&extracted), extracted.pages.len()),
            claims,
        ))
    }))
    .ok();
    let (bytes, size, claims) = match tied {
        Some(Err(DocError::Cancelled)) => return Err(DocError::Cancelled),
        Some(Ok(tied)) => tied,
        _ => return main,
    };
    let better = match (&main, base.size) {
        (Ok(_), Some((lines, pages))) => size.0 <= lines && size.1 <= pages,
        (Ok(_), None) => false,
        (Err(_), _) => true,
    };
    if !better {
        return main;
    }
    let own_pdf = Some(OwnPdf::of(&bytes));
    Ok(Rendered {
        bytes,
        claims,
        own_pdf,
    })
}

/// The render of `render_pdf_report` before the tied draw: main's layout, then the cited-row
/// recovery (#295).
fn render_baseline(
    content: &DocContent,
    sources: &[CitationRow],
    limits: &DocLimits,
    specs: &[&ClaimSpec],
    ordinals: &[u32],
) -> Result<Rendered, DocError> {
    // A row Typst breaks across a page, with a cited cell in each column, ends as `Internal` (the
    // writer cannot tag it) or as a claim that does not read back. Main's layout is tried first.
    // The report is drawn again only when that failure can be put down to such a row: a tagging
    // failure of the PDF writer, or a claim of a table row that the scan found split across pages
    // or without tags (the row of the failing claim itself, not any other row). The retry keeps
    // whole those rows, and the rows later failures implicate, a few times at most. Only a render
    // (or the deadline) ends it: whatever else the retries end in, a named limit included, the
    // first failure is the answer.
    let (blocks, _, places) = lay_out(content);
    RETRY.with(|retry| *retry.borrow_mut() = Retry::default());
    let none = BTreeSet::new();
    let first = render_once(content, sources, limits, (specs, ordinals, &places), &none);
    if !matches!(
        first,
        Err(DocError::Internal | DocError::Malformed("claim_unreadable"))
    ) {
        return first;
    }
    // From here on the first error is what a deadline answers with (the retries come later).
    offer_first(&first);
    #[cfg(test)]
    AT_FIRST_ERROR.with(|hook| hook.borrow().iter().for_each(|hook| hook()));
    let cited = cited_rows(&blocks);
    // The cited rows the last scan saw with no tag, and (unless `untagged`) those it saw on two
    // pages, that are not kept yet. A draw that failed before its scan ran saw nothing: that is
    // no row without tags.
    let split = |keep: &BTreeSet<(usize, usize)>, untagged: bool| -> BTreeSet<(usize, usize)> {
        RETRY.with(|retry| {
            let retry = retry.borrow();
            let Some(seen) = &retry.seen else {
                return BTreeSet::new();
            };
            cited
                .iter()
                .filter(|row| !seen.tagged.contains(row) || (!untagged && seen.split.contains(row)))
                .filter(|row| !keep.contains(row))
                .copied()
                .collect()
        })
    };
    // What the last draw's failure implicates, beyond the rows in `keep`: for a claim that did not
    // read back, its own row if a page splits it (a row `keep` already holds whole is no cause
    // any more); for a failed export, the rows without tags (the writer cannot tag a cited row
    // broken across a page, and a split row it did tag is not the cause); nothing for any other
    // failure, which no row explains.
    let implicated = |keep: &BTreeSet<(usize, usize)>| -> BTreeSet<(usize, usize)> {
        match RETRY.with(|retry| retry.borrow().cause) {
            None => BTreeSet::new(),
            Some(Cause::Export) => split(keep, true),
            Some(Cause::Claim(row)) => split(keep, false)
                .into_iter()
                .filter(|r| *r == row)
                .collect(),
        }
    };
    // The first retry keeps just that: other rows are added only when a later failure of a retry
    // implicates them (keeping a row whole moves what follows it), up to `MAX_KEEP_RETRIES`
    // retries, then the last resort. A failure no row explains ends it with the first error.
    let mut keep = implicated(&none);
    let mut tried = BTreeSet::new();
    for _ in 0..MAX_KEEP_RETRIES {
        if keep.is_empty() {
            return first;
        }
        tried.clone_from(&keep);
        // The retry is optional: before it, the first error is what a deadline answers with.
        offer_first(&first);
        match retry_once(content, sources, limits, (specs, ordinals, &places), &keep) {
            Err(DocError::Internal | DocError::Malformed(_)) => {
                let more = implicated(&keep);
                if more.is_empty() {
                    return first;
                }
                keep.extend(more);
            }
            second => return settle(first, second),
        }
    }
    // The last resort, reached when the retries ran out with the failure still implicating rows:
    // every cited row of the tables that needed a kept row, so that no table the failure did not
    // touch changes. It is skipped when it would repeat the last retry. As for every retry, only a
    // render or a deadline ends it: any other error is the first render's. (`render_pdf_report`
    // never reaches the `None`: the loop leaves only after a retry that added rows, so `last`
    // is a strict superset of `tried`. It stays as a guard, pinned through the helper.)
    let Some(last) = last_resort(&cited, &keep, &tried) else {
        return first;
    };
    offer_first(&first);
    let second = retry_once(content, sources, limits, (specs, ordinals, &places), &last);
    settle(first, second)
}

/// Offers the first render's error to the pool: if its deadline fires while a retry runs (the
/// pool does not wait for the job), the caller gets this error, as it would from main's code.
fn offer_first(first: &Result<Rendered, DocError>) {
    if let Err(error) = first {
        deadline::offer_error(*error);
    }
}

/// One retry (or the last resort): `render_once` with `keep` whole. A panic in it ends as
/// `Internal`, which the caller treats as a failure of the retry (the first error stands unless a
/// row is implicated), not as the report's own.
fn retry_once(
    content: &DocContent,
    sources: &[CitationRow],
    limits: &DocLimits,
    (specs, ordinals, places): (&[&ClaimSpec], &[u32], &Places),
    keep: &BTreeSet<(usize, usize)>,
) -> Result<Rendered, DocError> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        #[cfg(test)]
        {
            KEPT.with(|kept| kept.borrow_mut().push(keep.clone()));
            AT_RETRY.with(|hook| hook.borrow().iter().for_each(|hook| hook()));
        }
        render_once(content, sources, limits, (specs, ordinals, places), keep)
    }))
    .unwrap_or(Err(DocError::Internal))
}

/// The result of `render_pdf_report` once a retry (or the last resort) has ended without growing
/// the kept rows: a render stands, and so does a cancellation (the caller asked to stop). Any
/// other error of the retry, a named limit or the deadline included, is the retry's own doing, so
/// the first render's error is the answer. The pool's deadline and cancel token still act at
/// their next check.
fn settle(
    first: Result<Rendered, DocError>,
    second: Result<Rendered, DocError>,
) -> Result<Rendered, DocError> {
    match second {
        Ok(done) => Ok(done),
        Err(DocError::Cancelled) => Err(DocError::Cancelled),
        Err(_) => first,
    }
}

/// The most renders of narrow retries (kept rows added as failures implicate them)
/// `render_pdf_report` makes after main's layout failed. The last resort adds one more render of
/// its own; every render is up to four draws (`render_once`), so a report costs at most 24.
const MAX_KEEP_RETRIES: usize = 4;

/// The rows the last resort keeps whole: every cited row of the tables `keep` has a row of, so
/// that no table the failure did not touch changes. `None` when that is the set `tried` (the last
/// retry) already: the draw would repeat it.
fn last_resort(
    cited: &BTreeSet<(usize, usize)>,
    keep: &BTreeSet<(usize, usize)>,
    tried: &BTreeSet<(usize, usize)>,
) -> Option<BTreeSet<(usize, usize)>> {
    let groups: BTreeSet<usize> = keep.iter().map(|&(group, _)| group).collect();
    let last: BTreeSet<(usize, usize)> = cited
        .iter()
        .filter(|(group, _)| groups.contains(group))
        .copied()
        .collect();
    (last != *tried).then_some(last)
}

/// The `(group, row)` of every table row of `blocks` (the laid-out report) with a cited cell.
fn cited_rows(blocks: &[Value]) -> BTreeSet<(usize, usize)> {
    let mut out = BTreeSet::new();
    for block in blocks.iter().filter(|b| b["type"] == "table") {
        let Some(group) = block["group"].as_u64() else {
            continue;
        };
        for (at, row) in block["rows"].as_array().into_iter().flatten().enumerate() {
            let cited = row.as_array().into_iter().flatten().any(|cell| {
                cell.as_array().into_iter().flatten().any(|inline| {
                    inline["claim"]["cite"]
                        .as_array()
                        .is_some_and(|cite| !cite.is_empty())
                })
            });
            if cited {
                out.insert((group as usize, at));
            }
        }
    }
    out
}

/// One render of `content` in main's layout, or with the table rows of `keep` (`(group, row)`)
/// whole on their pages.
fn render_once(
    content: &DocContent,
    sources: &[CitationRow],
    limits: &DocLimits,
    (specs, ordinals, places): (&[&ClaimSpec], &[u32], &Places),
    keep: &BTreeSet<(usize, usize)>,
) -> Result<Rendered, DocError> {
    // A table gets the width of its whole figures when it has room. If that layout is refused, the
    // first draw says which tables to draw once more with the old widths (`Scan::fallback`), and
    // the rest of the report keeps its widths: at most two draws.
    let attempt = |whole: bool| {
        let mut seen = Scan::default();
        let first = draw(
            content,
            sources,
            limits,
            &[],
            &BTreeMap::new(),
            &mut seen,
            (whole, keep),
            &BTreeMap::new(),
        );
        // What the tied draw (#280) starts from: the last draw that has a document to read.
        let based = |fixed: Vec<usize>, need: BTreeMap<usize, Vec<f64>>, seen: &Scan| {
            if !seen.columns.is_empty() {
                TIED_BASE.with(|base| {
                    *base.borrow_mut() = Some(TiedBase {
                        fixed,
                        need,
                        whole,
                        keep: keep.clone(),
                        columns: seen.columns.clone(),
                        size: None,
                    });
                });
            }
        };
        based(vec![], BTreeMap::new(), &seen);
        match first {
            Err(error @ DocError::TooComplex("overflow" | "pages")) => {
                let (fixed, need) = seen.fallback(&error);
                if fixed.is_empty() && need.is_empty() {
                    return Err(error);
                }
                let mut again = Scan::default();
                let drawn = draw(
                    content,
                    sources,
                    limits,
                    &fixed,
                    &need,
                    &mut again,
                    (whole, keep),
                    &BTreeMap::new(),
                );
                based(fixed, need, &again);
                drawn
            }
            drawn => drawn,
        }
    };
    // The word-aware footnote breaks add success where main refused, but they can change where
    // Typst finds its own boundaries and take a footnote line more. When a draw with them is
    // refused for a limit main's breaks can pass (a line over a table rule or the page, the page
    // cap, the output size) and a name would be cut otherwise, main's breaks are the last
    // fallback, so the change only adds successes. At most four draws: two per attempt. The
    // retries of `render_pdf_report` (a split cited row, `MAX_KEEP_RETRIES` of them and a last
    // resort) each make a render of their own, so a report that needs them costs at most six
    // renders: 24 draws.
    let (bytes, extracted, order) = match attempt(false) {
        Err(DocError::TooComplex(_) | DocError::TooLarge(_))
            if sources
                .iter()
                .any(|row| footnote_name(row, false) != footnote_name(row, true)) =>
        {
            attempt(true)?
        }
        drawn => drawn?,
    };
    TIED_BASE.with(|base| {
        if let Some(base) = base.borrow_mut().as_mut() {
            base.size = Some((text_lines(&extracted), extracted.pages.len()));
        }
    });
    let claims = place_claims(&extracted, &order, specs, ordinals, places)?;
    let own_pdf = Some(OwnPdf::of(&bytes));
    Ok(Rendered {
        bytes,
        claims,
        own_pdf,
    })
}

/// The parameters of the last draw whose document `scan` read (`fixed`, `need`, `whole`, the kept
/// rows) and the widths of the columns it drew (`Scan::columns`): what the tied draw (#280)
/// starts from, so that it cannot bring back a row split that the cited-row recovery repaired.
/// `lines` and `pages` are those of the render that drew them, once it has one.
struct TiedBase {
    fixed: Vec<usize>,
    need: BTreeMap<usize, Vec<f64>>,
    whole: bool,
    keep: BTreeSet<(usize, usize)>,
    columns: BTreeMap<usize, Vec<f64>>,
    size: Option<(usize, usize)>,
}

thread_local! {
    static TIED_BASE: std::cell::RefCell<Option<TiedBase>> = const { std::cell::RefCell::new(None) };
}

/// The text lines of a read-back PDF, as the parity grids count them.
fn text_lines(extracted: &super::Extracted) -> usize {
    extracted
        .blocks
        .iter()
        .map(|block| block.text.split('\n').count())
        .sum()
}

/// Each cited claim on the first page, from the previous claim's, that holds its text and
/// footnote markers, in the order the template draws them. A claim that does not read back names
/// its row for the retries (`RETRY`).
fn place_claims(
    extracted: &super::Extracted,
    order: &[usize],
    specs: &[&ClaimSpec],
    ordinals: &[u32],
    places: &Places,
) -> Result<Vec<PlacedClaim>, DocError> {
    let pages = PdfPages::new(extracted, true)?;
    let last = extracted.pages.len() as u32;
    let mut claims: Vec<Option<PlacedClaim>> = vec![None; specs.len()];
    let mut page = 1u32;
    let mut footnote = 0usize;
    // In the order the template draws the claims: its footnotes are numbered, and its pages
    // run, in that order.
    for &index in order {
        deadline::check()?;
        let (spec, ordinal) = (specs[index], ordinals[index]);
        let marks: String = (1..=spec.cite.len())
            .map(|k| format!("[{}]", footnote + k))
            .collect();
        footnote += spec.cite.len();
        let found = (page..=last)
            .find(|&p| pages.holds(p, &format!("{}{marks}", spec.text)))
            .or_else(|| (page..=last).find(|&p| pages.holds(p, &spec.text)))
            // The drawn text differs from the claim (Thai marks the font stacks into others): the
            // Kat's own text, so a named refusal.
            .ok_or_else(|| {
                if let Some(&place) = places.get(&index) {
                    RETRY.with(|retry| retry.borrow_mut().cause = Some(Cause::Claim(place)));
                }
                DocError::Malformed("claim_unreadable")
            })?;
        page = found;
        claims[index] = Some(PlacedClaim {
            ordinal,
            kind: spec.kind,
            text: spec.text.clone(),
            location: format!("page:{found}"),
            cite: spec.cite.clone(),
            derive: spec.derive.clone(),
            cited: true,
        });
    }
    let claims: Vec<PlacedClaim> = claims
        .into_iter()
        .collect::<Option<_>>()
        .ok_or(DocError::Internal)?;
    Ok(claims)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_run_of_letters_costs_the_unit_join_a_bounded_number_of_steps() {
        let text = format!("{}1", "a".repeat(40_000));
        UNIT_SCAN_STEPS.with(|steps| steps.set(0));
        assert_eq!(join_figure_units(&text), text);
        let steps = UNIT_SCAN_STEPS.with(|steps| steps.get());
        assert!(steps <= 40, "{steps} characters examined in 40,001");
        // A space after a numeral looks at no more than a unit's length and one more.
        let spaced = "1 abcdefgh".repeat(1_000);
        UNIT_SCAN_STEPS.with(|steps| steps.set(0));
        join_figure_units(&spaced);
        let steps = UNIT_SCAN_STEPS.with(|steps| steps.get());
        assert!(
            steps <= 6_000,
            "{steps} characters examined for 1,000 spaces"
        );
    }

    #[test]
    fn only_a_listed_unit_joins_the_figure_before_it() {
        for unit in [
            "%", "\u{2030}", "\u{00B0}", "kg", "g", "mg", "km", "m", "cm", "mm", "l", "ml", "h",
            "min", "s", "ms", "USD", "THB", "EUR", "JPY", "GBP", "CNY",
        ] {
            assert_eq!(
                join_figure_units(&format!("12 {unit} x")),
                format!("12\u{A0}{unit} x"),
                "{unit}"
            );
        }
        for word in ["and", "the", "of", "KG", "Kg", "kgs", "mins", "usd"] {
            let text = format!("12 {word} 13");
            assert_eq!(join_figure_units(&text), text, "{word}");
        }
    }

    #[test]
    fn an_over_limit_page_count_is_refused_before_the_deadline_is_checked() {
        let limits = DocLimits {
            max_output_pages: 2,
            ..DocLimits::default()
        };
        let far = std::time::Instant::now() + std::time::Duration::from_secs(3_600);
        let run = |pages: usize| {
            deadline::scope(far, None, u64::MAX, || {
                // Every check from now on fails: only the order decides which error wins.
                deadline::expire_after_checks(0);
                after_compile(pages, &limits)
            })
        };
        assert_eq!(run(3), Err(DocError::TooComplex("pages")));
        assert_eq!(run(2), Err(DocError::Timeout));
    }

    fn block_of(rects: &[(u32, [f32; 4])]) -> Block {
        Block {
            ordinal: 0,
            piece: 0,
            text: String::new(),
            locator: Locator::PdfPage { page: 1 },
            lines: rects
                .iter()
                .map(|&(page, rect)| crate::docs::LineBox {
                    start: 0,
                    end: 0,
                    page,
                    rect,
                })
                .collect(),
            cell: None,
            unit_context: None,
            hidden: None,
            suspect: None,
        }
    }

    #[test]
    fn lines_overlap_by_their_boxes_not_by_a_rounded_baseline() {
        let overlap = |rects: &[(u32, [f32; 4])]| lines_overlap(&[block_of(rects)]);
        // The round-2 repro: baselines 761.60 and 761.48 round to 762 and 761, 11 pt overlap.
        assert!(overlap(&[
            (1, [72.9, 761.60, 140.9, 769.85]),
            (1, [129.6, 761.48, 178.5, 769.73]),
        ]));
        // A cell that merely touches, a line below, and the same box on another page are clear.
        assert!(!overlap(&[
            (1, [72.0, 700.0, 100.0, 708.0]),
            (1, [100.5, 700.0, 130.0, 708.0]),
        ]));
        assert!(!overlap(&[
            (1, [72.0, 700.0, 130.0, 708.0]),
            (1, [80.0, 689.0, 130.0, 697.0]),
        ]));
        assert!(!overlap(&[
            (1, [72.0, 700.0, 130.0, 708.0]),
            (2, [80.0, 700.0, 130.0, 708.0]),
        ]));
    }

    #[test]
    fn many_lines_stacked_in_one_column_cost_the_overlap_check_a_bounded_number_of_pairs() {
        // 3,000 lines of one paragraph share an x interval: each is compared with the few
        // boxes at its own height, not with every line above it.
        let rects: Vec<(u32, [f32; 4])> = (0..3_000)
            .map(|i| {
                let y = 800.0 - 12.0 * i as f32;
                (1, [72.0, y, 500.0, y + 10.0])
            })
            .collect();
        assert!(!lines_overlap(&[block_of(&rects)]));
        let pairs = OVERLAP_COMPARISONS.get();
        assert!(pairs <= 10 * 3_000, "{pairs} pairs for 3,000 lines");
    }

    #[test]
    fn a_thai_name_the_line_breaker_can_break_gets_no_fallback_break() {
        // Real words with no space: the line breaker finds every word boundary, so the fallback
        // break (which would fall between `ค` and `วาม` at the 40th character) is never added.
        let name = "ผลการดำเนินงานความถูกต้อง".repeat(6);
        assert_eq!(thai_breaks(&name, 40), name);
    }

    #[test]
    fn a_thai_stretch_with_no_break_is_cut_from_where_it_starts() {
        // After real words, a run with no break point is counted from its own start, and still
        // gets a break every 40 characters.
        let lead = "ผลการดำเนินงาน";
        let name = format!("{lead}{}", "ก".repeat(120));
        let out = thai_breaks(&name, 40);
        let first = out.chars().position(|c| c == '\u{200B}').expect("a break");
        assert!(first >= lead.chars().count() + 30, "first break at {first}");
        let cuts = out.matches('\u{200B}').count();
        assert!((2..=4).contains(&cuts), "{cuts} breaks");
        let long = "ก\u{0E48}".repeat(300);
        assert!(thai_breaks(&long, 40).matches('\u{200B}').count() >= 10);
    }

    #[test]
    fn a_long_thai_number_after_a_nearly_full_line_gets_a_break_before_it() {
        for digits in [39usize, 40, 60] {
            let name = format!("{}{}", "ก".repeat(30), "๑".repeat(digits));
            let out = thai_breaks(&name, 40);
            let at = out.chars().position(|c| c == '\u{200B}');
            assert_eq!(at, Some(30), "{digits} digits: {out:?}");
        }
        // A number that is not as long as a line (a year) stays on the line with what came
        // before it.
        for digits in [4usize, 20, 38] {
            let short = format!("{}{}", "ก".repeat(37), "๑".repeat(digits));
            assert_eq!(thai_breaks(&short, 40), short, "{digits} digits");
        }
    }

    #[test]
    fn a_long_thai_number_after_latin_in_one_stretch_gets_a_break_before_it() {
        let name = format!("{}{}", "W".repeat(20), "๘".repeat(39));
        let out = thai_breaks(&name, 40);
        assert_eq!(
            out.chars().position(|c| c == '\u{200B}'),
            Some(20),
            "{out:?}"
        );
    }

    #[test]
    fn a_long_thai_number_gets_no_break_after_an_ascii_digit_or_at_the_start_of_the_stretch() {
        // ASCII digits and Thai digits are one number to the reader: no break between scripts.
        let name = format!("{}{}", "1".repeat(39), "๘".repeat(39));
        assert_eq!(thai_breaks(&name, 40), name);
        // Nothing to break from at the start of a stretch.
        let long = "๑".repeat(45);
        assert!(thai_breaks(&long, 40).starts_with('๑'));
    }

    #[test]
    fn a_stretch_of_exactly_fit_characters_is_cut() {
        // One segment of 40 characters: `ก` and 39 digits, so the cutoff `>= fit` is pinned.
        let name = format!("ก{}", "๑".repeat(39));
        assert_eq!(name.chars().count(), 40);
        let out = thai_breaks(&name, 40);
        assert_eq!(
            out.chars().position(|c| c == '\u{200B}'),
            Some(1),
            "{out:?}"
        );
    }

    #[test]
    fn a_figure_with_a_thai_unit_word_is_reserved_its_width() {
        // The renderer's retry would hide a missing reservation, so check the template's input:
        // the figure, which the cell's column is made as wide as; the Thai unit word may break.
        for figure in ["1,000บาท", "๑,๒๓๔บาท", "12,345,678บาท"] {
            let found = cell_figures(&[Inline::Text(figure.to_owned())], 40, Draw::Old);
            let pieces: Vec<String> = found
                .as_array()
                .unwrap()
                .iter()
                .map(|f| {
                    f[0].to_string()
                        .replace(['"', ',', '[', ']', '\u{2060}'], "")
                })
                .collect();
            assert_eq!(pieces.len(), 1, "{figure}: {found}");
            let digits = figure.trim_end_matches(char::is_alphabetic);
            assert_eq!(pieces[0], digits.replace(',', ""), "{figure}: {found}");
        }
    }

    #[test]
    fn a_box_that_starts_lower_and_reaches_into_a_later_one_overlaps() {
        // The earlier box (by left edge) sits lower: the lookup must reach down by the tallest
        // box, or the box at bottom 100 is skipped for the one whose bottom is 102.
        assert!(lines_overlap(&[block_of(&[
            (1, [0.0, 100.0, 50.0, 110.0]),
            (1, [10.0, 102.0, 60.0, 112.0]),
        ])]));
        // Boxes of different heights: a tall one reaches the short one beside it.
        assert!(lines_overlap(&[block_of(&[
            (1, [0.0, 100.0, 50.0, 140.0]),
            (1, [10.0, 130.0, 60.0, 138.0]),
        ])]));
        assert!(!lines_overlap(&[block_of(&[
            (1, [0.0, 100.0, 50.0, 140.0]),
            (1, [10.0, 141.0, 60.0, 150.0]),
        ])]));
    }

    #[test]
    fn stacked_upward_or_side_by_side_the_overlap_check_still_compares_a_bounded_number_of_pairs() {
        // Lines stacked upward: the boxes below the current one are out of its range.
        let up: Vec<(u32, [f32; 4])> = (0..3_000)
            .map(|i| {
                let y = 12.0 * i as f32;
                (1, [72.0, y, 500.0, y + 10.0])
            })
            .collect();
        assert!(!lines_overlap(&[block_of(&up)]));
        let pairs = OVERLAP_COMPARISONS.get();
        assert!(
            pairs <= 10 * 3_000,
            "{pairs} pairs for 3,000 lines stacked upward"
        );
        // A row of cells, one box after the other at one height: a box that no longer reaches
        // the next leaves the set.
        let row: Vec<(u32, [f32; 4])> = (0..3_000)
            .map(|i| {
                let x = 20.0 * i as f32;
                (1, [x, 100.0, x + 10.0, 110.0])
            })
            .collect();
        assert!(!lines_overlap(&[block_of(&row)]));
        let pairs = OVERLAP_COMPARISONS.get();
        assert!(
            pairs <= 10 * 3_000,
            "{pairs} pairs for 3,000 boxes in a row"
        );
    }

    #[test]
    fn own_pdf_vouches_for_its_bytes_only() {
        let own = own_pdf_for_test(b"%PDF-1.7 a");
        assert!(own.vouches_for(b"%PDF-1.7 a"));
        assert!(!own.vouches_for(b"%PDF-1.7 b"));
        assert!(!own.vouches_for(b""));
    }

    #[test]
    fn the_common_spellings_of_a_unit_join_the_figure_before_them() {
        for unit in [
            "L", "mL", "t", "kW", "kWh", "MW", "GW", "GB", "MB", "TB", "M", "bn", "K", "B", "pp",
            "bps", "MHz", "SGD", "HKD", "AUD", "CHF", "MYR", "KRW", "INR", "VND", "IDR", "PHP",
        ] {
            assert_eq!(
                join_figure_units(&format!("12 {unit} x")),
                format!("12\u{A0}{unit} x"),
                "{unit}"
            );
        }
        // A listed unit still never runs into a longer word.
        for word in ["Mx", "bnk", "kWhs", "tx", "SGDs", "pps"] {
            let text = format!("12 {word} 13");
            assert_eq!(join_figure_units(&text), text, "{word}");
        }
    }

    #[test]
    fn a_table_with_no_figure_is_drawn_once_when_it_overflows() {
        // An unbreakable Thai word is refused, and no other width could have saved it.
        let one: DocContent = serde_json::from_value(serde_json::json!({"blocks": [
            {"type": "table", "header": [], "rows": [[["\u{0e01}".repeat(200)]]]}
        ]}))
        .unwrap();
        DRAWS.with(|draws| draws.set(0));
        let refused = render_pdf_report(&one, &[], &DocLimits::default());
        assert_eq!(refused.map(|_| ()), Err(DocError::TooComplex("overflow")));
        assert_eq!(DRAWS.with(|draws| draws.get()), 1);
    }

    #[test]
    fn a_report_with_many_tables_and_one_that_overflows_is_drawn_twice() {
        let chain = CHAIN;
        let prose = "alpha bravo charlie delta echo foxtrot";
        let mut blocks: Vec<serde_json::Value> = (0..120)
            .map(|_| serde_json::json!({"type": "table", "header": [], "rows": [[["2019\u{2013}2023"], ["alpha bravo"]]]}))
            .collect();
        // The round-2 wide-label case: it overflows with roomy widths, so one redraw is due.
        blocks.push(serde_json::json!({"type": "table", "header": [], "rows": [
            [[chain], ["WWWWWWWWW WWWWWWWWW WWWWWWWWW"], [prose], [prose]]
        ]}));
        let many: DocContent =
            serde_json::from_value(serde_json::json!({ "blocks": blocks })).unwrap();
        DRAWS.with(|draws| draws.set(0));
        render_pdf_report(&many, &[], &DocLimits::default()).expect("the report is drawn");
        assert_eq!(DRAWS.with(|draws| draws.get()), 2);
    }

    fn cited_row(id: CitationId) -> CitationRow {
        let source_ref: crate::evidence::source_ref::SourceRef = serde_json::from_str(
            include_str!("../../tests/fixtures/evidence/source_ref_pdf.json"),
        )
        .unwrap();
        CitationRow {
            id,
            span_id: crate::ids::SpanId::new(),
            artifact_id: crate::ids::ArtifactId::new(),
            job_id: crate::ids::JobId::new(),
            exact: "x".into(),
            source_ref,
            display: "Source document".into(),
        }
    }

    /// `rows` x 4 cells, each a cited date range without spaces (a row Typst splits by a page
    /// ends as `Internal` in main's layout).
    fn cited_table(rows: usize) -> (DocContent, Vec<CitationRow>) {
        let mut sources = Vec::new();
        let body: Vec<serde_json::Value> = (0..rows)
            .map(|r| {
                let cells: Vec<serde_json::Value> = (0..4)
                    .map(|c| {
                        let id = CitationId::new();
                        sources.push(cited_row(id));
                        let text = format!("{}ม.ค.2569\u{2013}{}ก.พ.2569", 1 + (r + c) % 28, 1 + c);
                        serde_json::json!([{"claim": {"text": text, "kind": "date", "cite": [id]}}])
                    })
                    .collect();
                serde_json::Value::Array(cells)
            })
            .collect();
        let content = serde_json::from_value(
            serde_json::json!({"blocks": [{"type": "table", "header": [], "rows": body}]}),
        )
        .unwrap();
        (content, sources)
    }

    /// `rows` x `cols` cells, each a cited date range (spaced or not) with a citation of its own.
    fn cited_grid(rows: usize, cols: usize, spaced: bool) -> (DocContent, Vec<CitationRow>) {
        let abbr = [
            "ม.ค.",
            "ก.พ.",
            "มี.ค.",
            "เม.ย.",
            "พ.ค.",
            "มิ.ย.",
            "ก.ค.",
            "ส.ค.",
            "ก.ย.",
            "ต.ค.",
            "พ.ย.",
            "ธ.ค.",
        ];
        let s = if spaced { " " } else { "" };
        let mut sources = Vec::new();
        let body: Vec<serde_json::Value> = (0..rows)
            .map(|r| {
                let cells: Vec<serde_json::Value> = (0..cols)
                    .map(|c| {
                        let id = CitationId::new();
                        sources.push(cited_row(id));
                        let text = format!(
                            "{}{s}{}{s}2569\u{2013}{}{s}{}{s}2569",
                            1 + (r + c) % 28,
                            abbr[(r + c) % 12],
                            1 + (r * 3 + c) % 28,
                            abbr[(r + 2 * c) % 12]
                        );
                        serde_json::json!([{"claim": {"text": text, "kind": "date", "cite": [id]}}])
                    })
                    .collect();
                serde_json::Value::Array(cells)
            })
            .collect();
        let content = serde_json::from_value(
            serde_json::json!({"blocks": [{"type": "table", "header": [], "rows": body}]}),
        )
        .unwrap();
        (content, sources)
    }

    #[test]
    fn the_retry_of_a_split_cited_row_costs_one_more_render_and_no_more() {
        let (content, sources) = cited_table(24);
        DRAWS.with(|draws| draws.set(0));
        render_pdf_report(&content, &sources, &DocLimits::default()).expect("the report renders");
        // Measured: each render of the table is two draws (its widths, then the old ones), and
        // the retry is one render: never a third. The dates of this table are ranges, so the
        // report also gets the one tied draw (#280), after the recovery: five draws.
        assert_eq!(DRAWS.with(|draws| draws.get()), 5);
    }

    #[test]
    fn a_baseline_that_fails_for_another_reason_than_its_layout_gets_no_tied_draw() {
        // An unreadable claim is no layout the tied widths could cure: the baseline's one draw is
        // its answer, though the report holds a date range that offers a tie.
        let mut sources = Vec::new();
        let id = CitationId::new();
        sources.push(cited_row(id));
        let paragraph = serde_json::json!({"type": "paragraph", "text": [
            {"claim": {"text": UNREADABLE, "kind": "number", "cite": [id]}}
        ]});
        let dates = serde_json::json!({"type": "table", "header": [], "rows": [[
            ["1 \u{0E21}.\u{0E04}. 2569\u{2013}31 \u{0E18}.\u{0E04}. 2569"], ["x"]
        ]]});
        TIED_KEEP.with(|kept| kept.borrow_mut().clear());
        let (result, draws, _) = render_counted(&report(vec![paragraph, dates]), &sources);
        assert_eq!(result, Err(DocError::Malformed("claim_unreadable")));
        assert_eq!(draws, 1);
        assert!(TIED_KEEP.with(|kept| kept.borrow().is_empty()));
    }

    #[test]
    fn the_tied_draw_keeps_whole_the_rows_the_recovery_kept() {
        // The table needs #295's retry (a cited row a page splits) and holds date ranges, so the
        // tied draw runs after it: with the rows the retry kept whole, never with none.
        let (content, sources) = cited_table(24);
        KEPT.with(|kept| kept.borrow_mut().clear());
        TIED_KEEP.with(|kept| kept.borrow_mut().clear());
        render_pdf_report(&content, &sources, &DocLimits::default()).expect("the report renders");
        let retried = KEPT.with(|kept| kept.borrow().clone());
        let tied = TIED_KEEP.with(|kept| kept.borrow().clone());
        assert!(!retried.is_empty() && !retried[0].is_empty(), "{retried:?}");
        assert_eq!(tied, vec![retried.last().unwrap().clone()]);
    }

    #[test]
    fn the_retry_keeps_whole_only_the_split_rows_of_the_table_that_needs_it() {
        // Two cited tables: only the first has a row a page splits, so only its rows may be kept
        // whole and the second is drawn as main draws it.
        let (mut content, mut sources) = cited_table(24);
        let (second, more) = cited_table(3);
        content.blocks.extend(second.blocks);
        sources.extend(more);
        KEPT.with(|kept| kept.borrow_mut().clear());
        render_pdf_report(&content, &sources, &DocLimits::default()).expect("the report renders");
        let kept = KEPT.with(|kept| kept.borrow().clone());
        assert_eq!(kept.len(), 1, "one retry");
        assert!(!kept[0].is_empty());
        assert!(
            kept[0].iter().all(|&(group, row)| group == 0 && row < 24),
            "{:?}",
            kept[0]
        );
        // Not every cited row of the first table: only the split one.
        assert!(kept[0].len() < 24, "{:?}", kept[0]);
    }

    #[test]
    fn a_one_page_table_whose_cited_cell_cannot_read_back_is_drawn_once() {
        // The same claim in a one-row table: no row is split by a page, so none is the cause.
        let thai =
            "\u{0E01}\u{0E49}\u{0E32}\u{0E01}\u{0E35}\u{0E49}\u{0E35}\u{0E01}\u{0E39}\u{0E49}";
        let id = CitationId::new();
        let content: DocContent = serde_json::from_value(serde_json::json!({"blocks": [
            {"type": "table", "header": [], "rows": [[[{"claim": {"text": thai, "kind": "number", "cite": [id]}}]]]}
        ]}))
        .unwrap();
        DRAWS.with(|draws| draws.set(0));
        assert_eq!(
            render_pdf_report(&content, &[cited_row(id)], &DocLimits::default()).map(|_| ()),
            Err(DocError::Malformed("claim_unreadable"))
        );
        assert_eq!(DRAWS.with(|draws| draws.get()), 1);
    }

    #[test]
    fn a_paragraph_the_pdf_cannot_read_back_is_drawn_once() {
        // U+0E35 twice around a tone mark: the extracted text differs from the claim. No table is
        // in the report, so no row can be the cause and nothing is drawn again.
        let thai =
            "\u{0E01}\u{0E49}\u{0E32}\u{0E01}\u{0E35}\u{0E49}\u{0E35}\u{0E01}\u{0E39}\u{0E49}";
        let id = CitationId::new();
        let content: DocContent = serde_json::from_value(serde_json::json!({"blocks": [
            {"type": "paragraph", "text": [{"claim": {"text": thai, "kind": "number", "cite": [id]}}]}
        ]}))
        .unwrap();
        DRAWS.with(|draws| draws.set(0));
        assert_eq!(
            render_pdf_report(&content, &[cited_row(id)], &DocLimits::default()).map(|_| ()),
            Err(DocError::Malformed("claim_unreadable"))
        );
        assert_eq!(DRAWS.with(|draws| draws.get()), 1);
    }

    /// A claim whose text the PDF does not read back as written (U+0E35 twice around a tone mark).
    const UNREADABLE: &str =
        "\u{0E01}\u{0E49}\u{0E32}\u{0E01}\u{0E35}\u{0E49}\u{0E35}\u{0E01}\u{0E39}\u{0E49}";

    /// A table of one row: `words` uncited words, then a cited date range. A page splits it when
    /// `words` is large, and its claim reads back when the table is alone.
    fn long_cited_row(words: usize, sources: &mut Vec<CitationRow>) -> serde_json::Value {
        let id = CitationId::new();
        sources.push(cited_row(id));
        serde_json::json!({"type": "table", "header": [], "rows": [[
            ["alpha ".repeat(words)],
            [{"claim": {"text": "1 ม.ค. 2569\u{2013}2 ก.พ. 2569", "kind": "date", "cite": [id]}}]
        ]]})
    }

    fn report(blocks: Vec<serde_json::Value>) -> DocContent {
        serde_json::from_value(serde_json::json!({ "blocks": blocks })).unwrap()
    }

    /// The row sets (`(group, row)`) the retries of a render kept whole, in order.
    type KeptSets = Vec<BTreeSet<(usize, usize)>>;

    /// What `render_pdf_report` did with `content`: its result, the draws it cost and the row sets
    /// its retries kept whole.
    fn render_counted(
        content: &DocContent,
        sources: &[CitationRow],
    ) -> (Result<(), DocError>, usize, KeptSets) {
        DRAWS.with(|draws| draws.set(0));
        KEPT.with(|kept| kept.borrow_mut().clear());
        let result = render_pdf_report(content, sources, &DocLimits::default()).map(|_| ());
        let kept = KEPT.with(|kept| kept.borrow().clone());
        (result, DRAWS.with(|draws| draws.get()), kept)
    }

    /// The `(group, row)` of the table rows a page splits in the last document drawn.
    fn rows_split_in_the_last_draw() -> BTreeSet<(usize, usize)> {
        DRAWN.with(|drawn| scan(drawn.borrow().last().expect("a draw")).split_rows)
    }

    #[test]
    fn an_unreadable_claim_in_an_unsplit_row_is_drawn_once_when_a_later_cited_row_splits() {
        // The Thai claim is in group 0; the row a page splits is group 1's. Keeping that row whole
        // would not make the claim read back: it would only turn the refusal into `overflow`.
        let mut sources = Vec::new();
        let id = CitationId::new();
        sources.push(cited_row(id));
        let thai = serde_json::json!({"type": "table", "header": [], "rows": [[
            [{"claim": {"text": UNREADABLE, "kind": "number", "cite": [id]}}]
        ]]});
        let long = long_cited_row(1500, &mut sources);
        let (alone, ..) = render_counted(&report(vec![long.clone()]), &sources);
        assert_eq!(alone, Ok(()), "the later row reads back on its own");
        let (result, draws, kept) = render_counted(&report(vec![thai, long]), &sources);
        assert!(rows_split_in_the_last_draw().contains(&(1, 0)));
        assert_eq!(result, Err(DocError::Malformed("claim_unreadable")));
        assert_eq!((draws, kept.len()), (1, 0));
    }

    #[test]
    fn an_unreadable_paragraph_claim_is_drawn_once_when_a_cited_row_splits() {
        let mut sources = Vec::new();
        let id = CitationId::new();
        sources.push(cited_row(id));
        let paragraph = serde_json::json!({"type": "paragraph", "text": [
            {"claim": {"text": UNREADABLE, "kind": "number", "cite": [id]}}
        ]});
        let long = long_cited_row(1500, &mut sources);
        let (result, draws, kept) = render_counted(&report(vec![paragraph, long]), &sources);
        assert!(rows_split_in_the_last_draw().contains(&(1, 0)));
        assert_eq!(result, Err(DocError::Malformed("claim_unreadable")));
        assert_eq!((draws, kept.len()), (1, 0));
    }

    #[test]
    fn a_pdf_export_error_beside_a_split_row_the_writer_can_tag_is_drawn_once() {
        // U+20000 has no glyph in the fonts: the PDF/A export fails. A cited row is split by a
        // page, and the writer tags it: it is not the cause of the failure.
        let mut sources = Vec::new();
        let long = long_cited_row(1500, &mut sources);
        let paragraph = serde_json::json!({"type": "paragraph", "text": ["alpha \u{20000} beta"]});
        let (result, draws, kept) = render_counted(&report(vec![paragraph, long]), &sources);
        assert!(rows_split_in_the_last_draw().contains(&(1, 0)));
        assert_eq!(result, Err(DocError::Internal));
        assert_eq!((draws, kept.len()), (1, 0));
    }

    #[test]
    fn a_retry_that_fails_on_a_row_it_kept_whole_returns_the_first_error() {
        // A tall cell with a cited claim in it, and one cited row after it: the retry keeps the row
        // of the claim that failed whole, and the same claim fails again. A row already kept whole
        // is no cause any more: nothing more is kept or drawn, and the first error is the answer.
        let mut sources = Vec::new();
        let (id, id2) = (CitationId::new(), CitationId::new());
        sources.push(cited_row(id));
        sources.push(cited_row(id2));
        let words = [
            "budget",
            "Revenue",
            "alpha",
            "Cost",
            "รายได้",
            "period",
            "โครงการ",
            "ค่าใช้จ่าย",
        ];
        let tall: String = words
            .iter()
            .cycle()
            .take(100)
            .map(|w| format!("{w} "))
            .collect();
        let (a, b) = (CitationId::new(), CitationId::new());
        sources.push(cited_row(a));
        sources.push(cited_row(b));
        let rows = vec![
            serde_json::json!([
                [tall, {"claim": {"text": "42", "kind": "number", "cite": [id]}}],
                [{"claim": {"text": "4ก.พ.2569\u{2013}2ก.พ.2569", "kind": "date", "cite": [id2]}}]
            ]),
            serde_json::json!([
                [{"claim": {"text": "1 ม.ค. 2569\u{2013}2 ก.พ. 2569", "kind": "date", "cite": [a]}}],
                [{"claim": {"text": "1 ม.ค. 2569\u{2013}2 ก.พ. 2569", "kind": "date", "cite": [b]}}]
            ]),
        ];
        let content = report(vec![
            serde_json::json!({"type": "table", "header": [], "rows": rows}),
        ]);
        let (result, draws, kept) = render_counted(&content, &sources);
        assert_eq!(result, Err(DocError::Malformed("claim_unreadable")));
        assert_eq!(kept, [BTreeSet::from([(0, 0)])]);
        assert_eq!(draws, 4, "main's layout and the retry, two draws each");
    }

    #[test]
    fn the_last_resort_keeps_whole_only_the_cited_rows_of_the_tables_that_needed_a_row() {
        let cited: BTreeSet<(usize, usize)> =
            [(0, 1), (0, 2), (0, 3), (1, 0), (1, 4), (2, 0)].into();
        let keep: BTreeSet<(usize, usize)> = [(0, 1), (1, 0)].into();
        let tried: BTreeSet<(usize, usize)> = [(0, 1)].into();
        assert_eq!(
            last_resort(&cited, &keep, &tried),
            Some([(0, 1), (0, 2), (0, 3), (1, 0), (1, 4)].into())
        );
        // Everything the last resort would keep is what the last retry kept: no draw.
        let tried: BTreeSet<(usize, usize)> = [(0, 1), (0, 2), (0, 3)].into();
        assert_eq!(last_resort(&cited, &[(0, 2)].into(), &tried), None);
    }

    #[test]
    fn retries_that_keep_dividing_rows_end_with_every_cited_row_of_their_table_whole() {
        // 60 rows of 5 spaced cells: each retry keeps the rows it found split and splits others
        // in turn, so the retries run out and the last resort keeps all 60 rows of the table.
        let (content, sources) = cited_grid(60, 5, true);
        let (result, draws, kept) = render_counted(&content, &sources);
        assert_eq!(result, Ok(()));
        // The bound: the retries and the last resort, each render at most four draws.
        assert_eq!(kept.len(), MAX_KEEP_RETRIES + 1, "{kept:?}");
        assert!(draws <= 4 * (MAX_KEEP_RETRIES + 2), "{draws} draws");
        let all: BTreeSet<(usize, usize)> = (0..60).map(|row| (0, row)).collect();
        assert_eq!(kept.last(), Some(&all));
    }

    /// The 12x5 table of `a_retry_that_ends_in_a_named_limit_returns_the_first_error`: main's
    /// layout ends `claim_unreadable`, so a retry follows.
    fn first_error_fixture() -> (DocContent, Vec<CitationRow>) {
        let (content, sources) = cited_grid(12, 5, true);
        let mut value = serde_json::to_value(&content).unwrap();
        value["blocks"][0]["rows"][11][0]
            .as_array_mut()
            .unwrap()
            .push(serde_json::json!("alpha ".repeat(400)));
        (serde_json::from_value(value).unwrap(), sources)
    }

    /// Renders `content` in a job scope whose deadline and cancel token `at_retry` can end the
    /// moment a retry is about to render.
    fn render_with_retry_hook(
        content: &DocContent,
        sources: &[CitationRow],
        at_retry: impl Fn(&tokio_util::sync::CancellationToken) + 'static,
    ) -> Result<(), DocError> {
        let token = tokio_util::sync::CancellationToken::new();
        let hook_token = token.clone();
        AT_RETRY.with(|hook| *hook.borrow_mut() = Some(Box::new(move || at_retry(&hook_token))));
        let result = crate::docs::deadline::scope(
            std::time::Instant::now() + std::time::Duration::from_secs(600),
            Some(token),
            u64::MAX,
            || render_pdf_report(content, sources, &DocLimits::default()).map(|_| ()),
        );
        AT_RETRY.with(|hook| *hook.borrow_mut() = None);
        result
    }

    #[test]
    fn a_deadline_during_a_retry_returns_the_first_error() {
        let (content, sources) = first_error_fixture();
        let result = render_with_retry_hook(&content, &sources, |_| {
            crate::docs::deadline::expire_after_checks(0);
        });
        assert_eq!(result, Err(DocError::Malformed("claim_unreadable")));
    }

    #[test]
    fn a_panic_in_a_retry_returns_the_first_error() {
        // A retry compiles a layout main never draws: a panic there must not replace main's error
        // (the pool would map it to `Internal`).
        let (content, sources) = first_error_fixture();
        let result = render_with_retry_hook(&content, &sources, |_| panic!("a retry panics"));
        assert_eq!(result, Err(DocError::Malformed("claim_unreadable")));
    }

    #[test]
    fn a_cancellation_during_a_retry_returns_cancelled() {
        let (content, sources) = first_error_fixture();
        let result = render_with_retry_hook(&content, &sources, |token| token.cancel());
        assert_eq!(result, Err(DocError::Cancelled));
    }

    type TestHook = std::cell::RefCell<Option<Box<dyn Fn()>>>;

    /// `first_error_fixture` through a one-thread `DocPool` whose call timeout is four times the
    /// first render's (at least 5 s), as the product runs it. The job holds its first retry until
    /// `release` is dropped: the pool's own deadline, or a cancel, then ends the call while Typst
    /// is still held. `during_hold` runs once the retry is held, with the cancel token. The pool
    /// is returned for a second job.
    async fn pooled_retry_held(
        hold_at: &'static std::thread::LocalKey<TestHook>,
        during_hold: impl FnOnce(&tokio_util::sync::CancellationToken),
    ) -> (
        Result<(), DocError>,
        super::super::pool::DocPool,
        std::sync::mpsc::Sender<()>,
    ) {
        let (content, sources) = first_error_fixture();
        let timer = std::time::Instant::now();
        let _ = render_pdf_report(&content, &sources, &DocLimits::default());
        let limits = DocLimits {
            call_timeout: (timer.elapsed() * 4).max(std::time::Duration::from_secs(5)),
            ..DocLimits::default()
        };
        // Fails the test if the call has not returned by then, whatever the worker is doing: the
        // pool's own call timeout ends a call well inside it. It covers the startup and the wait
        // for the hold; the hold arriving restarts it for the wait for the call's return.
        let call_timeout = limits.call_timeout;
        let watchdog = tokio::time::sleep(call_timeout * 3);
        let pool = super::super::pool::DocPool::new(1, limits).unwrap();
        let cancel = tokio_util::sync::CancellationToken::new();
        let (release, job_release) = std::sync::mpsc::channel::<()>();
        let (held_tx, mut held_rx) = tokio::sync::oneshot::channel::<()>();
        let result = {
            let call = pool.run(
                crate::ids::WorkspaceId::new(),
                &cancel,
                None,
                move |limits| {
                    hold_at.with(|hook| {
                        let held_tx = std::cell::Cell::new(Some(held_tx));
                        *hook.borrow_mut() = Some(Box::new(move || {
                            if let Some(held_tx) = held_tx.take() {
                                let _ = held_tx.send(());
                            }
                            // Held until the test drops `release` (on return or on unwind): only
                            // the pool's deadline or a cancel can end the call before that.
                            let _ = job_release.recv();
                        }));
                    });
                    let result = render_pdf_report(&content, &sources, limits).map(|_| ());
                    hold_at.with(|hook| *hook.borrow_mut() = None);
                    result
                },
            );
            tokio::pin!(call);
            tokio::pin!(watchdog);
            // The watchdog bounds every wait, so none is fixed here: a call that ends
            // before the retry is held is the failure, with its result. A hold signal that
            // arrived counts first; a closed channel (the job ended early) is not a hold, and the
            // call then reports its own result.
            tokio::select! {
                biased;
                Ok(()) = &mut held_rx => {}
                result = &mut call => panic!("the call ended before its retry was held: {result:?}"),
                () = &mut watchdog => panic!("the retry was never held"),
            }
            watchdog
                .as_mut()
                .reset(tokio::time::Instant::now() + call_timeout * 3);
            during_hold(&cancel);
            // A result that is ready beats the watchdog.
            tokio::select! {
                biased;
                result = &mut call => result,
                () = &mut watchdog => panic!("the call did not return: nothing ended the held retry"),
            }
        };
        (result, pool, release)
    }

    #[tokio::test]
    async fn the_pool_returns_the_first_error_when_its_deadline_fires_during_a_retry() {
        // Nothing ends the held retry but the pool's own call timeout.
        let (result, _pool, release) = pooled_retry_held(&AT_RETRY, |_| {}).await;
        drop(release);
        assert_eq!(result, Err(DocError::Malformed("claim_unreadable")));
    }

    #[tokio::test]
    async fn the_pool_returns_the_first_error_when_its_deadline_fires_before_the_retry_is_prepared()
    {
        // Held right after the first render failed, before the cited rows are scanned.
        let (result, _pool, release) = pooled_retry_held(&AT_FIRST_ERROR, |_| {}).await;
        drop(release);
        assert_eq!(result, Err(DocError::Malformed("claim_unreadable")));
    }

    #[tokio::test]
    async fn a_caller_cancel_during_a_pooled_retry_returns_cancelled() {
        let (result, _pool, release) = pooled_retry_held(&AT_RETRY, |cancel| cancel.cancel()).await;
        drop(release);
        assert_eq!(result, Err(DocError::Cancelled));
    }

    #[tokio::test]
    async fn the_worker_is_free_after_the_pool_returns_the_offered_first_error() {
        let (result, pool, release) = pooled_retry_held(&AT_RETRY, |_| {}).await;
        assert_eq!(result, Err(DocError::Malformed("claim_unreadable")));
        // The deadline answered while the job was still held; letting it go, it stops at its
        // next check, and the next job gets the only worker.
        drop(release);
        let next = pool
            .run(
                crate::ids::WorkspaceId::new(),
                &tokio_util::sync::CancellationToken::new(),
                // A slot that is never released fails the assertion below instead of hanging.
                Some(tokio::time::Instant::now() + std::time::Duration::from_secs(30)),
                |_| Ok(7_u8),
            )
            .await;
        assert_eq!(next, Ok(7));
    }

    #[test]
    fn a_last_resort_that_ends_in_a_named_limit_returns_the_first_error() {
        // The 60x5 table of the last-resort test with 400 plain words in the last row: the four
        // narrow retries and the last resort all run, and the last resort ends as `overflow`.
        let (content, sources) = cited_grid(60, 5, true);
        let mut value = serde_json::to_value(&content).unwrap();
        value["blocks"][0]["rows"][59][0]
            .as_array_mut()
            .unwrap()
            .push(serde_json::json!("alpha ".repeat(400)));
        let content: DocContent = serde_json::from_value(value).unwrap();
        let (result, _, kept) = render_counted(&content, &sources);
        assert_eq!(result, Err(DocError::Malformed("claim_unreadable")));
        assert_eq!(kept.len(), MAX_KEEP_RETRIES + 1, "{kept:?}");
    }

    #[test]
    fn a_claim_failure_seeds_the_retry_with_its_own_row_only() {
        // The Thai claim of row (0, 11) fails; the 1,500-word cited row of the next table is split
        // by a page and tagged, and reads back. Keeping it whole too would end as `overflow`.
        let (mut content, mut sources) = cited_grid(12, 5, true);
        let long = long_cited_row(1500, &mut sources);
        content.blocks.extend(report(vec![long]).blocks);
        let (result, _, kept) = render_counted(&content, &sources);
        assert_eq!(result, Ok(()));
        assert_eq!(kept.len(), 1, "{kept:?}");
        assert_eq!(
            kept[0].len(),
            1,
            "only the failing claim's row: {:?}",
            kept[0]
        );
        assert!(kept[0].iter().all(|&(group, _)| group == 0));
        let rendered = render_pdf_report(&content, &sources, &DocLimits::default()).unwrap();
        assert_eq!(rendered.claims.len(), 12 * 5 + 1);
    }

    /// A 24x4 cited table (its rows the writer cannot tag), then `paragraph`.
    fn cited_table_then(paragraph: serde_json::Value) -> (DocContent, Vec<CitationRow>) {
        let (mut content, mut sources) = cited_table(24);
        let id = CitationId::new();
        sources.push(cited_row(id));
        let paragraph = serde_json::json!({"type": "paragraph", "text": paragraph});
        let mut paragraph = paragraph;
        if let Some(text) = paragraph["text"].as_array_mut()
            && let Some(claim) = text.iter_mut().find(|t| t["claim"].is_object())
        {
            claim["claim"]["cite"] = serde_json::json!([id]);
        }
        content.blocks.extend(report(vec![paragraph]).blocks);
        (content, sources)
    }

    #[test]
    fn a_retry_that_exposes_an_unreadable_paragraph_is_not_drawn_again() {
        // The first retry fixes the tagging failure and exposes the paragraph's claim, which no
        // row explains: the first error is returned, not a growing keep set or a last resort.
        let (content, sources) = cited_table_then(serde_json::json!([
            {"claim": {"text": UNREADABLE, "kind": "number", "cite": []}}
        ]));
        let (result, draws, kept) = render_counted(&content, &sources);
        assert_eq!(result, Err(DocError::Internal));
        assert_eq!(kept.len(), 1, "{kept:?}");
        assert!(draws <= 4, "{draws} draws");
    }

    #[test]
    fn a_retry_that_exposes_a_missing_glyph_is_not_drawn_again() {
        let (content, sources) = cited_table_then(serde_json::json!(["alpha \u{20000} beta"]));
        let (result, draws, kept) = render_counted(&content, &sources);
        assert_eq!(result, Err(DocError::Internal));
        assert_eq!(kept.len(), 1, "{kept:?}");
        assert!(draws <= 4, "{draws} draws");
    }

    #[test]
    fn a_retry_that_ends_in_a_named_limit_returns_the_first_error() {
        // The 12x5 table of `a_claim_failure_seeds_the_retry_with_its_own_row_only`, with 400
        // plain words after the cited date of the last row's first cell. Main's layout ends as
        // `claim_unreadable`; keeping that row whole does not fit its page, and the retry ends
        // as `overflow`. The error of the render main would have made is the answer.
        let (content, sources) = cited_grid(12, 5, true);
        let mut value = serde_json::to_value(&content).unwrap();
        value["blocks"][0]["rows"][11][0]
            .as_array_mut()
            .unwrap()
            .push(serde_json::json!("alpha ".repeat(400)));
        let content: DocContent = serde_json::from_value(value).unwrap();
        let (result, draws, kept) = render_counted(&content, &sources);
        assert_eq!(result, Err(DocError::Malformed("claim_unreadable")));
        assert_eq!(kept.len(), 1, "{kept:?}");
        assert_eq!(draws, 4, "main's layout and the retry, two draws each");
    }

    #[test]
    fn a_claim_whose_citation_is_missing_is_drawn_once() {
        // The report fails before any scan ran: no row is without tags for that.
        let (content, _) = cited_table(24);
        let (result, draws, kept) = render_counted(&content, &[]);
        assert_eq!(result, Err(DocError::Internal));
        assert_eq!((draws, kept.len()), (1, 0));
    }

    #[test]
    fn a_run_that_reaches_a_rule_crosses_it_and_one_inside_the_inset_does_not() {
        assert!(crosses((100.0, 150.0), 150.0, 0.0));
        assert!(crosses((150.0, 160.0), 150.0, 0.0));
        assert!(!crosses((100.0, 148.0), 150.0, 0.0));
        assert!(!crosses((152.0, 200.0), 150.0, 0.0));
        // Codex's name: its ink ends 0.277 pt before the edge of a 1 pt stroke.
        assert!(!crosses((100.0, 161.757), 162.534, 0.5));
        // The slash: its ink runs 1.3 pt past the stroke.
        assert!(crosses((72.9, 166.245), 164.446, 0.5));
        // Ink inside the stroke, short of its centre.
        assert!(crosses((100.0, 162.2), 162.534, 0.5));
    }

    fn run(x0: f64, x1: f64, ink: Option<(f64, f64)>, baseline: f64, size: f64) -> Run {
        Run {
            x0,
            x1,
            ink,
            baseline,
            size,
            group: None,
            cell: None,
        }
    }

    #[test]
    fn runs_that_meet_on_one_baseline_are_one_line_and_a_line_across_a_rule_crosses_it() {
        // Two runs that meet at a rule at 150: one line, whose ink spans both sides.
        let mut met = [
            run(100.0, 150.0, Some((101.0, 149.6)), 200.0, 11.0),
            run(150.0, 170.0, Some((150.4, 169.0)), 200.0, 11.0),
        ];
        let joined = lines(&mut met);
        assert_eq!(joined.len(), 1);
        assert_eq!(joined[0].ink, Some((101.0, 169.0)));
        assert!(crosses(joined[0].ink.unwrap(), 150.0, 0.5));
        // Trailing spaces end at 141.9 and the next cell starts at 139.6: two lines.
        let mut apart = [
            run(100.0, 141.9, Some((101.0, 135.6)), 200.0, 11.0),
            run(139.6, 190.0, Some((141.6, 189.0)), 200.0, 11.0),
        ];
        assert_eq!(lines(&mut apart).len(), 2);
        // A run of spaces between two abutting runs keeps the chain joined and adds no ink.
        let mut spaced = [
            run(100.0, 120.0, Some((101.0, 119.0)), 200.0, 11.0),
            run(120.0, 124.0, None, 200.0, 11.0),
            run(124.0, 150.0, Some((125.0, 149.0)), 200.0, 11.0),
        ];
        let joined = lines(&mut spaced);
        assert_eq!(joined.len(), 1);
        assert_eq!(joined[0].ink, Some((101.0, 149.0)));
        // A footnote mark on a raised baseline joins the text before it.
        let mut marked = [
            run(100.0, 150.0, Some((101.0, 149.0)), 200.0, 8.0),
            run(150.0, 155.0, Some((150.2, 154.8)), 196.0, 5.6),
        ];
        let joined = lines(&mut marked);
        assert_eq!(joined.len(), 1);
        assert!(crosses(joined[0].ink.unwrap(), 152.0, 0.5));
        // The next row, one line height down, is no part of it.
        let mut rows = [
            run(100.0, 150.0, Some((101.0, 149.0)), 200.0, 11.0),
            run(150.0, 190.0, Some((151.0, 189.0)), 214.85, 11.0),
        ];
        assert_eq!(lines(&mut rows).len(), 2);
        // Two runs whose advances abut in two cells are two lines; in one cell, one.
        let abut = |cells: [(usize, f64); 2]| {
            let mut runs = [
                Run {
                    cell: Some(cells[0]),
                    ..run(100.0, 120.0, Some((101.0, 119.0)), 200.0, 11.0)
                },
                Run {
                    cell: Some(cells[1]),
                    ..run(120.0, 150.0, Some((121.0, 149.0)), 200.0, 11.0)
                },
            ];
            lines(&mut runs).len()
        };
        assert_eq!(abut([(0, 90.0), (1, 140.0)]), 2);
        assert_eq!(abut([(0, 90.0), (0, 90.0)]), 1);
    }

    #[test]
    fn ink_outside_its_cell_leaves_it() {
        // Codex's `1`: the advance starts in the cell, the ink is past the cell's right rule.
        assert!(leaves((82.997, 86.836), (70.866, 0.5), Some((80.916, 0.5))));
        // `42`, in the first column (its left border is the table's left rule).
        assert!(!leaves(
            (72.562, 81.562),
            (70.866, 0.5),
            Some((83.941, 0.5))
        ));
        // `Control`, in the next cell.
        assert!(!leaves((86.222, 120.0), (83.941, 0.5), Some((140.0, 0.5))));
        // Ink that touches the left stroke leaves, as ink that touches the right one does.
        assert!(leaves((71.366, 80.0), (70.866, 0.5), Some((83.941, 0.5))));
        assert!(leaves((72.0, 83.441), (70.866, 0.5), Some((83.941, 0.5))));
        // No right border: only the left one counts.
        assert!(!leaves((90.0, 400.0), (70.866, 0.5), None));
    }

    #[test]
    fn every_run_of_a_row_split_across_pages_belongs_to_a_cell() {
        // One row whose first cell runs over a page: its second page is a piece of the cell.
        let c = table_of(json!([[[PROSE9.repeat(120)], ["x"]]]));
        let world = ReportWorld::new(report_data(&c, &[]).unwrap());
        let document = typst::compile::<PagedDocument>(&world).output.unwrap();
        assert!(document.pages().len() >= 2);
        let mut cells = HashMap::new();
        let mut current = None;
        for (index, page) in document.pages().iter().enumerate() {
            let mut walk = Walk {
                rules: Vec::new(),
                runs: Vec::new(),
                current,
                differs: Vec::new(),
                label: Label::new(PicoStr::intern("kw-table")).expect("a label"),
                cells: std::mem::take(&mut cells),
                cell: None,
                cell_at: None,
                page: index,
                splits: Splits::default(),
            };
            walk.frame(&page.frame, Transform::identity());
            current = walk.current;
            cells = std::mem::take(&mut walk.cells);
            assert!(!walk.runs.is_empty(), "page {}", index + 1);
            for run in &walk.runs {
                let (_, left) = run
                    .cell
                    .unwrap_or_else(|| panic!("a run of page {} has no cell", index + 1));
                assert!(
                    walk.rules.iter().any(|rule| (rule.0 - left).abs() <= 0.01),
                    "page {}: no rule at {left}",
                    index + 1
                );
            }
        }
    }

    const CHAIN: &str = "100,000\u{2192}\u{2013}200,000\u{2192}\u{2013}300,000\u{2192}\u{2013}400,000\u{2192}\u{2013}500,000";
    const PROSE9: &str = "alpha bravo charlie delta echo foxtrot golf hotel india";
    const NAME: &str = "ประภัสสรศิริวัฒนกุล";
    const MONTHLY: &str =
        "Monthly operating expenses for the regional office including facilities and payroll";
    const THAI_LINE: &str = "รายงานผลการดำเนินงานประจำเดือนสำหรับหน่วยงานในพื้นที่และสรุปค่าใช้จ่าย";

    fn table_of(rows: serde_json::Value) -> DocContent {
        serde_json::from_value(json!({"blocks": [{"type": "table", "header": [], "rows": rows}]}))
            .unwrap()
    }

    /// What the first draw of `c` shows to `scan`.
    fn first_scan(c: &DocContent) -> Scan {
        let world = ReportWorld::new(report_data(c, &[]).unwrap());
        let document = typst::compile::<PagedDocument>(&world).output.unwrap();
        scan(&document)
    }

    /// The text items `c` is drawn with for the given retry state (`fixed`, `need`).
    fn drawn_text(
        c: &DocContent,
        fixed: &[usize],
        need: &BTreeMap<usize, Vec<f64>>,
    ) -> Vec<String> {
        fn items(frame: &Frame, out: &mut Vec<String>) {
            for (_, item) in frame.items() {
                match item {
                    FrameItem::Group(group) => items(&group.frame, out),
                    FrameItem::Text(text) => out.push(text.text.to_string()),
                    _ => {}
                }
            }
        }
        let world = ReportWorld::new(data(c, &[], fixed, need).unwrap().0);
        let document = typst::compile::<PagedDocument>(&world).output.unwrap();
        let mut out = Vec::new();
        for page in document.pages() {
            items(&page.frame, &mut out);
        }
        out
    }

    /// Whether a draw lets a date range break after its dash (a zero-width space there).
    fn hints_a_range(drawn: &[String]) -> bool {
        drawn.iter().any(|t| t.contains("\u{2013}\u{200B}"))
    }

    const RANGE: &str = "1/2/2569\u{2013}31/12/2569";

    /// The x of each vertical rule of the first page of `c` for the given retry state, left to right.
    fn rule_xs(c: &DocContent, fixed: &[usize], need: &BTreeMap<usize, Vec<f64>>) -> Vec<f64> {
        fn walk(frame: &Frame, ts: Transform, out: &mut Vec<f64>) {
            for (pos, item) in frame.items() {
                match item {
                    FrameItem::Group(group) => walk(
                        &group.frame,
                        ts.pre_concat(Transform::translate(pos.x, pos.y))
                            .pre_concat(group.transform),
                        out,
                    ),
                    FrameItem::Shape(shape, _) => {
                        if let Geometry::Line(line) = &shape.geometry
                            && line.x.to_pt() == 0.0
                        {
                            out.push(pos.transform(ts).x.to_pt());
                        }
                    }
                    _ => {}
                }
            }
        }
        let world = ReportWorld::new(data(c, &[], fixed, need).unwrap().0);
        let document = typst::compile::<PagedDocument>(&world).output.unwrap();
        let mut out = Vec::new();
        walk(&document.pages()[0].frame, Transform::identity(), &mut out);
        out.sort_by(f64::total_cmp);
        out.dedup_by(|a, b| (*a - *b).abs() < 0.01);
        out
    }

    #[test]
    fn a_retry_with_the_old_widths_gives_a_thai_figure_column_the_width_of_its_old_pieces() {
        // A chain of Thai percentages: with its digits joined into one figure its pieces are
        // narrower (about 45 pt) than the old ones (about 122 pt). The retry is main's: the old
        // pieces, whatever the first draw broke.
        let wide = "WWWWWWWWWW alpha bravo charlie delta echo foxtrot golf hotel india";
        let c: DocContent = serde_json::from_value(json!({"blocks": [{
            "type": "table",
            "header": [[""], [""], ["\u{0E51}\u{0E52}.\u{0E55}%\u{2013}\u{0E51}\u{0E55}.\u{0E50}%\u{2013}\u{0E51}\u{0E57}.\u{0E55}%"], [wide]],
            "rows": [[["\u{0e01}\u{0e48}".repeat(36)], ["alpha bravo charlie"], [""], [""]]],
        }]}))
        .unwrap();
        let xs = rule_xs(&c, &[0], &BTreeMap::new());
        assert_eq!(xs.len(), 5, "{xs:?}");
        assert!(xs[3] - xs[2] > 100.0, "{xs:?}");
    }

    #[test]
    fn only_the_first_draw_of_a_table_without_room_lets_a_date_range_break() {
        // Eight narrow columns of ranges: no room, so the first draw breaks the range after its
        // dash. A retry (the old widths or the measured ones) draws the range as before.
        let narrow = table_of(json!([[
            [RANGE],
            [RANGE],
            [RANGE],
            [RANGE],
            [RANGE],
            [RANGE],
            [RANGE],
            [RANGE]
        ]]));
        assert!(hints_a_range(&drawn_text(&narrow, &[], &BTreeMap::new())));
        assert!(!hints_a_range(&drawn_text(&narrow, &[0], &BTreeMap::new())));
        let need = BTreeMap::from([(0, vec![50.0; 8])]);
        assert!(!hints_a_range(&drawn_text(&narrow, &[], &need)));
        assert!(!hints_a_range(&drawn_text(&narrow, &[0], &need)));
        // A table with room for every range whole (long prose wraps beside it) never hints one.
        let roomy = table_of(json!([[[PROSE9.repeat(6)], [RANGE]]]));
        assert!(!hints_a_range(&drawn_text(&roomy, &[], &BTreeMap::new())));
    }

    /// A report of two tables: `first`, a narrow row, and `second`, which needs a retry.
    fn two_tables(first: serde_json::Value, second: serde_json::Value) -> DocContent {
        serde_json::from_value(json!({"blocks": [
            {"type": "table", "header": [], "rows": [first]},
            second,
        ]}))
        .unwrap()
    }

    /// The second table of a report that needs a retry: Thai pairs that cross their rule on the
    /// first draw, beside a wide header word and `header` figure (in column 3 of 4).
    fn crossing_table(figure: &str, pairs: usize) -> serde_json::Value {
        let wide = "WWWWWWWWWW alpha bravo charlie delta echo foxtrot golf hotel india";
        json!({
            "type": "table",
            "header": [[""], [""], [figure], [wide]],
            "rows": [[["\u{0e01}\u{0e48}".repeat(pairs)], ["alpha bravo charlie"], [""], [""]]],
        })
    }

    /// What the first table of `c` (a one-row table at the top of the first page) shows for the
    /// given retry state: its text items with their x, and the x of each of its vertical rules.
    /// The table is the rules at the page's top (its row's rules all start at one y and run the
    /// row's height) and the text between them.
    fn top_row(
        c: &DocContent,
        fixed: &[usize],
        need: &BTreeMap<usize, Vec<f64>>,
    ) -> (Vec<(String, f64)>, Vec<f64>) {
        let world = ReportWorld::new(data(c, &[], fixed, need).unwrap().0);
        top_row_of(&typst::compile::<PagedDocument>(&world).output.unwrap())
    }

    /// The x of the vertical rules of each row of tables on the first page of `document`, top
    /// to bottom (rules that start at the same y are one row).
    fn rule_rows(document: &PagedDocument) -> Vec<Vec<f64>> {
        rule_rows_on(document, 0)
    }

    /// `rule_rows` of page `page` (from 0).
    fn rule_rows_on(document: &PagedDocument, page: usize) -> Vec<Vec<f64>> {
        fn walk(frame: &Frame, ts: Transform, out: &mut Vec<(f64, f64)>) {
            for (pos, item) in frame.items() {
                match item {
                    FrameItem::Group(group) => walk(
                        &group.frame,
                        ts.pre_concat(Transform::translate(pos.x, pos.y))
                            .pre_concat(group.transform),
                        out,
                    ),
                    FrameItem::Shape(shape, _) => {
                        if let Geometry::Line(line) = &shape.geometry
                            && line.x.to_pt() == 0.0
                        {
                            let at = pos.transform(ts);
                            out.push((at.y.to_pt(), at.x.to_pt()));
                        }
                    }
                    _ => {}
                }
            }
        }
        let mut found = Vec::new();
        walk(
            &document.pages()[page].frame,
            Transform::identity(),
            &mut found,
        );
        found.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
        let mut rows: Vec<(f64, Vec<f64>)> = Vec::new();
        for (y, x) in found {
            match rows.last_mut() {
                Some((top, xs)) if (*top - y).abs() < 0.01 => {
                    if !xs.iter().any(|seen| (seen - x).abs() < 0.01) {
                        xs.push(x);
                    }
                }
                _ => rows.push((y, vec![x])),
            }
        }
        rows.into_iter().map(|r| r.1).collect()
    }

    /// `top_row` of a compiled document.
    fn top_row_of(document: &PagedDocument) -> (Vec<(String, f64)>, Vec<f64>) {
        type Texts = Vec<(String, f64, f64)>;
        type Rules = Vec<(f64, f64, f64)>;
        fn walk(frame: &Frame, ts: Transform, texts: &mut Texts, rules: &mut Rules) {
            for (pos, item) in frame.items() {
                match item {
                    FrameItem::Group(group) => walk(
                        &group.frame,
                        ts.pre_concat(Transform::translate(pos.x, pos.y))
                            .pre_concat(group.transform),
                        texts,
                        rules,
                    ),
                    FrameItem::Text(text) => {
                        let at = pos.transform(ts);
                        texts.push((text.text.to_string(), at.x.to_pt(), at.y.to_pt()));
                    }
                    FrameItem::Shape(shape, _) => {
                        if let Geometry::Line(line) = &shape.geometry
                            && line.x.to_pt() == 0.0
                        {
                            let at = pos.transform(ts);
                            rules.push((at.x.to_pt(), at.y.to_pt(), line.y.to_pt()));
                        }
                    }
                    _ => {}
                }
            }
        }
        let (mut texts, mut rules) = (Vec::new(), Vec::new());
        walk(
            &document.pages()[0].frame,
            Transform::identity(),
            &mut texts,
            &mut rules,
        );
        let top = rules.iter().map(|r| r.1).fold(f64::INFINITY, f64::min);
        let height = rules
            .iter()
            .find(|r| (r.1 - top).abs() < 0.01)
            .expect("the first table draws rules")
            .2;
        let mut xs: Vec<f64> = rules
            .iter()
            .filter(|r| (r.1 - top).abs() < 0.01)
            .map(|r| r.0)
            .collect();
        xs.sort_by(f64::total_cmp);
        xs.dedup_by(|a, b| (*a - *b).abs() < 0.01);
        let items = texts
            .into_iter()
            .filter(|t| t.2 > top && t.2 < top + height)
            .map(|t| (t.0, t.1))
            .collect();
        (items, xs)
    }

    /// A word only the second table holds, in both reports (the first holds dates).
    const SECOND_MARK: &str = "foxtrot";

    /// The first table is drawn on the retry as on the two-table report's own first draw (its
    /// rows, its break, its widths and every rule), whichever retry the second table needs, and
    /// the exported PDF holds it: that is what `fresh` in the template says of a table whose
    /// own group is not in the retry. `fragments` are the date parts of the first table's cells;
    /// each must be drawn once per cell.
    fn assert_an_untouched_table_keeps_its_first_draw(
        first: serde_json::Value,
        second: serde_json::Value,
        crossing: &str,
        measured: bool,
    ) {
        let cells = first.as_array().unwrap().len();
        let fragments: Vec<String> = first
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|cell| {
                cell[0]
                    .as_str()
                    .unwrap()
                    .split('\u{2013}')
                    .map(String::from)
            })
            .collect();
        let expected = |fragment: &str| {
            first
                .as_array()
                .unwrap()
                .iter()
                .filter(|cell| cell[0].as_str().unwrap().contains(fragment))
                .count()
        };
        let second_json = second.to_string();
        let both = two_tables(first.clone(), second);
        let (before, before_rules) = top_row(&both, &[], &BTreeMap::new());
        assert_eq!(before_rules.len(), cells + 1, "{before_rules:?}");
        let names: Vec<String> = before.iter().map(|t| t.0.clone()).collect();
        assert!(hints_a_range(&names), "{names:?}");
        for fragment in &fragments {
            let n = names
                .iter()
                .filter(|t| t.contains(fragment.as_str()))
                .count();
            assert_eq!(n, expected(fragment), "{fragment} not drawn: {names:?}");
        }
        // The retry the renderer makes: the second table is group 1, the first is group 0.
        let (fixed, need) = first_scan(&both).fallback(&DocError::TooComplex("overflow"));
        if measured {
            assert!(
                fixed.is_empty() && need.keys().copied().eq([1usize]),
                "{fixed:?} {need:?}"
            );
        } else {
            assert!(fixed == [1] && need.is_empty(), "{fixed:?} {need:?}");
        }
        let (retry, retry_rules) = top_row(&both, &fixed, &need);
        assert_eq!(retry, before, "the first table's text moved");
        assert_eq!(retry_rules, before_rules, "a rule of the first table moved");
        // What the renderer itself drew and exported: two draws, the first one's first table is
        // the second one's, cell by cell, and the exported PDF holds both tables.
        DRAWS.with(|draws| draws.set(0));
        DRAWN.with(|drawn| drawn.borrow_mut().clear());
        EXPORTED.with(|exported| exported.borrow_mut().clear());
        let rendered =
            render_pdf_report(&both, &[], &DocLimits::default()).expect("the report renders");
        assert_eq!(DRAWS.with(|draws| draws.get()), 2, "no retry was made");
        let drawn = DRAWN.with(|drawn| drawn.borrow().clone());
        assert_eq!(drawn.len(), 2);
        let (first_text, first_rules) = top_row_of(&drawn[0]);
        let handed = EXPORTED.with(|exported| exported.borrow().clone());
        assert_eq!(handed.len(), 1, "one draw reached the export");
        let (exported, exported_rules) = top_row_of(&handed[0]);
        // The second table is still a table of its own columns in what was exported.
        let tables = rule_rows(&handed[0]);
        assert!(
            tables.len() >= 2 && tables.last().unwrap().len() == 5,
            "the second table is not a table of four columns: {tables:?}"
        );
        assert_eq!(
            first_rules, before_rules,
            "the first draw is not the baseline"
        );
        assert_eq!(
            exported, first_text,
            "the exported first table's text moved"
        );
        assert_eq!(
            exported_rules, first_rules,
            "a rule of the exported first table moved"
        );
        for (i, cell) in first.as_array().unwrap().iter().enumerate() {
            let held: Vec<&str> = exported
                .iter()
                .filter(|t| t.1 >= exported_rules[i] - 0.01 && t.1 < exported_rules[i + 1] - 0.01)
                .map(|t| t.0.as_str())
                .collect();
            for fragment in cell[0].as_str().unwrap().split('\u{2013}') {
                assert!(
                    held.iter().any(|t| t.contains(fragment)),
                    "cell {i} lost {fragment}: {held:?}"
                );
            }
        }
        let read =
            crate::docs::extract(MediaKind::Pdf, &rendered.bytes, &DocLimits::default()).unwrap();
        let text: String = read
            .blocks
            .iter()
            .map(|b| b.text.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        for fragment in &fragments {
            let in_pdf = text.matches(fragment.as_str()).count();
            let wanted = expected(fragment) + second_json.matches(fragment.as_str()).count();
            assert_eq!(in_pdf, wanted, "{fragment} in the PDF: {text}");
        }
        assert_eq!(
            text.matches(crossing).count(),
            second_json.matches(crossing).count(),
            "the crossing cell of the second table is not in the PDF: {text}"
        );
        assert_eq!(
            text.matches(SECOND_MARK).count(),
            second_json.matches(SECOND_MARK).count(),
            "the second table's content is not in the PDF: {text}"
        );
    }

    /// The rows of the first table: four ranges, as in the reproducer of the review, and eight.
    fn narrow_rows() -> [serde_json::Value; 2] {
        let row = |range: &str, n: usize| {
            serde_json::Value::Array((0..n).map(|_| json!([range])).collect())
        };
        [row("2024-01-01\u{2013}2024-12-31", 4), row(RANGE, 8)]
    }

    #[test]
    fn an_untouched_narrow_table_keeps_its_first_draw_on_the_measured_width_retry() {
        let adjacent = crossing_table("5/6/2570\u{2013}30/11/2570", 36);
        for first in narrow_rows() {
            assert_an_untouched_table_keeps_its_first_draw(
                first,
                adjacent.clone(),
                "\u{0e01}\u{0e48}",
                true,
            );
        }
    }

    #[test]
    fn an_untouched_narrow_table_keeps_its_first_draw_on_the_piece_width_retry() {
        // The round-2 wide-label case: it crosses with roomy widths, and has no measured need.
        let chain = CHAIN;
        let prose = "alpha bravo charlie delta echo foxtrot";
        let wide_label = json!({"type": "table", "header": [], "rows": [
            [[chain], ["WWWWWWWWW WWWWWWWWW WWWWWWWWW"], [prose], [prose]]
        ]});
        for first in narrow_rows() {
            assert_an_untouched_table_keeps_its_first_draw(
                first,
                wide_label.clone(),
                "300,000",
                false,
            );
        }
    }

    #[test]
    fn a_figure_pushed_past_its_cell_by_leading_spaces_fails_the_check() {
        // Five no-break spaces and a `1` are one run: its advance starts inside the first cell,
        // its ink starts past the cell's right rule.
        let nbsp = "\u{a0}".repeat(5);
        let c = table_of(json!([
            [[nbsp, "1"], [""], [CHAIN], [CHAIN], [MONTHLY], [THAI_LINE]],
            [
                [""],
                ["Statement of operating expenses or service costs"],
                [""],
                [""],
                [""],
                [""]
            ],
        ]));
        let seen = first_scan(&c);
        assert!(seen.crossings);
        assert_eq!(seen.crossed, [0]);
        // Whatever the retry does, the table is never accepted on its first draw.
        DRAWS.with(|draws| draws.set(0));
        match render_pdf_report(&c, &[], &DocLimits::default()) {
            Ok(_) | Err(DocError::TooComplex("overflow")) => {}
            Err(other) => panic!("{other:?}"),
        }
        assert_eq!(DRAWS.with(|draws| draws.get()), 2);
    }

    #[test]
    fn a_table_whose_measured_retry_still_crosses_is_refused_after_two_draws() {
        // A takes 54 pairs of a consonant and a tone mark, so it crosses and its measured column
        // is `need`. W fits its column on the first draw (its ink ends 0.81 pt inside the content
        // edge, so it is not kept) and is squeezed across its rule on the second. No layout fits:
        // A's column, W's natural column, the empty column and the narrowest the prose column
        // can be (its widest word and the insets) are wider than the page.
        const W_NATURAL: f64 = 93.14; // W's ink (88.64 pt), both insets and half a point
        const PROSE_NARROWEST: f64 = 36.04; // `foxtrot`, the widest word of PROSE9: ink 32.04 + 4
        let c = table_of(json!([
            [["\u{0e01}\u{0e48}".repeat(54)], [NAME], [""], [""]],
            [[""], [""], [""], [PROSE9]],
        ]));
        let seen = first_scan(&c);
        assert_eq!(seen.crossed, [0]);
        assert!(seen.differs.is_empty());
        let (fixed, need) = seen.fallback(&DocError::TooComplex("overflow"));
        assert!(fixed.is_empty());
        let sum: f64 = need[&0].iter().sum();
        assert!(sum > 0.0 && sum <= TEXT_WIDTH_PT, "{sum}");
        let empty_column = 2.0 * CELL_INSET_PT;
        assert!(
            sum + W_NATURAL + empty_column + PROSE_NARROWEST > TEXT_WIDTH_PT,
            "a layout fits: {sum}"
        );
        DRAWS.with(|draws| draws.set(0));
        let refused = render_pdf_report(&c, &[], &DocLimits::default());
        assert_eq!(refused.map(|_| ()), Err(DocError::TooComplex("overflow")));
        assert_eq!(DRAWS.with(|draws| draws.get()), 2);
    }

    /// The Codex repro: a date range beside an `auto` column that fills the line.
    fn repro() -> DocContent {
        let approval = "Regional planning committee review pending";
        table_with_header(json!([
            [
                ["1 ม.ค. 2569\u{2013}31 ธ.ค. 2569"],
                [approval],
                [
                    "The local planning committee reviewed comments from residents and approved a revised construction schedule for the community center"
                ]
            ],
            [["1234567890123456"], [approval], ["Approved"]],
            [["Current"], [approval], ["Pending"]],
        ]))
    }

    fn table_with_header(rows: serde_json::Value) -> DocContent {
        serde_json::from_value(json!({"blocks": [{"type": "table",
            "header": [["Period"], ["Approval"], ["Status and notes"]], "rows": rows}]}))
        .unwrap()
    }

    /// What `repro` reads back as on main cde1220 (read from a run on main before the tie
    /// existed): the blocks of the PDF, which hold the text lines of the page.
    const MAIN_REPRO: [&str; 2] = [
        "Period Approval Status and notes\n1 ม.ค. 2569–31 ธ.ค.\n2569\nRegional planning committee\nreview pending\nThe local planning committee\nreviewed comments from residents\nand approved a revised construction\nschedule for the community center\n1234567890123456 Regional planning committee\nreview pending\nApproved",
        "Current Regional planning committee\nreview pending\nPending",
    ];

    /// The text blocks of `rendered`, as the PDF reader gives them.
    fn blocks_of(rendered: &Rendered) -> Vec<String> {
        crate::docs::extract(MediaKind::Pdf, &rendered.bytes, &DocLimits::default())
            .unwrap()
            .blocks
            .into_iter()
            .map(|b| b.text)
            .collect()
    }

    fn text_lines(blocks: &[String]) -> usize {
        blocks.iter().map(|b| b.split('\n').count()).sum()
    }

    /// Sets a hook and clears it when the test ends, also when it fails.
    struct Hook(&'static std::thread::LocalKey<std::cell::Cell<bool>>);
    impl Hook {
        fn set(key: &'static std::thread::LocalKey<std::cell::Cell<bool>>) -> Hook {
            key.with(|k| k.set(true));
            Hook(key)
        }
    }
    impl Drop for Hook {
        fn drop(&mut self) {
            self.0.with(|k| k.set(false));
        }
    }

    fn widths_between(xs: &[f64]) -> Vec<f64> {
        xs.windows(2).map(|w| w[1] - w[0]).collect()
    }

    fn assert_widths(got: &[f64], want: &[f64], what: &str) {
        assert_eq!(got.len(), want.len(), "{what}: {got:?} {want:?}");
        for (g, w) in got.iter().zip(want) {
            assert!((g - w).abs() < 0.02, "{what}: {got:?} {want:?}");
        }
    }

    #[test]
    fn scan_reads_the_column_widths_typst_drew() {
        // The Codex repro: its `auto` column is 176.37 pt wide on main.
        let c = repro();
        let want = widths_between(&rule_xs(&c, &[], &BTreeMap::new()));
        let columns = first_scan(&c).columns;
        assert_widths(&columns[&0], &want, "repro");
        assert!((columns[&0][1] - 176.37).abs() < 0.05, "{:?}", columns[&0]);
        // 60 rows over several pages, then a table of four columns that starts on a later page:
        // its rules are on that page only.
        let row = json!([
            ["1 ม.ค. 2569\u{2013}31 ธ.ค. 2569"],
            ["12,345.67 บาท"],
            [
                "รายงานผลการดำเนินงานประจำเดือนสำหรับหน่วยงานในพื้นที่และสรุปค่าใช้จ่ายของโครงการทั้งหมดในปีงบประมาณนี้"
            ],
        ]);
        let c: DocContent = serde_json::from_value(json!({"blocks": [
            {"type": "table", "header": [], "rows": vec![row; 60]},
            {"type": "table", "header": [], "rows": [[["a"], ["b"], ["c"], ["d"]]]},
        ]}))
        .unwrap();
        let world = ReportWorld::new(report_data(&c, &[]).unwrap());
        let document = typst::compile::<PagedDocument>(&world).output.unwrap();
        let pages = document.pages().len();
        assert!(pages > 1, "{pages} pages");
        let columns = scan(&document).columns;
        assert_eq!(columns.len(), 2, "{columns:?}");
        let first = &rule_rows_on(&document, 0)[0];
        assert_widths(&columns[&0], &widths_between(first), "60 rows");
        assert!(rule_rows_on(&document, 0).iter().all(|xs| xs.len() != 5));
        let last = rule_rows_on(&document, pages - 1);
        let second = last
            .iter()
            .find(|xs| xs.len() == 5)
            .expect("the second table");
        assert_widths(&columns[&1], &widths_between(second), "second table");
    }

    /// The date `date` is whole on a line of `blocks` this many times.
    fn dates_whole(blocks: &[String], date: &str) -> usize {
        let key = |s: &str| -> String {
            s.chars()
                .filter(|c| !c.is_whitespace() && !matches!(c, '\u{200B}' | '\u{2060}'))
                .collect()
        };
        blocks
            .iter()
            .flat_map(|b| b.split('\n'))
            .map(|l| key(l).matches(&key(date)).count())
            .sum()
    }

    #[test]
    fn a_tied_table_keeps_every_other_column_at_its_main_width() {
        let range = "1 ม.ค. 2569\u{2013}31 ธ.ค. 2569";
        let mut row: Vec<serde_json::Value> = (0..6).map(|_| json!([range])).collect();
        row.push(json!(["ok"]));
        let c = table_of(json!([row]));
        DRAWN.with(|drawn| drawn.borrow_mut().clear());
        let rendered = render_pdf_report(&c, &[], &DocLimits::default()).expect("renders");
        let drawn = DRAWN.with(|drawn| drawn.borrow().clone());
        assert!(drawn.len() >= 2, "{} draws: no tied draw", drawn.len());
        // The tied draw is the last one, main's returned document the one before it.
        let main = widths_between(&rule_rows(&drawn[drawn.len() - 2])[0]);
        let tied = widths_between(&rule_rows(&drawn[drawn.len() - 1])[0]);
        assert_eq!(main.len(), 7);
        assert!((tied[6] - main[6]).abs() < 0.01, "{main:?} {tied:?}");
        for j in 0..6 {
            assert!(tied[j] >= main[j] - 0.01, "{j}: {main:?} {tied:?}");
        }
        let blocks = blocks_of(&rendered);
        for date in ["1 ม.ค. 2569", "31 ธ.ค. 2569"] {
            assert_eq!(dates_whole(&blocks, date), 6, "{date}: {blocks:?}");
        }
    }

    #[test]
    fn a_tie_that_adds_text_lines_is_not_used() {
        // Every measured width halved: the tied layout is worse than main's, which is returned.
        let rendered = {
            let _hook = Hook::set(&NARROW_TIE);
            render_pdf_report(&repro(), &[], &DocLimits::default()).unwrap()
        };
        let blocks = blocks_of(&rendered);
        assert_eq!(text_lines(&blocks), 15, "{blocks:?}");
        assert_eq!(blocks, MAIN_REPRO);
    }

    #[test]
    fn a_refused_tied_draw_gives_main_render() {
        let rendered = {
            let _hook = Hook::set(&FAIL_TIED_DRAW);
            render_pdf_report(&repro(), &[], &DocLimits::default()).unwrap()
        };
        assert_eq!(blocks_of(&rendered), MAIN_REPRO);
    }

    #[test]
    fn a_timed_out_tied_draw_gives_main_render() {
        let rendered = {
            let _hook = Hook::set(&TIMEOUT_TIED_DRAW);
            render_pdf_report(&repro(), &[], &DocLimits::default()).unwrap()
        };
        assert_eq!(blocks_of(&rendered), MAIN_REPRO);
    }

    #[test]
    fn a_panicking_tied_draw_gives_main_render() {
        let rendered = {
            let _hook = Hook::set(&PANIC_TIED_DRAW);
            render_pdf_report(&repro(), &[], &DocLimits::default()).unwrap()
        };
        assert_eq!(blocks_of(&rendered), MAIN_REPRO);
    }

    #[test]
    fn a_report_without_a_tied_cell_draws_as_before() {
        let draws = |c: &DocContent| {
            DRAWS.with(|draws| draws.set(0));
            let _ = render_pdf_report(c, &[], &DocLimits::default());
            DRAWS.with(|draws| draws.get())
        };
        // The counts of main cde1220, read from runs on the structure commit, which draws as main.
        let ascii: Vec<serde_json::Value> = (0..6)
            .map(|_| json!(["1 Jan 2569\u{2013}31 Dec 2569"]))
            .collect();
        assert_eq!(draws(&table_of(json!([ascii]))), 1, "ASCII month names");
        let paragraph: DocContent = serde_json::from_value(json!({"blocks": [
            {"type": "paragraph", "text": ["ช่วง 1 ม.ค. 2569\u{2013}31 ธ.ค. 2569 รวม"]}]}))
        .unwrap();
        assert_eq!(draws(&paragraph), 1, "a paragraph");
        let words = "alpha bravo charlie delta echo foxtrot";
        let file = table_of(json!([[
            ["docs/(รอบ 1 ม.ค. 2569\u{2013}31 ธ.ค. 2569 ฉบับร่าง).pdf"],
            [words],
            [words]
        ]]));
        assert_eq!(draws(&file), 1, "a bracketed file name");
        // A row of month ranges that main renders (1 draw) costs one more.
        let row: Vec<serde_json::Value> = (0..6)
            .map(|_| json!(["1 ม.ค. 2569\u{2013}31 ธ.ค. 2569"]))
            .collect();
        assert_eq!(draws(&table_of(json!([row]))), 2, "month ranges");
    }

    #[test]
    fn offers_tie_holds_the_cell_cap() {
        let table = |header: bool, rows: usize, range: bool| -> DocContent {
            let rows: Vec<serde_json::Value> = (0..rows)
                .map(|i| match range && i == 0 {
                    true => json!([["1 ม.ค. 2569\u{2013}31 ธ.ค. 2569"]]),
                    false => json!([["x"]]),
                })
                .collect();
            let header: Vec<serde_json::Value> = if header { vec![json!(["h"])] } else { vec![] };
            serde_json::from_value(json!({"blocks": [
                {"type": "table", "header": header, "rows": rows}]}))
            .unwrap()
        };
        assert!(offers_tie(&table(false, 4_000, true)));
        assert!(!offers_tie(&table(false, 4_001, true)));
        // The header cells count.
        assert!(offers_tie(&table(true, 3_999, true)));
        assert!(!offers_tie(&table(true, 4_000, true)));
        assert!(!offers_tie(&table(false, 4_000, false)));
    }

    /// The text a segment of a tied cell draws, with the no-break spaces as spaces and the places
    /// a line may break (zero-width spaces, word joiners) removed.
    fn read_as_written(segments: Vec<Segment>) -> String {
        segments
            .into_iter()
            .flat_map(|segment| match segment {
                Segment::Plain(text) => vec![text],
                Segment::Range(first, second) => vec![first, second],
            })
            .collect::<String>()
            .chars()
            .filter(|c| !matches!(c, '\u{200B}' | '\u{2060}'))
            .map(|c| if c == '\u{A0}' { ' ' } else { c })
            .collect()
    }

    #[test]
    fn every_tied_cell_reads_as_its_source_text() {
        // No character of a cell is drawn twice or left out, whatever the shape of its dates: a
        // chain of dates, a range with spaces around its dash, a bare first day, a year range with
        // an era, a URL, two ranges in a cell, and words around a range.
        for text in [
            "1 ม.ค. 69\u{2013}2 ม.ค. 69\u{2013}3 ม.ค. 69",
            "1ม.ค.2569\u{2013}31ธ.ค.2569\u{2013}5ม.ค.2570",
            "1 ม.ค. 2569 \u{2013} 31 ธ.ค. 2569",
            "1\u{2013}31 ม.ค. 2569",
            "1 ม.ค.\u{2013}31 ธ.ค. 2569",
            "พ.ศ. 2567\u{2013}พ.ศ. 2569",
            "https://example.com/1ม.ค.2569\u{2013}31ธ.ค.2569",
            "ช่วง 1 ม.ค. 2569\u{2013}31 ธ.ค. 2569 และ 1 ก.พ. 2569\u{2014}28 ก.พ. 2569 รวม",
            "1 ม.ค. 2569\u{2013}31 ธ.ค. 2569\u{2013}",
        ] {
            let source = read_as_written(cell_segments(text, Draw::Old));
            assert_eq!(
                read_as_written(cell_segments(text, Draw::Tied)),
                source,
                "{text}"
            );
        }
    }

    #[test]
    fn column_widths_ignore_rules_a_hair_apart_and_known_groups() {
        // Group 0: a rule drawn twice 0.004 pt apart is one rule; group 1 is known already.
        let rule = |x: f64, group: usize| (x, 0.0, 10.0, 0.5, Some(group));
        let rules = [
            rule(10.0, 0),
            rule(10.004, 0),
            rule(30.0, 0),
            rule(10.0, 1),
            rule(20.0, 1),
        ];
        let known = BTreeMap::from([(1usize, vec![5.0])]);
        let found = column_widths(&rules, &known);
        assert_eq!(found.keys().copied().collect::<Vec<_>>(), [0]);
        assert_eq!(found[&0], [20.0]);
    }

    #[test]
    fn a_spaced_dash_is_tied_to_its_first_date_and_a_chain_is_not_a_range() {
        let range = "1 ม.ค. 2569 \u{2013} 31 ธ.ค. 2569";
        let [Segment::Range(first, second)] = &cell_segments(range, Draw::Tied)[..] else {
            panic!("one range");
        };
        // The spaces before the dash are no-break spaces: it never starts a line; those after it
        // stay spaces, where the line breaks.
        assert_eq!(first, "1\u{a0}ม.ค.\u{a0}2569\u{a0}\u{2013} ");
        assert_eq!(second, "31\u{a0}ธ.ค.\u{a0}2569");
        let quoted = "\u{201C}1 ม.ค. 2569\u{2013}31 ธ.ค. 2569\u{201D}";
        let [Segment::Range(first, second)] = &cell_segments(quoted, Draw::Tied)[..] else {
            panic!("one range");
        };
        assert!(first.starts_with('\u{201C}') && second.ends_with('\u{201D}'));
        // Each side of a dash of a chain holds a range: the cell stays one plain stretch.
        let chain = "1 ม.ค. 69\u{2013}2 ม.ค. 69\u{2013}3 ม.ค. 69";
        assert!(matches!(
            &cell_segments(chain, Draw::Tied)[..],
            [Segment::Plain(_)]
        ));
    }

    #[test]
    fn a_tied_draw_keeps_the_widths_beside_url_columns() {
        // The URL row of the integration test: the columns without a tied date keep main's widths.
        let c = table_of(json!([[
            ["ok"],
            ["สรุปผลการประเมิน"],
            ["งบประมาณ"],
            ["https://example.com/20กุมภาพันธ์2569~7พฤษภาคม2569,"],
            ["https://example.com/12 มกราคม 2569\u{2013}23 กันยายน 69/x"],
            ["\"25 ธ.ค. 2569\u{2013}13 ก.ค. 69,"],
        ]]));
        DRAWN.with(|drawn| drawn.borrow_mut().clear());
        render_pdf_report(&c, &[], &DocLimits::default()).expect("renders");
        let drawn = DRAWN.with(|drawn| drawn.borrow().clone());
        assert!(drawn.len() >= 2, "{} draws", drawn.len());
        let main = widths_between(&rule_rows(&drawn[drawn.len() - 2])[0]);
        let tied = widths_between(&rule_rows(&drawn[drawn.len() - 1])[0]);
        for j in 0..5 {
            assert!((tied[j] - main[j]).abs() < 0.01, "{j}: {main:?} {tied:?}");
        }
    }

    /// A one-thread pool whose tied draw signals the returned receiver when it is entered, and
    /// then holds (`hold_tied_draw`); `key` is unique to the test.
    fn held_pool(
        key: u64,
        call_timeout: std::time::Duration,
    ) -> (
        crate::docs::pool::DocPool,
        tokio::sync::mpsc::UnboundedReceiver<()>,
    ) {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        TIED_ENTERED.lock().unwrap().push((key, tx));
        let limits = DocLimits {
            call_timeout,
            max_input_bytes: key,
            ..DocLimits::default()
        };
        (crate::docs::pool::DocPool::new(1, limits).unwrap(), rx)
    }

    /// Waits for the signal that the tied draw was entered, bounded only to end a hung test.
    async fn entered(rx: &mut tokio::sync::mpsc::UnboundedReceiver<()>) {
        let wait = tokio::time::timeout(std::time::Duration::from_secs(300), rx.recv());
        wait.await
            .expect("the tied draw was never entered")
            .unwrap();
    }

    #[tokio::test]
    async fn a_finished_baseline_is_returned_when_the_tied_draw_outlasts_the_pool_deadline() {
        let call_timeout = std::time::Duration::from_secs(30);
        let (pool, mut rx) = held_pool(123_456_789, call_timeout);
        let c = repro();
        let cancel = tokio_util::sync::CancellationToken::new();
        let run = pool.run(
            crate::ids::WorkspaceId::new(),
            &cancel,
            None,
            move |limits| render_pdf_report(&c, &[], limits),
        );
        // Once the held tied draw is entered, the clock jumps past the call deadline.
        let expire = async {
            entered(&mut rx).await;
            tokio::time::pause();
            tokio::time::advance(call_timeout + std::time::Duration::from_secs(1)).await;
        };
        let (rendered, ()) = tokio::join!(run, expire);
        let rendered = rendered.expect("the finished baseline stands");
        assert_eq!(blocks_of(&rendered), MAIN_REPRO);
    }

    #[tokio::test]
    async fn an_explicit_cancel_during_the_tied_draw_is_cancelled() {
        let (pool, mut rx) = held_pool(123_456_790, std::time::Duration::from_secs(30));
        let cancel = tokio_util::sync::CancellationToken::new();
        let c = repro();
        let run = pool.run(
            crate::ids::WorkspaceId::new(),
            &cancel,
            None,
            move |limits| render_pdf_report(&c, &[], limits),
        );
        // The cancel comes only after the tied draw is entered.
        let stop = async {
            entered(&mut rx).await;
            cancel.cancel();
        };
        let (result, ()) = tokio::join!(run, stop);
        assert_eq!(result, Err(DocError::Cancelled));
    }
}

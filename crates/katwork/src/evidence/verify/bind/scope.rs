//! The scope of a figure (round 6 of #361): everything its evidence says beyond its value, read
//! from the source alone. A figure is supported only when every code point of its scope is read:
//! part of a figure or a date, a gap, a mark of the allowed set, or a word the closed vocabulary
//! or the claim reads. This file is the source side (the scope walk, the tokenizer, the mark set
//! and the vocabulary); the claim side is `Subject::unread`.
use std::collections::HashMap;
use std::sync::OnceLock;

use katwork_thai::{Ctx, Found, Number, NumberRole, find_dates, find_numbers, is_gap};
use serde_json::{Value, json};

use super::{Bindings, Group, Kind, points, sign, step, steps};
use crate::evidence::verify::subject::{
    STOP_WORDS, THAI_PREFIXES, UNIT_WORDS, is_thai, runs, with_unit_words,
};

/// Scale words a unit text may state that `find_numbers` does not read after `1` ("in
/// thousands", "(Millions of Baht)", "THB thousands", "Unit: millions"), and the Thai scales.
pub(in crate::evidence::verify) const SCALE_WORDS: &[&str] = &[
    "thousand",
    "thousands",
    "million",
    "millions",
    "billion",
    "billions",
    "mn",
    "bn",
    "000",
];

/// The words that make a sign-only difference a matter of wording ("a loss of 1,250" against
/// "(1,250)"), not a contradiction.
pub(in crate::evidence::verify) const SIGN_WORDS: &[&str] = &[
    "ขาดทุน",
    "ติดลบ",
    "ลบ",
    "ลดลง",
    "loss",
    "losses",
    "deficit",
    "negative",
    "decrease",
    "decline",
];

/// Lead words of a unit text, and the Thai scales the scanner reads.
const UNIT_TEXT: &[&str] = &["unit", "units", "หน่วย", "ล้าน", "พันล้าน"];

/// Whether the scanner read a figure in scientific notation as its mantissa and exponent sign
/// (`1.25E` then `05` of `1.25E-05`): the code is the figure's own text.
fn exponent(n: &Found<Number>) -> bool {
    n.value.role == NumberRole::Code
        && n.raw.strip_suffix(['E', 'e']).is_some_and(|m| {
            !m.is_empty()
                && m.chars()
                    .all(|c| c.is_ascii_digit() || c == '.' || c == ',')
        })
}

/// The first code point no rule reads.
#[derive(Debug, Clone, PartialEq)]
pub(in crate::evidence::verify) enum Unread {
    /// A mark outside the allowed set.
    Mark(char),
    /// A figure glued to this one: only words lie between them.
    Figure((usize, usize)),
    /// A word the vocabulary and the claim do not read.
    Word(String),
    /// A text too long to scan.
    TooLong,
    /// The figure's place in the block is not known (a quote relocated by its match key).
    Unlocated,
}

impl Unread {
    /// The detail a hold carries.
    pub(in crate::evidence::verify) fn detail(&self) -> Value {
        match self {
            Unread::Mark(c) => json!({"mark": c.to_string()}),
            Unread::Figure((a, b)) => json!({"figure": [a, b]}),
            Unread::Word(w) => json!({"word": w}),
            Unread::TooLong => json!({"text": "too_long"}),
            Unread::Unlocated => json!({"text": "unlocated"}),
        }
    }
}

/// A word the vocabulary does not read, as `subject::runs` writes it.
#[derive(Debug, Clone)]
pub(in crate::evidence::verify) struct Word {
    pub text: String,
    /// Written in capitals, two letters or more.
    pub caps: bool,
    /// A Thai run.
    pub thai: bool,
    /// A Thai run that joins the run before it across gaps or brackets only.
    pub joins: bool,
}

/// What a figure's evidence says beyond its value, from the source alone.
#[derive(Debug, Clone, Default)]
pub(in crate::evidence::verify) struct Scope {
    /// The words the closed vocabulary does not read, in order (a Thai run is always kept: it
    /// is read against the claim as a whole).
    pub words: Vec<Word>,
    /// The first code point no rule reads: the figure holds whatever the claim says.
    pub unread: Option<Unread>,
}

impl Scope {
    fn hold(&mut self, why: Unread) {
        self.unread.get_or_insert(why);
    }

    /// `other`'s words and first unread point after this scope's own.
    fn join(&mut self, other: &Scope) {
        self.words.extend(other.words.iter().cloned());
        if let Some(why) = &other.unread {
            self.hold(why.clone());
        }
    }
}

/// Whether the mark at `text[i]` is in the allowed set (a letter, a digit, a gap, a sign
/// character, clause or figure punctuation, a bracket, a coordinator, `%`, an accent on its own
/// letter, an apostrophe inside a word, or a multiplication or division sign between two
/// figures). Anything else is read by no rule.
pub(in crate::evidence::verify) fn mark_read(text: &[char], i: usize) -> bool {
    let c = text[i];
    let figure = |c: Option<&char>| c.is_some_and(|c| c.is_numeric() || *c == '%');
    let letter = |c: Option<&char>| c.is_some_and(|c| c.is_alphabetic());
    c.is_alphanumeric()
        || is_thai(c)
        || is_gap(c)
        || sign::is_sign(c)
        || bracket(c)
        || matches!(c, '.' | ',' | ';' | ':' | '/' | '&' | '%')
        || match c {
            '\'' | '\u{2019}' => {
                letter(i.checked_sub(1).and_then(|p| text.get(p))) && letter(text.get(i + 1))
            }
            '\u{300}'..='\u{36f}' => i > 0 && text[i - 1].is_alphabetic(),
            '\u{d7}' | '\u{f7}' => {
                figure(text[..i].iter().rev().find(|c| !is_gap(**c)))
                    && figure(text[i + 1..].iter().find(|c| !is_gap(**c)))
            }
            _ => false,
        }
}

fn bracket(c: char) -> bool {
    matches!(c, '(' | ')' | '[' | ']' | '\u{ff08}' | '\u{ff09}')
}

/// The single words the closed vocabulary reads in any script but Thai, lower case.
fn vocabulary() -> &'static std::collections::HashSet<String> {
    static WORDS: OnceLock<std::collections::HashSet<String>> = OnceLock::new();
    WORDS.get_or_init(|| {
        let mut set = std::collections::HashSet::new();
        for w in lists() {
            if !w.contains(' ') && !w.chars().any(is_thai) {
                set.insert(w.to_lowercase());
            }
        }
        set
    })
}

/// Every word of every list this module reads, in the order of its sources.
pub(in crate::evidence::verify) fn lists() -> Vec<&'static str> {
    let mut all: Vec<&'static str> = Vec::new();
    all.extend(STOP_WORDS);
    all.extend(UNIT_WORDS.iter().map(|(w, _, _)| *w));
    all.extend(points::WORDS.iter().map(|(w, _)| *w));
    all.extend(points::PERCENT);
    all.extend(UNIT_TEXT);
    all.extend(SCALE_WORDS);
    all.extend(SIGN_WORDS);
    all.extend(sign::SIGN_WORDS);
    all
}

type Pieces = (HashMap<char, Vec<Vec<char>>>, Vec<Vec<char>>);

/// The Thai pieces a run is cut into, by their first code point, and the Thai prefixes.
fn thai_pieces() -> &'static Pieces {
    static PIECES: OnceLock<Pieces> = OnceLock::new();
    PIECES.get_or_init(|| {
        let mut by_first: HashMap<char, Vec<Vec<char>>> = HashMap::new();
        for w in lists().into_iter().filter(|w| w.chars().all(is_thai)) {
            let chars: Vec<char> = w.chars().collect();
            by_first.entry(chars[0]).or_default().push(chars);
        }
        let prefixes = THAI_PREFIXES.iter().map(|w| w.chars().collect()).collect();
        (by_first, prefixes)
    })
}

/// Whether a Thai cluster (the runs joined across gaps or brackets, written together) is an
/// exact concatenation of read pieces: the closed Thai vocabulary, a claim run (`claim`), a
/// piece `extra` the claim adds (a sign pair's other word, an order word), or a prefix at the
/// start of a run (`starts`). The split is a dynamic program, `steps` counts its work.
pub(in crate::evidence::verify) fn thai_reads(
    cluster: &[char],
    starts: &[bool],
    claim: &[Vec<char>],
    extra: &[Vec<char>],
) -> bool {
    let (vocab, prefixes) = thai_pieces();
    let len = cluster.len();
    let mut reach = vec![false; len + 1];
    reach[0] = true;
    for i in 0..len {
        if !reach[i] {
            continue;
        }
        let mut try_piece = |piece: &[char]| {
            step();
            if cluster[i..].starts_with(piece) {
                reach[i + piece.len()] = true;
            }
        };
        for piece in vocab.get(&cluster[i]).into_iter().flatten() {
            try_piece(piece);
        }
        for piece in claim.iter().chain(extra).filter(|p| p[0] == cluster[i]) {
            try_piece(piece);
        }
        if starts[i] {
            for piece in prefixes {
                try_piece(piece);
            }
        }
    }
    reach[len]
}

/// Reads the live code points of `text` (those in scope and not part of a figure or a date) into
/// `scope`: each mark must be in the allowed set, each word the closed vocabulary does not read
/// is kept.
fn read_text(text: &[char], live: &[bool], scope: &mut Scope) {
    steps(text.len());
    let mut masked = String::with_capacity(text.len());
    for (i, c) in text.iter().enumerate() {
        // A standalone `ฯ` ends a clause: a gap, as the layout reads it.
        let alone = *c == '\u{e2f}'
            && i.checked_sub(1).is_none_or(|p| is_gap(text[p]))
            && text.get(i + 1).is_none_or(|n| is_gap(*n));
        if live[i] && alone {
            masked.push(' ');
        } else if live[i] {
            if !mark_read(text, i) {
                scope.hold(Unread::Mark(*c));
            }
            masked.push(*c);
        } else {
            masked.push(' ');
        }
    }
    let mut prev: Option<(usize, bool)> = None;
    for t in runs(&masked) {
        let thai = t.text.chars().any(is_thai);
        let joins = thai
            && prev.is_some_and(|(end, prev_thai)| {
                prev_thai
                    && text
                        .get(end.min(t.at)..t.at)
                        .is_some_and(|between| between.iter().all(|c| is_gap(*c) || bracket(*c)))
            });
        prev = Some((t.end, thai));
        let stop = STOP_WORDS.contains(&t.text.as_str()) && t.caps;
        if !thai && !stop && vocabulary().contains(&t.text) {
            continue;
        }
        scope.words.push(Word {
            text: t.text,
            caps: t.caps,
            thai,
            joins,
        });
    }
}

/// Reads one field of the ref (a header, a unit, a sheet name): figures and dates the scanner
/// reads in it are read.
fn read_field(text: &str, ctx: &Ctx, scope: &mut Scope) {
    let chars: Vec<char> = text.chars().collect();
    steps(chars.len());
    // The default sheet name (`Sheet1`) says nothing.
    if text
        .to_lowercase()
        .strip_prefix("sheet")
        .is_some_and(|d| !d.is_empty() && d.chars().all(|c| c.is_ascii_digit()))
    {
        return;
    }
    let (Ok(numbers), Ok(dates)) = (find_numbers(text, ctx), find_dates(text, ctx)) else {
        scope.hold(Unread::TooLong);
        return;
    };
    let mut live = vec![true; chars.len()];
    let spans = numbers
        .iter()
        .filter(|n| n.value.role == NumberRole::Quantity || exponent(n))
        .map(|n| {
            let (s, e) = (n.start as usize, (n.end as usize).min(chars.len()));
            if n.value.unit.is_some() {
                with_unit_words(&chars, s.min(e), e)
            } else {
                (s, e)
            }
        })
        .chain(dates.iter().map(|d| (d.start as usize, d.end as usize)));
    for (s, e) in spans {
        live.iter_mut()
            .take(e.min(chars.len()))
            .skip(s)
            .for_each(|l| *l = false);
    }
    read_text(&chars, &live, scope);
}

/// The text of a segment's neighbourhood: from the end of the segment before it to the start of
/// the one after it, so the separators on both sides are in scope.
fn extent(bindings: &Bindings, segment: usize, len: usize) -> (usize, usize) {
    let from = segment.checked_sub(1).map_or(0, |p| bindings.segments[p].1);
    let to = bindings.segments.get(segment + 1).map_or(len, |s| s.0);
    (from.min(len), to.min(len))
}

/// The words and marks of every segment of the block that holds no figure, with the separators
/// beside them; made once per scan.
pub(in crate::evidence::verify) fn heading(
    block: &[char],
    bindings: &Bindings,
    numbers: &[Found<Number>],
) -> Scope {
    let len = block.len();
    let mut live = vec![false; len];
    for (at, (from, to)) in bindings.segments.iter().enumerate() {
        step();
        let first = bindings.figures.partition_point(|f| f.reach < *from);
        let has_figure = bindings.figures[first..]
            .iter()
            .take_while(|f| f.lead <= *to)
            .any(|f| numbers[f.found].value.role == NumberRole::Quantity);
        if !has_figure {
            let (a, b) = extent(bindings, at, len);
            live[a..b].iter_mut().for_each(|l| *l = true);
        }
    }
    for a in bindings
        .anchors
        .iter()
        .filter(|a| matches!(a.kind, Kind::Date { .. }))
    {
        live.iter_mut()
            .take(a.value.1.min(len))
            .skip(a.value.0)
            .for_each(|l| *l = false);
    }
    let mut scope = Scope::default();
    read_text(block, &live, &mut scope);
    scope
}

/// The scope of the figure at block offset `at`: its whole segment (the words of other figures
/// of it too), the separators beside it, `heading` (the figureless segments of the block), and
/// the ref's other fields.
pub(in crate::evidence::verify) fn of_figure(
    block: &[char],
    bindings: &Bindings,
    numbers: &[Found<Number>],
    at: usize,
    heading: &Scope,
    fields: &[&str],
    ctx: &Ctx,
) -> Scope {
    let mut scope = Scope::default();
    let Some(anchor) = bindings.figure_at(at) else {
        scope.hold(Unread::Unlocated);
        return scope;
    };
    let len = block.len();
    let (from, to) = extent(bindings, anchor.segment, len);
    let mut live = vec![false; len];
    live[from..to].iter_mut().for_each(|l| *l = true);
    let me = bindings
        .figures
        .binary_search_by_key(&at, |f| f.start)
        .unwrap_or(0);
    // A figure with only words between it and this one, and no separator of the layout, is
    // glued to it: nobody owns the words (`2020 revenue 50`). A year after `in` is a period.
    let glued = |other: Option<usize>| {
        let f = bindings.figures.get(other?)?;
        let n = &numbers[f.found];
        let other_group = bindings.anchors[bindings.figure_anchor[other?]].group;
        let (a, b) = if f.start < at {
            (f.reach, anchor.value.0)
        } else {
            (anchor.value.1, f.lead)
        };
        let between = block.get(a.min(b)..b)?;
        let separated = bindings.separators[0]
            .iter()
            .any(|(s, e)| *s >= a && *e <= b);
        (n.value.role == NumberRole::Quantity
            && !f.year
            && (from..to).contains(&f.start)
            && !separated
            && other_group == Group::Standalone
            && anchor.group == Group::Standalone
            && between.iter().any(|c| c.is_alphabetic()))
        .then_some(f.found)
    };
    let before = glued(me.checked_sub(1));
    let after = glued(Some(me + 1));
    steps(to - from);
    let first = bindings.figures.partition_point(|f| f.reach < from);
    for f in bindings.figures[first..]
        .iter()
        .take_while(|f| f.lead <= to)
    {
        step();
        let n = &numbers[f.found];
        if n.value.role != NumberRole::Quantity && !exponent(n) {
            continue;
        }
        if Some(f.found) == before || Some(f.found) == after {
            scope.hold(Unread::Figure((f.start, f.reach)));
            continue;
        }
        let (a, b) = (f.lead.min(n.start as usize), f.reach.max(n.end as usize));
        live.iter_mut()
            .take(b.min(len))
            .skip(a)
            .for_each(|l| *l = false);
    }
    for a in bindings
        .anchors
        .iter()
        .filter(|a| matches!(a.kind, Kind::Date { .. }))
    {
        step();
        live.iter_mut()
            .take(a.value.1.min(len))
            .skip(a.value.0)
            .for_each(|l| *l = false);
    }
    read_text(block, &live, &mut scope);
    // The figureless segments of the block are read from the next slice on.
    scope.join(heading);
    for text in fields {
        read_field(text, ctx, &mut scope);
    }
    scope
}

/// The scope of a cell's value: the quote and every field.
pub(in crate::evidence::verify) fn of_cell(fields: &[&str], ctx: &Ctx) -> Scope {
    let mut scope = Scope::default();
    for text in fields {
        read_field(text, ctx, &mut scope);
    }
    scope
}

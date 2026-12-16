//! The scope of a figure (round 6 of #361): everything its evidence says beyond its value, read
//! from the source alone. A figure is supported only when every code point of its scope is read:
//! part of a figure or a date, a gap, a mark of the allowed set, or a word the claim or the
//! closed vocabulary reads. This file is the source side (the scope walk and the mark set); the
//! claim side is `Subject::unread`.
use katwork_thai::{Ctx, NumberRole, find_dates, find_numbers, is_gap};

use super::sign;
use super::{Bindings, Kind, step, steps};
use crate::evidence::verify::subject::{is_thai, with_unit_words};

/// The first code point no rule reads.
#[derive(Debug, Clone, PartialEq)]
pub(in crate::evidence::verify) enum Unread {
    /// A mark outside the allowed set.
    Mark(char),
    /// A text too long to scan.
    TooLong,
    /// The figure's place in the block is not known (a quote relocated by its match key).
    Unlocated,
}

impl Unread {
    /// The detail a hold carries.
    pub(in crate::evidence::verify) fn detail(&self) -> serde_json::Value {
        match self {
            Unread::Mark(c) => serde_json::json!({"mark": c.to_string()}),
            Unread::TooLong => serde_json::json!({"text": "too_long"}),
            Unread::Unlocated => serde_json::json!({"text": "unlocated"}),
        }
    }
}

/// What a figure's evidence says beyond its value, from the source alone.
#[derive(Debug, Clone, Default)]
pub(in crate::evidence::verify) struct Scope {
    pub unread: Option<Unread>,
}

impl Scope {
    fn hold(&mut self, why: Unread) {
        self.unread.get_or_insert(why);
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
        || matches!(
            c,
            '.' | ','
                | ';'
                | ':'
                | '('
                | ')'
                | '['
                | ']'
                | '\u{ff08}'
                | '\u{ff09}'
                | '/'
                | '&'
                | '%'
        )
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

/// Marks the code points of `text[from..to]` that no rule reads into `scope`; `covered` says
/// which code points belong to a figure or a date.
fn read_marks(text: &[char], covered: &[bool], from: usize, to: usize, scope: &mut Scope) {
    steps(to.saturating_sub(from));
    for i in from..to.min(text.len()) {
        if !covered[i] && !mark_read(text, i) {
            scope.hold(Unread::Mark(text[i]));
        }
    }
}

/// The code points of `from..to` that lie inside a figure (its value, its unit span) or a date
/// the scanner read, as a mask over the whole text.
fn covered(
    len: usize,
    from: usize,
    to: usize,
    bindings: &Bindings,
    numbers: &[katwork_thai::Found<katwork_thai::Number>],
) -> Vec<bool> {
    let mut mask = vec![false; len];
    let mut cover = |a: usize, b: usize| {
        steps(b.min(len).saturating_sub(a) + 1);
        mask.iter_mut()
            .take(b.min(len))
            .skip(a)
            .for_each(|c| *c = true);
    };
    let first = bindings.figures.partition_point(|f| f.reach < from);
    for f in bindings.figures[first..]
        .iter()
        .take_while(|f| f.lead <= to)
    {
        step();
        let n = &numbers[f.found];
        if n.value.role == NumberRole::Quantity {
            cover(f.lead.min(n.start as usize), f.reach.max(n.end as usize));
        }
    }
    for a in bindings
        .anchors
        .iter()
        .filter(|a| matches!(a.kind, Kind::Date { .. }))
    {
        step();
        cover(a.value.0, a.value.1);
    }
    mask
}

/// The text of `from..to` of a block, as its segment span: from the end of the segment before it
/// to the start of the one after it, so the separators on both sides are in scope.
fn extent(bindings: &Bindings, segment: usize, len: usize) -> (usize, usize) {
    let from = segment.checked_sub(1).map_or(0, |p| bindings.segments[p].1);
    let to = bindings.segments.get(segment + 1).map_or(len, |s| s.0);
    (from, to)
}

/// The scope of the figure at block offset `at`, plus the ref's other fields.
pub(in crate::evidence::verify) fn of_figure(
    block: &[char],
    bindings: &Bindings,
    numbers: &[katwork_thai::Found<katwork_thai::Number>],
    at: usize,
    fields: &[&str],
    ctx: &Ctx,
) -> Scope {
    let mut scope = Scope::default();
    let Some(anchor) = bindings.figure_at(at) else {
        scope.hold(Unread::Unlocated);
        return scope;
    };
    let (from, to) = extent(bindings, anchor.segment, block.len());
    let mask = covered(block.len(), from, to, bindings, numbers);
    read_marks(block, &mask, from, to, &mut scope);
    read_fields(fields, ctx, &mut scope);
    scope
}

/// The scope of a cell's value: the quote and every field.
pub(in crate::evidence::verify) fn of_cell(fields: &[&str], ctx: &Ctx) -> Scope {
    let mut scope = Scope::default();
    read_fields(fields, ctx, &mut scope);
    scope
}

/// The marks of each field, once: figures and dates the scanner reads in it are read.
fn read_fields(fields: &[&str], ctx: &Ctx, scope: &mut Scope) {
    for text in fields {
        let chars: Vec<char> = text.chars().collect();
        steps(chars.len());
        let (Ok(numbers), Ok(dates)) = (find_numbers(text, ctx), find_dates(text, ctx)) else {
            scope.hold(Unread::TooLong);
            continue;
        };
        let mut mask = vec![false; chars.len()];
        let spans = numbers
            .iter()
            .filter(|n| n.value.role == NumberRole::Quantity)
            .map(|n| {
                let (s, e) = (n.start as usize, n.end as usize);
                if n.value.unit.is_some() {
                    with_unit_words(&chars, s, e.min(chars.len()))
                } else {
                    (s, e)
                }
            })
            .chain(dates.iter().map(|d| (d.start as usize, d.end as usize)));
        for (s, e) in spans {
            mask.iter_mut()
                .take(e.min(chars.len()))
                .skip(s)
                .for_each(|c| *c = true);
        }
        read_marks(&chars, &mask, 0, chars.len(), scope);
    }
}

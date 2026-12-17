//! The scope of a figure (round 6 of #361): everything its evidence says beyond its value, read
//! from the source alone. A figure is supported only when every code point of its scope is read:
//! part of a figure or a date, a gap, a mark of the allowed set, or a word the closed vocabulary
//! or the claim reads. This file is the source side (the scope walk, the tokenizer, the mark set
//! and the vocabulary); the claim side is `Subject::unread`.
use katwork_thai::{Ctx, Found, Number, NumberRole, find_dates, find_numbers, is_gap};
use serde_json::{Value, json};

use super::lexicon::{self, CLOSE, OPEN, Place, bracket, mark_read};
use super::{Bindings, Group, Kind, step, steps};
use crate::evidence::verify::subject::{STOP_WORDS, is_thai, runs, with_unit_words};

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

/// Whether a figure is a scale token (`000` of `('000)`, or `(000)`, which the scanner reads as
/// an accounting negative): never a figure, it stays live and reads as the scale word it is.
fn scale_token(n: &Found<Number>) -> bool {
    let digits = n.raw.trim_matches(['(', ')']);
    n.value.role == NumberRole::Quantity && digits.len() >= 3 && digits.chars().all(|c| c == '0')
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
    /// Where the word stands: a word of the applied unit field reads the unit words too.
    pub place: Place,
    /// The run before it, when this run is alone in brackets right after that run (`profit
    /// (loss)`): only gaps and one opening bracket between them, a closing bracket after it.
    pub bracketed: Option<String>,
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

/// Reads the live code points of `text` (those in scope and not part of a figure or a date) into
/// `scope`: each mark must be in the allowed set, each word the closed vocabulary does not read
/// is kept.
pub(super) fn read_text(text: &[char], live: &[bool], place: Place, scope: &mut Scope) {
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
            // `%` is read only inside a figure's own span (masked) or the applied unit field.
            if !mark_read(text, i) || (*c == '%' && place == Place::Scope) {
                scope.hold(Unread::Mark(*c));
            }
            masked.push(*c);
        } else {
            masked.push(' ');
        }
    }
    let mut prev: Option<(usize, bool, String)> = None;
    for t in runs(&masked) {
        let thai = t.text.chars().any(is_thai);
        let before = prev.take();
        let joins = thai
            && before.as_ref().is_some_and(|(end, prev_thai, _)| {
                *prev_thai
                    && text
                        .get((*end).min(t.at)..t.at)
                        .is_some_and(|between| between.iter().all(|c| is_gap(*c) || bracket(*c)))
            });
        let bracketed = before.as_ref().and_then(|(end, _, word)| {
            let between = text.get((*end).min(t.at)..t.at)?;
            let mut opens = between.iter().filter(|c| !is_gap(**c));
            let open = opens.next().is_some_and(|c| OPEN.contains(c)) && opens.next().is_none();
            let close = text[t.end.min(text.len())..].iter().find(|c| !is_gap(**c));
            (open && close.is_some_and(|c| CLOSE.contains(c))).then(|| word.clone())
        });
        prev = Some((t.end, thai, t.text.clone()));
        let stop = STOP_WORDS.contains(&t.text.as_str()) && t.caps;
        if !thai && !stop && lexicon::reads(&t.text, place) {
            continue;
        }
        scope.words.push(Word {
            text: t.text,
            caps: t.caps,
            thai,
            joins,
            place,
            bracketed,
        });
    }
}

/// Reads one field of the ref (a header, a unit, a sheet name): figures and dates the scanner
/// reads in it are read.
fn read_field(text: &str, place: Place, ctx: &Ctx, scope: &mut Scope) {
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
        .filter(|n| (n.value.role == NumberRole::Quantity || exponent(n)) && !scale_token(n))
        .map(|n| {
            let (s, e) = (n.start as usize, (n.end as usize).min(chars.len()));
            let (s, e) = if n.value.unit.is_some() {
                with_unit_words(&chars, s.min(e), e)
            } else {
                (s, e)
            };
            // The points word after a figure (`2.5 pp`) is part of its own unit span.
            (
                s,
                super::points::suffix(&chars, e).map_or(e, |(_, end)| end),
            )
        })
        .chain(dates.iter().map(|d| (d.start as usize, d.end as usize)));
    for (s, e) in spans {
        live.iter_mut()
            .take(e.min(chars.len()))
            .skip(s)
            .for_each(|l| *l = false);
    }
    read_text(&chars, &live, place, scope);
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
            .any(|f| {
                numbers[f.found].value.role == NumberRole::Quantity
                    && !scale_token(&numbers[f.found])
            });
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
    read_text(block, &live, Place::Scope, &mut scope);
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
    fields: &[(&str, Place)],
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
    steps(bindings.anchors.len());
    let date_spans: Vec<(usize, usize)> = bindings
        .anchors
        .iter()
        .filter(|a| matches!(a.kind, Kind::Date { .. }))
        .map(|a| a.value)
        .collect();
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
        // Two figures with only function words or marks between them (`50 60`, `50 (60)`,
        // `50 and 60`) are glued whatever the separators say (founder ruling 2026-12-17).
        let dated = date_spans.iter().any(|(a, b)| (*a..*b).contains(&f.start));
        let words: String = between.iter().collect();
        steps(between.len());
        let bare = runs(&words).iter().all(|t| lexicon::function_word(&t.text));
        (n.value.role == NumberRole::Quantity
            && !f.year
            && !dated
            && (from..to).contains(&f.start)
            && (bare
                || (!separated
                    && other_group == Group::Standalone
                    && anchor.group == Group::Standalone
                    && between.iter().any(|c| c.is_alphabetic()))))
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
        if scale_token(n) {
            continue;
        }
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
    read_text(block, &live, Place::Scope, &mut scope);
    // The figureless segments of the block are read from the next slice on.
    scope.join(heading);
    for (text, place) in fields {
        read_field(text, *place, ctx, &mut scope);
    }
    scope
}

/// The scope of a cell's value: the quote and every field.
pub(in crate::evidence::verify) fn of_cell(fields: &[(&str, Place)], ctx: &Ctx) -> Scope {
    let mut scope = Scope::default();
    for (text, place) in fields {
        read_field(text, *place, ctx, &mut scope);
    }
    scope
}

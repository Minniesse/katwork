//! One reading of a ref per claim: its block and its quote are each scanned once, and the
//! figures, dates, words, qualifiers and clause layout found are shared by every check of that
//! ref.
use std::collections::BTreeMap;

use katwork_thai::{
    Ctx, DateValue, Flags, Found, Number, NumberRole, Unit, find_dates, find_numbers,
};
use serde_json::json;

use super::number::{self, Context, Stop};
use super::qualifier::{self, Meaning};
use super::subject::{self, Source, UNIT_WORDS};
use super::{CheckMethod, ResolvedRef, boundary, cell};
use crate::docs::CellFacts;

pub(super) struct Scan<'a> {
    pub ordinal: u32,
    pub exact: &'a str,
    quote_chars: Vec<char>,
    pub cell: Option<&'a CellFacts>,
    pub fields: Vec<(&'a str, bool)>,
    /// `find_numbers` of the quote, every role.
    pub numbers: Vec<Found<Number>>,
    /// `find_dates` of the quote.
    pub dates: Vec<Found<DateValue>>,
    pub source: Source,
    /// Every field but the quote (the cell facts), read on their own.
    pub headers: Source,
    pub context: Context,
    /// How often each negation and comparator occurs over every field (quote and cell facts).
    pub counts: BTreeMap<Meaning, usize>,
    /// The quote's qualifiers paired with its figures, as `qualifier::pair_with_numbers` pairs
    /// them.
    pub paired: Vec<(Meaning, Option<usize>)>,
    layout: Layout,
}

/// Where the block's figures and clause separators sit, found once per ref.
struct Layout {
    quote_start: usize,
    quote_end: usize,
    block: Vec<char>,
    /// The block's quantities (amounts in words aside) and the runs it could not read that start
    /// with a digit, by start.
    figures: Vec<Figure>,
    /// Whether a range or a product joins each figure to the next.
    joined_next: Vec<bool>,
    /// Clause separators, by start, outside every figure and date.
    separators: Vec<(usize, usize)>,
}

#[derive(Clone, Copy, Debug)]
struct Figure {
    start: usize,
    /// The end of the figure as read.
    end: usize,
    /// The end with the unit word beside it.
    reach: usize,
    percent: bool,
}

/// A ref read for comparison, or why its figures cannot be compared, first match: a cell fact
/// that bars the value (`Cell`), a block too long to scan or a quote that cuts a figure or a
/// date (`quote_cuts_number`), a quote or field too long to scan (`text_too_long`).
pub(super) fn read<'a>(
    ordinal: u32,
    r: &'a ResolvedRef,
    method: CheckMethod,
    ctx: &Ctx,
) -> Result<Scan<'a>, Stop> {
    let ResolvedRef::Ok {
        exact,
        block_text,
        quote_start,
        quote_end,
        cell,
        ..
    } = r
    else {
        return Err((method, "stale", json!({})));
    };
    if let Some(code) = cell.as_ref().and_then(cell::gate) {
        return Err((CheckMethod::Cell, code, json!({})));
    }
    let cut = || (method, "quote_cuts_number", json!({"quote": exact}));
    let too_long = number::too_long(method);
    let block: Vec<char> = block_text.chars().collect();
    let whole = *quote_start == 0 && *quote_end as usize == block.len() && exact == block_text;
    // A quote of the whole block is the block: it is scanned once and cuts nothing.
    let (numbers, dates, block_numbers, block_dates) = if whole {
        let numbers = find_numbers(exact, ctx).map_err(|_| cut())?;
        let dates = find_dates(exact, ctx).map_err(|_| cut())?;
        (numbers.clone(), dates.clone(), numbers, dates)
    } else {
        let block_numbers = find_numbers(block_text, ctx).map_err(|_| cut())?;
        let block_dates = find_dates(block_text, ctx).map_err(|_| cut())?;
        if boundary::cuts_in(*quote_start, *quote_end, &block_numbers, &block_dates) {
            return Err(cut());
        }
        let numbers = find_numbers(exact, ctx).map_err(&too_long)?;
        let dates = find_dates(exact, ctx).map_err(&too_long)?;
        (numbers, dates, block_numbers, block_dates)
    };
    let fields = subject::fields(r);
    let source = Source::read_with(&fields, Some((&numbers, &dates)), ctx).map_err(&too_long)?;
    let headers = Source::read(&fields[1..], ctx).map_err(&too_long)?;
    let mut counts = BTreeMap::new();
    let mut paired = Vec::new();
    for (at, (text, _)) in fields.iter().enumerate() {
        let spans = qualifier::spans(text);
        for q in &spans {
            *counts.entry(q.meaning).or_insert(0) += 1;
        }
        if at == 0 {
            paired = number::pair(&spans, &numbers);
        }
    }
    let layout = Layout::new(
        block,
        *quote_start as usize,
        *quote_end as usize,
        &block_numbers,
        &block_dates,
    );
    Ok(Scan {
        ordinal,
        exact,
        quote_chars: exact.chars().collect(),
        cell: cell.as_ref(),
        context: number::context(r, ctx),
        fields,
        numbers,
        dates,
        source,
        headers,
        counts,
        paired,
        layout,
    })
}

/// Clause separators: punctuation, and the words that join two clauses.
const SEPARATOR_WORDS: &[&str] = &["และ", "แต่", "while", "whereas"];

/// Text between two figures that joins them into one range, product or alternative
/// (`1,250 to 1,300`, `1,250–1,300`, `ถึง`, `between ... and`, `1,250 x 2`, `1,250 or 1,300`).
const JOINERS: &[&str] = &[
    "-",
    "–",
    "—",
    "to",
    "ถึง",
    "จนถึง",
    "through",
    "until",
    "or",
    "หรือ",
    "x",
    "×",
    "*",
];

impl Layout {
    fn new(
        block: Vec<char>,
        quote_start: usize,
        quote_end: usize,
        numbers: &[Found<Number>],
        dates: &[Found<DateValue>],
    ) -> Layout {
        let len = block.len();
        let mut figures: Vec<Figure> = numbers
            .iter()
            .filter(|n| {
                let quantity = n.value.role == NumberRole::Quantity
                    && !n.flags.contains(Flags::AMOUNT_IN_WORDS);
                let unread =
                    n.value.role == NumberRole::Code && n.raw.starts_with(|c: char| c.is_numeric());
                quantity || unread
            })
            .map(|n| {
                let (start, end) = ((n.start as usize).min(len), (n.end as usize).min(len));
                let reach = if n.value.unit.is_some() {
                    subject::with_unit_words(&block, start, end).1
                } else {
                    end
                };
                Figure {
                    start,
                    end,
                    reach,
                    percent: n.value.unit == Some(Unit::Percent),
                }
            })
            .collect();
        figures.sort_by_key(|f| f.start);
        figures.dedup_by_key(|f| f.start);
        // A sign inside a figure or a date (`1,250`, `ต.ค.`, `พ.ศ.`) separates nothing; a full
        // stop ends a clause only before a space or the block's end.
        let mut covered = vec![false; len];
        for (s, e) in numbers
            .iter()
            .map(|n| (n.start, n.end))
            .chain(dates.iter().map(|d| (d.start, d.end)))
        {
            for c in covered
                .iter_mut()
                .take((e as usize).min(len))
                .skip(s as usize)
            {
                *c = true;
            }
        }
        let stop = |i: usize| block.get(i + 1).is_none_or(|c| c.is_whitespace());
        let mut separators: Vec<(usize, usize)> = block
            .iter()
            .enumerate()
            .filter(|(i, c)| {
                !covered[*i] && (matches!(c, ',' | ';' | '\n') || (**c == '.' && stop(*i)))
            })
            .map(|(i, _)| (i, i + 1))
            .collect();
        let lower: Vec<char> = block
            .iter()
            .map(|c| c.to_lowercase().next().unwrap_or(*c))
            .collect();
        for word in SEPARATOR_WORDS {
            let w: Vec<char> = word.chars().collect();
            let latin = w[0].is_ascii_alphabetic();
            let edge = |c: Option<&char>| c.is_none_or(|c| !c.is_alphanumeric());
            for i in 0..len.saturating_sub(w.len() - 1) {
                if lower[i..].starts_with(&w)
                    && !covered[i]
                    && (!latin
                        || (edge(i.checked_sub(1).and_then(|p| lower.get(p)))
                            && edge(lower.get(i + w.len()))))
                {
                    separators.push((i, i + w.len()));
                }
            }
        }
        separators.sort_unstable();
        let mut kept: Vec<(usize, usize)> = Vec::with_capacity(separators.len());
        for s in separators {
            if kept.last().is_none_or(|last| s.0 >= last.1) {
                kept.push(s);
            }
        }
        let mut layout = Layout {
            quote_start,
            quote_end,
            block,
            figures,
            joined_next: vec![],
            separators: kept,
        };
        layout.joined_next = (0..layout.figures.len())
            .map(|k| k + 1 < layout.figures.len() && layout.joins(k))
            .collect();
        layout
    }

    fn text(&self, from: usize, to: usize) -> String {
        let to = to.min(self.block.len());
        self.block[from.min(to)..to]
            .iter()
            .collect::<String>()
            .trim()
            .to_lowercase()
    }

    /// Whether figure `k` and the next are one range, product or alternative.
    fn joins(&self, k: usize) -> bool {
        let (here, next) = (self.figures[k], self.figures[k + 1]);
        if next.start < here.reach {
            return false;
        }
        let between = without_unit_words(&self.text(here.reach, next.start));
        let opens_range = || {
            let before = self.text(here.start.saturating_sub(16), here.start);
            before.ends_with("between") || before.ends_with("ระหว่าง")
        };
        JOINERS.contains(&between.as_str()) || (between == "and" && opens_range())
    }

    fn has_words(&self, from: usize, to: usize) -> bool {
        self.block[from.min(to)..to.min(self.block.len())]
            .iter()
            .any(|c| c.is_alphanumeric())
    }

    /// A numbered-list marker or a leading percent opening a clause (`1.`, `(1)`, `1)`, `๑.`,
    /// `10% ...`): not one of the clause's figures.
    fn is_marker(&self, k: usize, clause_start: usize) -> bool {
        let f = self.figures[k];
        if self.has_words(clause_start, f.start) {
            return false;
        }
        let after = self.block.get(f.end).copied();
        let before = self.block[clause_start..f.start]
            .iter()
            .rev()
            .find(|c| !c.is_whitespace())
            .copied();
        f.percent || matches!(after, Some('.' | ')')) || (before == Some('(') && after == Some(')'))
    }

    /// The readings of the figure that starts at `start` in the block, each cut to the quote:
    /// its clause (the text between two separators) when the clause holds no other figure.
    /// Otherwise its own part: in a clause laid out "label figure" (words before the first
    /// figure, none after the last) the words before it back to the previous figure, in one
    /// laid out "figure label" the words after it up to the next figure, and when either
    /// layout fits, both readings. A range, product or alternative joins its figures into one
    /// part (`joined`). `None` when no figure starts there.
    fn readings(&self, start: usize) -> Option<(Vec<String>, bool)> {
        let k = self
            .figures
            .binary_search_by_key(&start, |f| f.start)
            .ok()?;
        let fig = self.figures[k];
        let i = self.separators.partition_point(|s| s.0 < fig.start);
        let clause_start = i.checked_sub(1).map_or(0, |p| self.separators[p].1);
        let clause_end = self.separators.get(i).map_or(self.block.len(), |s| s.0);
        let lo = self.figures.partition_point(|f| f.start < clause_start);
        let hi = self.figures.partition_point(|f| f.start < clause_end);
        let mut first = lo;
        if first < hi && first != k && self.is_marker(first, clause_start) {
            first += 1;
        }
        // The clause's figures, grouped by joiners.
        let mut groups: Vec<(usize, usize)> = Vec::new();
        for j in first..hi {
            match groups.last_mut() {
                Some(last) if j > first && self.joined_next[j - 1] => last.1 = j,
                _ => groups.push((j, j)),
            }
        }
        let g = groups.iter().position(|(a, b)| *a <= k && k <= *b)?;
        let (a, b) = groups[g];
        let joined = a != b;
        let spans: Vec<(usize, usize)> = if groups.len() == 1 {
            vec![(clause_start, clause_end)]
        } else {
            let lead = self.has_words(clause_start, self.figures[groups[0].0].start);
            let last = groups[groups.len() - 1].1;
            let trail = self.has_words(self.figures[last].reach, clause_end);
            let previous = g.checked_sub(1).map(|p| self.figures[groups[p].1].reach);
            let next = groups.get(g + 1).map(|n| self.figures[n.0].start);
            let label = (
                previous.unwrap_or(clause_start),
                next.map_or(clause_end, |_| self.figures[b].reach),
            );
            let figure = (self.figures[a].start, next.unwrap_or(clause_end));
            match (lead, trail) {
                (true, false) => vec![label],
                (false, true) => vec![figure],
                _ => vec![label, figure],
            }
        };
        let readings = spans
            .into_iter()
            .map(|(from, to)| {
                let (from, to) = (from.max(self.quote_start), to.min(self.quote_end));
                self.block[from.min(to)..to].iter().collect()
            })
            .collect();
        Some((readings, joined))
    }
}

impl Scan<'_> {
    /// The readings of the quote figure at `index` of [`Scan::numbers`] (see
    /// [`Layout::readings`]), read from the block around the quote and cut to the quote.
    /// `None` too when the block's text there is not the quote's (a quote relocated by its
    /// match key may differ from the block in its code points).
    pub fn part(&self, index: usize) -> Option<(Vec<String>, bool)> {
        let n = self.numbers.get(index)?;
        let (start, end) = (n.start as usize, n.end as usize);
        let at = self.layout.quote_start + start;
        let same = self
            .quote_chars
            .get(start..end)
            .is_some_and(|quoted| self.layout.block.get(at..at + (end - start)) == Some(quoted));
        if !same {
            return None;
        }
        self.layout.readings(at)
    }
}

/// `text` (trimmed and lowercased) without a unit word at either end: `baht to` and
/// `ถึงร้อยละ` are `to` and `ถึง`.
fn without_unit_words(text: &str) -> String {
    let mut out = text.to_owned();
    for (word, _, _) in UNIT_WORDS {
        let word = word.to_lowercase();
        if let Some(rest) = out.strip_prefix(&word) {
            out = rest.trim().to_owned();
        }
        if let Some(rest) = out.strip_suffix(&word) {
            out = rest.trim().to_owned();
        }
    }
    out
}

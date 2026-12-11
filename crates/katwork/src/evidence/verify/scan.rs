//! One reading of a ref per claim: its block and its quote are each scanned once, and the
//! figures, dates, words, qualifiers and clause layout found are shared by every check of that
//! ref.
use std::collections::BTreeMap;

use katwork_thai::{Ctx, DateValue, Found, Number, find_dates, find_numbers};
use serde_json::json;

use super::bind;
use super::number::{self, Context, Stop};
use super::qualifier::{self, Meaning};
use super::subject::{self, Source};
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
    /// A unit text states a scale no reading could read (see `number::scale_unread`).
    pub scale_unread: bool,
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
    bindings: bind::Bindings,
}

/// The set a source's own clause reading uses (dates, the source's other labels): every weak
/// separator ends a clause only between two figures.
pub(super) use super::bind::THROUGH_ALL;
pub(super) use super::bind::Through;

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
    let context = number::context(r, ctx);
    let bindings = bind::bind(&block, &block_numbers, &block_dates);
    let layout = Layout {
        quote_start: *quote_start as usize,
        quote_end: *quote_end as usize,
        block,
        bindings,
    };
    Ok(Scan {
        ordinal,
        exact,
        quote_chars: exact.chars().collect(),
        cell: cell.as_ref(),
        context: context.clone(),
        scale_unread: number::scale_unread(r, &context),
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

impl Layout {
    /// A span cut to the quote.
    fn cut(&self, span: (usize, usize)) -> (usize, usize) {
        let (from, to) = (span.0.max(self.quote_start), span.1.min(self.quote_end));
        (from.min(to), to)
    }

    /// The two sides of the figure that starts at `start` in the block, as code-point spans cut
    /// to the quote (see `Bindings::reading`). `None` when no figure starts there.
    fn sides(&self, start: usize, through: Through) -> Option<Sides> {
        let read = self.bindings.reading(&self.block, start, through)?;
        let wide = self.bindings.reading(&self.block, start, THROUGH_ALL);
        Some(Sides {
            label: read.label.map(|s| self.cut(s)),
            figure: read.figure.map(|s| self.cut(s)),
            own: self.cut(read.own),
            group: read.group,
            wide_label: wide.and_then(|w| w.label).map(|s| self.cut(s)),
            wide_figure: wide.and_then(|w| w.figure).map(|s| self.cut(s)),
        })
    }
}

/// A figure's two sides (see `Layout::sides`): its label side, its figure side, the figure
/// itself, and how a joiner groups it with another figure.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) struct Sides {
    pub label: Option<(usize, usize)>,
    pub figure: Option<(usize, usize)>,
    pub own: (usize, usize),
    /// How the joiner groups it (`Standalone` when none does).
    pub group: bind::Group,
    /// The label and figure sides when no weak separator ends a clause (see [`THROUGH_ALL`]),
    /// for the sign-pair and label searches: `profit and loss` is one label there.
    pub wide_label: Option<(usize, usize)>,
    pub wide_figure: Option<(usize, usize)>,
}

impl Scan<'_> {
    /// The readings of the quote figure at `index` of [`Scan::numbers`] (see
    /// [`Layout::readings`]), read from the block around the quote and cut to the quote.
    /// `None` too when the block's text there is not the quote's (a quote relocated by its
    /// match key may differ from the block in its code points).
    pub fn part(&self, index: usize, through: Through) -> Option<Sides> {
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
        self.layout.sides(at, through)
    }

    /// The block's length in code points.
    pub fn text_len(&self) -> usize {
        self.layout.block.len()
    }

    /// The block's text over a span.
    pub fn text(&self, (from, to): (usize, usize)) -> String {
        self.layout.block[from.min(to)..to.min(self.layout.block.len())]
            .iter()
            .collect()
    }

    /// The two sides of a date at the quote position `at` (`len` code points): its label side,
    /// back to its clause's start, and its date side, on to its clause's end, each `None` when
    /// it holds no words, cut to the quote. `None` when the block's text there is not the
    /// quote's.
    pub fn date_sides(&self, at: usize, len: usize) -> Option<Sides> {
        let pos = self.layout.quote_start + at;
        let same = self
            .quote_chars
            .get(at..at + len)
            .is_some_and(|quoted| self.layout.block.get(pos..pos + len) == Some(quoted));
        if !same {
            return None;
        }
        let (from, to) = self
            .layout
            .bindings
            .clause(self.layout.block.len(), pos, THROUGH_ALL);
        let cut = |span| self.layout.cut(span);
        let has_words = |from, to| bind::Bindings::has_words(&self.layout.block, from, to);
        let label = has_words(from, pos).then(|| cut((from, pos + len)));
        let figure = has_words(pos + len, to).then(|| cut((pos, to)));
        Some(Sides {
            label,
            figure,
            own: cut((pos, pos + len)),
            group: bind::Group::Standalone,
            wide_label: None,
            wide_figure: None,
        })
    }
}

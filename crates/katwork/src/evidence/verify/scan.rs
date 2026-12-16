//! One reading of a ref per claim: its block and its quote are each scanned once, and the
//! figures, dates, words, qualifiers and clause layout found are shared by every check of that
//! ref.
use std::collections::BTreeMap;

use katwork_thai::{Ctx, DateValue, Found, Number, find_dates, find_numbers};
use serde_json::{Value, json};

use super::bind;
use super::number::{self, Context, Stop};
use super::qualifier::{self, Meaning};
use super::subject::{self, Source};
use super::{CheckMethod, ResolvedRef, boundary, cell};
use crate::docs::CellFacts;

pub(super) struct Scan<'a> {
    pub ordinal: u32,
    pub exact: &'a str,
    pub quote_chars: Vec<char>,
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
    /// `find_numbers` of the block, every role.
    numbers: Vec<Found<Number>>,
    bindings: bind::Bindings,
    /// The words and marks of the block's figureless segments, made on first use.
    heading: std::cell::OnceCell<bind::scope::Scope>,
}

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
        // A date keeps the block's reading and confidence: a quote that leaves out the other
        // date beside it does not make it the more certain (R1, R6d).
        let (from, to) = (*quote_start, *quote_end);
        let dates = block_dates
            .iter()
            .filter(|d| d.start >= from && d.end <= to)
            .map(|d| Found {
                start: d.start - from,
                end: d.end - from,
                ..d.clone()
            })
            .collect();
        (numbers, dates, block_numbers, block_dates)
    };
    bind::steps(block.len());
    let bindings = bind::bind(&block, &block_numbers, &block_dates);
    // A narrowed quote holds the whole value it reads: a unit, a currency prefix or a points
    // suffix the quote leaves out would change what the figure says.
    if !whole && bindings.cuts_value(*quote_start as usize, *quote_end as usize) {
        return Err(cut());
    }
    let fields = subject::fields(r);
    bind::steps(fields.iter().map(|(text, _)| text.chars().count()).sum());
    let source = Source::read_with(&fields, Some((&numbers, &dates)), ctx).map_err(&too_long)?;
    let headers = Source::read(&fields[1..], ctx).map_err(&too_long)?;
    let mut counts = BTreeMap::new();
    let mut paired = Vec::new();
    for (at, (text, _)) in fields.iter().enumerate() {
        let spans = qualifier::spans(text);
        bind::steps(text.chars().count());
        for q in &spans {
            *counts.entry(q.meaning).or_insert(0) += 1;
        }
        if at == 0 {
            paired = number::pair(&spans, &numbers);
        }
    }
    let context = number::context(r, ctx);
    let layout = Layout {
        quote_start: *quote_start as usize,
        quote_end: *quote_end as usize,
        block,
        numbers: block_numbers,
        bindings,
        heading: std::cell::OnceCell::new(),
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

    /// The sides of the figure that starts at `start` in the block, as its anchor holds them,
    /// cut to the quote. `None` when no figure starts there.
    fn sides(&self, start: usize) -> Option<Sides> {
        Some(self.adapt(self.bindings.figure_at(start)?, true))
    }

    /// `anchor` as [`Sides`]: the owned spans only (a disputed span belongs to no one), each
    /// from the near end through the figure, and the reach the contiguity rule allows. Reads the
    /// block's bindings and nothing of a claim.
    fn adapt(&self, anchor: &bind::Anchor, clip: bool) -> Sides {
        let cut = |span| if clip { self.cut(span) } else { span };
        let (from, to) = anchor.span;
        let owned = |side| match side {
            bind::Side::Owned(span) => Some(span),
            _ => None,
        };
        let label = owned(anchor.label).map(|(start, _)| cut((start, to)));
        let figure = owned(anchor.post).map(|(_, end)| cut((from, end)));
        Sides {
            joint_label: anchor.joint_from.map(|start| cut((start, from))),
            joint_post: anchor.joint_to.map(|end| cut((to, end))),
            label,
            figure,
            own: cut(anchor.span),
            group: anchor.group,
            value_first: anchor.value_first,
            wide_label: anchor.label_reach.map(|start| cut((start, to))).or(label),
            wide_figure: anchor.post_reach.map(|end| cut((from, end))).or(figure),
        }
    }
}

/// The word keys of a figure's bound spans (see [`Scan::side_keys`]), each `None` when the
/// figure has no such span.
pub(super) struct SideKeys {
    pub label: Option<String>,
    pub post: Option<String>,
    pub joint_label: Option<String>,
    pub joint_post: Option<String>,
}

/// A figure's two sides (see `Layout::adapt`): its label side, its figure side, the figure
/// itself, and how a joiner groups it with another figure.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) struct Sides {
    pub label: Option<(usize, usize)>,
    pub figure: Option<(usize, usize)>,
    pub own: (usize, usize),
    /// How the joiner groups it (`Standalone` when none does).
    pub group: bind::Group,
    /// The source lays the figure out before its words (R6c): a claim's words must start right
    /// after it.
    pub value_first: bool,
    /// The label and figure sides when no weak separator ends a clause, for the sign-pair and
    /// label searches: `profit and loss` is one label there.
    pub wide_label: Option<(usize, usize)>,
    pub wide_figure: Option<(usize, usize)>,
    /// The words before the figure when a coordinator joins them (`revenue and cost`): a claim
    /// meets them only by reproducing them.
    pub joint_label: Option<(usize, usize)>,
    /// The same for the words after the figure (`managers or staff`).
    pub joint_post: Option<(usize, usize)>,
}

impl Sides {
    /// The words the figure has before it: from the start of its label to the figure.
    pub fn label_span(&self) -> Option<(usize, usize)> {
        self.label.map(|(from, _)| (from, self.own.0))
    }

    /// The words the figure has after it: from the figure to the end of its post.
    pub fn post_span(&self) -> Option<(usize, usize)> {
        self.figure.map(|(_, to)| (self.own.1, to))
    }

    /// The owner detail of these sides: the figure, the words before it and the words after it,
    /// as offsets in the block clipped to the quote.
    pub fn owner(&self) -> Value {
        let span = |span: Option<(usize, usize)>| span.map_or(Value::Null, |(a, b)| json!([a, b]));
        json!({
            "value": [self.own.0, self.own.1],
            "label": span(self.label_span()),
            "post": span(self.post_span()),
        })
    }

    /// These sides as a claim that holds weak separators reads them: a side runs past every weak
    /// separator only for a claim whose own words hold one there (see [`Scan::unreproduced`]).
    /// This is matching; who owns a span never depends on the claim.
    pub fn under(self, through: Through) -> Sides {
        Sides {
            label: if through.label() {
                self.wide_label
            } else {
                self.label
            },
            figure: if through.post() {
                self.wide_figure
            } else {
                self.figure
            },
            ..self
        }
    }
}

#[cfg(test)]
thread_local! {
    /// Every `Sides` that [`Scan::part`] returned on this thread, for the test that ownership
    /// does not depend on the claim.
    pub(super) static PARTS: std::cell::RefCell<Vec<Sides>> = const { std::cell::RefCell::new(Vec::new()) };
}

impl Scan<'_> {
    /// Whether the quote differs from the block's code points where it stands (a quote
    /// relocated by its match key).
    pub(super) fn relocated(&self) -> bool {
        let from = self.layout.quote_start;
        self.layout.block.get(from..from + self.quote_chars.len()) != Some(&self.quote_chars[..])
    }

    /// The text the quote's figures are read in and the offset of the quote in it: the block when
    /// it holds the quote as written (a figure then keeps the suffix and sign the block gives
    /// it), else the quote alone (a quote relocated by its match key differs from the block in
    /// its code points).
    pub fn reading(&self) -> (&[char], usize) {
        let from = self.layout.quote_start;
        let block = &self.layout.block;
        match block.get(from..from + self.quote_chars.len()) {
            Some(same) if same == self.quote_chars => (block, from),
            _ => (&self.quote_chars, 0),
        }
    }

    /// The figures of the block outside the quote, each with its sides read from the block and
    /// not cut to the quote: other readings the quote leaves out.
    pub fn outside(&self) -> Vec<(&Found<Number>, Sides)> {
        let l = &self.layout;
        let outside = |at: usize| at < l.quote_start || at >= l.quote_end;
        number::counted(&l.numbers)
            .filter(|(_, n)| outside(n.start as usize))
            .filter_map(|(_, n)| {
                let anchor = l.bindings.figure_at(n.start as usize)?;
                Some((n, l.adapt(anchor, false)))
            })
            .collect()
    }

    /// The texts of the quote and of its headers (a cell's row and column headers): who the quote
    /// is about.
    pub fn field_texts(&self) -> Vec<String> {
        self.fields
            .iter()
            .map(|(text, _)| (*text).to_owned())
            .collect()
    }

    /// What the figure at quote index `index` owns, for who it is about: its label and post and
    /// the headers, or for a cell's value (`None`) the quote and the headers.
    pub(in crate::evidence::verify) fn owned_texts(&self, index: Option<usize>) -> Vec<String> {
        let Some(at) = index else {
            return self.field_texts();
        };
        let mut texts = self
            .part(at)
            .map(|s| self.sides_text(&s))
            .unwrap_or_default();
        texts.extend(self.fields[1..].iter().map(|(text, _)| (*text).to_owned()));
        texts
    }

    /// The words a figure's sides hold before and after it (label and post), for who it is about.
    pub fn sides_text(&self, sides: &Sides) -> Vec<String> {
        let spans = [sides.label_span(), sides.post_span()]
            .into_iter()
            .flatten();
        let mut texts: Vec<String> = spans
            .map(|span| {
                bind::steps(span.1.saturating_sub(span.0));
                self.text(span)
            })
            .collect();
        // A bracketed note names who or what a figure is about too (`revenue 10 (France)`).
        let mut note: Option<String> = None;
        for c in self.fields[0].0.chars() {
            match (c, &mut note) {
                ('(' | '[' | '\u{ff08}', None) => note = Some(String::new()),
                (')' | ']' | '\u{ff09}', Some(_)) => texts.extend(note.take()),
                (c, Some(n)) => n.push(c),
                _ => {}
            }
        }
        texts
    }

    /// The owner detail of the quote figure at `index` (`None`: a cell's value); `null` when it
    /// has no located sides.
    pub fn owner_at(&self, index: Option<usize>) -> Value {
        index
            .and_then(|i| self.part(i))
            .map_or(Value::Null, |sides| sides.owner())
    }

    /// The scope of the quote figure at `index` (`None`: a cell's value), see `bind::scope`.
    pub(in crate::evidence::verify) fn scope(
        &self,
        index: Option<usize>,
        ctx: &Ctx,
    ) -> bind::scope::Scope {
        let fields: Vec<&str> = self.fields.iter().map(|(text, _)| *text).collect();
        let Some(n) = index.and_then(|i| self.numbers.get(i)) else {
            return bind::scope::of_cell(&fields, ctx);
        };
        let l = &self.layout;
        let heading = l
            .heading
            .get_or_init(|| bind::scope::heading(&l.block, &l.bindings, &l.numbers));
        bind::scope::of_figure(
            &l.block,
            &l.bindings,
            &l.numbers,
            l.quote_start + n.start as usize,
            heading,
            &fields[1..],
            ctx,
        )
    }

    /// The block's text.
    pub fn block(&self) -> &[char] {
        &self.layout.block
    }

    /// The sides of the quote figure at `index` of [`Scan::numbers`], read from the block around
    /// the quote and cut to the quote. `None` too when the block's text there is not the
    /// quote's (a quote relocated by its match key may differ from the block in its code
    /// points).
    pub fn part(&self, index: usize) -> Option<Sides> {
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
        let sides = self.layout.sides(at);
        #[cfg(test)]
        PARTS.with(|parts| parts.borrow_mut().extend(sides));
        sides
    }

    /// The word keys of the bound spans around a figure, for the comparison layer to match
    /// against a claim's words: the label and the post run to the figure, the joint spans are
    /// those a coordinator makes joint. Reads the block's bindings and nothing of a claim.
    pub fn side_keys(&self, sides: &Sides, ctx: &Ctx) -> SideKeys {
        let key = |(from, to): (usize, usize)| subject::word_key(&self.text((from, to)), ctx);
        SideKeys {
            label: sides.label.map(|(from, _)| key((from, sides.own.0))),
            post: sides.figure.map(|(_, to)| key((sides.own.1, to))),
            joint_label: sides.joint_label.map(key),
            joint_post: sides.joint_post.map(key),
        }
    }

    /// Whether `words`, read in the text after the figure, start right after it (true when no
    /// text follows the figure).
    pub fn starts(&self, sides: &Sides, words: &[subject::Term], ctx: &Ctx) -> bool {
        sides
            .figure
            .is_none_or(|(_, to)| subject::starts_at(words, &self.text((sides.own.1, to)), ctx))
    }

    /// The block's text over a span.
    pub fn text(&self, (from, to): (usize, usize)) -> String {
        self.layout.block[from.min(to)..to.min(self.layout.block.len())]
            .iter()
            .collect()
    }

    /// The sides of a date at the quote position `at` (`len` code points), as its anchor holds
    /// them, cut to the quote. `None` when the block's text there is not the quote's.
    pub fn date_sides(&self, at: usize, len: usize) -> Option<Sides> {
        let pos = self.layout.quote_start + at;
        let same = self
            .quote_chars
            .get(at..at + len)
            .is_some_and(|quoted| self.layout.block.get(pos..pos + len) == Some(quoted));
        if !same {
            return None;
        }
        Some(self.layout.adapt(self.layout.bindings.date_at(pos)?, true))
    }
}

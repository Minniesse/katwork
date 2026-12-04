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
    /// The block's quantities (amounts in words aside) and the runs it could not read that start
    /// with a digit, by start.
    figures: Vec<Figure>,
    /// Whether a range or a product joins each figure to the next.
    joined_next: Vec<bool>,
    /// Clause separators, by start, outside every figure and date, for each set of weak
    /// separators a claim's own label holds (see [`Through`]).
    separators: [Vec<(usize, usize)>; 8],
}

/// Which weak separators (a comma, `and`, `และ`) the claim's own words before its figure hold,
/// as a bit set: the label side runs back past such a separator only then (`selling and
/// administrative expenses 1,250`); otherwise it starts after it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Through(u8);

const COMMA: u8 = 1;
const AND: u8 = 2;
const AND_THAI: u8 = 4;
/// The set a source's own clause reading uses (dates, the source's other labels): every weak
/// separator ends a clause only between two figures.
pub(super) const THROUGH_ALL: Through = Through(7);

impl Through {
    /// The weak separators in `before`, the claim's text before its figure.
    pub fn of(before: &str) -> Through {
        let lower = before.to_lowercase();
        let chars: Vec<char> = lower.chars().collect();
        let and = chars.windows(3).enumerate().any(|(i, w)| {
            w == ['a', 'n', 'd']
                && i.checked_sub(1)
                    .and_then(|p| chars.get(p))
                    .is_none_or(|c| !c.is_alphanumeric())
                && chars.get(i + 3).is_none_or(|c| !c.is_alphanumeric())
        });
        Through(
            if lower.contains(',') { COMMA } else { 0 }
                | if and { AND } else { 0 }
                | if lower.contains("และ") {
                    AND_THAI
                } else {
                    0
                },
        )
    }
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
    let context = number::context(r, ctx);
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

/// Words that end a clause wherever they stand.
const STRONG_WORDS: &[&str] = &["แต่", "while", "whereas", "but"];

/// Separators that end a figure's clause only right after a figure (spaces between): a colon,
/// an opening bracket, a spaced dash, ส่วน, and a space before a Thai word. Before a figure they
/// label it (`revenue: 1,250`).
const AFTER_FIGURE: &[&str] = &["(", "[", "- ", "– ", "ส่วน"];

/// Text between two figures that joins them into one range, product or alternative
/// (`1,250 to 1,300`, `1,250–1,300`, `ถึง`, `between ... and`, `1,250 x 2`, `1,250 or 1,300`).
const JOINERS: &[&str] = &[
    "บวก",
    "ลบ",
    "หาร",
    "multiplied by",
    "divided by",
    "by",
    ":",
    "/",
    "÷",
    "=",
    "&",
    "plus",
    "minus",
    "less",
    "times",
    "คูณ",
    "plus or minus",
    "till",
    "and/or",
    "vs",
    "vs.",
    "versus",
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
                let reach = past_points(&block, reach);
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
        // A colon ends a clause when words follow it (`seminar: meeting 1 October`), not when a
        // figure does (`revenue: 1,250`).
        let word_follows = |i: usize| {
            block[i + 1..]
                .iter()
                .find(|c| !c.is_whitespace())
                .is_some_and(|c| c.is_alphabetic())
        };
        let lower: Vec<char> = block
            .iter()
            .map(|c| c.to_lowercase().next().unwrap_or(*c))
            .collect();
        let edge = |c: Option<&char>| c.is_none_or(|c| !c.is_alphanumeric());
        let find_words = |words: &[&str]| -> Vec<(usize, usize)> {
            let mut out = Vec::new();
            for word in words {
                let w: Vec<char> = word.chars().collect();
                let latin = w[0].is_ascii_alphabetic();
                for i in 0..len.saturating_sub(w.len() - 1) {
                    if lower[i..].starts_with(&w)
                        && !covered[i]
                        && (!latin
                            || (edge(i.checked_sub(1).and_then(|p| lower.get(p)))
                                && edge(lower.get(i + w.len()))))
                    {
                        out.push((i, i + w.len()));
                    }
                }
            }
            out
        };
        // Strong separators always end a clause; weak ones (a comma, and, และ, a space before a
        // Thai word after a figure) only between two figures, so `property, plant and
        // equipment` and `ค่าใช้จ่ายในการขายและบริหาร` stay one label.
        let mut strong: Vec<(usize, usize)> = block
            .iter()
            .enumerate()
            .filter(|(i, c)| {
                !covered[*i]
                    && (matches!(c, ';' | '\n')
                        || (**c == '.' && stop(*i))
                        || (**c == ':' && word_follows(*i)))
            })
            .map(|(i, _)| (i, i + 1))
            .collect();
        strong.extend(find_words(STRONG_WORDS));
        let weak: Vec<(usize, usize)> = block
            .iter()
            .enumerate()
            .filter(|(i, c)| !covered[*i] && **c == ',')
            .map(|(i, _)| (i, i + 1))
            .collect();
        let mut weak: Vec<(usize, usize, u8)> =
            weak.into_iter().map(|(s, e)| (s, e, COMMA)).collect();
        weak.extend(find_words(&["and"]).into_iter().map(|(s, e)| (s, e, AND)));
        weak.extend(
            find_words(&["และ"])
                .into_iter()
                .map(|(s, e)| (s, e, AND_THAI)),
        );
        let mut layout = Layout {
            quote_start,
            quote_end,
            block,
            figures,
            joined_next: vec![],
            separators: Default::default(),
        };
        layout.joined_next = (0..layout.figures.len())
            .map(|k| k + 1 < layout.figures.len() && layout.joins(k))
            .collect();
        strong.sort_unstable();
        let strong_ends: Vec<usize> = strong.iter().map(|(_, e)| *e).collect();
        let starts: Vec<usize> = layout.figures.iter().map(|f| f.start).collect();
        let reaches: Vec<usize> = layout.figures.iter().map(|f| f.reach).collect();
        let clause_of = |pos: usize| {
            let i = strong.partition_point(|s| s.0 < pos);
            let from = i.checked_sub(1).map_or(0, |p| strong_ends[p]);
            let to = strong.get(i).map_or(len, |s| s.0);
            (from, to)
        };
        let opens_with_words = |pos: usize| {
            let (from, _) = clause_of(pos);
            let first = starts.partition_point(|s| *s < from);
            let first_start = starts.get(first).copied().unwrap_or(pos).min(pos);
            layout.has_words(from, first_start)
        };
        // Right after a figure, in a clause that opens with words: an opening bracket, a spaced
        // dash and ส่วน end its clause (strong); a space before a Thai word is weak.
        let mut after: Vec<(usize, usize)> = Vec::new();
        for f in &layout.figures {
            if !opens_with_words(f.start) {
                continue;
            }
            let mut at = f.reach;
            while layout.block.get(at).is_some_and(|c| *c == ' ') {
                at += 1;
            }
            let spaced = at > f.reach;
            let here = &lower[at.min(len)..];
            if spaced && here.first().is_some_and(|c| subject::is_thai(*c)) {
                weak.push((f.reach, at, 0));
            }
            for word in AFTER_FIGURE {
                let w: Vec<char> = word.chars().collect();
                let needs_space = word.starts_with('-') || word.starts_with('–');
                if here.starts_with(&w) && (spaced || !needs_space) {
                    after.push((at, at + w.len()));
                }
            }
        }
        // A weak separator ends a clause with a figure on each side of it in its clause, and
        // (kinds the claim's label does not hold) wherever it stands.
        let between = |s: usize, e: usize| {
            let (from, to) = clause_of(s);
            let left = reaches
                .iter()
                .zip(&starts)
                .any(|(r, st)| *r <= s && *st >= from);
            let right = starts.partition_point(|st| *st < e);
            left && starts.get(right).is_some_and(|st| *st < to)
        };
        let weak_ok: Vec<bool> = weak.iter().map(|(s, e, _)| between(*s, *e)).collect();
        // A range or product between two figures is not a clause break (`ระหว่าง 1,250 และ
        // 1,300`). The joined gaps are sorted and disjoint: each separator is looked up.
        let joined: Vec<(usize, usize)> = (0..layout.figures.len())
            .filter(|k| layout.joined_next[*k])
            .map(|k| (layout.figures[k].reach, layout.figures[k + 1].start))
            .collect();
        let mut sets: [Vec<(usize, usize)>; 8] = Default::default();
        for (mask, set) in sets.iter_mut().enumerate() {
            let mut kept = strong.clone();
            kept.extend(after.iter().copied());
            kept.extend(
                weak.iter()
                    .zip(&weak_ok)
                    .filter(|((_, _, kind), ok)| **ok || (*kind != 0 && mask as u8 & kind == 0))
                    .map(|((s, e, _), _)| (*s, *e)),
            );
            kept.retain(|(s, _)| {
                let i = joined.partition_point(|(a, _)| a <= s);
                i == 0 || !(joined[i - 1].0..joined[i - 1].1).contains(s)
            });
            kept.sort_unstable();
            let mut separators: Vec<(usize, usize)> = Vec::with_capacity(kept.len());
            for s in kept {
                if separators
                    .last()
                    .is_none_or(|last: &(usize, usize)| s.0 >= last.1)
                {
                    separators.push(s);
                }
            }
            *set = separators;
        }
        layout.separators = sets;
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
        // A sign word read into the next figure (`minus 1,300`, `plus or minus 10`) joins too.
        let next_text = self.text(next.start, next.end);
        if let Some(word) = next_text
            .split(' ')
            .next()
            .filter(|w| w.chars().all(char::is_alphabetic) && !w.is_empty())
        {
            let joined = format!("{between} {word}");
            if JOINERS.contains(&joined.trim()) {
                return true;
            }
        }
        let opens_range = || {
            let before = self.text(here.start.saturating_sub(16), here.start);
            before.ends_with("between") || before.ends_with("ระหว่าง")
        };
        JOINERS.contains(&between.as_str())
            || (matches!(between.as_str(), "and" | "และ") && opens_range())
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

    /// The two sides of the figure that starts at `start` in the block, as code-point spans cut
    /// to the quote. In its clause (the text between two separators), laid out "label figure"
    /// (words before the first figure, none after the last), the label side runs back to the
    /// previous figure; laid out "figure label", the figure side runs on to the next figure;
    /// with words on both sides of the clause's figures, it has both. A side with no words in
    /// the block is `None`. A range, product or alternative joins its figures into one part
    /// (`joined`). `None` when no figure starts there.
    fn sides(&self, start: usize, through: Through) -> Option<Sides> {
        let mut sides = self.sides_in(start, through)?;
        if let Some(all) = self.sides_in(start, THROUGH_ALL) {
            (sides.wide_label, sides.wide_figure) = (all.label, all.figure);
        }
        Some(sides)
    }

    fn sides_in(&self, start: usize, through: Through) -> Option<Sides> {
        let k = self
            .figures
            .binary_search_by_key(&start, |f| f.start)
            .ok()?;
        let fig = self.figures[k];
        let (clause_start, clause_end) = self.clause(fig.start, through);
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
        let lead = self.has_words(clause_start, self.figures[groups[0].0].start);
        let last = groups[groups.len() - 1].1;
        let trail = self.has_words(self.figures[last].reach, clause_end);
        let previous = g.checked_sub(1).map(|p| self.figures[groups[p].1].reach);
        let next = groups.get(g + 1).map(|n| self.figures[n.0].start);
        let label = (previous.unwrap_or(clause_start), self.figures[b].reach);
        let figure = (self.figures[a].start, next.unwrap_or(clause_end));
        let (label, figure) = match (lead, trail) {
            (true, false) | (false, false) => (Some(label), None),
            (false, true) => (None, Some(figure)),
            (true, true) => (Some(label), Some(figure)),
        };
        let worded = |span: (usize, usize)| {
            let words_before = self.has_words(span.0, self.figures[a].start);
            let words_after = self.has_words(self.figures[b].reach, span.1);
            words_before || words_after
        };
        let cut = |span: (usize, usize)| {
            let (from, to) = (span.0.max(self.quote_start), span.1.min(self.quote_end));
            (from.min(to), to)
        };
        Some(Sides {
            label: label.filter(|s| worded(*s)).map(cut),
            figure: figure.filter(|s| worded(*s)).map(cut),
            own: cut((self.figures[a].start, self.figures[b].reach)),
            joined: a != b,
            wide_label: None,
            wide_figure: None,
        })
    }

    /// The clause around `pos`: between the separators before and after it.
    fn clause(&self, pos: usize, through: Through) -> (usize, usize) {
        let separators = &self.separators[usize::from(through.0)];
        let i = separators.partition_point(|s| s.0 < pos);
        let from = i.checked_sub(1).map_or(0, |p| separators[p].1);
        let to = separators.get(i).map_or(self.block.len(), |s| s.0);
        (from, to)
    }
}

/// A figure's two sides (see `Layout::sides`): its label side, its figure side, the figure
/// itself, and whether a joiner groups it with another figure.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) struct Sides {
    pub label: Option<(usize, usize)>,
    pub figure: Option<(usize, usize)>,
    pub own: (usize, usize),
    pub joined: bool,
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
        let (from, to) = self.layout.clause(pos, THROUGH_ALL);
        let cut = |span: (usize, usize)| {
            let (from, to) = (
                span.0.max(self.layout.quote_start),
                span.1.min(self.layout.quote_end),
            );
            (from.min(to), to)
        };
        let label = self
            .layout
            .has_words(from, pos)
            .then(|| cut((from, pos + len)));
        let figure = self.layout.has_words(pos + len, to).then(|| cut((pos, to)));
        Some(Sides {
            label,
            figure,
            own: cut((pos, pos + len)),
            joined: false,
            wide_label: None,
            wide_figure: None,
        })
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

/// `reach` moved past a points word right after it (`2.5% points`, `25 bps`, `2.5 จุด`), which
/// belongs to the figure as its unit does.
fn past_points(block: &[char], reach: usize) -> usize {
    const POINTS: &[&str] = &[
        "percentage points",
        "percentage point",
        "basis points",
        "basis point",
        "points",
        "point",
        "pts",
        "ppt",
        "pt",
        "pp",
        "bps",
        "bp",
        "จุด",
    ];
    let mut at = reach;
    while block.get(at).is_some_and(|c| *c == ' ' || *c == '-') {
        at += 1;
    }
    let rest: Vec<char> = block[at.min(block.len())..]
        .iter()
        .take(20)
        .map(|c| c.to_lowercase().next().unwrap_or(*c))
        .collect();
    for word in POINTS {
        let w: Vec<char> = word.chars().collect();
        let edge = rest.get(w.len()).is_none_or(|c| !c.is_alphanumeric());
        if rest.starts_with(&w) && (edge || !w[0].is_ascii_alphabetic()) {
            return at + w.len();
        }
    }
    reach
}

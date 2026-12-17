//! The reading side of claim binding (issue #171): which span of a block owns which figure or
//! date, decided from the block and its scanner output alone, never from a claim. It holds the
//! block's clause segments, its anchors (a figure or a date with its group, label and post), the
//! joiners that group figures, the weak separators with the claim's own choice of which of them
//! it crosses (`Through`), and the sign pairs that name the two signs of one line.
//!
//! Imports are limited to `std`, `katwork_thai` and the word-shape helpers of `subject` that
//! read no claim, so `number` can read these types without a cycle.
use katwork_thai::{DateValue, Flags, Found, Number, NumberRole, Unit};

use super::subject::{UNIT_WORDS, with_unit_words};

#[cfg(test)]
thread_local! {
    /// The work `check_claim` did on this thread, in visits (the work-budget test reads it).
    pub(super) static STEPS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Counts `n` visits when tests run; compiled to nothing otherwise.
#[inline]
pub(super) fn steps(n: usize) {
    #[cfg(test)]
    STEPS.with(|total| total.set(total.get() + n as u64));
    #[cfg(not(test))]
    let _ = n;
}

/// Counts one visit.
#[inline]
pub(super) fn step() {
    steps(1);
}

mod gaps;
pub(super) mod lexicon;
pub(super) mod points;
pub(super) mod readings;
pub(super) mod scope;
pub(super) mod sign;
pub(super) use gaps::Through;
use gaps::{Reading, THROUGH_ALL};

/// Words that end a clause wherever they stand.
const STRONG_WORDS: &[&str] = &["แต่", "while", "whereas", "but"];

/// A block's hard clause segments: the text between two strong separators (`;`, `!`, `?`, a
/// standalone `ฯ`, a newline, a full stop before a space that is no abbreviation, a colon before
/// a word, a strong word), outside every figure and date.
/// There is one more segment than separators; a segment may be empty.
#[derive(Debug, Clone, PartialEq, Default)]
pub(super) struct Bindings {
    pub segments: Vec<(usize, usize)>,
    /// Every figure and date of the block, by start.
    pub anchors: Vec<Anchor>,
    /// The block's figures, by start (the anchors of kind `Figure`, with their ends).
    figures: Vec<Figure>,
    /// The index in `anchors` of each of `figures`.
    figure_anchor: Vec<usize>,
    /// The first and last index in `figures` of the joined series each figure belongs to.
    chain: Vec<(usize, usize)>,
    /// Clause separators for each set of weak separators a claim's label holds (see
    /// [`Through`]), by start.
    separators: [Vec<(usize, usize)>; 16],
}

/// What an anchor is: the index of its scanner reading in `numbers` or `dates`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    Figure { found: usize },
    Date { found: usize },
}

/// Who owns a span next to an anchor: the anchor (`Owned`), or no one because the layout leaves
/// the gap to a neighbour as well (`Disputed`); a disputed span never satisfies a claim word.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Side {
    Owned((usize, usize)),
    Disputed((usize, usize)),
    Empty,
}

/// How a figure joins its neighbours.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Group {
    Standalone,
    Range,
    Operator,
    Alternative,
}

/// One figure or date and what the block says about it, from the block alone.
///
/// The label and the post are the words before and after the value up to the nearest weak
/// boundary (a comma, `and`, `และ`, a Thai space); the reach is where the side would start (end)
/// if a claim reproduced every such boundary contiguously. A side is joint when one coordinator
/// (`and`, `or`, `&`, `/`, `และ`, `หรือ`) with words on both sides stands inside it, unless the two
/// sides name the two signs of one line (a sign pair).
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Anchor {
    pub kind: Kind,
    /// The token with its unit, in block code points.
    pub value: (usize, usize),
    /// The figures joined with this one into a range, product or alternative, as one span
    /// (`value` when none joins it).
    pub span: (usize, usize),
    /// Index into `Bindings::segments`.
    pub segment: usize,
    pub label: Side,
    /// Where the label starts when every weak boundary is crossed, if that is before `label`.
    pub label_reach: Option<usize>,
    pub joint_label: bool,
    /// Where the joint run starts: the word before the coordinator nearest the figure.
    pub joint_from: Option<usize>,
    pub post: Side,
    /// Where the post ends when every weak boundary is crossed, if that is after `post`.
    pub post_reach: Option<usize>,
    pub joint_post: bool,
    /// Where the joint run ends: the word after the first coordinator after the figure.
    pub joint_to: Option<usize>,
    pub group: Group,
    /// How the figure joins the next one, if it does.
    pub joins_next: Option<Group>,
    /// The figure comes before its words (no words before the clause's first figure, words after
    /// the last).
    pub value_first: bool,
}

/// A quantity (or an unread run starting with a digit) of the block, as the layout sees it.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Figure {
    /// Index into the scanner's `numbers`.
    pub found: usize,
    pub start: usize,
    /// The end of the figure as read.
    pub end: usize,
    /// The end with the unit word beside it.
    pub reach: usize,
    /// The start with the unit word before it (a currency prefix), else `start`.
    pub lead: usize,
    pub percent: bool,
    /// A bare four-digit year after `in`, `during`, `for` or `ใน` (`in 2024`): a period, whose
    /// following words are the next figure's, not its own.
    pub year: bool,
}

/// The end of the figure `n` of `block` with its unit word and points suffix.
pub(super) fn reach(block: &[char], n: &Found<Number>) -> usize {
    let (start, end) = (
        (n.start as usize).min(block.len()),
        (n.end as usize).min(block.len()),
    );
    let end = if n.value.unit.is_some() {
        with_unit_words(block, start, end).1
    } else {
        end
    };
    past_points(block, end)
}

/// Whether `n` is a bare year opening a period: four digits, no unit, in the range of a CE or BE
/// year, right after `in`, `during`, `for` or `ใน`.
fn is_year(block: &[char], n: &Found<Number>, start: usize) -> bool {
    let year = n.raw.len() == 4
        && n.raw.chars().all(|c| c.is_ascii_digit())
        && n.value.unit.is_none()
        && n.raw
            .parse::<u32>()
            .is_ok_and(|y| (1900..=2100).contains(&y) || (2443..=2643).contains(&y));
    // The word right before the figure, read from the figure back: `during` and the code point
    // before it fit in eight, so the block before the figure is never read whole.
    let mut end = start;
    while end > 0 && block[end - 1].is_whitespace() {
        end -= 1;
    }
    let before: String = block[end.saturating_sub(8)..end]
        .iter()
        .inspect(|_| step())
        .collect::<String>()
        .to_lowercase();
    let word = |w: &str| {
        before.ends_with(w)
            && (w == "ใน"
                || before[..before.len() - w.len()]
                    .chars()
                    .next_back()
                    .is_none_or(|c| !c.is_alphanumeric()))
    };
    year && ["in", "during", "for", "ใน"].iter().any(|w| word(w))
}

/// The block's figures, by start.
fn figures(block: &[char], numbers: &[Found<Number>]) -> Vec<Figure> {
    let len = block.len();
    let mut figures: Vec<Figure> = numbers
        .iter()
        .enumerate()
        .filter(|(_, n)| {
            let quantity =
                n.value.role == NumberRole::Quantity && !n.flags.contains(Flags::AMOUNT_IN_WORDS);
            let unread =
                n.value.role == NumberRole::Code && n.raw.starts_with(|c: char| c.is_numeric());
            quantity || unread
        })
        .map(|(found, n)| {
            step();
            let (start, end) = ((n.start as usize).min(len), (n.end as usize).min(len));
            let lead = if n.value.unit.is_some() {
                with_unit_words(block, start, end).0
            } else {
                start
            };
            Figure {
                found,
                start,
                end,
                reach: reach(block, n),
                lead,
                percent: n.value.unit == Some(Unit::Percent),
                year: is_year(block, n, start),
            }
        })
        .collect();
    figures.sort_by_key(|f| f.start);
    figures.dedup_by_key(|f| f.start);
    figures
}

/// Which code points lie inside a figure or a date the scanner read.
fn covered(len: usize, numbers: &[Found<Number>], dates: &[Found<DateValue>]) -> Vec<bool> {
    let mut covered = vec![false; len];
    for (s, e) in numbers
        .iter()
        .map(|n| (n.start, n.end))
        .chain(dates.iter().map(|d| (d.start, d.end)))
    {
        steps((e as usize).min(len).saturating_sub(s as usize) + 1);
        for c in covered
            .iter_mut()
            .take((e as usize).min(len))
            .skip(s as usize)
        {
            *c = true;
        }
    }
    covered
}

/// The block lower-cased code point by code point, so offsets stay the block's.
fn lowered(block: &[char]) -> Vec<char> {
    steps(block.len());
    block
        .iter()
        .map(|c| c.to_lowercase().next().unwrap_or(*c))
        .collect()
}

/// Every occurrence of one of `words` outside figures and dates; a Latin word is a whole word.
fn find_words(lower: &[char], covered: &[bool], words: &[&str]) -> Vec<(usize, usize)> {
    let len = lower.len();
    let edge = |c: Option<&char>| c.is_none_or(|c| !c.is_alphanumeric());
    let mut out = Vec::new();
    for word in words {
        steps(len);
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
}

/// A `.` before a space that does not end a clause: the word before it is a single letter or a
/// dotted run (`J.`, `e.g.`), or a short word with no digit before a figure (`No. 5`). A full
/// stop before a lowercase word still ends a clause (`revenue 900 note. cost 1,250`).
fn abbreviation_dot(block: &[char], i: usize) -> bool {
    let start = block[..i]
        .iter()
        .rposition(|c| c.is_whitespace())
        .map_or(0, |p| p + 1);
    let word = &block[start..i];
    let digit_next = block[i + 1..]
        .iter()
        .find(|c| !c.is_whitespace())
        .is_some_and(|c| c.is_numeric());
    (word.len() == 1 && word[0].is_alphabetic())
        || (word.len() > 1 && word.contains(&'.'))
        || (digit_next && word.len() <= 3 && word.iter().all(|c| c.is_alphabetic()))
}

/// The strong separators of `block`, sorted by start.
fn strong_separators(
    block: &[char],
    covered: &[bool],
    lower: &[char],
    values: &[usize],
) -> Vec<(usize, usize)> {
    steps(block.len());
    let stop = |i: usize| block.get(i + 1).is_none_or(|c| c.is_whitespace());
    // A colon ends a clause when words follow it (`seminar: meeting 1 October`), not when a
    // figure does (`revenue: 1,250`) or when the first thing after it is a value the scanner
    // read (`total revenue: THB 1,250`, `meeting: October 1, 2025`): the text before it labels
    // that value. A raw month or currency word that starts no reading does not count.
    let next_word = |from: usize| {
        block[from..]
            .iter()
            .position(|c| !c.is_whitespace())
            .map(|n| from + n)
    };
    let word_follows = |i: usize| {
        let Some(at) = next_word(i + 1) else {
            return false;
        };
        // The Thai date marker `วันที่` is part of the date it opens.
        let marker: Vec<char> = "วันที่".chars().collect();
        let value = if block[at..].starts_with(&marker) {
            next_word(at + marker.len()).unwrap_or(at)
        } else {
            at
        };
        block[at].is_alphabetic() && values.binary_search(&value).is_err()
    };
    // `ฯ` ends a clause only on its own (`รายได้เติบโต ฯ ค่าใช้จ่าย`); attached to a word it
    // abbreviates (`กรุงเทพฯ`), and `ฯลฯ` is one mark.
    let standalone_paiyannoi = |i: usize| {
        block[i] == 'ฯ'
            && i.checked_sub(1).is_none_or(|p| block[p].is_whitespace())
            && !block[i + 1..].starts_with(&['ล', 'ฯ'])
    };
    let mut strong: Vec<(usize, usize)> = block
        .iter()
        .enumerate()
        .filter(|(i, c)| {
            !covered[*i]
                && (matches!(c, ';' | '\n' | '!' | '?')
                    || standalone_paiyannoi(*i)
                    || (**c == '.' && stop(*i) && !abbreviation_dot(block, *i))
                    || (**c == ':' && word_follows(*i)))
        })
        .map(|(i, _)| (i, i + 1))
        .collect();
    strong.extend(find_words(lower, covered, STRONG_WORDS));
    strong.sort_unstable();
    strong
}

/// Words that join two label (or post) runs of one gap into a joint label (`revenue and cost`);
/// the subject reader keeps them apart as words and as the coordinator of a Thai sign pair.
pub(super) const COORDINATORS: &[&str] = &["and", "or", "&", "/", "และ", "หรือ"];

/// Pairs of words that name the two signs of one line (`profit or loss`, `กำไร/ขาดทุน`).
pub(super) const SIGN_PAIRS: &[(&str, &str)] = &[
    ("profit", "loss"),
    ("profits", "losses"),
    ("gain", "loss"),
    ("gains", "losses"),
    ("income", "expense"),
    ("income", "loss"),
    ("surplus", "deficit"),
    ("inflow", "outflow"),
    ("inflows", "outflows"),
    ("receipts", "payments"),
    ("assets", "liabilities"),
    ("increase", "decrease"),
    ("กำไร", "ขาดทุน"),
    ("รายได้", "ค่าใช้จ่าย"),
    ("เพิ่มขึ้น", "ลดลง"),
];

/// Whether `a` and `b` name the two signs of one line, in either order; `hit(text, word)` says
/// whether a text holds a pair word (equal for one word, contained for a phrase).
pub(super) fn is_sign_pair(a: &str, b: &str, hit: impl Fn(&str, &str) -> bool) -> bool {
    SIGN_PAIRS
        .iter()
        .any(|(x, y)| (hit(a, x) && hit(b, y)) || (hit(a, y) && hit(b, x)))
}

/// Text between two figures that joins them into one range, product or alternative
/// (`1,250 to 1,300`, `1,250–1,300`, `ถึง`, `between ... and`, `1,250 x 2`, `1,250 or 1,300`),
/// with how it joins them.
const JOINERS: &[(&str, Group)] = &[
    ("บวก", Group::Operator),
    ("บวกกับ", Group::Operator),
    ("ลบ", Group::Operator),
    ("หาร", Group::Operator),
    ("หารด้วย", Group::Operator),
    ("multiplied by", Group::Operator),
    ("multiplied with", Group::Operator),
    ("divided by", Group::Operator),
    ("added to", Group::Operator),
    ("by", Group::Operator),
    (":", Group::Operator),
    ("÷", Group::Operator),
    ("=", Group::Operator),
    ("plus", Group::Operator),
    ("minus", Group::Operator),
    ("less", Group::Operator),
    ("times", Group::Operator),
    ("คูณ", Group::Operator),
    ("plus or minus", Group::Operator),
    ("+", Group::Operator),
    ("\u{2212}", Group::Operator),
    ("x", Group::Operator),
    ("×", Group::Operator),
    ("*", Group::Operator),
    ("/", Group::Alternative),
    ("&", Group::Alternative),
    ("and/or", Group::Alternative),
    ("vs", Group::Alternative),
    ("vs.", Group::Alternative),
    ("versus", Group::Alternative),
    ("or", Group::Alternative),
    ("หรือ", Group::Alternative),
    ("till", Group::Range),
    ("-", Group::Range),
    ("–", Group::Range),
    ("—", Group::Range),
    ("to", Group::Range),
    ("ถึง", Group::Range),
    ("จนถึง", Group::Range),
    ("through", Group::Range),
    ("until", Group::Range),
];

fn joiner(text: &str) -> Option<Group> {
    JOINERS.iter().find(|(j, _)| *j == text).map(|(_, g)| *g)
}

/// `block[from..to]` trimmed and lower-cased.
fn text(block: &[char], from: usize, to: usize) -> String {
    let to = to.min(block.len());
    block[from.min(to)..to]
        .iter()
        .inspect(|_| step())
        .collect::<String>()
        .trim()
        .to_lowercase()
}

/// How figure `k` joins the next one, if it does: a joiner between them, across a unit word or
/// currency on either side, or a sign the next figure's token consumed, or `and` inside a
/// `between` / `ระหว่าง` range.
fn joins(block: &[char], figures: &[Figure], k: usize) -> Option<Group> {
    let (here, next) = (figures[k], *figures.get(k + 1)?);
    if next.start < here.reach {
        return None;
    }
    let between = without_unit_words(&text(block, here.reach, next.start));
    let next_text = text(block, next.start, next.end);
    // A sign word read into the next figure (`minus 1,300`, `plus or minus 10`) joins too.
    if let Some(word) = next_text
        .split(' ')
        .next()
        .filter(|w| w.chars().all(char::is_alphabetic) && !w.is_empty())
        && let Some(group) = joiner(format!("{between} {word}").trim())
    {
        return Some(group);
    }
    // A sign the figure's own token consumed (`1,250 baht \u{2212}300 baht`).
    if between.is_empty() {
        let first = next_text.chars().next()?;
        if matches!(first, '+' | '\u{2212}') {
            return joiner(&first.to_string());
        }
    }
    // The currency before the first figure may sit between `between` and the figure.
    let opens_range = || {
        let before = without_unit_words(&text(block, here.start.saturating_sub(24), here.start));
        before.ends_with("between") || before.ends_with("ระหว่าง")
    };
    joiner(&between).or_else(|| {
        (matches!(between.as_str(), "and" | "และ") && opens_range()).then_some(Group::Range)
    })
}

/// How each figure joins the next, by index in `figures`.
fn links(block: &[char], figures: &[Figure]) -> Vec<Option<Group>> {
    (0..figures.len())
        .map(|k| joins(block, figures, k))
        .collect()
}

/// Reads the block: its hard segments, its anchors and the clause separators around them. The
/// block and its scanner output are all it sees.
pub(super) fn bind(
    block: &[char],
    numbers: &[Found<Number>],
    dates: &[Found<DateValue>],
) -> Bindings {
    let covered = covered(block.len(), numbers, dates);
    let lower = lowered(block);
    // Where a value the scanner read starts (a quantity with its currency prefix, or a date).
    let mut values: Vec<usize> = numbers
        .iter()
        .filter(|n| n.value.role == NumberRole::Quantity)
        .map(|n| {
            let (start, end) = (n.start as usize, (n.end as usize).min(block.len()));
            match n.value.unit {
                Some(_) => with_unit_words(block, start.min(end), end).0,
                None => start,
            }
        })
        .chain(dates.iter().map(|d| d.start as usize))
        .collect();
    values.sort_unstable();
    let strong = strong_separators(block, &covered, &lower, &values);
    let mut segments = Vec::with_capacity(strong.len() + 1);
    let mut from = 0;
    for (s, e) in &strong {
        segments.push((from, *s));
        from = *e;
    }
    segments.push((from, block.len()));
    let segment_of = |at: usize| {
        segments
            .partition_point(|s| s.1 < at)
            .min(segments.len() - 1)
    };
    let figs = figures(block, numbers);
    let links = links(block, &figs);
    // A figure takes the group of the join after it, else of the join before it.
    let group_of = |k: usize| {
        links[k]
            .or_else(|| k.checked_sub(1).and_then(|p| links[p]))
            .unwrap_or(Group::Standalone)
    };
    let mut anchors: Vec<Anchor> = figs
        .iter()
        .enumerate()
        .map(|(k, f)| {
            (
                Kind::Figure { found: f.found },
                (f.start, f.reach),
                group_of(k),
                links[k],
            )
        })
        .chain(dates.iter().enumerate().map(|(found, d)| {
            (
                Kind::Date { found },
                (d.start as usize, d.end as usize),
                Group::Standalone,
                None,
            )
        }))
        .map(|(kind, value, group, joins_next)| Anchor {
            kind,
            value,
            span: value,
            segment: segment_of(value.0),
            label: Side::Empty,
            label_reach: None,
            joint_label: false,
            joint_from: None,
            post: Side::Empty,
            post_reach: None,
            joint_post: false,
            joint_to: None,
            group,
            joins_next,
            value_first: false,
        })
        .collect();
    anchors.sort_by_key(|a| a.value.0);
    // The anchor of each figure, in one pass over the anchors.
    let mut anchor_of = vec![usize::MAX; numbers.len()];
    for (at, a) in anchors.iter().enumerate() {
        step();
        if let Kind::Figure { found } = a.kind {
            anchor_of[found] = at;
        }
    }
    let figure_anchor: Vec<usize> = figs
        .iter()
        .map(|f| {
            let at = anchor_of[f.found];
            assert_ne!(at, usize::MAX, "every figure has an anchor");
            at
        })
        .collect();
    // The first and last figure of the joined series each figure belongs to, in two passes.
    let joins = |k: usize| anchors[figure_anchor[k]].joins_next.is_some();
    let mut chain: Vec<(usize, usize)> = (0..figs.len()).map(|k| (k, k)).collect();
    for k in 1..figs.len() {
        step();
        if joins(k - 1) {
            chain[k].0 = chain[k - 1].0;
        }
    }
    for k in (0..figs.len().saturating_sub(1)).rev() {
        step();
        if joins(k) {
            chain[k].1 = chain[k + 1].1;
        }
    }
    let separators = gaps::separator_sets(block, &covered, &lower, strong, &figs, &links);
    let mut bindings = Bindings {
        segments,
        anchors,
        figures: figs,
        figure_anchor,
        chain,
        separators,
    };
    for i in 0..bindings.anchors.len() {
        step();
        let filled = bindings.own(block, &lower, &bindings.anchors[i]);
        bindings.anchors[i] = filled;
    }
    bindings
}

/// A side's owned span, else the disputed one, else nothing.
fn side(owned: Option<(usize, usize)>, disputed: Option<(usize, usize)>) -> Side {
    match (owned, disputed) {
        (Some(span), _) => Side::Owned(span),
        (None, Some(span)) => Side::Disputed(span),
        (None, None) => Side::Empty,
    }
}

impl Bindings {
    /// `anchor` with its label and post: the words up to the nearest weak boundary, the reach
    /// across all of them, and whether a coordinator makes the side joint.
    fn own(&self, block: &[char], lower: &[char], anchor: &Anchor) -> Anchor {
        let (near, all) = match anchor.kind {
            Kind::Figure { .. } => {
                let read = |through| self.reading(block, anchor.value.0, through);
                let (Some(near), Some(all)) = (read(Through::default()), read(THROUGH_ALL)) else {
                    return anchor.clone();
                };
                (near, all)
            }
            Kind::Date { .. } => {
                let read = |through| self.date_reading(block, anchor.value, through);
                let to_reading = |(label, figure): (Option<_>, Option<_>)| Reading {
                    label,
                    figure,
                    own: anchor.value,
                    group: Group::Standalone,
                    label_disputed: None,
                    figure_disputed: None,
                    value_first: false,
                };
                (
                    to_reading(read(Through::default())),
                    to_reading(read(THROUGH_ALL)),
                )
            }
        };
        let (own_start, own_end) = near.own;
        let before = |span: Option<(usize, usize)>| span.map(|(from, _)| (from, own_start));
        let after = |span: Option<(usize, usize)>| span.map(|(_, to)| (own_end.min(to), to));
        let is_figure = matches!(anchor.kind, Kind::Figure { .. });
        let joint_label = all
            .label
            .filter(|_| is_figure)
            .and_then(|(from, _)| gaps::joint(block, lower, (from, own_start), true));
        let joint_post = all
            .figure
            .filter(|_| is_figure)
            .and_then(|(_, to)| gaps::joint(block, lower, (own_end, to), false));
        Anchor {
            label: side(before(near.label), near.label_disputed),
            label_reach: all
                .label
                .map(|(from, _)| from)
                .filter(|from| near.label.is_none_or(|(near, _)| from < &near)),
            joint_label: joint_label.is_some(),
            joint_from: joint_label.map(|(from, _)| from),
            post: side(after(near.figure), near.figure_disputed),
            post_reach: all
                .figure
                .map(|(_, to)| to)
                .filter(|to| near.figure.is_none_or(|(_, near)| to > &near)),
            joint_post: joint_post.is_some(),
            joint_to: joint_post.map(|(_, to)| to),
            span: near.own,
            value_first: near.value_first,
            ..anchor.clone()
        }
    }

    /// The anchor of the figure that starts at `start`.
    pub(super) fn figure_at(&self, start: usize) -> Option<&Anchor> {
        let k = self
            .figures
            .binary_search_by_key(&start, |f| f.start)
            .ok()?;
        self.anchors.get(self.figure_anchor[k])
    }

    /// The anchor of the date that starts at `start`.
    pub(super) fn date_at(&self, start: usize) -> Option<&Anchor> {
        self.anchors
            .iter()
            .find(|a| matches!(a.kind, Kind::Date { .. }) && a.value.0 == start)
    }

    /// Whether `start..end` cuts a figure's value expression (its currency prefix, unit, scale
    /// or points suffix) that starts inside it.
    pub(super) fn cuts_value(&self, start: usize, end: usize) -> bool {
        self.figures
            .iter()
            .any(|f| f.start >= start && f.start < end && (f.lead < start || f.reach > end))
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
    points::suffix(block, reach).map_or(reach, |(_, end)| end)
}

#[cfg(test)]
mod tests;

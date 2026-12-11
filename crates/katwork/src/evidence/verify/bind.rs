//! The reading side of claim binding (issue #171): which span of a block owns which figure,
//! decided from the block and its scanner output alone, never from a claim. This step holds the
//! clause segments only; anchors, gaps and joiners are added by the later steps.
//!
//! Imports are limited to `std`, `katwork_thai` and the word-shape helpers of `subject` and
//! `qualifier` that read no claim, so `number` can read these types without a cycle.
use katwork_thai::{DateValue, Found, Number};

/// Words that end a clause wherever they stand.
pub(super) const STRONG_WORDS: &[&str] = &["แต่", "while", "whereas", "but"];

/// A block's hard clause segments: the text between two strong separators (`;`, a newline, a full
/// stop before a space, a colon before a word, a strong word), outside every figure and date.
/// There is one more segment than separators; a segment may be empty.
#[derive(Debug, Clone, PartialEq, Default)]
pub(super) struct Bindings {
    pub segments: Vec<(usize, usize)>,
}

impl Bindings {
    /// The strong separators, as the gaps between consecutive segments.
    pub fn separators(&self) -> Vec<(usize, usize)> {
        self.segments.windows(2).map(|w| (w[0].1, w[1].0)).collect()
    }
}

/// Which code points lie inside a figure or a date the scanner read.
pub(super) fn covered(
    len: usize,
    numbers: &[Found<Number>],
    dates: &[Found<DateValue>],
) -> Vec<bool> {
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
    covered
}

/// The block lower-cased code point by code point, so offsets stay the block's.
pub(super) fn lowered(block: &[char]) -> Vec<char> {
    block
        .iter()
        .map(|c| c.to_lowercase().next().unwrap_or(*c))
        .collect()
}

/// Every occurrence of one of `words` outside figures and dates; a Latin word is a whole word.
pub(super) fn find_words(lower: &[char], covered: &[bool], words: &[&str]) -> Vec<(usize, usize)> {
    let len = lower.len();
    let edge = |c: Option<&char>| c.is_none_or(|c| !c.is_alphanumeric());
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
}

/// The strong separators of `block`, sorted by start.
fn strong_separators(block: &[char], covered: &[bool], lower: &[char]) -> Vec<(usize, usize)> {
    let stop = |i: usize| block.get(i + 1).is_none_or(|c| c.is_whitespace());
    // A colon ends a clause when words follow it (`seminar: meeting 1 October`), not when a
    // figure does (`revenue: 1,250`).
    let word_follows = |i: usize| {
        block[i + 1..]
            .iter()
            .find(|c| !c.is_whitespace())
            .is_some_and(|c| c.is_alphabetic())
    };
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
    strong.extend(find_words(lower, covered, STRONG_WORDS));
    strong.sort_unstable();
    strong
}

/// Reads the block's hard segments. The block and its scanner output are all it sees.
pub(super) fn bind(
    block: &[char],
    numbers: &[Found<Number>],
    dates: &[Found<DateValue>],
) -> Bindings {
    let covered = covered(block.len(), numbers, dates);
    let lower = lowered(block);
    let strong = strong_separators(block, &covered, &lower);
    let mut segments = Vec::with_capacity(strong.len() + 1);
    let mut from = 0;
    for (s, e) in strong {
        segments.push((from, s));
        from = e;
    }
    segments.push((from, block.len()));
    Bindings { segments }
}

#[cfg(test)]
mod tests;

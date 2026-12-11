//! The points or basis-points word after a figure (`5 pp`, `2.5%-pts`, `25 bps`, `2.5 จุด`),
//! read by one recognizer for the binding (the figure's reach) and the comparison (what it
//! counts). A word counts only when it is complete: `pointsman` and `ppm` are no unit.

/// What a figure counts when a points word follows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::evidence::verify) enum Dimension {
    Points,
    Basis,
}

/// The words, longest first so a longer one wins over its prefix.
const WORDS: &[(&str, Dimension)] = &[
    ("percentage points", Dimension::Points),
    ("percentage point", Dimension::Points),
    ("basis points", Dimension::Basis),
    ("basis point", Dimension::Basis),
    ("points", Dimension::Points),
    ("point", Dimension::Points),
    ("pts", Dimension::Points),
    ("ppt", Dimension::Points),
    ("pt", Dimension::Points),
    ("pp", Dimension::Points),
    ("bps", Dimension::Basis),
    ("bp", Dimension::Basis),
    ("จุด", Dimension::Points),
];

/// A percent word that may stand between a figure and its points word (`2.5 percent points`).
const PERCENT: &[&str] = &["%", "percent", "per cent", "pct", "เปอร์เซ็นต์", "เปอร์เซนต์"];

/// How far after the figure the suffix is looked for.
const WINDOW: usize = 48;

fn skip_gap(text: &[char], mut at: usize) -> usize {
    while text.get(at).is_some_and(|c| c.is_whitespace() || *c == '-') {
        at += 1;
    }
    at
}

fn starts_with(text: &[char], at: usize, word: &str) -> bool {
    word.chars()
        .enumerate()
        .all(|(i, w)| text.get(at + i).is_some_and(|c| lower(*c) == w))
}

fn lower(c: char) -> char {
    c.to_lowercase().next().unwrap_or(c)
}

/// The points word after `from` (a gap of spaces or `-`, an optional percent word, another gap),
/// as its dimension and the index just past it. `None` when no complete word follows.
pub(in crate::evidence::verify) fn suffix(
    text: &[char],
    from: usize,
) -> Option<(Dimension, usize)> {
    let limit = (from + WINDOW).min(text.len());
    let text = &text[..limit];
    let mut at = skip_gap(text, from);
    if let Some(word) = PERCENT.iter().find(|w| starts_with(text, at, w)) {
        at = skip_gap(text, at + word.chars().count());
    }
    let (word, dimension) = WORDS.iter().find(|(w, _)| starts_with(text, at, w))?;
    let end = at + word.chars().count();
    // A word of letters ends at a non-letter: `pointsman` and `ppm` are no unit.
    let thai = !word.is_ascii();
    (thai || text.get(end).is_none_or(|c| !c.is_alphanumeric())).then_some((*dimension, end))
}

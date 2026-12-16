//! The points or basis-points word after a figure (`5 pp`, `2.5%-pts`, `25 bps`, `2.5 จุด`),
//! read by one recognizer for the binding (the figure's reach) and the comparison (what it
//! counts). A word counts only when it is complete: `pointsman` and `ppm` are no unit.

/// What a figure counts when a word after it says: percentage points or basis points, or the
/// figure's own unit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::evidence::verify) enum Per {
    Unit,
    /// `points`, `pts`, `pt`, `pp`, `ppt`, `pct pts`, `percentage points`, `จุด`.
    Points,
    /// `bp`, `bps`, `basis points`.
    Basis,
}

impl Per {
    /// A stable name for stored details.
    pub(in crate::evidence::verify) fn name(self) -> &'static str {
        match self {
            Per::Unit => "unit",
            Per::Points => "points",
            Per::Basis => "basis_points",
        }
    }
}

/// The words, longest first so a longer one wins over its prefix.
pub(super) const WORDS: &[(&str, Per)] = &[
    ("percentage points", Per::Points),
    ("percentage point", Per::Points),
    ("basis points", Per::Basis),
    ("basis point", Per::Basis),
    ("points", Per::Points),
    ("point", Per::Points),
    ("pts", Per::Points),
    ("ppt", Per::Points),
    ("pt", Per::Points),
    ("pp", Per::Points),
    ("bps", Per::Basis),
    ("bp", Per::Basis),
    ("จุดเปอร์เซ็นต์", Per::Points),
    ("จุดเปอร์เซนต์", Per::Points),
    ("จุดร้อยละ", Per::Points),
    ("จุด", Per::Points),
];

/// A percent word that may stand between a figure and its points word (`2.5 percent points`).
pub(super) const PERCENT: &[&str] = &["%", "percent", "per cent", "pct", "เปอร์เซ็นต์", "เปอร์เซนต์"];

/// How far after the figure the suffix is looked for.
pub(in crate::evidence::verify) const WINDOW: usize = 48;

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
pub(in crate::evidence::verify) fn suffix(text: &[char], from: usize) -> Option<(Per, usize)> {
    // The window bounds where the word may start; the boundary after it is read in the whole text.
    let limit = (from + WINDOW).min(text.len());
    let mut at = skip_gap(&text[..limit], from);
    if let Some(word) = PERCENT.iter().find(|w| starts_with(text, at, w)) {
        at = skip_gap(&text[..limit.max(at)], at + word.chars().count());
    }
    let (word, dimension) = WORDS.iter().find(|(w, _)| starts_with(text, at, w))?;
    let end = at + word.chars().count();
    // A word of letters ends at a non-letter: `pointsman` and `ppm` are no unit.
    // A Thai word ends before the next Thai letter too (`จุดหมาย` is no points word).
    let thai = !word.is_ascii();
    let letter = |c: &char| {
        if thai {
            ('\u{0e01}'..='\u{0e4e}').contains(c)
        } else {
            c.is_alphanumeric()
        }
    };
    // A hyphen and a letter go on with the word too (`point-of-sale`).
    let compound = text.get(end) == Some(&'-') && text.get(end + 1).is_some_and(letter);
    let ends = text.get(end).is_none_or(|c| !letter(c));
    (ends && !compound).then_some((*dimension, end))
}

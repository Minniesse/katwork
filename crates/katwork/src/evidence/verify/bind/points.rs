//! The points or basis-points word after a figure (`5 pp`, `2.5%-pts`, `25 bps`, `2.5 จุด`),
//! read by one recognizer for the binding (the figure's reach) and the comparison (what it
//! counts). A word counts only when it is complete: `pointsman` and `ppm` are no unit. The
//! cell's two witnesses (its display and its format's literal) are read here too.
use serde_json::{Value, json};

use super::steps;
use crate::docs::{CellFacts, numfmt};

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
const WORDS: &[(&str, Per)] = &[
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
pub(in crate::evidence::verify) fn suffix(text: &[char], from: usize) -> Option<(Per, usize)> {
    let limit = (from + WINDOW).min(text.len());
    let text = &text[..limit];
    let mut at = skip_gap(text, from);
    if let Some(word) = PERCENT.iter().find(|w| starts_with(text, at, w)) {
        at = skip_gap(text, at + word.chars().count());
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
    text.get(end)
        .is_none_or(|c| !letter(c))
        .then_some((*dimension, end))
}

/// What follows the figure ending at `end`: a percent sign or word, then a `-` or spaces, may
/// stand between it and the word (`2.5%-pts`, `2.5 percent points`).
pub(in crate::evidence::verify) fn per_after(text: &[char], end: usize) -> Per {
    steps(WINDOW);
    suffix(text, end).map_or(Per::Unit, |(per, _)| per)
}

/// What a number cell counts, from its two witnesses: the text it displays after the number and
/// the literal its active format section shows after it. A missing witness says nothing; one
/// that names points or basis points decides, and two that name different ones conflict.
pub(in crate::evidence::verify) fn cell_per(cell: Option<&CellFacts>) -> Result<Per, Value> {
    let Some(cell) = cell else {
        return Ok(Per::Unit);
    };
    let display = cell.displayed.as_deref().map(|shown| {
        let chars: Vec<char> = shown.chars().collect();
        let digits = |c: &char| c.is_ascii_digit() || matches!(c, '.' | ',');
        let start = chars.iter().position(char::is_ascii_digit).unwrap_or(0);
        let run = chars[start..].iter().take_while(|c| digits(c)).count();
        let end = start
            + chars[start..start + run]
                .iter()
                .rposition(char::is_ascii_digit)
                .map_or(0, |at| at + 1);
        // A closing bracket of an accounting negative (`(2.5) pp`) is no unit.
        let closing = chars[end..]
            .iter()
            .take_while(|c| matches!(c, ')' | ']'))
            .count();
        per_after(&chars, end + closing)
    });
    let layout = cell.cached.as_deref().zip(cell.number_format.as_deref());
    let format = layout
        .and_then(|(cached, format)| numfmt::suffix(cached, format))
        .map(|suffix| {
            let chars: Vec<char> = suffix.trim_start_matches([')', ']']).chars().collect();
            per_after(&chars, 0)
        });
    // A layout KatWork cannot read, with a literal that could state the unit, is no scalar: the
    // unit stays unresolved unless the display already names points or basis points.
    let unreadable = format.is_none() && layout.is_some_and(|(_, f)| numfmt::has_literal(f));
    if unreadable && display.unwrap_or(Per::Unit) == Per::Unit {
        return Err(json!({"reason": "cell_format_unreadable"}));
    }
    match (display.unwrap_or(Per::Unit), format.unwrap_or(Per::Unit)) {
        (a, b) if a == b => Ok(a),
        (Per::Unit, b) => Ok(b),
        (a, Per::Unit) => Ok(a),
        (a, b) => {
            Err(json!({"reason": "cell_per_conflict", "display": a.name(), "format": b.name()}))
        }
    }
}

//! The sign of a figure, bound once from the whole run of sign characters and gaps before it
//! (`+50%`, `− 50%`, `-  50%`, `－50%`, `− + 50%`). A gap is what `katwork_thai::is_gap` says.
//! One recognised sign across gaps is that sign; more than one, or a sign the scanner already
//! took into the value, is a conflict the caller holds.
use katwork_thai::is_gap;

/// A sign the text states before a figure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::evidence::verify) enum Sign {
    Plus,
    /// A minus sign (`−`, `－`): never a dash.
    Minus,
    /// A hyphen or a dash (`-`, `–`, `‒`, `﹣`): a minus or a separator.
    Dash,
}

fn read(c: char) -> Option<Sign> {
    match c {
        '+' | '\u{ff0b}' | '\u{2795}' | '\u{fe62}' => Some(Sign::Plus),
        '\u{2212}' | '\u{ff0d}' | '\u{2796}' | '\u{2d7}' => Some(Sign::Minus),
        '-' | '\u{2013}' | '\u{2012}' | '\u{2010}' | '\u{2011}' | '\u{fe63}' => Some(Sign::Dash),
        _ => None,
    }
}

/// The sign characters right before `start`, across gaps: how many, and the nearest one.
pub(in crate::evidence::verify) fn run(text: &[char], start: usize) -> (usize, Option<Sign>) {
    let mut found = (0, None);
    for c in text.get(..start).unwrap_or_default().iter().rev() {
        match read(*c) {
            Some(sign) => found = (found.0 + 1, found.1.or(Some(sign))),
            None if is_gap(*c) => {}
            None => break,
        }
    }
    found
}

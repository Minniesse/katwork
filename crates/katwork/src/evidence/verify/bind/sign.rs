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

/// What the run of signs before a figure makes of it, against how the scanner read the figure.
pub(in crate::evidence::verify) struct Bound {
    /// The nearest sign of the run.
    pub sign: Option<Sign>,
    /// A lone minus the scanner did not read: the value turns.
    pub flip: bool,
    /// A minus and accounting brackets (`−(1,254)`): no label reads its sign.
    pub doubly_negative: bool,
    /// More than one sign, or a sign against the one the scanner read: no direction to trust.
    pub held: bool,
}

/// The sign characters right before `start`, across gaps, bound once: `read_negative` says the
/// scanner made the value negative (a joined minus, brackets, a sign word), `paren` that
/// brackets did.
pub(in crate::evidence::verify) fn bind(
    text: &[char],
    start: usize,
    (read_negative, paren): (bool, bool),
) -> Bound {
    let (mut count, mut sign) = (0, None);
    for c in text.get(..start).unwrap_or_default().iter().rev() {
        match read(*c) {
            Some(s) => (count, sign) = (count + 1, sign.or(Some(s))),
            None if is_gap(*c) => {}
            None => break,
        }
    }
    let doubly_negative = paren && matches!(sign, Some(Sign::Minus | Sign::Dash));
    Bound {
        sign,
        flip: count == 1 && sign == Some(Sign::Minus) && !read_negative,
        doubly_negative,
        held: count > 1 || (count == 1 && read_negative && !doubly_negative),
    }
}

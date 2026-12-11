//! The explicit sign written before a figure (`+50%`, `− 50%`, `- 50%`, `－50%`), read with
//! the same whitespace rule for plus and minus: the nearest character that is no white space.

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

/// White space, and the characters that show nothing (Unicode's default-ignorable code points
/// as `katwork-thai`'s normaliser deletes them, less the Hangul fillers, which make the figure a
/// code: zero-width and bidi marks, the soft hyphen, variation selectors, tags).
fn gap(c: char) -> bool {
    c.is_whitespace()
        || matches!(
            c,
            '\u{ad}'
                | '\u{34f}'
                | '\u{17b4}'..='\u{17b5}'
                | '\u{61c}'
                | '\u{180b}'..='\u{180f}'
                | '\u{200b}'..='\u{200f}'
                | '\u{202a}'..='\u{202e}'
                | '\u{2060}'..='\u{206f}'
                | '\u{fe00}'..='\u{fe0f}'
                | '\u{feff}'
                | '\u{fff0}'..='\u{fffb}'
                | '\u{1bca0}'..='\u{1bca3}'
                | '\u{1d173}'..='\u{1d17a}'
                | '\u{e0000}'..='\u{e0fff}'
        )
}

/// The sign right before `start`, past any gap.
pub(in crate::evidence::verify) fn before(text: &[char], start: usize) -> Option<Sign> {
    text.get(..start)?
        .iter()
        .rev()
        .find(|c| !gap(**c))
        .and_then(|c| read(*c))
}

/// Whether a minus sign or a dash stands right before `start`, with no gap.
pub(in crate::evidence::verify) fn negative_adjacent(text: &[char], start: usize) -> bool {
    start
        .checked_sub(1)
        .and_then(|before| text.get(before))
        .is_some_and(|c| matches!(read(*c), Some(Sign::Minus | Sign::Dash)))
}

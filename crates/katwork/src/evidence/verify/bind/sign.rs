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
        '+' | '\u{ff0b}' | '\u{2795}' | '\u{fe62}' | '\u{207a}' | '\u{208a}' | '\u{fb29}' => {
            Some(Sign::Plus)
        }
        '\u{2212}' | '\u{ff0d}' | '\u{2796}' | '\u{2d7}' | '\u{207b}' | '\u{208b}' | '\u{2052}'
        | '\u{b1}' | '\u{2213}' => Some(Sign::Minus),
        '-' | '\u{2013}' | '\u{2012}' | '\u{2010}' | '\u{2011}' | '\u{fe63}' | '\u{2014}'
        | '\u{2015}' | '\u{2043}' | '\u{1806}' | '\u{2e3a}' | '\u{fe58}' => Some(Sign::Dash),
        _ => None,
    }
}

/// What the signs around a figure make of it, against how the scanner read the figure.
pub(in crate::evidence::verify) struct Bound {
    /// The nearest sign of the run.
    pub sign: Option<Sign>,
    /// A lone minus the scanner did not read: the value turns.
    pub flip: bool,
    /// More than one sign, a sign against the scanner's, a sign apart from the figure by
    /// anything but a gap, or a sign after the figure: no direction to trust.
    pub held: bool,
    /// A dash that may be a minus or a separator: a source figure it precedes stays ambiguous,
    /// a claim's direction words are read as before.
    pub loose_dash: bool,
}

/// A plus-minus sign states both signs.
fn weight(c: char) -> usize {
    if matches!(c, '\u{b1}' | '\u{2213}') {
        2
    } else {
        1
    }
}

/// The signs of the figure that stands in `text[start..end]`, bound once: the run of signs and
/// gaps before it, and a minus right after it. `read_negative` says the scanner made the value
/// negative (a joined minus, brackets, a sign word), which a sign of the run states twice.
pub(in crate::evidence::verify) fn bind(
    text: &[char],
    (start, end): (usize, usize),
    read_negative: bool,
) -> Bound {
    let (mut count, mut sign, mut at) = (0, None, start);
    let before = text.get(..start).unwrap_or_default();
    let stop = loop {
        let Some(&c) = at.checked_sub(1).and_then(|i| before.get(i)) else {
            break None;
        };
        match read(c) {
            Some(s) => (count, sign) = (count + weight(c), sign.or(Some(s))),
            None if is_gap(c) => {}
            None => break Some(c),
        }
        at -= 1;
    };
    // A sign, then up to three marks that are no gap (`−~50`, `−€50`, `−“50”`), then the figure.
    let apart = count == 0 && stop.is_some() && {
        let marks = before[..at]
            .iter()
            .rev()
            .take(3)
            .take_while(|c| !c.is_alphanumeric() && read(**c).is_none() && !is_gap(**c))
            .count();
        let signed = |c: &&char| read(**c).is_some();
        before[..at - marks]
            .iter()
            .rev()
            .find(|c| !is_gap(**c))
            .is_some_and(|c| signed(&c))
    };
    // A dash after a figure is a range or a subtraction; any other dash may be a minus.
    let loose_dash = count == 1
        && sign == Some(Sign::Dash)
        && !stop.is_some_and(|c| c.is_numeric() || matches!(c, '%' | ')'));
    let after = text.get(end).is_some_and(|c| read(*c) == Some(Sign::Minus))
        && !text.get(end + 1).is_some_and(|c| c.is_numeric());
    Bound {
        sign,
        flip: count == 1 && sign == Some(Sign::Minus) && !read_negative,
        held: count > 1 || (count == 1 && read_negative) || apart || after,
        loose_dash,
    }
}

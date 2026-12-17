//! The sign of a figure, bound once from the whole run of sign characters and gaps before it
//! (`+50%`, `− 50%`, `-  50%`, `－50%`, `− + 50%`). A gap is what `katwork_thai::is_gap` says.
//! One recognised sign across gaps is that sign; more than one, or a sign the scanner already
//! took into the value, is a conflict the caller holds.
use katwork_thai::is_gap;

use super::{UNIT_WORDS, lexicon};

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
        '+' | '\u{ff0b}' | '\u{2795}' | '\u{fe62}' | '\u{207a}' | '\u{208a}' | '\u{fb29}'
        | '\u{2d6}' => Some(Sign::Plus),
        '\u{2212}' | '\u{ff0d}' | '\u{2796}' | '\u{2d7}' | '\u{207b}' | '\u{208b}' | '\u{2052}'
        | '\u{b1}' | '\u{2213}' | '\u{2a2a}' | '\u{2238}' | '\u{2a29}' | '\u{2a2c}' => {
            Some(Sign::Minus)
        }
        '-' | '\u{2013}' | '\u{2012}' | '\u{2010}' | '\u{2011}' | '\u{fe63}' | '\u{2014}'
        | '\u{2015}' | '\u{2043}' | '\u{1806}' | '\u{2e3a}' | '\u{fe58}' => Some(Sign::Dash),
        _ => None,
    }
}

/// Whether `c` is a sign character.
pub(in crate::evidence::verify) fn is_sign(c: char) -> bool {
    read(c).is_some()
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

/// Em dashes and bars: a label's separator, never a minus.
fn long_dash(c: char) -> bool {
    matches!(
        c,
        '\u{2014}' | '\u{2015}' | '\u{2043}' | '\u{1806}' | '\u{2e3a}' | '\u{fe58}'
    )
}

/// Words that state a sign: a figure after one has no sign the scanner resolved.
pub(super) const SIGN_WORDS: [&str; 3] = ["minus", "negative", "\u{e25}\u{e1a}"];

/// Text that may stand between a sign and its figure or after the figure: no digit, no sign,
/// no clause end (`.`, `;`, `,`, `:`).
fn between(c: char) -> bool {
    !c.is_numeric() && read(c).is_none() && !matches!(c, '.' | ';' | ',' | ':')
}

/// Whether a sign stands before `before`'s end across up to three marks and one unit word; a
/// dash counts only when it leads a unit word or the figure already has a sign (`signed`).
fn signed_beyond(before: &[char], signed: bool) -> bool {
    let (mut k, mut marks, mut unit) = (before.len(), 3, true);
    loop {
        while k > 0 && is_gap(before[k - 1]) {
            k -= 1;
        }
        let Some(&c) = k.checked_sub(1).and_then(|i| before.get(i)) else {
            return false;
        };
        if let Some(sign) = read(c) {
            // A dash is a minus only when it leads a unit word (`-USD 50`).
            return sign != Sign::Dash || !unit || signed;
        }
        if !c.is_alphanumeric() && marks > 0 {
            if !lexicon::mark_read(before, k - 1) {
                return true;
            }
            (marks, k) = (marks - 1, k - 1);
        } else if c.is_alphabetic() && unit {
            let run = before[..k]
                .iter()
                .rev()
                .take_while(|c| c.is_alphabetic())
                .count();
            let word: String = before[k - run..k].iter().collect::<String>().to_lowercase();
            if !UNIT_WORDS.iter().any(|(w, _, _)| w.to_lowercase() == word) {
                return false;
            }
            (unit, k) = (false, k - run);
        } else {
            return false;
        }
    }
}

/// Whether the word before `before`'s end, across gaps, is a sign word (a Thai word may end a
/// longer run of letters).
fn sign_word(before: &[char]) -> bool {
    let end = before
        .iter()
        .rposition(|c| !is_gap(*c))
        .map_or(0, |i| i + 1);
    let run = before[..end]
        .iter()
        .rev()
        .take_while(|c| c.is_alphabetic())
        .count();
    let word: String = before[end - run..end]
        .iter()
        .collect::<String>()
        .to_lowercase();
    SIGN_WORDS
        .iter()
        .any(|w| word == *w || (!w.is_ascii() && word.ends_with(w)))
}

/// Whether a true minus or a mark no rule classifies stands among the last words and marks before
/// `before`'s end (`sales − about 50`), up to a digit or a clause end.
fn marked_before(before: &[char]) -> bool {
    let (mut k, mut chars) = (before.len(), 0);
    while k > 0 {
        let c = before[k - 1];
        k -= 1;
        if is_gap(c) {
            continue;
        }
        if c.is_numeric() || matches!(c, '.' | ';' | ',' | ':') {
            return false;
        }
        if read(c) == Some(Sign::Minus) || !lexicon::mark_read(before, k) {
            return true;
        }
        chars += 1;
        // The scan ends before a boundary: what lies beyond is unread.
        if chars == MAX_STRETCH {
            return true;
        }
    }
    false
}

/// The most code points of text a sign reaches across (a currency word, a mark, a unit of several
/// words), before or after a figure; a scan that has not reached a boundary by then holds.
const MAX_STRETCH: usize = 64;

/// The signs of the figure that stands in `text[start..end]`, bound once: the run of signs and
/// gaps before it, a sign across a word or mark before it, and a minus after it (past its unit).
/// `read_negative` says the scanner made the value negative (a joined minus, brackets, a sign
/// word), which a sign of the run states twice. A sign right after another figure
/// (`1,250 − 300`) is an operator, not a sign.
pub(in crate::evidence::verify) fn bind(
    text: &[char],
    (start, end): (usize, usize),
    read_negative: bool,
) -> Bound {
    let (mut count, mut sign, mut nearest, mut at) = (0, None, None, start);
    let before = text.get(..start).unwrap_or_default();
    let stop = loop {
        let Some(&c) = at.checked_sub(1).and_then(|i| before.get(i)) else {
            break None;
        };
        match read(c) {
            Some(s) => {
                (count, sign) = (count + weight(c), sign.or(Some(s)));
                nearest = nearest.or(Some(c));
            }
            None if is_gap(c) => {}
            None => break Some(c),
        }
        at -= 1;
    };
    // A whole figure before the run (`1,250 − 300`), not a period code that ends in a digit (`Q3`).
    let token_has_letter = before[..at]
        .iter()
        .rev()
        .take_while(|c| !is_gap(**c))
        .any(|c| c.is_alphabetic());
    let after_figure = stop.is_some_and(|c| c.is_numeric() || c == '%') && !token_has_letter;
    let operator = count > 0 && after_figure;
    // A sign word the scanner did not read stands before the figure (a mark no rule classifies is
    // found by `marked_before`).
    let unresolved = !read_negative && sign_word(&before[..at]);
    // A sign, then marks or a unit word that are no gap (`−~50`, `−€50`, `−USD 50`), then the figure.
    let apart =
        stop.is_some() && (signed_beyond(&before[..at], count > 0) || marked_before(&before[..at]));
    // A minus after the figure and its unit (`50 baht −`), or a dash against it (`1,250.00-`).
    let rest = text.get(end..).unwrap_or_default();
    // The whole gap run is skipped, then at most MAX_STRETCH code points; a mark no rule
    // classifies in that stretch leaves the sign unresolved.
    let (mut chars, mut skipped, mut mark) = (0, 0, false);
    while let Some(&c) = rest.get(skipped) {
        if is_gap(c) {
            skipped += 1;
            continue;
        }
        if !between(c) {
            break;
        }
        // The scan ends before a boundary (a figure, a sign, a clause end, the text's end): what
        // lies beyond is unread, so the sign is unresolved.
        if chars == MAX_STRETCH {
            mark = true;
            break;
        }
        mark |= !lexicon::mark_read(text, end + skipped);
        (chars, skipped) = (chars + 1, skipped + 1);
    }
    let trailing = rest.get(skipped).copied();
    let after = trailing.is_some_and(|c| {
        let next = rest[skipped + 1..].iter().find(|c| !is_gap(**c));
        let ends = !next.is_some_and(|n| n.is_numeric());
        match read(c) {
            Some(Sign::Minus) => ends,
            Some(Sign::Dash) => !next.is_some_and(|n| n.is_alphanumeric()),
            _ => false,
        }
    });
    // A long dash set apart is a label's separator; joined to the figure it may be a minus.
    let joined = before.last().is_some_and(|c| read(*c).is_some());
    let loose_dash = count == 1
        && sign == Some(Sign::Dash)
        && !after_figure
        && (joined || !nearest.is_some_and(long_dash));
    Bound {
        sign: if operator { None } else { sign },
        flip: count == 1 && sign == Some(Sign::Minus) && !read_negative && !operator,
        held: unresolved
            || mark
            || count > 1
            || (count == 1 && read_negative && !operator)
            || apart
            || after,
        loose_dash,
    }
}

//! The closed vocabulary of the scope walk (round 6 of #361): every word the verifier reads
//! without the claim stating it, and the Thai pieces a Thai run may be cut into.
use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

use katwork_thai::is_gap;

use super::{points, sign, step};
use crate::evidence::verify::subject::{STOP_WORDS, THAI_PREFIXES, UNIT_WORDS, is_thai};

/// Scale words a unit text may state that `find_numbers` does not read after `1` ("in
/// thousands", "(Millions of Baht)", "THB thousands", "Unit: millions"), and the Thai scales.
pub(in crate::evidence::verify) const SCALE_WORDS: &[&str] = &[
    "thousand",
    "thousands",
    "million",
    "millions",
    "billion",
    "billions",
    "mn",
    "bn",
    "000",
];

/// The words that make a sign-only difference a matter of wording ("a loss of 1,250" against
/// "(1,250)"), not a contradiction.
pub(in crate::evidence::verify) const SIGN_WORDS: &[&str] = &[
    "ขาดทุน",
    "ติดลบ",
    "ลบ",
    "ลดลง",
    "loss",
    "losses",
    "deficit",
    "negative",
    "decrease",
    "decline",
];

/// Lead words of a unit text, and the Thai scales the scanner reads.
const UNIT_TEXT: &[&str] = &["unit", "units", "หน่วย", "ล้าน", "พันล้าน"];

/// The single words the closed vocabulary reads in any script but Thai, lower case.
pub(super) fn vocabulary() -> &'static HashSet<String> {
    static WORDS: OnceLock<HashSet<String>> = OnceLock::new();
    WORDS.get_or_init(|| {
        let mut set = HashSet::new();
        for w in lists() {
            if !w.contains(' ') && !w.chars().any(is_thai) {
                set.insert(w.to_lowercase());
            }
        }
        set
    })
}

/// Every word of every list this module reads, in the order of its sources.
pub(in crate::evidence::verify) fn lists() -> Vec<&'static str> {
    let mut all: Vec<&'static str> = Vec::new();
    all.extend(STOP_WORDS);
    all.extend(UNIT_WORDS.iter().map(|(w, _, _)| *w));
    all.extend(points::WORDS.iter().map(|(w, _)| *w));
    all.extend(points::PERCENT);
    all.extend(UNIT_TEXT);
    all.extend(SCALE_WORDS);
    all.extend(SIGN_WORDS);
    all.extend(sign::SIGN_WORDS);
    all
}

/// Opening and closing brackets.
pub(super) const OPEN: &[char] = &['(', '[', '\u{ff08}'];
pub(super) const CLOSE: &[char] = &[')', ']', '\u{ff09}'];

/// Clause and figure punctuation, the coordinator `&`, and `%`.
const MARKS: &[char] = &['.', ',', ';', ':', '/', '&', '%'];

pub(super) fn bracket(c: char) -> bool {
    OPEN.contains(&c) || CLOSE.contains(&c)
}

/// Whether the mark at `text[i]` is in the allowed set (a letter, a digit, a gap, a sign
/// character, clause or figure punctuation, a bracket, a coordinator, `%`, an accent on its own
/// letter, an apostrophe inside a word, or a multiplication or division sign between two
/// figures). Anything else is read by no rule.
pub(in crate::evidence::verify) fn mark_read(text: &[char], i: usize) -> bool {
    let c = text[i];
    let figure = |c: Option<&char>| c.is_some_and(|c| c.is_numeric() || *c == '%');
    let letter = |c: Option<&char>| c.is_some_and(|c| c.is_alphabetic());
    c.is_alphanumeric()
        || is_thai(c)
        || is_gap(c)
        || sign::is_sign(c)
        || bracket(c)
        || MARKS.contains(&c)
        || match c {
            '\'' | '\u{2019}' => {
                letter(i.checked_sub(1).and_then(|p| text.get(p))) && letter(text.get(i + 1))
            }
            '\u{300}'..='\u{36f}' => i > 0 && text[i - 1].is_alphabetic(),
            '\u{d7}' | '\u{f7}' => {
                figure(text[..i].iter().rev().find(|c| !is_gap(**c)))
                    && figure(text[i + 1..].iter().find(|c| !is_gap(**c)))
            }
            _ => false,
        }
}

type Pieces = (HashMap<char, Vec<Vec<char>>>, Vec<Vec<char>>);

/// The Thai pieces a run is cut into, by their first code point, and the Thai prefixes.
fn thai_pieces() -> &'static Pieces {
    static PIECES: OnceLock<Pieces> = OnceLock::new();
    PIECES.get_or_init(|| {
        let mut by_first: HashMap<char, Vec<Vec<char>>> = HashMap::new();
        for w in lists().into_iter().filter(|w| w.chars().all(is_thai)) {
            let chars: Vec<char> = w.chars().collect();
            by_first.entry(chars[0]).or_default().push(chars);
        }
        let prefixes = THAI_PREFIXES.iter().map(|w| w.chars().collect()).collect();
        (by_first, prefixes)
    })
}

/// Whether a Thai cluster (the runs joined across gaps or brackets, written together) is an
/// exact concatenation of read pieces: the closed Thai vocabulary, a claim run (`claim`), a
/// piece `extra` the claim adds (a sign pair's other word, an order word), or a prefix at the
/// start of a run (`starts`). The split is a dynamic program, `steps` counts its work.
pub(in crate::evidence::verify) fn thai_reads(
    cluster: &[char],
    starts: &[bool],
    claim: &[Vec<char>],
    extra: &[Vec<char>],
) -> bool {
    let (vocab, prefixes) = thai_pieces();
    let len = cluster.len();
    let mut reach = vec![false; len + 1];
    reach[0] = true;
    for i in 0..len {
        if !reach[i] {
            continue;
        }
        let mut try_piece = |piece: &[char]| {
            step();
            if cluster[i..].starts_with(piece) {
                reach[i + piece.len()] = true;
            }
        };
        for piece in vocab.get(&cluster[i]).into_iter().flatten() {
            try_piece(piece);
        }
        for piece in claim.iter().chain(extra).filter(|p| p[0] == cluster[i]) {
            try_piece(piece);
        }
        if starts[i] {
            for piece in prefixes {
                try_piece(piece);
            }
        }
    }
    reach[len]
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use katwork_thai::is_gap;

    use super::super::sign;
    use crate::evidence::verify::subject::{THAI_PREFIXES, is_thai};

    /// The sorted union of every list the scope walk reads, written out. A word added to or
    /// removed from a list changes what the verifier reads without the claim stating it: it is a
    /// product decision, so this list changes in the same commit, with its reason.
    const CLOSED: &[&str] = &[
        "%",
        "000",
        "THB",
        "USD",
        "a",
        "an",
        "and",
        "are",
        "as",
        "at",
        "baht",
        "basis point",
        "basis points",
        "be",
        "billion",
        "billions",
        "bn",
        "bp",
        "bps",
        "by",
        "decline",
        "decrease",
        "deficit",
        "for",
        "in",
        "is",
        "its",
        "loss",
        "losses",
        "million",
        "millions",
        "minus",
        "mn",
        "negative",
        "of",
        "on",
        "or",
        "pct",
        "per cent",
        "percent",
        "percentage point",
        "percentage points",
        "point",
        "points",
        "pp",
        "ppt",
        "pt",
        "pts",
        "the",
        "their",
        "thousand",
        "thousands",
        "to",
        "unit",
        "units",
        "was",
        "were",
        "with",
        "กับ",
        "ของ",
        "ขาดทุน",
        "คือ",
        "จาก",
        "จำนวน",
        "จุด",
        "จุดร้อยละ",
        "จุดเปอร์เซนต์",
        "จุดเปอร์เซ็นต์",
        "ซึ่ง",
        "ติดลบ",
        "ที่",
        "นั้น",
        "นี้",
        "บาท",
        "บาทถ้วน",
        "พันล้าน",
        "มี",
        "ร้อยละ",
        "ลดลง",
        "ลบ",
        "ล้าน",
        "ว่า",
        "หน่วย",
        "หรือ",
        "เปอร์เซนต์",
        "เปอร์เซ็นต์",
        "เป็น",
        "แก่",
        "และ",
        "แห่ง",
        "โดย",
        "ใน",
        "ได้",
    ];

    /// The sign pairs, written out (`bind::SIGN_PAIRS`): a pair added makes the verifier read a
    /// word without the claim stating it.
    const PAIRS: &[(&str, &str)] = &[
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

    /// The Thai prefixes a source run may start with, written out.
    const PREFIXES: &[&str] = &["บริษัทมี", "มี", "ของ", "จาก", "สำหรับ", "โดย", "ซึ่ง", "ไม่"];

    /// The words that order the two operands of a change, written out.
    const ORDER: &[&str] = &[
        "now",
        "base",
        "current",
        "previous",
        "prior",
        "before",
        "after",
        "new",
        "old",
        "latest",
        "earlier",
        "later",
        "initial",
        "final",
        "opening",
        "closing",
        "start",
        "end",
        "beginning",
        "present",
        "past",
        "baseline",
        "ปัจจุบัน",
        "ก่อน",
        "หลัง",
        "เดิม",
        "ใหม่",
    ];

    #[test]
    fn vocabulary_is_closed() {
        let mut all: Vec<&str> = super::lists();
        all.sort_unstable();
        all.dedup();
        assert_eq!(all, CLOSED);
        assert_eq!(super::super::SIGN_PAIRS, PAIRS);
        assert_eq!(THAI_PREFIXES, PREFIXES);
        assert_eq!(crate::evidence::verify::subject::ORDER_WORDS, ORDER);
        // The mark set, by enumeration: a change to `mark_read` changes this set.
        let mut marks: BTreeSet<char> = BTreeSet::new();
        for c in (0..=0x2ffff).filter_map(char::from_u32) {
            if !c.is_alphanumeric() && !is_thai(c) && !is_gap(c) && !sign::is_sign(c) {
                if super::mark_read(&['a', c, 'a'], 1) || super::mark_read(&['1', c, '1'], 1) {
                    marks.insert(c);
                }
            }
        }
        let mut want: BTreeSet<char> = BTreeSet::new();
        want.extend(super::MARKS);
        want.extend(super::OPEN);
        want.extend(super::CLOSE);
        want.extend(['\'', '\u{2019}', '\u{d7}', '\u{f7}']);
        want.extend(('\u{300}'..='\u{36f}').filter(|c| !c.is_alphanumeric() && !is_gap(*c)));
        assert_eq!(marks, want);
    }
}

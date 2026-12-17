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

/// Lead words of a unit text.
const UNIT_TEXT: &[&str] = &["unit", "units", "หน่วย"];

/// The Thai scales the scanner reads after a figure.
const THAI_SCALES: &[&str] = &["ล้าน", "พันล้าน"];

/// Stop words that make a plan or modal phrase (`revenue is to be 50`): dropped from a claim,
/// never read in a source (founder ruling 2026-12-17).
pub(in crate::evidence::verify) const PLAN_WORDS: &[&str] = &["to", "be"];

/// Where a word or mark stands, which decides the lists that read it (founder ruling
/// 2026-12-17).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::evidence::verify) enum Place {
    /// Anywhere in a figure's scope: function words only.
    Scope,
    /// The unit field whose unit this figure takes, at scale 0: function words, unit words, `%`.
    Unit,
    /// The unit field whose scale (above 0) this figure takes: the `Unit` words and scale words.
    Scaled,
}

/// Words read anywhere in a figure's scope.
pub(in crate::evidence::verify) fn anywhere_lists() -> Vec<&'static str> {
    let mut all: Vec<&'static str> = Vec::new();
    all.extend(STOP_WORDS.iter().filter(|w| !PLAN_WORDS.contains(w)));
    all
}

/// Unit, currency, points, percent and unit-text words: read in the unit field (`Unit`,
/// `Scaled`).
pub(in crate::evidence::verify) fn unit_lists() -> Vec<&'static str> {
    let mut all: Vec<&'static str> = Vec::new();
    all.extend(UNIT_WORDS.iter().map(|(w, _, _)| *w));
    all.extend(points::WORDS.iter().map(|(w, _)| *w));
    all.extend(points::PERCENT);
    all.extend(UNIT_TEXT);
    all
}

/// Scale words: read in the unit field only at `Scaled`.
pub(in crate::evidence::verify) fn scale_lists() -> Vec<&'static str> {
    let mut all: Vec<&'static str> = Vec::new();
    all.extend(SCALE_WORDS);
    all.extend(THAI_SCALES);
    all
}

/// The single words of a list in any script but Thai, lower case.
fn latin(words: Vec<&'static str>) -> HashSet<String> {
    words
        .into_iter()
        .filter(|w| !w.contains(' ') && !w.chars().any(is_thai))
        .map(str::to_lowercase)
        .collect()
}

/// Whether a Latin word (lower case, as `runs` writes it) is read at `place`.
pub(super) fn reads(word: &str, place: Place) -> bool {
    static SETS: OnceLock<[HashSet<String>; 3]> = OnceLock::new();
    let [anywhere, unit, scale] = SETS.get_or_init(|| {
        [
            latin(anywhere_lists()),
            latin(unit_lists()),
            latin(scale_lists()),
        ]
    });
    anywhere.contains(word)
        || (place != Place::Scope && unit.contains(word))
        || (place == Place::Scaled && scale.contains(word))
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

/// Whether a run is a function word: in `anywhere_lists()` (Latin compared lower case, Thai as
/// the whole run).
pub(super) fn function_word(word: &str) -> bool {
    static THAI: OnceLock<HashSet<&'static str>> = OnceLock::new();
    reads(word, Place::Scope)
        || THAI
            .get_or_init(|| {
                anywhere_lists()
                    .into_iter()
                    .filter(|w| w.chars().any(is_thai))
                    .collect()
            })
            .contains(word)
}

type Map = HashMap<char, Vec<Vec<char>>>;

/// The Thai pieces of each list, by their first code point, and the Thai prefixes.
struct Pieces {
    anywhere: Map,
    unit: Map,
    scale: Map,
    prefixes: Vec<Vec<char>>,
}

fn thai_pieces() -> &'static Pieces {
    static PIECES: OnceLock<Pieces> = OnceLock::new();
    PIECES.get_or_init(|| {
        let map = |words: Vec<&'static str>| {
            let mut by_first: Map = HashMap::new();
            for w in words.into_iter().filter(|w| w.chars().all(is_thai)) {
                let chars: Vec<char> = w.chars().collect();
                by_first.entry(chars[0]).or_default().push(chars);
            }
            by_first
        };
        Pieces {
            anywhere: map(anywhere_lists()),
            unit: map(unit_lists()),
            scale: map(scale_lists()),
            prefixes: THAI_PREFIXES.iter().map(|w| w.chars().collect()).collect(),
        }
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
    place: Place,
) -> bool {
    let pieces = thai_pieces();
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
        let maps = [
            Some(&pieces.anywhere),
            (place != Place::Scope).then_some(&pieces.unit),
            (place == Place::Scaled).then_some(&pieces.scale),
        ];
        for map in maps.into_iter().flatten() {
            for piece in map.get(&cluster[i]).into_iter().flatten() {
                try_piece(piece);
            }
        }
        for piece in claim.iter().chain(extra).filter(|p| p[0] == cluster[i]) {
            try_piece(piece);
        }
        if starts[i] {
            for piece in &pieces.prefixes {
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

    /// The sorted words read anywhere in a figure's scope, written out. A word added to or removed from a list changes what the verifier reads without the claim stating it: it is a product decision, so this list changes in the same commit, with its reason.
    const ANYWHERE: &[&str] = &[
        "a",
        "an",
        "and",
        "are",
        "as",
        "at",
        "by",
        "for",
        "in",
        "is",
        "its",
        "of",
        "on",
        "or",
        "the",
        "their",
        "was",
        "were",
        "with",
        "กับ",
        "ของ",
        "คือ",
        "จาก",
        "จำนวน",
        "ซึ่ง",
        "ที่",
        "นั้น",
        "นี้",
        "มี",
        "ว่า",
        "หรือ",
        "เป็น",
        "แก่",
        "และ",
        "แห่ง",
        "โดย",
        "ใน",
        "ได้",
    ];

    /// The sorted words read in the unit field applied to a figure, written out.
    const UNIT: &[&str] = &[
        "%",
        "THB",
        "USD",
        "baht",
        "basis point",
        "basis points",
        "bp",
        "bps",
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
        "unit",
        "units",
        "จุด",
        "จุดร้อยละ",
        "จุดเปอร์เซนต์",
        "จุดเปอร์เซ็นต์",
        "บาท",
        "บาทถ้วน",
        "ร้อยละ",
        "หน่วย",
        "เปอร์เซนต์",
        "เปอร์เซ็นต์",
    ];

    /// The sorted scale words, read in the unit field only when it applies a scale, written out.
    const SCALE: &[&str] = &[
        "000",
        "billion",
        "billions",
        "bn",
        "million",
        "millions",
        "mn",
        "thousand",
        "thousands",
        "พันล้าน",
        "ล้าน",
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
        let sorted = |mut all: Vec<&'static str>| {
            all.sort_unstable();
            all.dedup();
            all
        };
        assert_eq!(sorted(super::anywhere_lists()), ANYWHERE);
        assert_eq!(sorted(super::unit_lists()), UNIT);
        assert_eq!(sorted(super::scale_lists()), SCALE);
        assert_eq!(super::super::SIGN_PAIRS, PAIRS);
        assert_eq!(THAI_PREFIXES, PREFIXES);
        assert_eq!(crate::evidence::verify::subject::ORDER_WORDS, ORDER);
        // The mark set, by enumeration: a change to `mark_read` changes this set.
        let mut marks: BTreeSet<char> = BTreeSet::new();
        for c in (0..=0x2ffff).filter_map(char::from_u32) {
            if !c.is_alphanumeric()
                && !is_thai(c)
                && !is_gap(c)
                && !sign::is_sign(c)
                && (super::mark_read(&['a', c, 'a'], 1) || super::mark_read(&['1', c, '1'], 1))
            {
                marks.insert(c);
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

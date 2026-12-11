//! The key of the fact a figure states (R17): its owned label and post, in the squashed form
//! `match_key` gives, with the words that only say who reported it left out, so `revenue 1250
//! as reported` and `revenue 1300 as announced` are two readings of one fact. The period and
//! the entity stay in the key as words of the label or post, so another period or entity is
//! another fact.

/// Reporting words, longest first so `restated` goes before `stated` and `unaudited` before
/// `audited`. A bare `as` is not removed: only `as` joined to one of these words is.
const REPORTING: &[&str] = &[
    "asoriginallyreported",
    "aspreviouslyreported",
    "accordingtothereport",
    "asannounced",
    "asdisclosed",
    "aspublished",
    "asreported",
    "asrestated",
    "asestimated",
    "asstated",
    "originally",
    "previously",
    "preliminary",
    "provisional",
    "announced",
    "disclosed",
    "published",
    "estimated",
    "unaudited",
    "restated",
    "reported",
    "audited",
    "stated",
    "ตามที่รายงาน",
    "ตามที่ประกาศ",
    "ตามที่แถลง",
    "ตามที่เปิดเผย",
    "รายงาน",
    "ประกาศ",
    "แถลง",
];

/// `key_text` (a span read through `match_key`) without its reporting words.
pub(in crate::evidence::verify) fn without_reporting(key_text: &str) -> String {
    let mut text = key_text.to_owned();
    for word in REPORTING {
        text = text.replace(word, "");
    }
    text
}

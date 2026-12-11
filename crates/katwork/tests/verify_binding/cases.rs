//! The claim-binding corpus (issue #171): false claims that must never pass, unclear rows that are
//! decided, and true claims that must pass. Grouped rows expand to one case per phrase, with ids
//! suffixed `a`, `b`, `c`, ... in the order written.
#[path = "rows_false.rs"]
mod rows_false;
#[path = "rows_true.rs"]
mod rows_true;

use super::harness::{Case, Want, date, number};
use katwork::evidence::verify::{Basis, CheckMethod, ClaimInput};

/// Corpus rows that do not meet their want yet. Each code commit removes the ids it fixes.
pub const PENDING: &[&str] = &[
    "F01", "TH-F01", "F02", "TH-F02", "F03", "TH-F03", "F04a", "F04b", "F05a", "F05b", "F05c",
    "F06a", "F06b", "TH-F06", "F07", "F08", "F09", "F10a", "F10b", "F10c", "F10d", "F10e", "F10f",
    "F10g", "F11", "F12a", "F12b", "F13a", "F13b", "TH-F13", "F14c", "F15", "F16", "F17", "F18",
    "F19", "F20", "TH-F20", "F21", "F24", "F26", "F11b", "F21b", "F30", "F31", "F32", "F33",
    "F28c", "U02", "T01", "T02", "T03a", "T03b", "T04b", "T06a", "T09a", "T09b", "T14", "T15a",
    "T15b", "T15c", "T15d", "T26", "T30a", "T30b", "V1-F05", "V1-F08", "V1-F13b", "V1-F19",
    "V1-F20", "V1-T15a",
];

pub(super) const NUM: Want = Want::Pass(CheckMethod::Number, Basis::Exact);
pub(super) const DATE: Want = Want::Pass(CheckMethod::Date, Basis::Exact);
pub(super) const ARITH: Want = Want::Pass(CheckMethod::Arithmetic, Basis::Derived);
pub(super) const SUBJECT: Want = Want::Held("subject_not_in_source");

pub(super) struct Out(pub(super) Vec<Case>);

impl Out {
    pub(super) fn add(&mut self, id: &str, claim: ClaimInput, want: Want) {
        self.0.push(Case {
            id: id.into(),
            claim,
            want,
            owner_value: None,
        });
    }

    /// One case per `(claim, source)` pair: a number claim against a block it quotes whole.
    pub(super) fn numbers(&mut self, id: &str, want: Want, pairs: &[(&str, &str)]) {
        for (i, (c, s)) in pairs.iter().enumerate() {
            self.add(&suffixed(id, pairs.len(), i), number(c, s), want);
        }
    }

    pub(super) fn dates(&mut self, id: &str, want: Want, pairs: &[(&str, &str)]) {
        for (i, (c, s)) in pairs.iter().enumerate() {
            self.add(&suffixed(id, pairs.len(), i), date(c, s), want);
        }
    }

    /// A claim against its own text.
    pub(super) fn selves(&mut self, id: &str, want: Want, texts: &[&str]) {
        for (i, t) in texts.iter().enumerate() {
            self.add(&suffixed(id, texts.len(), i), number(t, t), want);
        }
    }
}

pub(super) fn suffixed(id: &str, n: usize, i: usize) -> String {
    if n == 1 {
        id.into()
    } else {
        format!("{id}{}", (b'a' + i as u8) as char)
    }
}

/// Where the planner's offsets for T15 point: the block text at `[s, e)` must be the figure.
pub(super) fn offsets(block: &str, s: u64, e: u64) -> (u64, u64) {
    let slice: String = block
        .chars()
        .skip(s as usize)
        .take((e - s) as usize)
        .collect();
    assert_eq!(slice, "1,250", "offsets {s}..{e} of {block:?}");
    (s, e)
}

/// The same row with its values changed and its labels swapped.
fn swap(s: &str) -> String {
    s.replace("1,250", "3,400")
        .replace("1,300", "2,100")
        .replace("900", "700")
        .replace("revenue", "sales")
        .replace("Revenue", "Sales")
        .replace("รายได้", "ยอดขาย")
}

#[rustfmt::skip]
fn unclear(o: &mut Out) {
    o.numbers(
        "U01",
        SUBJECT,
        &[("Entity B revenue 1,250", "Entity B, Entity A revenue 1,250")],
    );
    o.numbers(
        "U02",
        Want::Joined("alternative"),
        &[("รายได้ 1,250", "รายได้ 1,250 หรือ 1,300")],
    );
    o.dates(
        "U03",
        DATE,
        &[("seminar 1 October 2025", "seminar meeting 1 October 2025")],
    );
    o.numbers("U04", NUM, &[("loss 1,250", "profit; loss 1,250")]);
}

/// Variants of nine rows: values changed and labels swapped (V1), clause order reversed (V2).
#[rustfmt::skip]
fn variants(o: &mut Out) {
    let parents: [(&str, &str, &str, Want); 9] = [
        (
            "F05",
            "revenue 1,250 baht",
            "Revenue grew! Operating costs 1,250 baht",
            SUBJECT,
        ),
        ("F08", "รายได้ 1,250", "รายได้คงที่ ค่าใช้จ่าย 1,250", SUBJECT),
        ("F13b", "cost 1,250", "revenue and cost 1,250", SUBJECT),
        (
            "F19",
            "Revenue was 1,250 baht in Europe",
            "Global revenue 1,250 baht Europe revenue 900 baht in FY2026",
            SUBJECT,
        ),
        (
            "F20",
            "Operating loss 1,250",
            "Profit (loss) held steady and operating loss provision was (1,250)",
            SUBJECT,
        ),
        (
            "T04a",
            "Operating costs 1,250 baht",
            "Revenue grew! Operating costs 1,250 baht",
            NUM,
        ),
        (
            "T06b",
            "revenue 1,250 baht",
            "(1) Revenue 1,250 baht: costs unchanged",
            NUM,
        ),
        (
            "T15a",
            "revenue 1,250",
            "revenue 1,250 to 1,300; revenue 1,250",
            NUM,
        ),
        ("T19", "รายได้ 1,250 ล้านบาท", "บริษัทมีรายได้ 1,250 ล้านบาท", NUM),
    ];
    for (id, c, s, want) in parents {
        o.add(&format!("V1-{id}"), number(&swap(c), &swap(s)), want);
    }
    let reversed: [(&str, &str, &str, Want); 5] = [
        (
            "F05",
            "revenue 1,250 baht",
            "Operating costs 1,250 baht! Revenue grew",
            SUBJECT,
        ),
        ("F08", "รายได้ 1,250", "ค่าใช้จ่าย 1,250 รายได้คงที่", SUBJECT),
        ("F13b", "cost 1,250", "cost and revenue 1,250", SUBJECT),
        (
            "T04a",
            "Operating costs 1,250 baht",
            "Operating costs 1,250 baht; Revenue grew",
            NUM,
        ),
        (
            "T15a",
            "revenue 1,250",
            "revenue 1,250; revenue 1,250 to 1,300",
            NUM,
        ),
    ];
    for (id, c, s, want) in reversed {
        o.add(&format!("V2-{id}"), number(c, s), want);
    }
}

pub fn cases() -> Vec<Case> {
    let mut o = Out(Vec::new());
    rows_false::false_claims(&mut o);
    unclear(&mut o);
    rows_true::true_claims(&mut o);
    variants(&mut o);
    o.0
}

//! Claims that must never pass (review of PR #361, round 6). A figure passes only when every
//! code point of its scope is read: a mark outside the allowed set, a word nothing reads, a
//! neighbouring segment or a field the claim does not name leaves the figure held. More false
//! holds are accepted by the founder ruling of 2026-12-16; no wrong pass is.
use super::false_passes::{never_passes, passes};
use super::harness::number;

fn same(text: &str) {
    passes(text, number(text, text));
}

#[test]
fn unread_marks_hold() {
    for (claim, source) in [
        ("sales 50", "sales 50\u{2030}"),
        ("sales 50", "sales \u{2030}50"),
        ("sales 50", "sales 50\u{2031}"),
        ("sales 50", "sales 50\u{2032}"),
        ("sales 50", "sales 50\u{2033}"),
        ("sales 50", "sales 50\u{b0}"),
        ("sales 50", "sales 50?"),
        ("sales 50", "sales \u{a4}50"),
        ("sales 50 baht", "sales =50 baht"),
        ("sales 50 baht", "sales = 50 baht"),
        ("sales 50", "sales |50"),
        ("sales 50", "sales 50|"),
        ("sales 50", "sales | 50 | baht"),
        ("sales 50", "sales \"50\""),
        ("ยอดขาย 50 บาท", "ยอดขาย 50\u{2030} บาท"),
        ("ยอดขาย 50 บาท", "ยอดขาย \u{a4}50 บาท"),
    ] {
        never_passes(source, &number(claim, source));
    }
}

#[test]
fn read_marks_still_pass() {
    for text in [
        "sales 50 baht",
        "revenue: 50",
        "revenue 50.",
        "sales $50",
        "ยอดขาย ฿50",
        "cost-center 1,250",
        "R&D costs 50",
    ] {
        same(text);
    }
    passes(
        "bracketed loss",
        number("net loss 1,254", "net profit (loss) (1,254)"),
    );
    passes(
        "em dash",
        number("revenue 1,250", "revenue \u{2014} 1,250"),
    );
}

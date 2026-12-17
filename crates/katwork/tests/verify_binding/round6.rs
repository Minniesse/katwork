//! Claims that must never pass (review of PR #361, round 6). A figure passes only when every
//! code point of its scope is read: a mark outside the allowed set, a word nothing reads, a
//! neighbouring segment or a field the claim does not name leaves the figure held. More false
//! holds are accepted by the founder ruling of 2026-12-16; no wrong pass is.
use super::false_passes::{never_passes, passes};
use super::harness::{cell_quoting, claim, derived, number, number_cell, number_in, q, row};
use katwork::evidence::claim::{ClaimKind, DeriveOp};
use katwork::evidence::verify::{ClaimInput, ResolvedRef};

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
    passes("em dash", number("revenue 1,250", "revenue \u{2014} 1,250"));
}

/// A cell claim: the quote is the value `50`, the row header, sheet and unit context as given.
pub(super) fn cell(
    text: &str,
    header: &str,
    sheet: Option<&str>,
    unit_context: Option<&str>,
) -> ClaimInput {
    let mut r = cell_quoting("50", row(number_cell("50"), header));
    if let ResolvedRef::Ok {
        sheet: s,
        unit_context: u,
        ..
    } = &mut r
    {
        *s = sheet.map(Into::into);
        *u = unit_context.map(Into::into);
    }
    claim(ClaimKind::Number, text, vec![r])
}

#[test]
fn every_word_of_a_figure_is_read() {
    for source in [
        "acme revenue 50",
        "บริษัทเอ revenue 50",
        "東京 revenue 50",
        "مصر revenue 50",
        "москва revenue 50",
        "domestic revenue 50",
        "segment revenue 50",
        "subsidiary revenue 50",
        "forecast revenue 50",
        "budget revenue 50",
        "pro forma revenue 50",
        "projected revenue 50",
        "target revenue 50",
        "prior year revenue 50",
        "ON revenue 50",
        "IN revenue 50",
        "revenue (restated) 50",
        "revenue 50 (unaudited)",
        "3M revenue 50",
        "\u{2160}\u{2161} revenue 50",
        "2020 revenue 50",
    ] {
        never_passes(source, &number("revenue 50", source));
    }
    never_passes(
        "cell row header",
        &cell("revenue 50", "acme revenue", None, None),
    );
    for (claim, source) in [
        ("sales 50", "7UP sales 50"),
        ("dividend 50 baht", "dividend 50 baht per share"),
        ("revenue 1250", "revenue 1250 as reported"),
        ("costs 20", "Acme revenue 50, costs 20"),
        ("costs 20", "revenue 10, costs 20"),
        ("Acme revenue 50", "Acme's revenue 50"),
    ] {
        never_passes(source, &number(claim, source));
    }
}

#[test]
fn every_thai_word_of_a_figure_is_read() {
    for source in [
        "บริษัทเอ รายได้ 50 บาท",
        "บริษัทเอมีรายได้ 50 บาท",
        "รายได้บริษัทเอ 50 บาท",
        "ประมาณการรายได้ 50 บาท",
        "รายได้ 50 บาท (ประมาณการ)",
        "3M รายได้ 50 บาท",
    ] {
        never_passes(source, &number("รายได้ 50 บาท", source));
    }
}

#[test]
fn thai_pieces_do_not_join_across_a_letter() {
    // `ราย` and `ได้` are not the claim's run `รายได้` once a word of another script stands
    // between them.
    never_passes(
        "joined across a letter",
        &number("รายได้ 50", "ราย to ได้ 50"),
    );
    passes("one run", number("รายได้ 50", "รายได้ 50"));
}

#[test]
fn words_a_claim_reads_still_pass() {
    passes("case folded", number("revenue 50", "Revenue 50"));
    passes("named both", number("acme revenue 50", "Acme revenue 50"));
    for text in [
        "April Smith revenue 50",
        "eBay revenue 50",
        "Acme's revenue 50",
        "Q1 revenue 50",
        "ON revenue 50",
    ] {
        same(text);
    }
}

#[test]
fn words_outside_the_segment_are_read() {
    for source in [
        "France: revenue 50",
        "revenue 50 - France",
        "France\nrevenue 50",
        "revenue 50\n(France)",
        "St. Lucia: revenue 50",
        "n. Ireland: revenue 50",
    ] {
        never_passes(source, &number("revenue 50", source));
    }
    // A claim that names the name still holds against the initial before it.
    for (claim, source) in [
        ("Lucia revenue 50", "St. Lucia revenue 50"),
        ("Ireland revenue 50", "n. Ireland revenue 50"),
    ] {
        never_passes(source, &number(claim, source));
    }
    // A narrow quote still sees the words of its block.
    never_passes(
        "narrow quote",
        &number_in("revenue 50", "revenue 50", "France: revenue 50"),
    );
    // A cell reads its sheet name and unit context.
    never_passes(
        "sheet",
        &cell("revenue 50", "revenue", Some("France"), None),
    );
    never_passes("unit", &cell("revenue 50", "revenue", None, Some("France")));
    never_passes(
        "mark",
        &cell("revenue 50", "revenue", None, Some("\u{2030}")),
    );
    for source in [
        "France: revenue 50; costs 20",
        "France\nrevenue 50\ncosts 20",
    ] {
        never_passes(source, &number("costs 20", source));
    }
    for source in ["ฝรั่งเศส: รายได้ 50 บาท", "ฝรั่งเศส\nรายได้ 50 บาท"]
    {
        never_passes(source, &number("รายได้ 50 บาท", source));
    }
}

#[test]
fn words_outside_the_segment_that_are_read_still_pass() {
    passes(
        "another segment's own words",
        number("Europe revenue 50", "Europe revenue 50; Asia revenue 60"),
    );
    passes(
        "a figured neighbour",
        number("revenue 50", "revenue 50; costs 60"),
    );
    passes("no sheet", cell("revenue 50", "revenue", None, None));
    passes(
        "default sheet",
        cell("revenue 50", "revenue", Some("Sheet1"), None),
    );
    passes(
        "unit text",
        cell("revenue 50 ล้านบาท", "revenue", None, Some("หน่วย: ล้านบาท")),
    );
}

pub(super) fn change(text: &str, from: &str, to: &str) -> ClaimInput {
    derived(text, DeriveOp::PercentChange, vec![q(from), q(to)])
}

#[test]
fn every_operand_word_is_read() {
    for (text, from, to) in [
        (
            "revenue increased 50%",
            "France: revenue 10",
            "Germany: revenue 15",
        ),
        (
            "revenue increased 50%",
            "revenue 10 - France",
            "revenue 15 - Germany",
        ),
        ("revenue increased 50%", "3M revenue 10", "7UP revenue 15"),
        (
            "revenue increased 50%",
            "acme revenue 10",
            "globex revenue 15",
        ),
        ("increased 50%", "G-7 10", "G-20 15"),
        ("รายได้เพิ่มขึ้น 50%", "บริษัทเอ รายได้ 10", "บริษัทบี รายได้ 15"),
    ] {
        never_passes(&format!("{from} -> {to}"), &change(text, from, to));
    }
    // Held by design under the founder ruling of 2026-12-16, not a wrong pass: the claim is true
    // but its operands carry words it does not state.
    for (text, op, a, b) in [
        (
            "revenue total 30",
            DeriveOp::Sum,
            "acme revenue 10",
            "globex revenue 20",
        ),
        (
            "sales difference 5",
            DeriveOp::Difference,
            "acme sales 15",
            "globex sales 10",
        ),
        (
            "sales share 150%",
            DeriveOp::Share,
            "acme sales 15",
            "globex sales 10",
        ),
        (
            "sales 1.5",
            DeriveOp::Ratio,
            "acme sales 15",
            "globex sales 10",
        ),
    ] {
        never_passes(text, &derived(text, op, vec![q(a), q(b)]));
    }
}

#[test]
fn operand_words_that_are_read_still_pass() {
    passes(
        "order words",
        change("revenue increased 50%", "revenue base 10", "revenue now 15"),
    );
}

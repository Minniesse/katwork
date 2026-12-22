//! Claims that must never pass (review of PR #361, round 7; founder ruling 2026-12-17). A figure
//! passes only when every word of its scope is read, and a word is read only where its kind is
//! read: function words anywhere in the scope; unit, scale and percent words only at the figure
//! or in the unit field applied to it; sign words only when the claim states them. Only holds are
//! added: no wrong pass is accepted.
use super::false_passes::{passes, wrong_pass};
use super::harness::{derived, number, number_in, q};
use super::round6::{cell, change};
use katwork::evidence::claim::DeriveOp;
use katwork::evidence::scan_ctx;
use katwork::evidence::verify::{ClaimInput, ClaimStatus, check_claim, roll_up};

/// Every row is checked with `never_passes`' condition; all wrong passes are listed at once.
fn none_pass(rows: Vec<(String, ClaimInput)>) {
    let passed: Vec<String> = rows
        .iter()
        .filter_map(|(id, c)| wrong_pass(c).map(|why| format!("{id}: {why}")))
        .collect();
    assert!(
        passed.is_empty(),
        "{} wrong passes:\n{}",
        passed.len(),
        passed.join("\n")
    );
}

fn id(claim: &str, source: &str) -> String {
    format!("{claim} | {source}").replace('\n', "\\n")
}

/// A number claim against a block it quotes whole.
fn num(claim: &str, source: &str) -> (String, ClaimInput) {
    (id(claim, source), number(claim, source))
}

/// A number claim against a quote cut out of a block.
fn narrow(claim: &str, block: &str) -> (String, ClaimInput) {
    (id(claim, block), number_in(claim, claim, block))
}

/// A cell claim: the quote is `50`, with the row header, sheet and unit context as given.
fn cel(
    claim: &str,
    header: &str,
    sheet: Option<&str>,
    unit_context: Option<&str>,
) -> (String, ClaimInput) {
    let source = format!("cell hdr={header} sheet={sheet:?} uc={unit_context:?}");
    (id(claim, &source), cell(claim, header, sheet, unit_context))
}

/// A derived claim over two operands.
fn op2(claim: &str, op: DeriveOp, a: &str, b: &str) -> (String, ClaimInput) {
    (
        id(claim, &format!("{a} -> {b}")),
        derived(claim, op, vec![q(a), q(b)]),
    )
}

/// A percent change over two operands.
fn pc(claim: &str, from: &str, to: &str) -> (String, ClaimInput) {
    (
        id(claim, &format!("{from} -> {to}")),
        change(claim, from, to),
    )
}

#[test]
fn round6_regressions_hold() {
    // Round 6 let these pass: a sign or scale word of an operand was read against nothing.
    // They hold again with the sign words (slice C) and the scale words (slice A).
    none_pass(vec![
        pc("revenue increased 50%", "revenue loss 10", "revenue 15"),
        pc("revenue increased 50%", "revenue losses 10", "revenue 15"),
        pc(
            "revenue increased 50%",
            "revenue (millions) 10",
            "revenue 15",
        ),
        pc("revenue increased 50%", "revenue 10", "revenue decrease 15"),
        pc("รายได้เพิ่มขึ้น 50%", "รายได้ (ล้าน) 10", "รายได้ 15"),
        pc("รายได้เพิ่มขึ้น 50%", "รายได้ 10", "รายได้ ลดลง 15"),
    ]);
}

#[test]
fn scale_words_away_from_the_figure_hold() {
    let revenue = |sources: &[&str]| -> Vec<(String, ClaimInput)> {
        sources.iter().map(|s| num("revenue 50", s)).collect()
    };
    let mut rows = revenue(&[
        "revenue (millions) 50",
        "revenue (in thousands) 50",
        "revenue 50 (thousands)",
        "revenue 50 (in millions)",
        "million revenue 50",
        "revenue mn 50",
        "in thousands\nrevenue 50",
        "(millions)\nrevenue 50",
        "('000)\nrevenue 50",
        "Unit: millions\nrevenue 50",
        // A scale token is not a figure and stays unread.
        "(000)\nrevenue 50",
        "000 revenue 50",
        "revenue (000) 50",
        "revenue 50 (000)",
    ]);
    rows.push(narrow("revenue 50", "in thousands\nrevenue 50"));
    rows.extend([
        num("รายได้ 50", "หน่วย: ล้านบาท\nรายได้ 50"),
        num("รายได้ 50 บาท", "หน่วย: ล้านบาท\nรายได้ 50 บาท"),
        num("รายได้ 50 บาท", "(ล้านบาท)\nรายได้ 50 บาท"),
        num("รายได้ 50", "รายได้ (ล้าน) 50"),
        num("รายได้ 50", "รายได้ ล้าน 50"),
        num("รายได้ 50", "รายได้ (พันล้าน) 50"),
        cel("รายได้ 50", "รายได้ (ล้านบาท)", None, None),
        cel("revenue 50", "revenue", Some("millions"), None),
        cel("revenue 50", "revenue (000)", None, None),
        cel(
            "revenue 50",
            "revenue",
            Some("millions"),
            Some("in thousands"),
        ),
        // A scale the context did not apply: `find_numbers` reads these at scale 0.
        cel("revenue 50 baht", "revenue", None, Some("THB thousands")),
        cel("revenue 50 USD", "revenue", None, Some("USD thousands")),
        cel("revenue 50 baht", "revenue", None, Some("baht millions")),
        op2(
            "revenue total 30",
            DeriveOp::Sum,
            "revenue (millions) 10",
            "revenue 20",
        ),
        op2(
            "revenue total 30",
            DeriveOp::Sum,
            "revenue (millions) 10",
            "revenue (millions) 20",
        ),
        op2(
            "revenue total 30",
            DeriveOp::Sum,
            "in thousands\nrevenue 10",
            "revenue 20",
        ),
        op2("รายได้ รวม 30", DeriveOp::Sum, "รายได้ (ล้าน) 10", "รายได้ 20"),
        pc(
            "revenue increased 50%",
            "revenue (millions) 10",
            "revenue 15",
        ),
    ]);
    none_pass(rows);
}

#[test]
fn scale_words_at_the_figure_still_pass() {
    for text in ["revenue 50 million", "รายได้ 50 ล้านบาท"] {
        passes(text, number(text, text));
    }
    passes(
        "unit context states the scale",
        cell("revenue 50 ล้านบาท", "revenue", None, Some("หน่วย: ล้านบาท")),
    );
    passes(
        "another figure's scale",
        number("revenue 50", "revenue 50; costs 10 million"),
    );
}

#[test]
fn unit_words_away_from_the_figure_hold() {
    let mut rows: Vec<(String, ClaimInput)> = [
        "margin % 50",
        "margin (%) 50",
        "margin 50 (%)",
        "margin percent 50",
        "margin points 50",
        "margin bps 50",
        "margin pp 50",
        "margin %\nmargin 50",
        "(%)\nmargin 50",
    ]
    .iter()
    .map(|s| num("margin 50", s))
    .collect();
    rows.extend(
        [
            "revenue (USD) 50",
            "revenue 50 (USD)",
            "revenue baht 50",
            "THB\nrevenue 50",
        ]
        .iter()
        .map(|s| num("revenue 50", s)),
    );
    rows.extend([
        num("อัตรา 50", "อัตรา 50 ร้อยละ"),
        num("อัตรา 50", "(ร้อยละ)\nอัตรา 50"),
        num("รายได้ 50", "(บาท)\nรายได้ 50"),
        cel("margin 50", "margin", None, Some("bps")),
        cel("margin 50", "margin (%)", None, None),
        cel("margin 50", "margin bps", None, None),
        cel("revenue 50", "revenue (USD)", None, None),
        op2(
            "margin difference 5",
            DeriveOp::Difference,
            "margin % 15",
            "margin bps 10",
        ),
    ]);
    none_pass(rows);
}

#[test]
fn unit_words_at_the_figure_still_pass() {
    for text in [
        "sales 50 baht",
        "sales $50",
        "ยอดขาย ฿50",
        "รายได้ 50 บาท",
        "margin 2.5 pp",
    ] {
        passes(text, number(text, text));
    }
    passes(
        "unit context states the unit",
        cell("revenue 50 ล้านบาท", "revenue", None, Some("หน่วย: ล้านบาท")),
    );
}

#[test]
fn sign_words_hold_unless_the_claim_states_them() {
    let mut rows: Vec<(String, ClaimInput)> = [
        "revenue decrease 50",
        "revenue deficit 50",
        "revenue loss 50",
        "revenue losses 50",
        "revenue decrease: 50",
        "revenue 50 decrease",
        "revenue 50 loss",
        "revenue 50 deficit",
        "decrease\nrevenue 50",
        "loss:\nrevenue 50",
        "revenue 50\ndecrease",
    ]
    .iter()
    .map(|s| num("revenue 50", s))
    .collect();
    rows.extend(
        [
            "รายได้ 50 ลดลง",
            "รายได้ 50 ขาดทุน",
            "รายได้ 50 (ขาดทุน)",
            "ลดลง\nรายได้ 50",
            "รายได้ 50\nขาดทุน",
        ]
        .iter()
        .map(|s| num("รายได้ 50", s)),
    );
    rows.extend([
        cel("revenue 50", "revenue loss", None, None),
        cel("revenue 50", "revenue decrease", None, None),
        cel("revenue 50", "revenue minus", None, None),
        cel("revenue 50", "revenue", None, Some("loss")),
        cel("revenue 50", "revenue", Some("loss"), None),
        pc("revenue increased 50%", "revenue loss 10", "revenue 15"),
        pc("revenue increased 50%", "revenue losses 10", "revenue 15"),
        pc("revenue increased 50%", "revenue 10", "revenue decrease 15"),
        op2(
            "revenue total 30",
            DeriveOp::Sum,
            "revenue loss 10",
            "revenue 20",
        ),
        op2(
            "sales difference 5",
            DeriveOp::Difference,
            "sales decrease 15",
            "sales 10",
        ),
        op2("รายได้ รวม 30", DeriveOp::Sum, "รายได้ 10 ขาดทุน", "รายได้ 20"),
    ]);
    none_pass(rows);
}

#[test]
fn sign_words_the_claim_states_still_pass() {
    for text in ["revenue decrease 50", "net loss 1,254"] {
        passes(text, number(text, text));
    }
    passes(
        "bracketed pair",
        number("net loss 1,254", "net profit (loss) (1,254)"),
    );
}

#[test]
fn sign_pair_words_read_only_in_brackets() {
    let rows = vec![
        num("ขาดทุนสุทธิ 50", "กำไร ขาดทุนสุทธิ 50"),
        cel("ขาดทุนสุทธิ 50", "กำไร ขาดทุนสุทธิ", None, None),
        num("รายได้ค่าเช่า 50", "ค่าใช้จ่าย รายได้ค่าเช่า 50"),
        num("ค่าใช้จ่ายพนักงาน 50", "รายได้ ค่าใช้จ่ายพนักงาน 50"),
        num("กำไรสะสม 50", "ขาดทุน กำไรสะสม 50"),
        num("กำไร 50", "ขาดทุน กำไร 50"),
        num("รายได้ 50", "ค่าใช้จ่าย รายได้ 50"),
        num("assets 50", "assets liabilities 50"),
        cel("assets 50", "assets and liabilities", None, None),
        num("surplus 50", "surplus deficit 50"),
        num("income 50", "expense\nincome 50"),
        num("expense 50", "income\nexpense 50"),
        num("profit 50", "profit loss 50"),
        num("net profit 50", "net profit loss 50"),
        // The bracket rule is exact runs, and the other word needs the bracket.
        num("ขาดทุนอื่น 50", "กำไร (ขาดทุนอื่น) 50"),
        num("ขาดทุนอื่น 50", "กำไร ขาดทุนอื่น 50"),
        num("profit 50", "profit or loss 50"),
        num("profit 50", "profit/loss 50"),
        num("กำไร 50", "กำไร (ขาดทุน) (ขาดทุน) 50"),
    ];
    none_pass(rows);
}

#[test]
fn sign_pairs_in_brackets_still_pass() {
    for (claim, source) in [
        ("gain 50", "gain (loss) 50"),
        ("increase 50", "increase (decrease) 50"),
        ("profit 50", "profit (loss) 50"),
        ("surplus 50", "surplus (deficit) 50"),
        ("กำไร 50", "กำไร (ขาดทุน) 50"),
        ("net loss 1,254", "net profit (loss) (1,254)"),
        (
            "ขาดทุนสุทธิ 1.25 พันล้านบาท",
            "กำไร (ขาดทุน) สุทธิ \u{2212}1,254 ล้านบาท",
        ),
    ] {
        passes(&format!("{claim} | {source}"), number(claim, source));
    }
}

#[test]
fn plan_phrases_hold() {
    let mut rows: Vec<(String, ClaimInput)> = [
        "revenue is to be 50",
        "revenue was to be 50",
        "revenue to be 50",
        "Revenue is to be 50",
        "revenue is expected to be 50",
    ]
    .iter()
    .map(|s| num("revenue 50", s))
    .collect();
    // Held by the founder ruling of 2026-12-17, not a wrong pass: a source with `to` or `be`
    // holds even against itself.
    rows.push(num("revenue is to be 50", "revenue is to be 50"));
    rows.push(num("รายได้ 50", "รายได้จะเป็น 50"));
    none_pass(rows);
}

#[test]
fn bare_figures_side_by_side_hold() {
    let mut rows: Vec<(String, ClaimInput)> = [
        "revenue 50 60",
        "revenue 50 (60)",
        "revenue 50, 60",
        "revenue 50 and 60",
        "50 60 revenue",
        "60 50 revenue",
        "2020 2019\nrevenue 50 60",
        // Another figure's unit or scale stays beside the figure only as its own (founder ruling
        // 2026-12-17, the figure's own unit span is the only one read as unit words).
        "revenue 50 baht 60 baht",
        "revenue 50 million 60",
        "revenue 60 million; revenue 50",
        "revenue 60 million revenue 50",
        // A bare year after the figure is a bare figure.
        "revenue 50 2020",
    ]
    .iter()
    .map(|s| num("revenue 50", s))
    .collect();
    rows.push(num("รายได้ 50", "รายได้ 50 60"));
    rows.push(num("รายได้ 50", "รายได้ 50 และ 60"));
    none_pass(rows);
    // A division sign joins the figures into a group: the roll-up holds on the qualifier. Its
    // figure check stays `Supported` (a follow-up of this round), so only the roll-up is checked.
    let c = number("revenue 50", "revenue 50 / 60");
    assert_ne!(
        roll_up(c.cited, &check_claim(&c, &scan_ctx())).0,
        ClaimStatus::Passed
    );
}

#[test]
fn figures_apart_still_pass() {
    for (claim, source) in [
        ("revenue 50", "revenue 50; costs 60"),
        ("Europe revenue 50", "Europe revenue 50; Asia revenue 60"),
        ("revenue 50", "revenue 50 in 2030"),
        ("revenue 50", "FY2020 revenue 50"),
    ] {
        passes(&format!("{claim} | {source}"), number(claim, source));
    }
}

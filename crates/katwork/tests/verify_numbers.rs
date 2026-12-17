//! Task 11: the number, date, cell and arithmetic checks with subject words. Pure functions; no
//! database. Every check runs through `check_claim`, with `evidence::scan_ctx()` so two-digit
//! years never depend on today's date.
use katwork::docs::numfmt::date_to_serial;
use katwork::docs::{CellFacts, CellKind};
use katwork::evidence::cite::widen_to_tokens;
use katwork::evidence::claim::{ClaimKind, Derive, DeriveOp};
use katwork::evidence::codes::CODES;
use katwork::evidence::scan_ctx;
use katwork::evidence::verify::subject::{self, OP_WORDS, STOP_WORDS};
use katwork::evidence::verify::{
    Basis, CheckMethod, CheckOutcome, CheckVerdict, ClaimInput, ClaimStatus, RefQuality,
    ResolvedRef, boundary, check_claim, roll_up,
};
use katwork_thai::MAX_SCAN_CODE_POINTS;

use CheckVerdict::{Contradicted, Inconclusive, Supported, Unsupported};

#[path = "support/verify_fixture.rs"]
mod fixture;
use fixture::{facts, in_block, q};

// ---------------------------------------------------------------- helpers

/// A full-quality cell ref quoting `quote`, its whole block.
fn cell_quoting(quote: &str, c: CellFacts) -> ResolvedRef {
    let mut r = q(quote);
    if let ResolvedRef::Ok { cell, .. } = &mut r {
        *cell = Some(c);
    }
    r
}

/// A full-quality cell ref quoting its cached value.
fn cell(c: CellFacts) -> ResolvedRef {
    let text = c.cached.clone().unwrap_or_default();
    cell_quoting(&text, c)
}

fn number_cell(cached: &str) -> CellFacts {
    facts(CellKind::Number, Some(cached))
}

fn row(mut c: CellFacts, header: &str) -> CellFacts {
    c.row_header = Some(header.into());
    c
}

fn col(mut c: CellFacts, header: &str) -> CellFacts {
    c.col_header = Some(header.into());
    c
}

fn fmt(mut c: CellFacts, format: &str) -> CellFacts {
    c.number_format = Some(format.into());
    c
}

fn with_unit_context(mut r: ResolvedRef, text: &str) -> ResolvedRef {
    if let ResolvedRef::Ok { unit_context, .. } = &mut r {
        *unit_context = Some(text.into());
    }
    r
}

fn with_sheet(mut r: ResolvedRef, name: &str) -> ResolvedRef {
    if let ResolvedRef::Ok { sheet, .. } = &mut r {
        *sheet = Some(name.into());
    }
    r
}

fn claim(kind: ClaimKind, text: &str, refs: Vec<ResolvedRef>) -> ClaimInput {
    ClaimInput {
        kind,
        text: text.into(),
        cited: !refs.is_empty(),
        derive: None,
        refs,
    }
}

fn number(text: &str, r: ResolvedRef) -> ClaimInput {
    claim(ClaimKind::Number, text, vec![r])
}

fn date(text: &str, r: ResolvedRef) -> ClaimInput {
    claim(ClaimKind::Date, text, vec![r])
}

fn derived(text: &str, op: DeriveOp, refs: Vec<ResolvedRef>) -> ClaimInput {
    let args = (0..refs.len() as u8).collect();
    ClaimInput {
        derive: Some(Derive { op, args }),
        ..claim(ClaimKind::Number, text, refs)
    }
}

fn checks(c: &ClaimInput) -> Vec<CheckOutcome> {
    check_claim(c, &scan_ctx())
}

fn status(c: &ClaimInput) -> (ClaimStatus, &'static str) {
    roll_up(c.cited, &checks(c))
}

const FIGURE_METHODS: [CheckMethod; 4] = [
    CheckMethod::Number,
    CheckMethod::Date,
    CheckMethod::Cell,
    CheckMethod::Arithmetic,
];

/// The first number, date, cell or arithmetic check of a claim.
fn figure(c: &ClaimInput) -> (CheckVerdict, &'static str) {
    let all = checks(c);
    let found = all
        .iter()
        .find(|o| FIGURE_METHODS.contains(&o.method))
        .unwrap_or_else(|| panic!("no figure check for {:?}: {all:?}", c.text));
    (found.verdict, found.code)
}

fn of_method(c: &ClaimInput, method: CheckMethod) -> Vec<CheckOutcome> {
    checks(c)
        .into_iter()
        .filter(|o| o.method == method)
        .collect()
}

/// Claims against a whole block that were supported until round 6 and are held since: the
/// block's segment holds a word, a mark or a figure the claim does not state (founder ruling of
/// 2026-12-16: more false holds, no wrong pass). `assert_figure` expects the hold for them.
const UNREAD: &[(&str, &str)] = &[
    ("revenue 1,250", "revenue 1,250: cost flat"),
    (
        "รายได\u{e49} 1,250 ล\u{e49}านบาท",
        "รายได\u{e49} 1,250 ล\u{e49}านบาท ค\u{e48}าใช\u{e49}จ\u{e48}ายคงท\u{e35}\u{e48}",
    ),
    (
        "รายได\u{e49} 1,250",
        "รายได\u{e49} 1,250ส\u{e48}วนค\u{e48}าใช\u{e49}จ\u{e48}ายคงท\u{e35}\u{e48}",
    ),
    (
        "รายได\u{e49} 1,250",
        "รายได\u{e49} 1,250 ส\u{e48}วนค\u{e48}าใช\u{e49}จ\u{e48}ายคงท\u{e35}\u{e48}",
    ),
    ("revenue 1,250", "revenue 1,250 but cost unchanged"),
    ("revenue 1,250", "revenue 1,250 – cost flat"),
    ("revenue 1,250", "cost 900, revenue 1,250"),
    ("revenue 1,250", "revenue 1,250 - cost flat"),
    ("managers 3", "5 staff and 3 managers"),
    ("revenue 1,300", "10% revenue 1,300 cost 1,250"),
    ("revenue 1,300", "revenue 1,300 cost 1,250"),
    ("revenue 1,250", "revenue 1,250 [cost flat]"),
    ("staff 5", "5 staff and 3 managers"),
    ("revenue 1,300", "1) revenue 1,300 cost 1,250"),
    ("revenue 1,250", "cost 1,250 revenue 1,250"),
    ("revenue 1,300", "1,300 revenue 1,250 cost"),
    ("note 1,250", "revenue 900 note cost 1,250"),
    ("revenue 1,250", "revenue 1,250 (cost flat)"),
    ("revenue 1,300", "(1) revenue 1,300 cost 1,250"),
    ("revenue 1,250", "revenue 1,250 cost 1,300"),
    ("plan a budget 1,250", "Plan A budget 1,250"),
    ("revenue 1,300", "1. revenue 1,300 cost 1,250"),
];

fn block_of(c: &ClaimInput) -> Option<&str> {
    match c.refs.first()? {
        ResolvedRef::Ok { block_text, .. } => Some(block_text),
        _ => None,
    }
}

fn assert_figure(c: &ClaimInput, want: (CheckVerdict, &str)) {
    let held = (Inconclusive, "number_ambiguous");
    let unread = want == OK && block_of(c).is_some_and(|b| UNREAD.contains(&(c.text.as_str(), b)));
    assert_eq!(
        figure(c),
        if unread { held } else { want },
        "{:?} against {:?}",
        c.text,
        c.refs
    );
    assert_known_codes(c);
}

#[test]
fn unread_rows_are_held() {
    for (text, block) in UNREAD {
        assert_eq!(
            figure(&number(text, q(block))),
            (Inconclusive, "number_ambiguous"),
            "{text} / {block}"
        );
    }
}

fn assert_known_codes(c: &ClaimInput) {
    for o in checks(c) {
        assert!(CODES.contains(&o.code), "{} not in CODES", o.code);
    }
}

const OK: (CheckVerdict, &str) = (Supported, "checked");

// ---------------------------------------------------------------- numbers

#[test]
fn number_checks_table() {
    let rows: Vec<(&str, ResolvedRef, (CheckVerdict, &str))> = vec![
        // The plan's rows.
        ("รายได้รวม 1,250 ล้านบาท", q("รายได้รวม ๑,๒๕๐ ล้านบาท"), OK),
        ("รายได้รวม 1.25 พันล้านบาท", q("รายได้รวม 1,250 ล้านบาท"), OK),
        (
            "รายได้รวม 1,300 ล้าน",
            q("รายได้รวม 1,254 ล้าน"),
            (Contradicted, "number_mismatch"),
        ),
        (
            "รายได้รวม 1,250 ล้านบาท",
            with_unit_context(cell(row(number_cell("1250"), "รายได้รวม")), "หน่วย: ล้านบาท"),
            OK,
        ),
        (
            "รายได้รวม 1,250 ล้านบาท",
            q("รายได้รวม 1,250"),
            (Inconclusive, "scale_unstated"),
        ),
        ("ขาดทุน -1,250", q("ขาดทุน (1,250)"), OK),
        (
            "growth 12.5%",
            cell_quoting("12.5%", col(fmt(number_cell("0.125"), "0.0%"), "growth")),
            OK,
        ),
        (
            "revenue 1,250 million",
            cell_quoting(
                "1,250",
                row(fmt(number_cell("1250000000"), "#,##0,,"), "revenue"),
            ),
            OK,
        ),
        (
            "growth 12.5%",
            q("growth 12.5 baht"),
            (Contradicted, "unit_mismatch"),
        ),
        (
            "total 3,450",
            q("total 3,451 and 200"),
            (Unsupported, "number_not_in_source"),
        ),
        (
            "งบประมาณ 3.48 ล้านล้านบาท",
            q("งบประมาณ 3,480,000 ล้านบาท"),
            OK,
        ),
        (
            "ค่าใช้จ่าย 1,200 บาท (หนึ่งพันสองร้อยบาทถ้วน)",
            q("ค่าใช้จ่าย 1,200 บาท"),
            OK,
        ),
        // Scale, unit and precision.
        (
            "revenue 1,250 baht",
            q("revenue 1,250 ล้านบาท"),
            (Inconclusive, "scale_unstated"),
        ),
        (
            "revenue 1,250 USD",
            q("revenue 1,250 THB"),
            (Contradicted, "unit_mismatch"),
        ),
        (
            "growth 12.5",
            q("growth 12.5%"),
            (Inconclusive, "scale_unstated"),
        ),
        ("revenue 1.2 mn", q("revenue 1.2 million"), OK),
        ("revenue 1,250.00 บาท", q("revenue 1,250 บาท"), OK),
        (
            "รายได้รวม 1,254 ล้านบาท",
            q("รายได้รวม 1.25 พันล้านบาท"),
            (Inconclusive, "precision_differs"),
        ),
        ("รายได้รวม 1,250 ล้านบาท", q("รายได้รวม 1.25 พันล้านบาท"), OK),
        // A value that differs only by its unstated scale is not contradicted.
        (
            "รายได้รวม 1,250 ล้านบาท",
            q("รายได้รวม 1.25"),
            (Inconclusive, "scale_unstated"),
        ),
        (
            "revenue 1,251",
            cell(row(number_cell("1250.5"), "revenue")),
            OK,
        ),
        (
            "revenue 1,250",
            cell(row(number_cell("1250.5"), "revenue")),
            (Contradicted, "number_mismatch"),
        ),
        (
            "revenue 1,250",
            cell_quoting(
                "1,250",
                row(fmt(number_cell("1250000000"), "#,##0,,"), "revenue"),
            ),
            (Inconclusive, "scale_unstated"),
        ),
        (
            "value 0.3",
            cell(row(number_cell("0.30000000000000004"), "value")),
            OK,
        ),
        (
            "value 0.0000125",
            cell(row(number_cell("1.25E-05"), "value")),
            OK,
        ),
        // Several source figures: one equal is enough; none equal is not in the source.
        // Held by the founder ruling of 2026-12-17: two bare figures with only a function word
        // between them are glued (see `figure_binds_to_its_own_words`).
        (
            "total 3,450",
            q("total 3,450 and 200"),
            (Inconclusive, "number_ambiguous"),
        ),
        ("revenue 1,250 ล้านบาท", q("revenue 1,250\nล้านบาท"), OK),
        ("revenue 1,250 บาท", q("revenue １，２５０ บาท"), OK),
        (
            "revenue 1,250 บาท",
            q("revenue 1,\n250 บาท"),
            (Unsupported, "number_not_in_source"),
        ),
        (
            "revenue 1,250",
            q("revenue none here"),
            (Unsupported, "number_not_in_source"),
        ),
        // A different subject or a comparator never lets a mismatch fail the claim.
        (
            "Entity B revenue 1,300 baht",
            q("Entity A revenue 1,250 baht"),
            (Inconclusive, "subject_not_in_source"),
        ),
        (
            "budget at most 1,300",
            q("budget at most 1,250"),
            (Inconclusive, "number_mismatch"),
        ),
        // A bare figure has no subject to check.
        (
            "1250",
            q("revenue 1250"),
            (Inconclusive, "subject_not_in_source"),
        ),
        // Cells that are never numbers, and cell facts.
        (
            "flag 1",
            cell(row(facts(CellKind::Bool, Some("TRUE")), "flag")),
            (Unsupported, "number_not_in_source"),
        ),
        (
            "flag 0",
            cell(row(facts(CellKind::Error, Some("#DIV/0!")), "flag")),
            (Unsupported, "number_not_in_source"),
        ),
        (
            "growth 12.5 baht",
            cell_quoting("12.5%", col(fmt(number_cell("0.125"), "0.0%"), "growth")),
            (Contradicted, "unit_mismatch"),
        ),
        // Held by the founder ruling of 2026-12-17: a scale word reads only at the figure or in
        // the unit field applied to it, not in a column header; and the unit context the header
        // unit outranks is a field the verifier does not apply, so its unit word is unread (the
        // same rows without them follow).
        (
            "รายได้ 1,250 ล้านบาท",
            with_unit_context(
                cell({
                    let mut c = col(number_cell("1250"), "รายได้ (ล้านบาท)");
                    c.header_unit = Some("ล้านบาท".into());
                    c
                }),
                "หน่วย: บาท",
            ),
            (Inconclusive, "number_ambiguous"),
        ),
        (
            "รายได้ 1,250 ล้านบาท",
            with_unit_context(
                cell({
                    let mut c = col(number_cell("1250"), "รายได้");
                    c.header_unit = Some("ล้านบาท".into());
                    c
                }),
                "หน่วย: บาท",
            ),
            (Inconclusive, "number_ambiguous"),
        ),
        // The header unit wins; with no second unit text beside it the cell passes.
        (
            "รายได้ 1,250 ล้านบาท",
            cell({
                let mut c = col(number_cell("1250"), "รายได้");
                c.header_unit = Some("ล้านบาท".into());
                c
            }),
            OK,
        ),
        (
            "รายได้ 1,250 ล้านบาท",
            with_unit_context(q("รายได้ 1,250"), "หน่วย: ล้านบาท"),
            OK,
        ),
        // A source amount in words that disagrees with its own figure.
        (
            "ค่าใช้จ่าย 1,200 บาท",
            q("ค่าใช้จ่าย 1,200 บาท (หนึ่งพันสามร้อยบาทถ้วน)"),
            (Inconclusive, "amount_words_mismatch"),
        ),
        // A header's scale word is never read into the quote's figure.
        (
            "revenue 1,250 ล้านบาท",
            cell_quoting(
                "revenue 1250",
                col(facts(CellKind::Text, Some("revenue 1250")), "ล้านบาท"),
            ),
            (Inconclusive, "scale_unstated"),
        ),
        // Both sides state a scale: a different value is a mismatch, not an unstated scale.
        (
            "รายได้รวม 1.25 พันล้านบาท",
            q("รายได้รวม 125 ล้านบาท"),
            (Contradicted, "number_mismatch"),
        ),
        (
            "รายได้รวม 1,250 ล้านบาท",
            q("รายได้รวม 1,250 พันล้านบาท"),
            (Contradicted, "number_mismatch"),
        ),
        // A date cell is not a number.
        (
            "ยอด 45931",
            cell(row(fmt(number_cell("45931"), "d/m/yyyy"), "ยอด")),
            (Unsupported, "number_not_in_source"),
        ),
        ("ยอด 45931", cell(row(number_cell("45931"), "ยอด")), OK),
    ];
    assert!(rows.len() >= 40, "{} rows", rows.len());
    for (text, r, want) in rows {
        assert_figure(&number(text, r), want);
    }
}

#[test]
fn amount_in_words_is_checked_against_its_figure() {
    let ok = number(
        "ค่าใช้จ่าย 1,200 บาท (หนึ่งพันสองร้อยบาทถ้วน)",
        q("ค่าใช้จ่าย 1,200 บาท"),
    );
    let words = of_method(&ok, CheckMethod::AmountWords);
    assert_eq!(words.len(), 1, "{words:?}");
    assert_eq!((words[0].verdict, words[0].basis), (Supported, Basis::None));
    assert_eq!(figure(&ok), OK);
    assert_eq!(status(&ok), (ClaimStatus::Passed, "checked"));
    let bad = number(
        "ค่าใช้จ่าย 1,200 บาท (หนึ่งพันสามร้อยบาทถ้วน)",
        q("ค่าใช้จ่าย 1,200 บาท"),
    );
    let words = of_method(&bad, CheckMethod::AmountWords);
    assert_eq!(
        (words[0].verdict, words[0].code),
        (Contradicted, "amount_words_mismatch")
    );
    assert_eq!(status(&bad), (ClaimStatus::Failed, "amount_words_mismatch"));
}

#[test]
fn amount_words_alone_never_passes() {
    let alone = CheckOutcome {
        method: CheckMethod::AmountWords,
        verdict: Supported,
        basis: Basis::None,
        code: "checked",
        ref_ordinal: None,
        advisory: false,
        detail: serde_json::json!({}),
    };
    assert_eq!(roll_up(true, &[alone]).0, ClaimStatus::Unverified);
    // The amount-in-words check on a claim whose every ref is hidden: nothing to fail it.
    let c = number(
        "ค่าใช้จ่าย 1,200 บาท (หนึ่งพันสามร้อยบาทถ้วน)",
        {
            let mut r = q("ค่าใช้จ่าย 1,200 บาท");
            if let ResolvedRef::Ok { quality, .. } = &mut r {
                *quality = RefQuality::Hidden;
            }
            r
        },
    );
    assert!(of_method(&c, CheckMethod::AmountWords).is_empty());
    assert_eq!(status(&c), (ClaimStatus::Unverified, "hidden_source"));
}

#[test]
fn same_value_wrong_entity_is_not_passed() {
    for (text, source) in [
        ("Entity B revenue 1,250 baht", "Entity A revenue 1,250 baht"),
        ("ฝ่าย ข งบประมาณ 1,250 ล้านบาท", "ฝ่าย ก งบประมาณ 1,250 ล้านบาท"),
    ] {
        let c = number(text, q(source));
        assert_figure(&c, (Inconclusive, "subject_not_in_source"));
        assert_eq!(status(&c).0, ClaimStatus::Unverified);
    }
}

#[test]
fn same_value_wrong_period_is_contradicted() {
    let c = number("รายได้ปี 2567 1,250 ล้านบาท", q("รายได้ปี 2566 1,250 ล้านบาท"));
    assert_figure(&c, (Contradicted, "period_mismatch"));
    assert_eq!(status(&c), (ClaimStatus::Failed, "period_mismatch"));
}

#[test]
fn era_and_fiscal_restatements_pass() {
    let rows = [
        ("รายได้ปี 2567 1,250 ล้านบาท", "รายได้ปี 2024 1,250 ล้านบาท", OK),
        (
            "งบประมาณ FY2026 3,450 ล้านบาท",
            "งบประมาณ ปีงบประมาณ 2569 3,450 ล้านบาท",
            OK,
        ),
        (
            "รายได้ปีงบประมาณ 2568 1,250",
            "รายได้ปี 2568 1,250",
            (Inconclusive, "period_ambiguous"),
        ),
        (
            "รายได้ปีงบประมาณ 2568 1,250",
            "รายได้ปีปฏิทิน 2568 1,250",
            (Inconclusive, "period_kind_differs"),
        ),
        (
            "Q2 revenue 1,250",
            "Q3 revenue 1,250",
            (Inconclusive, "subject_not_in_source"),
        ),
        (
            "Q2 FY2026 revenue 1,250",
            "Q3 FY2026 revenue 1,250",
            (Contradicted, "period_mismatch"),
        ),
        // A quarter and a whole year are not one period: never a mismatch.
        (
            "Q2 FY2026 revenue 1,250",
            "FY2026 revenue 1,250",
            (Inconclusive, "subject_not_in_source"),
        ),
        (
            "รายได้ ค.ศ. 2567 1,250",
            "รายได้ พ.ศ. 2567 1,250",
            (Contradicted, "period_mismatch"),
        ),
        (
            "รายได้ปีงบ 69 1,250",
            "รายได้ปีงบประมาณ 2569 1,250",
            (Inconclusive, "date_ambiguous"),
        ),
    ];
    for (text, source, want) in rows {
        assert_figure(&number(text, q(source)), want);
    }
}

#[test]
fn any_matching_source_period_satisfies() {
    // The quote's year matches; another year sits in the sheet name.
    let r = with_sheet(q("รายได้ปี 2567 1,250 ล้านบาท"), "ปี 2566");
    assert_figure(&number("รายได้ปี 2567 1,250 ล้านบาท", r), OK);
    // A year found only in the sheet name may agree but never contradicts.
    let r = with_sheet(q("รายได้ 1,250 ล้านบาท"), "ปี 2567");
    assert_figure(&number("รายได้ปี 2567 1,250 ล้านบาท", r), OK);
    let r = with_sheet(q("รายได้ 1,250 ล้านบาท"), "ปี 2566");
    assert_figure(
        &number("รายได้ปี 2567 1,250 ล้านบาท", r),
        (Inconclusive, "period_ambiguous"),
    );
    let r = with_unit_context(q("รายได้ 1,250 ล้านบาท"), "ปี 2566");
    assert_figure(
        &number("รายได้ปี 2567 1,250 ล้านบาท", r),
        (Inconclusive, "period_ambiguous"),
    );
}

#[test]
fn instruction_like_sheet_name_is_left_out() {
    let r = with_sheet(q("รายได้ 1,250 ล้านบาท"), "ปี 2567\u{E0041}");
    assert_figure(
        &number("รายได้ปี 2567 1,250 ล้านบาท", r.clone()),
        (Inconclusive, "subject_not_in_source"),
    );
    assert_eq!(subject::source_text(&r), "รายได้ 1,250 ล้านบาท");
}

#[test]
fn dropped_comparator_on_a_number_is_not_passed() {
    for (text, source) in [
        ("งบประมาณ 1,250 ล้านบาท", "งบประมาณไม่เกิน 1,250 ล้านบาท"),
        ("budget 1,250", "budget at least 1,250"),
    ] {
        assert_eq!(
            status(&number(text, q(source))),
            (ClaimStatus::Unverified, "qualifier_mismatch")
        );
    }
    let c = number(
        "งบประมาณไม่เกิน 1,250 ล้านบาท",
        q("งบประมาณไม่เกิน 1,250 ล้านบาท"),
    );
    assert_eq!(status(&c), (ClaimStatus::Passed, "checked"));
}

#[test]
fn comparator_belongs_to_a_different_figure() {
    // The counts agree (one "more than" each), but the source's belongs to the 3 (and the
    // words "more than" sit in the 3's clause, so the subject is not met either).
    let c = number("more than 5 staff", q("5 staff and more than 3 managers"));
    assert_eq!(
        status(&c),
        (ClaimStatus::Unverified, "subject_not_in_source")
    );
    assert!(
        of_method(&c, CheckMethod::Qualifier)
            .iter()
            .any(|o| o.code == "qualifier_mismatch")
    );
}

#[test]
fn postfix_comparator_pairs_with_the_previous_figure() {
    // The scan pairs "or more" with the next figure, so a postfix comparator is held open.
    let c = number("5 or more staff", q("5 or more staff, 3 managers"));
    assert_eq!(status(&c), (ClaimStatus::Unverified, "qualifier_mismatch"));
}

#[test]
fn changed_subject_word_is_not_passed() {
    assert_figure(
        &number("net revenue 1,250", q("gross revenue 1,250")),
        (Inconclusive, "subject_not_in_source"),
    );
}

#[test]
fn latin_word_is_whole_word() {
    assert_figure(
        &number(
            "Entity b revenue 1,250 baht",
            q("Entity revenue 1,250 baht"),
        ),
        (Inconclusive, "subject_not_in_source"),
    );
}

/// A figure's Thai subject word ends where the source's Thai run ends: `รายได้` is not
/// `รายได้สุทธิ` (issue #171, F12).
#[test]
fn thai_subject_that_is_a_prefix_of_a_longer_word_is_held() {
    assert_figure(
        &number("รายได้ 1,250", q("รายได้สุทธิ 1,250")),
        (Inconclusive, "subject_not_in_source"),
    );
}

#[test]
fn quote_that_cuts_a_number_or_date_is_not_passed() {
    let rows = [
        (
            ClaimKind::Number,
            "งบประมาณ 12",
            "งบประมาณ 12",
            "งบประมาณ 12,500 บาท",
        ),
        (
            ClaimKind::Number,
            "total revenue 1,250 baht",
            "1,250 baht total revenue",
            "11,250 baht total revenue",
        ),
        (
            ClaimKind::Date,
            "ประชุม 1 ต.ค. 2568",
            "1 ต.ค. 2568 ประชุม",
            "11 ต.ค. 2568 ประชุม",
        ),
        (
            ClaimKind::Number,
            "วาระที่ 3 อนุมัติงบ 3,450",
            "วาระที่ 3",
            "วาระที่ 31 อนุมัติงบ 3,450",
        ),
        // Thai digits, a scale word and a percent sign cut.
        (ClaimKind::Number, "งบ 1,250 บาท", "งบ ๑,๒", "งบ ๑,๒๕๐ บาท"),
        (
            ClaimKind::Number,
            "งบ 1,250 ล",
            "งบ 1,250 ล",
            "งบ 1,250 ล้าน",
        ),
        (
            ClaimKind::Number,
            "growth 12.5",
            "growth 12.5",
            "growth 12.5%",
        ),
    ];
    for (kind, text, exact, block) in rows {
        let r = in_block(exact, block);
        assert!(boundary::cuts(&r, &scan_ctx()), "{exact:?} in {block:?}");
        let c = claim(kind, text, vec![r]);
        let want = match kind {
            ClaimKind::Date => CheckMethod::Date,
            _ => CheckMethod::Number,
        };
        let found = checks(&c);
        let cut: Vec<_> = found
            .iter()
            .filter(|o| FIGURE_METHODS.contains(&o.method))
            .collect();
        assert_eq!(cut.len(), 1, "{found:?}");
        assert_eq!(
            (cut[0].method, cut[0].verdict, cut[0].code),
            (want, Inconclusive, "quote_cuts_number")
        );
        assert_eq!(status(&c).0, ClaimStatus::Unverified, "{text}");
    }
}

#[test]
fn cuts_agrees_with_cite_widening() {
    let ctx = scan_ctx();
    let blocks = [
        "งบประมาณ 12,500 บาท และวาระที่ 31",
        "11 ต.ค. 2568 ประชุม 1,250 ล้าน",
        "growth 12.5% in ๑,๒๕๐ units",
    ];
    for block in blocks {
        let len = block.chars().count() as u32;
        for start in 0..len {
            for end in start + 1..=len {
                let r = in_block(
                    &block
                        .chars()
                        .skip(start as usize)
                        .take((end - start) as usize)
                        .collect::<String>(),
                    block,
                );
                let r = match r {
                    ResolvedRef::Ok {
                        exact,
                        block_text,
                        unit_context,
                        cell,
                        sheet,
                        quality,
                        ..
                    } => ResolvedRef::Ok {
                        exact,
                        block_text,
                        quote_start: start,
                        quote_end: end,
                        unit_context,
                        cell,
                        sheet,
                        quality,
                    },
                    stale => stale,
                };
                let widened = widen_to_tokens(block, start, end, &ctx).unwrap();
                assert_eq!(
                    boundary::cuts(&r, &ctx),
                    widened != (start, end),
                    "{block:?} {start}..{end}"
                );
            }
        }
    }
}

#[test]
fn quote_at_a_figure_edge_does_not_cut_and_long_block_counts_as_cut() {
    let r = in_block("งบประมาณ", "งบประมาณ 12,500 บาท");
    assert!(!boundary::cuts(&r, &scan_ctx()));
    let long = "ก".repeat(MAX_SCAN_CODE_POINTS + 1);
    let r = in_block("ก", &long);
    assert!(boundary::cuts(&r, &scan_ctx()));
}

#[test]
fn text_cells_are_never_compared_as_numbers() {
    let text = cell_quoting("รายได้", row(facts(CellKind::Text, Some("9,999")), "รายได้"));
    assert_figure(
        &number("รายได้ 9,999", text),
        (Unsupported, "number_not_in_source"),
    );
    let num = cell(row(number_cell("9999"), "รายได้"));
    assert_figure(&number("รายได้ 9,999", num), OK);
}

#[test]
fn bool_and_error_cells_are_never_numbers() {
    for c in [
        facts(CellKind::Bool, Some("TRUE")),
        facts(CellKind::Error, Some("#N/A")),
    ] {
        let r = cell(row(c, "flag"));
        assert_eq!(
            figure(&number("flag 1", r)),
            (Unsupported, "number_not_in_source")
        );
    }
}

#[test]
fn hidden_cell_on_a_full_ref_is_not_compared() {
    let mut c = row(number_cell("9999"), "รายได้");
    c.hidden = true;
    let found = number("รายได้ 9,999", cell(c));
    assert_figure(&found, (Inconclusive, "hidden_source"));
    assert!(of_method(&found, CheckMethod::Number).is_empty());
}

#[test]
fn text_too_long_to_scan_is_inconclusive() {
    let long = "ก".repeat(MAX_SCAN_CODE_POINTS + 1);
    let c = number(&long, q("รายได้ 1,250"));
    let found = checks(&c);
    assert!(
        found
            .iter()
            .any(|o| o.verdict == Inconclusive && o.code == "text_too_long"),
        "{found:?}"
    );
    assert_eq!(status(&c).0, ClaimStatus::Unverified);
}

#[test]
fn header_unit_scales_a_cell() {
    let header = |unit: &str| {
        let mut c = col(number_cell("1250"), "รายได้");
        c.header_unit = Some(unit.into());
        cell(c)
    };
    assert_figure(&number("รายได้ 1,250 ล้านบาท", header("ล้านบาท")), OK);
    // Held by the founder ruling of 2026-12-17: the scale word of a column header is not read.
    let mut c = col(number_cell("1250"), "รายได้ (ล้านบาท)");
    c.header_unit = Some("ล้านบาท".into());
    assert_figure(
        &number("รายได้ 1,250 ล้านบาท", cell(c)),
        (Inconclusive, "number_ambiguous"),
    );
    assert_figure(
        &number("รายได้ 1,250 ล้านบาท", header("ล้านบาท\u{E0041}")),
        (Inconclusive, "scale_unstated"),
    );
}

#[test]
fn bare_figure_quote_is_not_passed() {
    assert_figure(
        &number("รายได้รวม 1,250 ล้านบาท", q("1,250 ล้านบาท")),
        (Inconclusive, "subject_not_in_source"),
    );
}

#[test]
fn year_in_claim_is_not_a_quantity() {
    let c = number("รายได้ปี 2567 1,250 ล้านบาท", q("รายได้ปี 2567 1,250 ล้านบาท"));
    assert_figure(&c, OK);
    assert!(
        checks(&c)
            .iter()
            .all(|o| o.code != "claim_number_ambiguous")
    );
}

#[test]
fn ordinal_beside_a_figure_is_not_ambiguous() {
    // The ordinal stands before the figure: a figure after a Thai space would end its clause.
    let text = "วาระที่ 3 งบ 1,250 ล้านบาท";
    assert_figure(&number(text, q(text)), OK);
}

#[test]
fn number_inside_a_fact_claim_is_still_number_checked() {
    let c = claim(
        ClaimKind::Fact,
        "รายได้รวม 1,300 ล้าน",
        vec![q("รายได้รวม 1,254 ล้าน")],
    );
    assert_figure(&c, (Contradicted, "number_mismatch"));
    assert_eq!(status(&c), (ClaimStatus::Failed, "number_mismatch"));
}

#[test]
fn several_claim_figures_are_ambiguous() {
    for text in ["ratio 3:1", "Thailand 2024 revenue 1,250", "1 250 baht"] {
        let c = number(text, q(text));
        assert_figure(&c, (Inconclusive, "claim_number_ambiguous"));
        assert_eq!(
            status(&c),
            (ClaimStatus::Unverified, "claim_number_ambiguous")
        );
    }
}

#[test]
fn single_letter_scale_is_not_a_quantity() {
    let c = number("revenue 1.2 M", q("revenue 1.2 million"));
    assert!(
        checks(&c)
            .iter()
            .all(|o| !FIGURE_METHODS.contains(&o.method))
    );
    assert_eq!(status(&c), (ClaimStatus::Unverified, "needs_review"));
}

#[test]
fn number_claim_without_a_figure_needs_review() {
    let c = number("รายได้รวม", q("รายได้รวม 1,250 ล้านบาท"));
    assert!(
        checks(&c)
            .iter()
            .all(|o| !FIGURE_METHODS.contains(&o.method))
    );
    assert_eq!(status(&c), (ClaimStatus::Unverified, "needs_review"));
}

#[test]
fn uncited_claim_gets_no_checks() {
    let mut c = number("9999", q("9999"));
    c.cited = false;
    assert!(checks(&c).is_empty());
    c.refs.clear();
    assert!(checks(&c).is_empty());
    assert_eq!(status(&c), (ClaimStatus::Unverified, "uncited"));
}

#[test]
fn only_resolved_refs_are_compared() {
    let mut r = q("รายได้รวม 1,254 ล้าน");
    if let ResolvedRef::Ok { quality, .. } = &mut r {
        *quality = RefQuality::Generated;
    }
    let c = number("รายได้รวม 1,300 ล้าน", r);
    assert!(
        checks(&c)
            .iter()
            .all(|o| !FIGURE_METHODS.contains(&o.method))
    );
    assert_eq!(status(&c), (ClaimStatus::Unverified, "source_generated"));
}

// ---------------------------------------------------------------- signs and ratios

#[test]
fn sign_trap_never_passes() {
    for (text, source, want) in [
        (
            "profit 5",
            "profit (5)",
            (ClaimStatus::Unverified, "number_ambiguous"),
        ),
        (
            "profit 5",
            "profit -5",
            (ClaimStatus::Failed, "number_mismatch"),
        ),
        (
            "profit 5",
            "profit negative 5",
            (ClaimStatus::Unverified, "number_ambiguous"),
        ),
        (
            "profit negative 5",
            "profit 5",
            (ClaimStatus::Unverified, "number_ambiguous"),
        ),
        (
            "กำไร 1,250",
            "กำไร (1,250)",
            (ClaimStatus::Failed, "number_mismatch"),
        ),
    ] {
        let c = number(text, q(source));
        assert_eq!(status(&c), want, "{text} / {source}");
    }
    assert_figure(
        &number("profit 5", q("profit negative 5")),
        (Inconclusive, "number_ambiguous"),
    );
    assert_figure(
        &number("กำไร 1,250", q("กำไร (1,250)")),
        (Contradicted, "number_mismatch"),
    );
    // A true loss claim against an accounting negative is never failed.
    let c = number("ขาดทุน 1,250", q("ขาดทุน (1,250)"));
    assert_figure(&c, (Inconclusive, "sign_differs"));
    assert_eq!(status(&c), (ClaimStatus::Unverified, "sign_differs"));
}

#[test]
fn ratio_trap_never_passes() {
    let c = number("ratio 3:1", q("ratio 1:3"));
    assert_eq!(
        status(&c),
        (ClaimStatus::Unverified, "claim_number_ambiguous")
    );
    // A fraction reads as two codes: no figure to check.
    let c = number("share 1/3", q("share 3/1"));
    assert_eq!(status(&c), (ClaimStatus::Unverified, "needs_review"));
}

// ---------------------------------------------------------------- dates

#[test]
fn date_checks_table() {
    let rows = [
        ("ประชุมวันที่ 1 ต.ค. 2568", q("ประชุมวันที่ 1 October 2025"), OK),
        (
            "ประชุมวันที่ 1 ต.ค. 68",
            q("ประชุมวันที่ 1 ต.ค. 2568"),
            (Inconclusive, "date_ambiguous"),
        ),
        ("งบ ปีงบประมาณ 2569", q("งบ FY2026"), OK),
        (
            "ประชุมวันที่ 2 ต.ค. 2568",
            q("ประชุมวันที่ 1 ต.ค. 2568"),
            (Contradicted, "date_mismatch"),
        ),
        (
            "ประชุม 1 ต.ค. 2568",
            in_block("1 ต.ค. 2568 ประชุม", "11 ต.ค. 2568 ประชุม"),
            (Inconclusive, "quote_cuts_number"),
        ),
        (
            "ประชุม ปี 2567-2568",
            q("ประชุม ปี 2567"),
            (Inconclusive, "date_ambiguous"),
        ),
        (
            "ประชุมวันที่ 1 ต.ค. 2568",
            q("ประชุมวันที่ เดือนหน้า"),
            (Unsupported, "date_not_in_source"),
        ),
        (
            "งบ ปีงบประมาณ 2568",
            q("งบ ปีปฏิทิน 2568"),
            (Inconclusive, "period_kind_differs"),
        ),
        (
            "งบ ปีงบประมาณ 2568",
            q("งบ ปี 2568"),
            (Inconclusive, "period_ambiguous"),
        ),
        // A month and a day do not compare.
        (
            "ประชุม ต.ค. 2568",
            q("ประชุม 1 ต.ค. 2568"),
            (Unsupported, "date_not_in_source"),
        ),
        ("ประชุม 1 ต.ค. 2568", q("ประชุมใหญ่ 1 ต.ค. 2568"), OK),
        (
            "ประชุมใหญ่ 1 ต.ค. 2568",
            q("ประชุม 1 ต.ค. 2568"),
            (Inconclusive, "subject_not_in_source"),
        ),
        (
            "1 ต.ค. 2568",
            q("ประชุม 1 ต.ค. 2568"),
            (Inconclusive, "subject_not_in_source"),
        ),
    ];
    for (text, r, want) in rows {
        assert_figure(&date(text, r), want);
    }
    let c = number("รายได้ ค.ศ. 2567 1,250", q("รายได้ พ.ศ. 2567 1,250"));
    assert_figure(&c, (Contradicted, "period_mismatch"));
}

#[test]
fn comparator_holds_a_date_mismatch_open() {
    let c = date("ประชุมไม่เกินวันที่ 2 ต.ค. 2568", q("ประชุมไม่เกินวันที่ 1 ต.ค. 2568"));
    assert_figure(&c, (Inconclusive, "date_mismatch"));
    assert_eq!(status(&c), (ClaimStatus::Unverified, "date_mismatch"));
}

#[test]
fn date_claim_finds_its_date_among_several() {
    let mut c = facts(CellKind::Text, Some("ประชุมวันที่ 1 ต.ค. 2568"));
    c.row_header = Some("5 ต.ค. 2568".into());
    let r = cell(c);
    assert_figure(&date("ประชุมวันที่ 1 ต.ค. 2568", r), OK);
}

fn serial(y: i32, m: u32, d: u32, date1904: bool) -> String {
    let day = chrono::NaiveDate::from_ymd_opt(y, m, d).unwrap();
    let s = date_to_serial(day.and_hms_opt(0, 0, 0).unwrap(), date1904).unwrap();
    format!("{s}")
}

#[test]
fn date_cell_compares_as_a_date() {
    let date_cell = |cached: &str, date1904: bool| {
        let mut c = row(fmt(number_cell(cached), "d/m/yyyy"), "ประชุมวันที่");
        c.date1904 = date1904;
        cell(c)
    };
    let s = serial(2025, 10, 1, false);
    assert_figure(&date("ประชุมวันที่ 1 ต.ค. 2568", date_cell(&s, false)), OK);
    assert_figure(
        &date("ประชุมวันที่ 1 ต.ค. 2568", date_cell(&s, true)),
        (Contradicted, "date_mismatch"),
    );
    let s1904 = serial(2025, 10, 1, true);
    assert_figure(&date("ประชุมวันที่ 1 ต.ค. 2568", date_cell(&s1904, true)), OK);
    // Excel's 29 February 1900 is no day: never a pass, never a failure.
    assert_figure(
        &date("ประชุมวันที่ 1 ต.ค. 2568", date_cell("60", false)),
        (Unsupported, "date_not_in_source"),
    );
}

// ---------------------------------------------------------------- cells

#[test]
fn formula_without_cache_and_untrusted_cache_are_inconclusive() {
    let mut not_calculated = row(facts(CellKind::Number, None), "รายได้");
    not_calculated.formula = Some("SUM(B1:B3)".into());
    let r = cell_quoting("", not_calculated);
    let c = number("รายได้ 9,999", r);
    assert_figure(&c, (Inconclusive, "cell_not_calculated"));
    assert_eq!(status(&c).0, ClaimStatus::Unverified);

    let mut untrusted = row(number_cell("9999"), "รายได้");
    untrusted.formula = Some("SUM(B1:B3)".into());
    untrusted.cache_untrusted = true;
    let c = number("รายได้ 9,999", cell(untrusted));
    assert_figure(&c, (Inconclusive, "cell_cache_untrusted"));
    assert_eq!(status(&c).0, ClaimStatus::Unverified);

    // A value cell of a recalculated workbook is trusted.
    let c = number("รายได้ 9,999", cell(row(number_cell("9999"), "รายได้")));
    assert_eq!(status(&c), (ClaimStatus::Passed, "checked"));
}

// ---------------------------------------------------------------- arithmetic

/// Held by design under the founder ruling of 2026-12-16, not a wrong pass: a true sum of
/// operands that carry words the claim does not state (`travel`, `food`).
#[test]
fn sums_of_differently_labelled_items_are_held() {
    let c = derived(
        "total 30",
        DeriveOp::Sum,
        vec![q("travel 10"), q("food 20")],
    );
    assert_eq!(status(&c), (ClaimStatus::Unverified, "number_ambiguous"));
}

#[test]
fn derived_sum_rolls_up_in_one_comparison() {
    // The operands state the claim's word: differently labelled operands (`travel`, `food`) are
    // held since round 6 (see `sums_of_differently_labelled_items_are_held`).
    let refs = || vec![q("total 10"), q("total 20")];
    let c = derived("total 30", DeriveOp::Sum, refs());
    assert_eq!(status(&c), (ClaimStatus::Passed, "checked"));
    let arith = of_method(&c, CheckMethod::Arithmetic);
    assert_eq!(arith.len(), 1);
    assert_eq!(arith[0].basis, Basis::Derived);
    let c = derived("total 31", DeriveOp::Sum, refs());
    assert_eq!(status(&c), (ClaimStatus::Failed, "arithmetic_mismatch"));
    assert!(of_method(&c, CheckMethod::Number).is_empty());
    assert!(checks(&c).iter().all(|o| o.code != "number_mismatch"));
}

#[test]
fn percent_change_and_division_by_zero() {
    let c = derived(
        "growth 50%",
        DeriveOp::PercentChange,
        vec![q("growth base 10"), q("growth now 15")],
    );
    assert_figure(&c, (Supported, "checked"));
    let c = derived(
        "growth 50%",
        DeriveOp::PercentChange,
        vec![q("growth base 0"), q("growth now 15")],
    );
    assert_figure(&c, (Inconclusive, "division_by_zero"));
}

#[test]
fn derived_operations() {
    let pair = || vec![q("sales 15"), q("sales 10")];
    let rows = [
        ("sales difference 5", DeriveOp::Difference, OK),
        ("sales 1.5", DeriveOp::Ratio, OK),
        ("sales share 150%", DeriveOp::Share, OK),
        (
            "sales difference 6",
            DeriveOp::Difference,
            (Contradicted, "arithmetic_mismatch"),
        ),
    ];
    for (text, op, want) in rows {
        assert_figure(&derived(text, op, pair()), want);
    }
}

#[test]
fn direction_word_must_match_the_sign() {
    let ops = || vec![q("ยอดขาย 15"), q("ยอดขาย 10")];
    let up = derived("ยอดขาย เพิ่มขึ้น 33.3%", DeriveOp::PercentChange, ops());
    assert_figure(&up, (Contradicted, "arithmetic_mismatch"));
    let down = derived("ยอดขาย ลดลง 33.3%", DeriveOp::PercentChange, ops());
    assert_figure(&down, OK);
    let unsaid = derived("ยอดขาย 33.3%", DeriveOp::PercentChange, ops());
    assert_figure(&unsaid, (Inconclusive, "arithmetic_mismatch"));
}

#[test]
fn operands_must_agree_and_resolve() {
    let c = derived(
        "total 1,210",
        DeriveOp::Sum,
        vec![q("travel 1,200 บาท"), q("food 10 USD")],
    );
    assert_figure(&c, (Inconclusive, "operand_units_differ"));
    let mut hidden = q("food 20");
    if let ResolvedRef::Ok { quality, .. } = &mut hidden {
        *quality = RefQuality::Hidden;
    }
    let c = derived("total 30", DeriveOp::Sum, vec![q("travel 10"), hidden]);
    assert_figure(&c, (Inconclusive, "operand_missing"));
    assert_eq!(status(&c), (ClaimStatus::Unverified, "hidden_source"));
    let c = derived(
        "total 30",
        DeriveOp::Sum,
        vec![q("travel 10"), q("food none")],
    );
    assert_figure(&c, (Inconclusive, "operand_missing"));
    // An operand's subject must hold the claim's words.
    let c = derived(
        "Entity B total 30",
        DeriveOp::Sum,
        vec![q("Entity A travel 10"), q("Entity A food 20")],
    );
    assert_figure(&c, (Inconclusive, "subject_not_in_source"));
    let c = derived(
        "Entity B total 31",
        DeriveOp::Sum,
        vec![q("Entity A travel 10"), q("Entity A food 20")],
    );
    assert_eq!(
        status(&c),
        (ClaimStatus::Unverified, "subject_not_in_source")
    );
}

#[test]
fn derived_claim_unit_must_match_its_operands() {
    let baht = || vec![q("total 10 บาท"), q("total 20 บาท")];
    let c = derived("total 30 USD", DeriveOp::Sum, baht());
    assert_figure(&c, (Inconclusive, "operand_units_differ"));
    assert_eq!(
        status(&c),
        (ClaimStatus::Unverified, "operand_units_differ")
    );
    assert_figure(&derived("total 30 บาท", DeriveOp::Sum, baht()), OK);
    let c = derived(
        "growth 50 บาท",
        DeriveOp::PercentChange,
        vec![q("growth base 10"), q("growth now 15")],
    );
    assert_figure(&c, (Inconclusive, "operand_units_differ"));
    let c = derived(
        "sales 1.5%",
        DeriveOp::Ratio,
        vec![q("sales 15"), q("sales 10")],
    );
    assert_figure(&c, (Inconclusive, "operand_units_differ"));
}

/// A derive that names one ref twice counts one figure twice: refused, never computed.
#[test]
fn repeated_operand_is_refused() {
    let repeated = |op, args: Vec<u8>, text: &str, source: &str| ClaimInput {
        derive: Some(Derive { op, args }),
        ..claim(ClaimKind::Number, text, vec![q(source)])
    };
    for c in [
        repeated(DeriveOp::Sum, vec![0; 2000], "travel 20000", "travel 10"),
        repeated(
            DeriveOp::Sum,
            vec![0, 0],
            "budget total 2,500",
            "budget 1,250",
        ),
        repeated(
            DeriveOp::Share,
            vec![0, 0],
            "ส่วนแบ่งตลาด 100%",
            "ส่วนแบ่งตลาด 1,250",
        ),
        repeated(
            DeriveOp::PercentChange,
            vec![0, 0],
            "sales change 0%",
            "sales 1,250",
        ),
    ] {
        assert_figure(&c, (Inconclusive, "operand_missing"));
        assert_eq!(status(&c), (ClaimStatus::Unverified, "operand_missing"));
    }
    assert!(
        !Derive {
            op: DeriveOp::Sum,
            args: vec![0, 0]
        }
        .indices_in(1)
    );
    assert!(
        !Derive {
            op: DeriveOp::Share,
            args: vec![1, 1]
        }
        .indices_in(2)
    );
    assert!(
        Derive {
            op: DeriveOp::Sum,
            args: vec![0, 1]
        }
        .indices_in(2)
    );
}

// ---------------------------------------------------------------- fix round 1

fn with_header_unit(mut c: CellFacts, unit: &str) -> CellFacts {
    c.header_unit = Some(unit.into());
    c
}

#[test]
fn header_negation_or_comparator_is_not_passed() {
    let mismatch = (ClaimStatus::Unverified, "qualifier_mismatch");
    let rows = [
        (
            "อนุมัติงบประมาณ 1,250 ล้านบาท",
            cell(with_header_unit(
                row(number_cell("1250"), "ไม่อนุมัติงบประมาณ"),
                "ล้านบาท",
            )),
        ),
        (
            "approved budget 1,250",
            cell(row(number_cell("1250"), "budget not approved")),
        ),
        (
            "budget 1,250",
            cell(row(number_cell("1250"), "budget at most")),
        ),
        (
            "budget 1,250",
            cell(col(row(number_cell("1250"), "budget"), "at least")),
        ),
        (
            "งบประมาณ 1,250 ล้านบาท",
            cell(with_header_unit(
                row(number_cell("1250"), "งบประมาณไม่เกิน"),
                "ล้านบาท",
            )),
        ),
    ];
    for (text, r) in rows {
        let c = number(text, r);
        assert_eq!(status(&c), mismatch, "{text}");
        assert!(
            of_method(&c, CheckMethod::Qualifier)
                .iter()
                .any(|o| o.code == "qualifier_mismatch")
        );
    }
    // A header with no qualifier passes.
    let c = number("budget 1,250", cell(row(number_cell("1250"), "budget")));
    assert_eq!(status(&c), (ClaimStatus::Passed, "checked"));
    // Dates.
    let s = serial(2025, 10, 1, false);
    let r = cell(row(fmt(number_cell(&s), "d/m/yyyy"), "ไม่ได้ประชุมวันที่"));
    assert_eq!(status(&date("ประชุมวันที่ 1 ต.ค. 2568", r)), mismatch);
    // Operands.
    let c = derived(
        "total 30",
        DeriveOp::Sum,
        vec![
            cell(row(number_cell("10"), "total not approved")),
            q("total 20"),
        ],
    );
    assert_eq!(status(&c), mismatch);
}

#[test]
fn profit_or_loss_line_needs_a_negative_figure_for_a_loss() {
    let held = (Inconclusive, "sign_differs");
    for (text, r) in [
        ("net loss 1,250", q("net profit (loss) 1,250")),
        ("net loss 1,250", q("net profit/(loss) 1,250")),
        ("ขาดทุน 1,250 ล้านบาท", q("กำไร (ขาดทุน) 1,250 ล้านบาท")),
        ("ขาดทุน 1,250", q("กำไร(ขาดทุน)สุทธิ 1,250")),
        (
            "ขาดทุน 1,250 ล้านบาท",
            cell(with_header_unit(
                row(number_cell("1250"), "กำไร (ขาดทุน)"),
                "ล้านบาท",
            )),
        ),
    ] {
        let c = number(text, r);
        assert_figure(&c, held);
        assert_eq!(
            status(&c),
            (ClaimStatus::Unverified, "sign_differs"),
            "{text}"
        );
    }
    // A negative figure on the line is the loss.
    for (text, r) in [
        (
            "ขาดทุน 1,250 ล้านบาท",
            cell(with_header_unit(
                row(number_cell("-1250"), "กำไร (ขาดทุน)"),
                "ล้านบาท",
            )),
        ),
        ("net loss 1,250", q("net profit (loss) (1,250)")),
    ] {
        assert_figure(&number(text, r), OK);
    }
    // A profit claim on the line keeps its plain reading.
    assert_figure(&number("กำไร 1,250", q("กำไร (ขาดทุน) 1,250")), OK);
}

#[test]
fn figure_binds_to_its_own_words() {
    let other_row = (Inconclusive, "subject_not_in_source");
    for (text, source) in [
        ("revenue 1,250", "revenue 1,300 cost 1,250"),
        (
            "รายได้ 1,250 ล้านบาท",
            "รายได้ 1,300 ล้านบาท ค่าใช้จ่าย 1,250 ล้านบาท",
        ),
        ("revenue 1,250", "cost 1,250 revenue 900"),
    ] {
        assert_figure(&number(text, q(source)), other_row);
    }
    for (text, source) in [
        ("revenue 1,250", "revenue 1,250 cost 1,300"),
        // A quote that opens with a figure puts each figure's words after it.
        ("staff 5", "5 staff and 3 managers"),
        ("managers 3", "5 staff and 3 managers"),
        ("revenue 1,250", "cost 900, revenue 1,250"),
    ] {
        assert_figure(&number(text, q(source)), OK);
    }
    // Held by the founder ruling of 2026-12-17: `200` is a bare figure beside `3,450`.
    assert_figure(
        &number("total 3,450", q("total 3,450 and 200")),
        (Inconclusive, "number_ambiguous"),
    );
    // A range or a factor qualifies both its figures.
    for (text, source) in [
        ("revenue 1,300", "revenue 1,250 to 1,300"),
        ("revenue 1,250", "revenue 1,250 to 1,300"),
        ("revenue 1,300", "revenue 1,250–1,300"),
        ("revenue 1,250", "revenue 1,000-1,250"),
        ("รายได้ 1,300 ล้านบาท", "รายได้ 1,250 ถึง 1,300 ล้านบาท"),
        ("revenue 1,250", "revenue between 1,250 and 1,300"),
        ("revenue 1,250", "revenue 1,250 x 2"),
    ] {
        let c = number(text, q(source));
        assert_eq!(
            status(&c),
            (ClaimStatus::Unverified, "qualifier_mismatch"),
            "{text} / {source}"
        );
    }
    // A sum's period and entity words must hold for every operand.
    let c = derived(
        "รายได้ปี 2567 รวม 30",
        DeriveOp::Sum,
        vec![q("รายได้ปี 2566 10"), q("รายได้ปี 2567 20")],
    );
    assert_figure(&c, (Inconclusive, "period_mismatch"));
    let c = derived(
        "Entity B total 30",
        DeriveOp::Sum,
        vec![q("Entity A travel 10"), q("Entity B food 20")],
    );
    assert_figure(&c, other_row);
    let c = derived(
        "รายได้ปี 2567 รวม 30",
        DeriveOp::Sum,
        vec![q("รายได้ปี 2567 10"), q("รายได้ปี 2567 20")],
    );
    assert_figure(&c, OK);
    // A percent change spans two periods: the union holds.
    let c = derived(
        "รายได้ เพิ่มขึ้น 50%",
        DeriveOp::PercentChange,
        vec![q("รายได้ปี 2566 10"), q("รายได้ปี 2567 15")],
    );
    assert_figure(&c, OK);
}

#[test]
fn capital_a_names_an_entity() {
    for (text, source) in [
        ("Entity A revenue 1,250 baht", "Entity B revenue 1,250 baht"),
        ("Plan A budget 1,250", "Plan B budget 1,250"),
        // An article in the source is not the entity letter.
        ("Plan A budget 1,250", "a plan budget 1,250"),
    ] {
        assert_figure(
            &number(text, q(source)),
            (Inconclusive, "subject_not_in_source"),
        );
    }
    assert_figure(
        &number(
            "Entity A revenue 1,250 baht",
            q("Entity A revenue 1,250 baht"),
        ),
        OK,
    );
    // The article stays a stop word.
    assert_figure(&number("a revenue of 1,250", q("revenue 1,250")), OK);
}

#[test]
fn percentage_points_are_not_percent() {
    for (text, source) in [
        ("margin up 2.5%", "margin up 2.5% points"),
        ("margin up 2.5%", "margin up 2.5% pp"),
        ("อัตรากำไร เพิ่มขึ้นร้อยละ 2.5", "อัตรากำไร เพิ่มขึ้นร้อยละ 2.5 จุด"),
    ] {
        assert_figure(&number(text, q(source)), (Inconclusive, "scale_unstated"));
    }
    assert_figure(
        &number("margin up 2.5% points", q("margin up 2.5% points")),
        OK,
    );
}

#[test]
fn operand_scales_are_compared_like_a_number() {
    for (text, refs) in [
        ("total 30 ล้าน", vec![q("total 10"), q("total 20")]),
        ("total 30 ล้านบาท", vec![q("total 10 ล้านบาท"), q("total 20")]),
    ] {
        let c = derived(text, DeriveOp::Sum, refs);
        assert_figure(&c, (Inconclusive, "scale_unstated"));
    }
    let c = derived(
        "total 30 ล้าน",
        DeriveOp::Sum,
        vec![q("total 10 ล้าน"), q("total 20 ล้าน")],
    );
    assert_figure(&c, OK);
    let c = derived(
        "total 30,000,000",
        DeriveOp::Sum,
        vec![q("total 10 ล้าน"), q("total 20 ล้าน")],
    );
    assert_figure(&c, OK);
}

#[test]
fn refs_past_the_cap_are_not_compared() {
    let refs: Vec<ResolvedRef> = (0..17).map(|_| q("รายได้ 1,250")).collect();
    let c = claim(ClaimKind::Number, "รายได้ 1,250", refs);
    let found = checks(&c);
    let numbers: Vec<_> = found
        .iter()
        .filter(|o| o.method == CheckMethod::Number)
        .collect();
    assert_eq!(numbers.len(), 17);
    assert_eq!(numbers.iter().filter(|o| o.code == "checked").count(), 16);
    let capped: Vec<_> = numbers
        .iter()
        .filter(|o| o.code == "too_many_refs")
        .collect();
    assert_eq!(capped.len(), 1);
    assert_eq!(
        (capped[0].verdict, capped[0].ref_ordinal),
        (Inconclusive, Some(16))
    );
    assert_eq!(status(&c), (ClaimStatus::Unverified, "too_many_refs"));
    let refs: Vec<ResolvedRef> = (0..17).map(|_| q("travel 1")).collect();
    let c = derived("travel 17", DeriveOp::Sum, refs);
    assert_figure(&c, (Inconclusive, "too_many_refs"));
}

#[test]
fn one_significant_digit_does_not_absorb_a_finer_source() {
    for (text, source) in [
        ("รายได้ 2 พันล้านบาท", "รายได้ 1,500 ล้านบาท"),
        ("revenue 1 billion", "revenue 1,499 million"),
        ("revenue 5", "revenue 5.2"),
    ] {
        assert_figure(
            &number(text, q(source)),
            (Inconclusive, "precision_differs"),
        );
    }
    assert_figure(&number("revenue 2 billion", q("revenue 2,000 million")), OK);
    assert_figure(&number("revenue 5", q("revenue 5")), OK);
}

#[test]
fn operands_are_read_in_order() {
    // (b - a) / a over a negative base reads the direction backwards: held open.
    for text in ["growth 50%", "growth -50%"] {
        let c = derived(
            text,
            DeriveOp::PercentChange,
            vec![q("growth base -10"), q("growth now -15")],
        );
        assert_figure(&c, (Inconclusive, "arithmetic_mismatch"));
    }
    let c = derived(
        "growth 50%",
        DeriveOp::PercentChange,
        vec![q("growth now 15"), q("growth base 10")],
    );
    assert_figure(&c, (Inconclusive, "operand_order"));
    let c = derived(
        "sales difference 5",
        DeriveOp::Difference,
        vec![q("sales 10"), q("sales 15")],
    );
    assert_figure(&c, (Inconclusive, "operand_order"));
    let c = derived(
        "sales 1.5",
        DeriveOp::Ratio,
        vec![q("sales 10"), q("sales 15")],
    );
    assert_figure(&c, (Inconclusive, "operand_order"));
}

#[test]
fn short_thai_sign_word_is_a_whole_word() {
    assert_figure(
        &number("ผลบวก 1,250", q("ผลบวก (1,250)")),
        (Contradicted, "number_mismatch"),
    );
}

#[test]
fn direction_and_ratio_words_are_the_operation() {
    let ops = || vec![q("sales 20"), q("sales 10")];
    assert_figure(
        &derived("sales decreased 50%", DeriveOp::PercentChange, ops()),
        OK,
    );
    assert_figure(
        &derived("sales fell 50%", DeriveOp::PercentChange, ops()),
        OK,
    );
    assert_figure(&derived("sales ratio 2", DeriveOp::Ratio, ops()), OK);
    assert_figure(&derived("sales อัตราส่วน 2", DeriveOp::Ratio, ops()), OK);
    let up = || vec![q("sales 10"), q("sales 20")];
    assert_figure(
        &derived("sales rose 100%", DeriveOp::PercentChange, up()),
        OK,
    );
}

#[test]
fn ranges_with_unit_words_still_join() {
    for (text, source) in [
        ("revenue 1,250 baht", "revenue 1,250 baht to 1,300 baht"),
        ("รายได้ 1,250 บาท", "รายได้ 1,250 บาท ถึง 1,300 บาท"),
        ("อัตรา ร้อยละ 5", "อัตรา ร้อยละ 5 ถึงร้อยละ 7"),
        (
            "revenue 1,250 baht",
            "revenue between 1,250 baht and 1,300 baht",
        ),
    ] {
        assert_eq!(
            status(&number(text, q(source))),
            (ClaimStatus::Unverified, "qualifier_mismatch"),
            "{text} / {source}"
        );
    }
    assert_figure(
        &number("margin up 2.5%", q("margin up 2.5 percent points")),
        (Inconclusive, "scale_unstated"),
    );
}

#[test]
fn each_clause_separator_bounds_a_figure() {
    // Without a separator the word belongs to the figure after it.
    assert_figure(&number("note 1,250", q("revenue 900 note cost 1,250")), OK);
    for sep in [",", ";", ".", "\n", " และ", " แต่", " while", " whereas"] {
        let source = format!("revenue 900 note{sep} cost 1,250");
        assert_figure(
            &number("note 1,250", q(&source)),
            (Inconclusive, "subject_not_in_source"),
        );
    }
    // The dots of a Thai date are not separators. Held by the founder ruling of 2026-12-17: the
    // other figure's label `ค่าใช้จ่าย` is a sign pair's other word, read only in brackets.
    assert_figure(
        &number("รายได้ 1,250", q("ค่าใช้จ่าย 900 รายได้ ต.ค. 2567 1,250")),
        (Inconclusive, "number_ambiguous"),
    );
    // A run the scan cannot read still bounds its neighbour's part.
    assert_figure(
        &number("revenue 1,250", q("revenue 1.2 M cost 1,250")),
        (Inconclusive, "subject_not_in_source"),
    );
    // A value the quote holds twice matches the figure whose part holds the words.
    assert_figure(&number("revenue 1,250", q("cost 1,250 revenue 1,250")), OK);
}

#[test]
fn fix_round_edges() {
    // One significant digit in a derived claim.
    let c = derived(
        "รวม 2 พันล้านบาท",
        DeriveOp::Sum,
        vec![q("ค่าเดินทาง 700 ล้านบาท"), q("ค่าอาหาร 800 ล้านบาท")],
    );
    assert_figure(&c, (Inconclusive, "precision_differs"));
    // A capital A behind an invisible character is still the entity letter.
    assert_figure(
        &number(
            "Entity \u{200B}A revenue 1,250 baht",
            q("Entity B revenue 1,250 baht"),
        ),
        (Inconclusive, "subject_not_in_source"),
    );
    // A sheet name does not make a line a profit-or-loss line.
    // Held since round 6: the sheet name is a word the claim does not state.
    let r = with_sheet(q("ขาดทุน 1,250"), "งบกำไรขาดทุน");
    assert_figure(
        &number("ขาดทุน 1,250", r),
        (Inconclusive, "number_ambiguous"),
    );
    // In a change the operands' scales cancel: a wrong change is contradicted.
    let c = derived(
        "growth 50%",
        DeriveOp::PercentChange,
        vec![q("growth base 10 ล้าน"), q("growth now 20 ล้าน")],
    );
    assert_figure(&c, (Contradicted, "arithmetic_mismatch"));
}

// ---------------------------------------------------------------- fix round 2

#[test]
fn only_a_gain_then_loss_label_reads_a_bracket_as_a_loss() {
    let held = (Inconclusive, "sign_differs");
    for (text, r) in [
        (
            "ขาดทุน จากการจำหน่ายสินทรัพย์ 1,250",
            q("ขาดทุน (กำไร) จากการจำหน่ายสินทรัพย์ (1,250)"),
        ),
        (
            "ขาดทุน 1,250",
            cell(row(number_cell("-1250"), "(กำไร) ขาดทุน")),
        ),
        ("net loss 1,250", q("net loss (income) (1,250)")),
        (
            "loss on disposal of assets 1,250",
            q("loss (gain) on disposal of assets (1,250)"),
        ),
    ] {
        let c = number(text, r);
        assert_figure(&c, held);
        assert_eq!(
            status(&c),
            (ClaimStatus::Unverified, "sign_differs"),
            "{text}"
        );
    }
    // A gain in another clause names no profit-or-loss line: no figure equals the claim.
    assert_figure(
        &number("loss 1,250", q("gain on sale 300, loss (1,250)")),
        (Unsupported, "number_not_in_source"),
    );
    for (text, r) in [
        ("net loss 1,250", q("net profit (loss) (1,250)")),
        ("net loss 1,250", q("net income (loss) (1,250)")),
        (
            "ขาดทุน 1,250 ล้านบาท",
            cell(with_header_unit(
                row(number_cell("-1250"), "กำไร (ขาดทุน)"),
                "ล้านบาท",
            )),
        ),
    ] {
        assert_figure(&number(text, r), OK);
    }
    // Held by the founder ruling of 2026-12-17: only the bracket form `A (B)` reads the pair's
    // other word, and `profit/(loss)` has a slash between the two.
    assert_figure(
        &number("net loss 1,250", q("net profit/(loss) (1,250)")),
        (Inconclusive, "number_ambiguous"),
    );
}

#[test]
fn a_change_needs_a_direction_it_can_read() {
    let held = (Inconclusive, "arithmetic_mismatch");
    let change =
        |text: &str, a: &str, b: &str| derived(text, DeriveOp::PercentChange, vec![q(a), q(b)]);
    for c in [
        change(
            "net profit decreased 50%",
            "net profit -10",
            "net profit -5",
        ),
        change(
            "net profit decreased 150%",
            "net profit -10",
            "net profit 5",
        ),
        change(
            "net profit increased 150%",
            "net profit -10",
            "net profit 5",
        ),
    ] {
        assert_figure(&c, held);
        assert_eq!(status(&c).0, ClaimStatus::Unverified);
    }
    // A bracketed operand read two ways is not computed.
    assert_figure(
        &change("กำไรสุทธิ ลดลง 50%", "กำไรสุทธิ (10)", "กำไรสุทธิ (5)"),
        (Inconclusive, "number_ambiguous"),
    );
    let diff = |text: &str, a: &str, b: &str| derived(text, DeriveOp::Difference, vec![q(a), q(b)]);
    // a is the earlier value: a fall needs b below a.
    // A direction word that goes the other way, once the change is bound, contradicts (R13).
    let against = (Contradicted, "arithmetic_mismatch");
    assert_figure(&diff("sales fell 5", "sales 10", "sales 15"), against);
    assert_figure(&diff("sales fell 5", "sales 15", "sales 10"), OK);
    assert_figure(&diff("sales rose 5", "sales 10", "sales 15"), OK);
    assert_figure(&diff("sales rose 5", "sales 15", "sales 10"), against);
    // An inconsistent claim stays held.
    assert_figure(&diff("sales rose and fell 5", "sales 10", "sales 15"), held);
}

#[test]
fn many_equal_figures_are_capped() {
    let quote = "x 1; ".repeat(100);
    let c = number("cost 1", q(quote.trim_end()));
    assert_figure(&c, (Inconclusive, "number_ambiguous"));
    let quote = "x 1; ".repeat(10);
    let c = number("cost 1", q(quote.trim_end()));
    assert_figure(&c, (Inconclusive, "subject_not_in_source"));
}

#[test]
fn the_figure_part_is_read_from_the_block() {
    let miss = (Inconclusive, "subject_not_in_source");
    for (text, source) in [
        ("cost 1,300", "1. revenue 1,300 cost 1,250"),
        ("cost 1,300", "(1) revenue 1,300 cost 1,250"),
        ("cost 1,300", "1) revenue 1,300 cost 1,250"),
        ("cost 1,300", "2) revenue 1,300 cost 1,250"),
        (
            "ค่าใช้จ่าย 1,300 ล้านบาท",
            "1. รายได้ 1,300 ล้านบาท ค่าใช้จ่าย 1,250 ล้านบาท",
        ),
        (
            "ค่าใช้จ่าย 1,300 ล้านบาท",
            "๑. รายได้ 1,300 ล้านบาท ค่าใช้จ่าย 1,250 ล้านบาท",
        ),
        ("cost 1,300", "10% revenue 1,300 cost 1,250"),
        ("cost 1,250", "revenue 1,250, cost unchanged"),
        // Words on both sides of the figures: the claim's words before its figure are read in
        // the source figure's label side.
        ("cost 1,300", "revenue 1,300 cost 1,250 profit"),
    ] {
        assert_figure(&number(text, q(source)), miss);
    }
    // A quote cut past the figure's label.
    for (text, quote, block) in [
        ("cost 1,300", "1,300 cost 1,250", "revenue 1,300 cost 1,250"),
        ("cost 1,300", "1,300 cost", "revenue 1,300 cost 1,250"),
        (
            "ค่าใช้จ่าย 1,300 ล้านบาท",
            "1,300 ล้านบาท ค่าใช้จ่าย",
            "รายได้ 1,300 ล้านบาท ค่าใช้จ่าย 1,250 ล้านบาท",
        ),
        (
            "ค่าใช้จ่าย 1,300",
            "1,300 ค่าใช้จ่าย",
            "รายได้ 1,300 ค่าใช้จ่าย 1,250",
        ),
    ] {
        assert_figure(&number(text, in_block(quote, block)), miss);
    }
    // Words outside the quote never count.
    assert_figure(
        &number(
            "revenue 1,300",
            in_block("1,300", "revenue 1,300 cost 1,250"),
        ),
        miss,
    );
    for (text, source) in [
        ("revenue 1,300", "1. revenue 1,300 cost 1,250"),
        ("revenue 1,300", "1,300 revenue 1,250 cost"),
        ("revenue 1,300", "revenue 1,300 cost 1,250"),
        ("growth 10%", "10% growth"),
    ] {
        assert_figure(&number(text, q(source)), OK);
    }
}

#[test]
fn more_points_ranges_and_entity_letters() {
    for source in [
        "margin up 2.5% pts",
        "margin up 2.5 %pts",
        "margin up 2.5%-pts",
        "margin up 2.5% pct pts",
        "margin up 2.5% pt",
    ] {
        assert_figure(
            &number("margin up 2.5%", q(source)),
            (Inconclusive, "scale_unstated"),
        );
    }
    for source in ["rate 25 bps", "rate 25 bp", "rate 25 basis points"] {
        assert_figure(
            &number("rate 0.25%", q(source)),
            (Inconclusive, "scale_unstated"),
        );
    }
    for (text, source) in [
        ("revenue 1,250", "revenue 1,250 or 1,300"),
        ("revenue 1,250", "revenue either 1,250 or 1,300"),
        ("revenue 1,250", "revenue 1,250 through 1,300"),
        ("revenue 1,250", "revenue 1,250 until 1,300"),
        ("รายได้ 1,250", "รายได้ 1,250 หรือ 1,300"),
        ("รายได้ 1,250", "รายได้ 1,250 จนถึง 1,300"),
    ] {
        assert_eq!(
            status(&number(text, q(source))),
            (ClaimStatus::Unverified, "qualifier_mismatch"),
            "{text} / {source}"
        );
    }
    assert_figure(
        &number("plan a budget 1,250", q("Plan B budget 1,250")),
        (Inconclusive, "subject_not_in_source"),
    );
    assert_figure(&number("plan a budget 1,250", q("Plan A budget 1,250")), OK);
    let c = derived(
        "Entity B revenue change 50%",
        DeriveOp::PercentChange,
        vec![q("Entity A revenue 10"), q("Entity B revenue 15")],
    );
    assert_figure(&c, (Inconclusive, "subject_not_in_source"));
}

#[test]
fn a_header_date_is_bound_to_its_field() {
    let mut c = facts(CellKind::Text, Some("ประชุม 1 ต.ค. 2568"));
    c.row_header = Some("สัมมนา 5 ต.ค. 2568".into());
    assert_figure(
        &date("สัมมนา 1 ต.ค. 2568", cell(c)),
        (Inconclusive, "subject_not_in_source"),
    );
}

#[test]
fn fix_round_2_edges() {
    // A lone figure contradicts only through its own clause.
    assert_figure(
        &number("cost 1,300", q("revenue 1,250, cost unchanged")),
        (Inconclusive, "subject_not_in_source"),
    );
    // A date in a text cell's quote takes the words of the cell's headers.
    let mut c = facts(CellKind::Text, Some("1 ต.ค. 2568"));
    c.row_header = Some("วันประชุม".into());
    assert_figure(&date("วันประชุม 1 ต.ค. 2568", cell(c)), OK);
    // A quote whose figure is not the block's text there is not located.
    let r = ResolvedRef::Ok {
        exact: "revenue 1,250".into(),
        block_text: "revenue ๑,๒๕๐".into(),
        quote_start: 0,
        quote_end: 13,
        unit_context: None,
        cell: None,
        sheet: None,
        quality: RefQuality::Full,
    };
    assert_figure(
        &number("revenue 1,250", r),
        (Inconclusive, "subject_not_in_source"),
    );
    // A list marker or a leading percent opens no part.
    for source in [
        "(1) revenue 1,300 cost 1,250",
        "1) revenue 1,300 cost 1,250",
        "10% revenue 1,300 cost 1,250",
    ] {
        assert_figure(&number("revenue 1,300", q(source)), OK);
    }
    // Only the first 64 equal figures are tried.
    let late = format!("{}cost 1", "x 1; ".repeat(64));
    assert_figure(
        &number("cost 1", q(&late)),
        (Inconclusive, "number_ambiguous"),
    );
    let early = format!("{}cost 1", "x 1; ".repeat(63));
    assert_figure(&number("cost 1", q(&early)), OK);
}

// ---------------------------------------------------------------- fix round 3

#[test]
fn a_one_figure_clause_is_read_like_any_other() {
    let miss = (Inconclusive, "subject_not_in_source");
    for (text, source) in [
        ("ค่าใช้จ่าย 1,250 ล้านบาท", "รายได้ 1,250 ล้านบาท ค่าใช้จ่ายคงที่"),
        ("ค่าใช้จ่าย 1,250", "รายได้ 1,250 ส่วนค่าใช้จ่ายคงที่"),
        ("costs 1,250", "revenue 1,250 and costs unchanged"),
        ("cost 1,250", "revenue 1,250 but cost unchanged"),
        ("cost 1,250", "revenue 1,250: cost flat"),
        ("cost 1,250", "revenue 1,250 - cost flat"),
        ("cost 1,250", "revenue 1,250 (cost flat)"),
        ("cost 1,250", "revenue 1,250 [cost flat]"),
        ("cost 1,250", "revenue 1,250 – cost flat"),
        // A figure-first run keeps each label with the figure before it.
        ("รายได้ 900", "1,250 รายได้ 900 ค่าใช้จ่าย"),
        ("revenue 900", "1,250 - revenue 900 - cost"),
        ("revenue 900", "1,250 (revenue) 900 (cost)"),
        // A list marker does not make a label-first row figure-first.
        ("cost 1,300", "(1) revenue 1,300 cost 1,250 profit"),
    ] {
        assert_figure(&number(text, q(source)), miss);
    }
    assert_figure(
        &number(
            "cost 1,250",
            in_block("1,250 cost", "revenue 1,250 cost; other 5"),
        ),
        miss,
    );
    for (text, source) in [
        ("staff 5", "5 staff"),
        ("revenue 1,250 baht", "revenue 1,250 baht"),
        ("revenue 1,250", "revenue: 1,250"),
        ("ค่าใช้จ่าย 1,250 ล้านบาท", "ค่าใช้จ่าย 1,250 ล้านบาท"),
        ("รายได้ 1,250", "1,250 รายได้"),
        // Each break after a figure gives the figure the words before it alone (without it,
        // words on both sides would demand the figure reading too).
        ("revenue 1,250", "revenue 1,250: cost flat"),
        ("revenue 1,250", "revenue 1,250 (cost flat)"),
        ("revenue 1,250", "revenue 1,250 [cost flat]"),
        ("revenue 1,250", "revenue 1,250 - cost flat"),
        ("revenue 1,250", "revenue 1,250 – cost flat"),
        ("revenue 1,250", "revenue 1,250 but cost unchanged"),
        ("รายได้ 1,250", "รายได้ 1,250 ส่วนค่าใช้จ่ายคงที่"),
        ("รายได้ 1,250", "รายได้ 1,250ส่วนค่าใช้จ่ายคงที่"),
        ("รายได้ 1,250 ล้านบาท", "รายได้ 1,250 ล้านบาท ค่าใช้จ่ายคงที่"),
    ] {
        assert_figure(&number(text, q(source)), OK);
    }
}

#[test]
fn more_joiners_hold_both_figures() {
    let held = (ClaimStatus::Unverified, "qualifier_mismatch");
    for (text, source) in [
        ("รายได้ 1,250", "รายได้ระหว่าง 1,250 และ 1,300"),
        ("ratio 3", "ratio 3:2"),
        ("ratio 3", "ratio 3 : 1"),
        ("score 3", "score 3:2"),
        ("odds 1", "odds 1:3"),
        ("revenue 1,250", "revenue 1,250 : 1,300"),
        ("revenue 1,250", "revenue 1,250 ÷ 2"),
        ("revenue 1,250", "revenue 1,250 minus 1,300"),
        ("revenue 1,250", "revenue 1,250 less 1,300"),
        ("revenue 1,250", "revenue 1,250 plus 1,300"),
        ("revenue 1,250", "revenue 1,250 & 1,300"),
        ("revenue 1,250", "revenue 1,250 times 2"),
        ("revenue 1,250", "revenue 1,250 plus or minus 10"),
        ("revenue 1,250", "revenue 1,250 till 1,300"),
        ("revenue 1,250", "revenue 1,250 and/or 1,300"),
        ("revenue 1,250", "revenue 1,250 vs 1,300"),
        ("revenue 1,250", "revenue 1,250 versus 1,300"),
        ("revenue 1,250", "revenue 1,250 vs. 1,300"),
        ("revenue 1,250", "revenue 1,250 / 2"),
        ("รายได้ 1,250", "รายได้ 1,250 คูณ 2"),
    ] {
        assert_eq!(status(&number(text, q(source))), held, "{text} / {source}");
    }
    // `=` is a mark no rule reads (round 6): the figure holds as unread, still held.
    assert_eq!(
        status(&number("revenue 1,250", q("revenue 1,250 = 1,300"))),
        (ClaimStatus::Unverified, "number_ambiguous"),
    );
    // The reviewer's probe with `and` in the label: a claim that holds the `and` reads the
    // whole label, so its bracketed alternative is caught; one without it reads the label
    // after the `and` (change 5) and does not meet the subject.
    assert_figure(
        &number(
            "decrease in cash and cash equivalents 1,250",
            q("net increase (decrease) in cash and cash equivalents 1,250"),
        ),
        (Inconclusive, "sign_differs"),
    );
    assert_figure(
        &number(
            "decrease in cash 1,250",
            q("net increase (decrease) in cash and cash equivalents 1,250"),
        ),
        (Inconclusive, "subject_not_in_source"),
    );
}

#[test]
fn a_bracketed_alternative_is_not_the_figure() {
    let held = (Inconclusive, "sign_differs");
    for (text, source) in [
        (
            "decrease in cash 1,250",
            "increase (decrease) in cash 1,250",
        ),
        (
            "decrease in cash 1,250",
            "net increase (decrease) in cash equivalents 1,250",
        ),
        ("deficit 1,250", "surplus (deficit) 1,250"),
        ("expense 1,250", "income (expense) 1,250"),
        ("payments 1,250", "receipts (payments) 1,250"),
        ("outflow 1,250", "net cash inflow (outflow) 1,250"),
        ("liabilities 1,250", "assets (liabilities) 1,250"),
        ("ค่าใช้จ่าย 1,250", "รายได้ (ค่าใช้จ่าย) 1,250"),
        ("เงินสด ลดลง 1,250", "เงินสด เพิ่มขึ้น (ลดลง) 1,250"),
        ("loss 1,250", "gain on sale (loss) 1,250"),
        ("loss 1,250", "regain (loss) (1,250)"),
    ] {
        let c = number(text, q(source));
        assert_figure(&c, held);
        assert_eq!(
            status(&c),
            (ClaimStatus::Unverified, "sign_differs"),
            "{text}"
        );
    }
    // A reversed label anywhere beside the figure keeps the bracket a gain.
    for r in [
        cell(col(
            row(number_cell("-1250"), "ขาดทุน (กำไร) จากอัตราแลกเปลี่ยน"),
            "กำไร (ขาดทุน) สุทธิ",
        )),
        cell(row(
            number_cell("-1250"),
            "กำไร(ขาดทุน)ก่อนภาษี | ขาดทุน (กำไร) จากอัตราแลกเปลี่ยน",
        )),
    ] {
        assert_figure(&number("ขาดทุน 1,250", r), held);
    }
    assert_figure(
        &number(
            "ขาดทุน 1,250",
            q("กำไร(ขาดทุน)ก่อนภาษี ขาดทุน (กำไร) จากอัตราแลกเปลี่ยน (1,250)"),
        ),
        held,
    );
    // The word outside the brackets is the figure's.
    assert_figure(
        &number(
            "increase in cash 1,250",
            q("increase (decrease) in cash 1,250"),
        ),
        OK,
    );
}

#[test]
fn fix_round_3_edges() {
    let miss = (Inconclusive, "subject_not_in_source");
    // A small a needs a capital A standing alone in the source.
    assert_figure(
        &number("plan a budget 1,250", q("Plan B has a budget of 1,250")),
        miss,
    );
    assert_figure(
        &number(
            "Entity a revenue 1,250",
            q("Entity B reported a revenue of 1,250"),
        ),
        miss,
    );
    let c = derived(
        "plan a total 30",
        DeriveOp::Sum,
        vec![
            q("Plan B has a travel budget 10"),
            q("Plan B has a food budget 20"),
        ],
    );
    assert_figure(&c, miss);
    // A date in the quote is bound to its clause.
    assert_figure(
        &date(
            "seminar 1 October 2025",
            q("seminar moved; meeting 1 October 2025"),
        ),
        miss,
    );
    assert_figure(
        &date(
            "meeting 1 October 2025",
            q("seminar moved; meeting 1 October 2025"),
        ),
        OK,
    );
    // A unit text with no readable scale holds the figure open.
    let unread = (Inconclusive, "scale_unstated");
    for text in ["revenue 1,250", "revenue 1,250,000"] {
        let r = with_unit_context(cell(row(number_cell("1250"), "revenue")), "in thousands");
        assert_figure(&number(text, r), unread);
        let r = cell(col(
            row(number_cell("1250"), "revenue"),
            "(Millions of Baht)",
        ));
        assert_figure(&number(text, r), unread);
        let r = with_unit_context(cell(row(number_cell("1250"), "revenue")), "Unit: millions");
        assert_figure(&number(text, r), unread);
    }
    // A direction word on a sum, ratio or share is held open.
    let held = (Inconclusive, "arithmetic_mismatch");
    assert_figure(
        &derived(
            "share decreased 25%",
            DeriveOp::Share,
            vec![q("share 25"), q("share 100")],
        ),
        held,
    );
    assert_figure(
        &derived(
            "total fell 30",
            DeriveOp::Sum,
            vec![q("travel 10"), q("food 20")],
        ),
        held,
    );
    assert_figure(
        &derived(
            "sales ratio fell 2",
            DeriveOp::Ratio,
            vec![q("sales 20"), q("sales 10")],
        ),
        held,
    );
    // An unread unit text leaves an operand's size open.
    let thousands = || with_unit_context(cell(row(number_cell("1250"), "travel")), "in thousands");
    assert_figure(
        &derived(
            "travel total 2,500",
            DeriveOp::Sum,
            vec![thousands(), thousands()],
        ),
        (Inconclusive, "scale_unstated"),
    );
}

/// A hyphen between two letters joins one word: `cost` is not `cost-center` (issue #171, F13a).
#[test]
fn subject_that_is_part_of_a_hyphen_compound_is_held() {
    assert_figure(
        &number("cost 1,250", q("cost-center 1,250")),
        (Inconclusive, "subject_not_in_source"),
    );
}

// ---------------------------------------------------------------- change 4

/// Ordinary true report sentences, each quoted against itself, must pass (founder decision:
/// compare the claim's words by side).
#[test]
fn ordinary_true_sentences_pass_against_themselves() {
    let sentences = [
        "the company employed 350 staff",
        "the plant produced 1,250 tonnes",
        "operating expenses of 1,250 million baht were reported",
        "dividend of 0.75 baht per share",
        "บริษัทมีพนักงาน 350 คน",
        "รายได้จากการขาย 1,250 ล้านบาท เพิ่มขึ้นจากปีก่อน",
        "งบประมาณ 1,250 ล้านบาท ได้รับอนุมัติ",
        "เงินปันผล 0.75 บาทต่อหุ้น",
        "selling and administrative expenses 1,250",
        "research and development spending 1,250",
        "property, plant and equipment 1,250",
        "ค่าใช้จ่ายในการขายและบริหาร 1,250 ล้านบาท",
        "เงินสดและรายการเทียบเท่าเงินสด 1,250 ล้านบาท",
        "ที่ดิน อาคารและอุปกรณ์ 1,250 ล้านบาท",
        "revenue of a unit 1,250",
        "the board approved a budget of 1,250 million baht",
        "revenue 1,250",
        "total revenue was 1,250 million baht",
        "net profit for the year 1,250 million baht",
        "cash and cash equivalents 1,250",
        "earnings per share 2.50 baht",
        "gross margin 32.5%",
        "Entity B revenue 1,250 baht",
        "รายได้รวม 1,250 ล้านบาท",
        "กำไรสุทธิ 1,250 ล้านบาท",
        "ต้นทุนขาย 1,250 ล้านบาท",
        "อัตรากำไรขั้นต้นร้อยละ 32.5",
        "ฝ่าย ข งบประมาณ 1,250 ล้านบาท",
        "ยอดขายปี 2567 1,250 ล้านบาท",
        // A bare year after in, during or for is a period, not a second quantity.
        "revenue was 1,250 in 2024",
    ];
    for text in sentences {
        let c = number(text, q(text));
        assert_eq!(status(&c), (ClaimStatus::Passed, "checked"), "{text}");
    }
    // Held by the founder ruling of 2026-12-17: `to` makes a plan phrase, so a source that
    // contains it holds even against itself.
    let text = "cost of sales rose to 1,250";
    assert_eq!(
        status(&number(text, q(text))),
        (ClaimStatus::Unverified, "number_ambiguous"),
        "{text}"
    );
    // Known gap (T02): the signal word `to` caps the year at 0.6 under the clean-paragraph rule,
    // so the period is not trusted.
    let text = "revenue increased to 1,250 million baht in 2567";
    assert_eq!(
        status(&number(text, q(text))),
        (ClaimStatus::Unverified, "date_ambiguous"),
        "{text}"
    );
}

#[test]
fn an_alternative_of_a_label_pair_is_not_the_figure() {
    let held = (Inconclusive, "sign_differs");
    for (text, source) in [
        ("loss 1,250", "profit or loss 1,250"),
        ("loss 1,250", "profit/loss 1,250"),
        ("loss 1,250", "statement of profit or loss 1,250"),
        ("loss 1,250", "profit and loss 1,250"),
        ("ขาดทุน 1,250", "กำไร/ขาดทุน 1,250"),
        ("ขาดทุน 1,250", "กำไร/ขาดทุน สุทธิ 1,250"),
        ("ขาดทุน 1,250", "กำไรหรือขาดทุน 1,250"),
        ("deficit 1,250", "surplus/deficit 1,250"),
        ("deficit 1,250", "surplus [deficit] 1,250"),
        ("outflow 1,250", "net inflow / outflow 1,250"),
    ] {
        let c = number(text, q(source));
        assert_figure(&c, held);
        assert_eq!(
            status(&c),
            (ClaimStatus::Unverified, "sign_differs"),
            "{text} / {source}"
        );
    }
    // Held by the founder ruling of 2026-12-17: the other alternative reads only in brackets.
    assert_figure(
        &number("profit 1,250", q("profit or loss 1,250")),
        (Inconclusive, "number_ambiguous"),
    );
}

#[test]
fn more_joiners_and_date_breaks() {
    let held = (ClaimStatus::Unverified, "qualifier_mismatch");
    for (text, source) in [
        ("รายได้ 1,250", "รายได้ 1,250 บวก 1,300"),
        ("รายได้ 1,250", "รายได้ 1,250 ลบ 300"),
        ("รายได้ 1,250", "รายได้ 1,250 หาร 2"),
        ("revenue 1,250", "revenue 1,250 multiplied by 2"),
        ("revenue 1,250", "revenue 1,250 divided by 2"),
        ("revenue 1,250", "revenue 1,250 by 2"),
    ] {
        assert_eq!(status(&number(text, q(source))), held, "{text} / {source}");
    }
    assert_figure(
        &date(
            "seminar 1 October 2025",
            q("seminar: meeting 1 October 2025"),
        ),
        (Inconclusive, "subject_not_in_source"),
    );
    assert_figure(
        &date(
            "meeting 1 October 2025",
            q("seminar: meeting 1 October 2025"),
        ),
        OK,
    );
    // A claim's words after its figure are read after the source figure.
    for source in [
        "revenue 1,250: cost flat",
        "revenue 1,250 (cost flat)",
        "revenue 1,250 [cost flat]",
        "revenue 1,250 - cost flat",
        "revenue 1,250 – cost flat",
    ] {
        assert_figure(
            &number("1,250 cost", q(source)),
            (Inconclusive, "subject_not_in_source"),
        );
    }
    assert_figure(
        &number("1,250 ค่าใช้จ่าย", q("รายได้ 1,250 ส่วนค่าใช้จ่าย")),
        (Inconclusive, "subject_not_in_source"),
    );
    // Rows that only one break decides: `but`; the Thai space between two figures; a points
    // word that belongs to its figure (so a range of points joins); a date's words after it.
    assert_figure(
        &number("1,250 cost", q("revenue 1,250 but cost unchanged")),
        (Inconclusive, "subject_not_in_source"),
    );
    assert_figure(
        &number(
            "1,250 ล้านบาท ค่าใช้จ่าย",
            q("รายได้ 1,250 ล้านบาท ค่าใช้จ่าย 900 ล้านบาท เพิ่มขึ้น"),
        ),
        (Inconclusive, "subject_not_in_source"),
    );
    assert_eq!(
        status(&number("margin 2.5% pts", q("margin 2.5% pts to 3.0% pts"))),
        (ClaimStatus::Unverified, "qualifier_mismatch")
    );
    assert_figure(
        &date(
            "1 October 2025 meeting",
            q("seminar 1 October 2025 meeting"),
        ),
        OK,
    );
}

/// A space between Thai words bounds a date's near label, so a word earlier in the same spaced
/// run of Thai (`สัมมนาเลื่อน`) is not in the date's label reading.
#[test]
fn thai_date_label_of_a_longer_source_run_is_held() {
    assert_figure(
        &date("สัมมนา 1 ต.ค. 2568", q("สัมมนาเลื่อน ประชุม 1 ต.ค. 2568")),
        (Inconclusive, "subject_not_in_source"),
    );
}

/// Every false pass the reviews of this PR found (all rounds): none may pass.
#[test]
fn reviewers_false_passes_never_pass() {
    let cells: Vec<(&str, ResolvedRef)> = vec![
        (
            "อนุมัติงบประมาณ 1,250 ล้านบาท",
            cell(with_header_unit(
                row(number_cell("1250"), "ไม่อนุมัติงบประมาณ"),
                "ล้านบาท",
            )),
        ),
        (
            "approved budget 1,250",
            cell(row(number_cell("1250"), "budget not approved")),
        ),
        (
            "budget 1,250",
            cell(row(number_cell("1250"), "budget at most")),
        ),
        (
            "budget 1,250",
            cell(col(row(number_cell("1250"), "budget"), "at least")),
        ),
        (
            "งบประมาณ 1,250 ล้านบาท",
            cell(with_header_unit(
                row(number_cell("1250"), "งบประมาณไม่เกิน"),
                "ล้านบาท",
            )),
        ),
        (
            "ขาดทุน 1,250 ล้านบาท",
            cell(with_header_unit(
                row(number_cell("1250"), "กำไร (ขาดทุน)"),
                "ล้านบาท",
            )),
        ),
        (
            "ขาดทุน 1,250",
            cell(row(number_cell("-1250"), "(กำไร) ขาดทุน")),
        ),
        (
            "ขาดทุน 1,250",
            cell(col(
                row(number_cell("-1250"), "ขาดทุน (กำไร) จากอัตราแลกเปลี่ยน"),
                "กำไร (ขาดทุน) สุทธิ",
            )),
        ),
        (
            "revenue 1,250",
            with_unit_context(cell(row(number_cell("1250"), "revenue")), "in thousands"),
        ),
    ];
    let quotes: Vec<(&str, &str)> = vec![
        ("net loss 1,250", "net profit (loss) 1,250"),
        ("net loss 1,250", "net profit/(loss) 1,250"),
        ("ขาดทุน 1,250 ล้านบาท", "กำไร (ขาดทุน) 1,250 ล้านบาท"),
        ("ขาดทุน 1,250", "กำไร(ขาดทุน)สุทธิ 1,250"),
        ("revenue 1,250", "revenue 1,300 cost 1,250"),
        (
            "รายได้ 1,250 ล้านบาท",
            "รายได้ 1,300 ล้านบาท ค่าใช้จ่าย 1,250 ล้านบาท",
        ),
        ("revenue 1,300", "revenue 1,250 to 1,300"),
        ("revenue 1,300", "revenue 1,250–1,300"),
        ("revenue 1,250", "revenue 1,000-1,250"),
        ("รายได้ 1,300 ล้านบาท", "รายได้ 1,250 ถึง 1,300 ล้านบาท"),
        ("revenue 1,250", "revenue 1,250 x 2"),
        ("Entity A revenue 1,250 baht", "Entity B revenue 1,250 baht"),
        ("Plan A budget 1,250", "Plan B budget 1,250"),
        ("margin up 2.5%", "margin up 2.5% points"),
        ("อัตรากำไร เพิ่มขึ้นร้อยละ 2.5", "อัตรากำไร เพิ่มขึ้นร้อยละ 2.5 จุด"),
        ("revenue 1,250", "cost 1,250 revenue 900"),
        ("รายได้ 2 พันล้านบาท", "รายได้ 1,500 ล้านบาท"),
        ("revenue 1 billion", "revenue 1,499 million"),
        (
            "ขาดทุน จากการจำหน่ายสินทรัพย์ 1,250",
            "ขาดทุน (กำไร) จากการจำหน่ายสินทรัพย์ (1,250)",
        ),
        ("net loss 1,250", "net loss (income) (1,250)"),
        (
            "loss on disposal of assets 1,250",
            "loss (gain) on disposal of assets (1,250)",
        ),
        ("loss 1,250", "gain on sale 300, loss (1,250)"),
        ("cost 1,300", "1. revenue 1,300 cost 1,250"),
        ("cost 1,300", "(1) revenue 1,300 cost 1,250"),
        ("cost 1,300", "1) revenue 1,300 cost 1,250"),
        ("cost 1,300", "2) revenue 1,300 cost 1,250"),
        (
            "ค่าใช้จ่าย 1,300 ล้านบาท",
            "1. รายได้ 1,300 ล้านบาท ค่าใช้จ่าย 1,250 ล้านบาท",
        ),
        (
            "ค่าใช้จ่าย 1,300 ล้านบาท",
            "๑. รายได้ 1,300 ล้านบาท ค่าใช้จ่าย 1,250 ล้านบาท",
        ),
        ("cost 1,300", "10% revenue 1,300 cost 1,250"),
        ("cost 1,250", "revenue 1,250, cost unchanged"),
        ("margin up 2.5%", "margin up 2.5% pts"),
        ("margin up 2.5%", "margin up 2.5 %pts"),
        ("margin up 2.5%", "margin up 2.5%-pts"),
        ("revenue 1,250", "revenue 1,250 or 1,300"),
        ("revenue 1,250", "revenue either 1,250 or 1,300"),
        ("revenue 1,250", "revenue 1,250 through 1,300"),
        ("revenue 1,250", "revenue 1,250 until 1,300"),
        ("รายได้ 1,250", "รายได้ 1,250 หรือ 1,300"),
        ("รายได้ 1,250", "รายได้ 1,250 จนถึง 1,300"),
        ("plan a budget 1,250", "Plan B budget 1,250"),
        ("ค่าใช้จ่าย 1,250 ล้านบาท", "รายได้ 1,250 ล้านบาท ค่าใช้จ่ายคงที่"),
        ("ค่าใช้จ่าย 1,250", "รายได้ 1,250 ส่วนค่าใช้จ่ายคงที่"),
        ("costs 1,250", "revenue 1,250 and costs unchanged"),
        ("1,250 cost", "revenue 1,250 cost flat"),
        ("1,250 ค่าใช้จ่าย", "รายได้ 1,250 ค่าใช้จ่ายคงที่"),
        ("staff 5", "5 managers and staff"),
        ("revenue 1,250", "revenue unchanged, cost 1,250"),
        ("revenue 1,250", "revenue unchanged and cost 1,250"),
        // `and` inside another word is no separator the claim holds.
        ("brand revenue 1,250", "brand unchanged and revenue 1,250"),
        ("andrew revenue 1,250", "andrew unchanged and revenue 1,250"),
        ("รายได้ 1,250", "รายได้คงที่ และค่าใช้จ่าย 1,250"),
        (
            "selling expenses 1,250",
            "selling and administrative expenses 1,250",
        ),
        ("ค่าใช้จ่ายในการขาย 1,250", "ค่าใช้จ่ายในการขายและบริหาร 1,250"),
        ("ขาดทุน 1,250", "กำไร และ ขาดทุน 1,250"),
        ("loss 1,250", "profit & loss 1,250"),
        ("loss 1,250", "profit-or-loss 1,250"),
        ("loss 1,250", "profit vs loss 1,250"),
        ("revenue and cost 1,250", "revenue unchanged and cost 1,250"),
        ("revenue and cost 1,250", "revenue and cost and other 1,250"),
        (
            "Sales and marketing costs 1,250 baht",
            "Sales and marketing costs were flat and payroll was 1,250 baht.",
        ),
        ("revenue, cost 1,250", "revenue unchanged, cost 1,250"),
        (
            "selling and expenses 1,250",
            "selling and administrative expenses 1,250",
        ),
        ("loss 1,250", "profit and/or loss 1,250"),
        ("loss 1,250", "profit + loss 1,250"),
        ("loss 1,250", "profit versus loss 1,250"),
        ("ขาดทุน 1,250", "กำไร-ขาดทุน 1,250"),
        ("cost 1,250", "revenue 1,250 but cost unchanged"),
        ("cost 1,250", "revenue 1,250: cost flat"),
        ("cost 1,250", "revenue 1,250 - cost flat"),
        ("cost 1,250", "revenue 1,250 (cost flat)"),
        ("รายได้ 1,250", "รายได้ระหว่าง 1,250 และ 1,300"),
        ("plan a budget 1,250", "Plan B has a budget of 1,250"),
        (
            "Entity a revenue 1,250",
            "Entity B reported a revenue of 1,250",
        ),
        ("revenue 1,250", "revenue 1,250 times 2"),
        ("revenue 1,250", "revenue 1,250 plus or minus 10"),
        ("revenue 1,250", "revenue 1,250 till 1,300"),
        ("revenue 1,250", "revenue 1,250 and/or 1,300"),
        ("รายได้ 1,250", "รายได้ 1,250 คูณ 2"),
        (
            "decrease in cash 1,250",
            "increase (decrease) in cash 1,250",
        ),
        ("deficit 1,250", "surplus (deficit) 1,250"),
        ("expense 1,250", "income (expense) 1,250"),
        ("payments 1,250", "receipts (payments) 1,250"),
        ("outflow 1,250", "net cash inflow (outflow) 1,250"),
        ("liabilities 1,250", "assets (liabilities) 1,250"),
        ("ค่าใช้จ่าย 1,250", "รายได้ (ค่าใช้จ่าย) 1,250"),
        ("เงินสด ลดลง 1,250", "เงินสด เพิ่มขึ้น (ลดลง) 1,250"),
        ("loss 1,250", "gain on sale (loss) 1,250"),
        ("loss 1,250", "regain (loss) (1,250)"),
        ("ratio 3", "ratio 3:2"),
        ("ratio 3", "ratio 3 : 1"),
        ("score 3", "score 3:2"),
        ("odds 1", "odds 1:3"),
        ("revenue 1,250", "revenue 1,250 : 1,300"),
        ("revenue 1,250", "revenue 1,250 ÷ 2"),
        ("revenue 1,250", "revenue 1,250 / 2"),
        ("revenue 1,250", "revenue 1,250 minus 1,300"),
        ("revenue 1,250", "revenue 1,250 less 1,300"),
        ("revenue 1,250", "revenue 1,250 plus 1,300"),
        ("revenue 1,250", "revenue 1,250 = 1,300"),
        ("revenue 1,250", "revenue 1,250 & 1,300"),
        ("loss 1,250", "profit or loss 1,250"),
        ("loss 1,250", "profit/loss 1,250"),
        ("loss 1,250", "statement of profit or loss 1,250"),
        ("loss 1,250", "profit and loss 1,250"),
        ("ขาดทุน 1,250", "กำไร/ขาดทุน 1,250"),
        ("ขาดทุน 1,250", "กำไร/ขาดทุน สุทธิ 1,250"),
        ("ขาดทุน 1,250", "กำไรหรือขาดทุน 1,250"),
        ("deficit 1,250", "surplus/deficit 1,250"),
        ("deficit 1,250", "surplus [deficit] 1,250"),
        ("outflow 1,250", "net inflow / outflow 1,250"),
        ("รายได้ 1,250", "รายได้ 1,250 บวก 1,300"),
        ("รายได้ 1,250", "รายได้ 1,250 ลบ 300"),
        ("รายได้ 1,250", "รายได้ 1,250 หาร 2"),
        ("revenue 1,250", "revenue 1,250 multiplied by 2"),
        ("revenue 1,250", "revenue 1,250 divided by 2"),
        ("revenue 1,250", "revenue 1,250 by 2"),
    ];
    let mut claims: Vec<(String, ClaimInput)> = cells
        .into_iter()
        .map(|(text, r)| (text.to_owned(), number(text, r)))
        .collect();
    claims.extend(
        quotes
            .into_iter()
            .map(|(text, source)| (format!("{text} / {source}"), number(text, q(source)))),
    );
    // Writer-cut quotes and dates.
    for (text, quote, block) in [
        ("cost 1,300", "1,300 cost 1,250", "revenue 1,300 cost 1,250"),
        ("cost 1,300", "1,300 cost", "revenue 1,300 cost 1,250"),
        ("cost 1,250", "1,250 cost", "revenue 1,250 cost; other 5"),
    ] {
        claims.push((
            format!("{text} / {quote}"),
            number(text, in_block(quote, block)),
        ));
    }
    claims.push((
        "seminar date".into(),
        date(
            "seminar 1 October 2025",
            q("seminar moved; meeting 1 October 2025"),
        ),
    ));
    claims.push((
        "seminar colon".into(),
        date(
            "seminar 1 October 2025",
            q("seminar: meeting 1 October 2025"),
        ),
    ));
    let mut header = facts(CellKind::Text, Some("ประชุม 1 ต.ค. 2568"));
    header.row_header = Some("สัมมนา 5 ต.ค. 2568".into());
    claims.push((
        "header date".into(),
        date("สัมมนา 1 ต.ค. 2568", cell(header)),
    ));
    // Derived claims.
    let change = |text: &str, op, a: &str, b: &str| derived(text, op, vec![q(a), q(b)]);
    for (label, c) in [
        (
            "sum period",
            derived(
                "รายได้ปี 2567 รวม 30",
                DeriveOp::Sum,
                vec![q("รายได้ปี 2566 10"), q("รายได้ปี 2567 20")],
            ),
        ),
        (
            "sum entity",
            derived(
                "Entity B total 30",
                DeriveOp::Sum,
                vec![q("Entity A travel 10"), q("Entity B food 20")],
            ),
        ),
        (
            "change entity",
            change(
                "Entity B revenue change 50%",
                DeriveOp::PercentChange,
                "Entity A revenue 10",
                "Entity B revenue 15",
            ),
        ),
        (
            "negative base",
            change(
                "net profit decreased 50%",
                DeriveOp::PercentChange,
                "net profit -10",
                "net profit -5",
            ),
        ),
        (
            "negative base 2",
            change(
                "net profit decreased 150%",
                DeriveOp::PercentChange,
                "net profit -10",
                "net profit 5",
            ),
        ),
        (
            "difference direction",
            change("sales fell 5", DeriveOp::Difference, "sales 10", "sales 15"),
        ),
        (
            "share direction",
            change(
                "share decreased 25%",
                DeriveOp::Share,
                "share 25",
                "share 100",
            ),
        ),
        (
            "sum direction",
            change("total fell 30", DeriveOp::Sum, "travel 10", "food 20"),
        ),
        (
            "ratio direction",
            change("ratio fell 2", DeriveOp::Ratio, "sales 20", "sales 10"),
        ),
    ] {
        claims.push((label.into(), c));
    }
    for (label, c) in claims {
        assert_ne!(status(&c).0, ClaimStatus::Passed, "{label}");
    }
}

// ---------------------------------------------------------------- change 5

/// A claim's words before its figure are read in the source's label side only, its words after
/// in the figure side only (the fallback to the other side needs no words on either).
#[test]
fn claim_sides_meet_the_sources_sides() {
    for (text, source) in [
        ("1,250 cost", "revenue 1,250 cost flat"),
        ("1,250 costs", "revenue 1,250 and costs unchanged"),
        ("1,250 ค่าใช้จ่าย", "รายได้ 1,250 ค่าใช้จ่ายคงที่"),
        ("staff 5", "5 managers and staff"),
    ] {
        assert_ne!(
            status(&number(text, q(source))).0,
            ClaimStatus::Passed,
            "{text} / {source}"
        );
    }
}

/// The label side runs back past a comma, `and` or `และ` only when the claim's own words before
/// its figure hold that separator.
#[test]
fn label_side_stops_at_a_separator_the_claim_lacks() {
    for (text, source) in [
        ("revenue 1,250", "revenue unchanged, cost 1,250"),
        ("revenue 1,250", "revenue unchanged and cost 1,250"),
        // `and` inside another word is no separator the claim holds.
        ("brand revenue 1,250", "brand unchanged and revenue 1,250"),
        ("andrew revenue 1,250", "andrew unchanged and revenue 1,250"),
        ("รายได้ 1,250", "รายได้คงที่ และค่าใช้จ่าย 1,250"),
        (
            "selling expenses 1,250",
            "selling and administrative expenses 1,250",
        ),
        ("ค่าใช้จ่ายในการขาย 1,250", "ค่าใช้จ่ายในการขายและบริหาร 1,250"),
    ] {
        assert_ne!(
            status(&number(text, q(source))).0,
            ClaimStatus::Passed,
            "{text} / {source}"
        );
    }
}

/// The second word of a sign pair after any common join is the line's other sign.
#[test]
fn sign_pair_joins_cover_thai_and_symbols() {
    for (text, source) in [
        ("ขาดทุน 1,250", "กำไร และ ขาดทุน 1,250"),
        ("loss 1,250", "profit & loss 1,250"),
        ("loss 1,250", "profit-or-loss 1,250"),
        ("loss 1,250", "profit vs loss 1,250"),
    ] {
        assert_eq!(
            status(&number(text, q(source))),
            (ClaimStatus::Unverified, "sign_differs"),
            "{text} / {source}"
        );
    }
    // `|` is a mark no rule reads (round 6): the figure holds as unread, still held.
    assert_eq!(
        status(&number("loss 1,250", q("profit | loss 1,250"))),
        (ClaimStatus::Unverified, "number_ambiguous"),
    );
}

// ---------------------------------------------------------------- change 6

/// A claim's label crosses a comma, `and` or `และ` only when its words around the separator sit
/// contiguous and in the same order right before the figure in the source.
#[test]
fn a_label_crosses_a_separator_only_as_the_source_has_it() {
    for (text, source) in [
        ("revenue and cost 1,250", "revenue unchanged and cost 1,250"),
        ("revenue and cost 1,250", "revenue and cost and other 1,250"),
        (
            "Sales and marketing costs 1,250 baht",
            "Sales and marketing costs were flat and payroll was 1,250 baht.",
        ),
        ("revenue, cost 1,250", "revenue unchanged, cost 1,250"),
        (
            "selling and expenses 1,250",
            "selling and administrative expenses 1,250",
        ),
        ("รายได้และค่าใช้จ่าย 1,250", "รายได้คงที่ และค่าใช้จ่าย 1,250"),
    ] {
        assert_ne!(
            status(&number(text, q(source))).0,
            ClaimStatus::Passed,
            "{text} / {source}"
        );
    }
}

/// The first word of a sign pair in the figure's sides makes a claim of only the second word
/// `sign_differs`, whatever stands between the two.
#[test]
fn a_sign_pair_is_held_whatever_joins_it() {
    for (text, source) in [
        ("loss 1,250", "profit and/or loss 1,250"),
        ("loss 1,250", "profit + loss 1,250"),
        ("loss 1,250", "profit versus loss 1,250"),
        ("ขาดทุน 1,250", "กำไร-ขาดทุน 1,250"),
    ] {
        assert_eq!(
            status(&number(text, q(source))),
            (ClaimStatus::Unverified, "sign_differs"),
            "{text} / {source}"
        );
    }
    // A claim that names both words is the line's own.
    for text in ["profit and loss 1,250", "กำไรและขาดทุน 1,250"] {
        assert_eq!(
            status(&number(text, q(text))),
            (ClaimStatus::Passed, "checked"),
            "{text}"
        );
    }
}

// ---------------------------------------------------------------- lists

#[test]
fn word_lists_are_written_as_normalize_th_writes_them() {
    for word in STOP_WORDS.iter().chain(OP_WORDS) {
        assert_eq!(katwork_thai::normalize_th(word).text, *word, "{word:?}");
    }
}

#[test]
fn every_new_code_is_listed() {
    for code in [
        "number_ambiguous",
        "sign_differs",
        "precision_differs",
        "too_many_refs",
        "operand_order",
    ] {
        assert!(CODES.contains(&code), "{code}");
    }
}

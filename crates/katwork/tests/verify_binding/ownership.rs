//! Who owns the words around a figure or a date (issue #171): the gap, weak-boundary, colon and
//! quote rules, run through `check_claim` and `roll_up` like the corpus.
use super::harness::{
    Case, Want, cell_quoting, claim, date, facts, meets, number, number_cell, number_in, row,
};
use katwork::docs::CellKind;
use katwork::evidence::claim::ClaimKind;
use katwork::evidence::scan_ctx;
use katwork::evidence::verify::{Basis, CheckMethod, CheckVerdict, ClaimInput, check_claim};
use serde_json::{Value, json};

const NUM: Want = Want::Pass(CheckMethod::Number, Basis::Exact);
const DATE: Want = Want::Pass(CheckMethod::Date, Basis::Exact);
const SUBJECT: Want = Want::Held("subject_not_in_source");
const HELD: Want = Want::Held("number_ambiguous");

fn run(rows: Vec<(&str, ClaimInput, Want)>) {
    let failures: Vec<String> = rows
        .into_iter()
        .filter_map(|(id, claim, want)| {
            meets(&Case {
                id: id.into(),
                claim,
                want,
                owner_value: None,
            })
            .err()
        })
        .collect();
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn thai_space_bounds_the_near_label() {
    run(vec![
        (
            "F08",
            number("รายได้ 1,250", "รายได้คงที่ ค่าใช้จ่าย 1,250"),
            SUBJECT,
        ),
        (
            "F09",
            date("สัมมนา 1 ต.ค. 2568", "สัมมนาเลื่อน ประชุม 1 ต.ค. 2568"),
            SUBJECT,
        ),
        (
            "F26",
            date("ยอดขาย 1 ต.ค. 2568", "ยอดขาย 350 ล้านบาท ประชุม 1 ต.ค. 2568"),
            SUBJECT,
        ),
        (
            "T05b",
            date("ประชุม 1 ต.ค. 2568", "สัมมนาเลื่อน ประชุม 1 ต.ค. 2568"),
            DATE,
        ),
    ]);
}

#[test]
fn spaced_entity_label_reaches_by_contiguity() {
    let text = "ฝ่าย ข งบประมาณ 1,250 ล้านบาท";
    run(vec![
        ("T05a", number(text, text), NUM),
        // Held since round 6: `ฝ่าย` is a word of the segment the claim does not state.
        ("T05c", number("ข งบประมาณ 1,250 ล้านบาท", text), HELD),
        ("T05d", number("ฝ่าย งบประมาณ 1,250 ล้านบาท", text), SUBJECT),
    ]);
}

#[test]
fn coordinator_inside_one_gap_is_a_joint_label() {
    run(vec![
        (
            "F13b",
            number("cost 1,250", "revenue and cost 1,250"),
            SUBJECT,
        ),
        (
            "TH-F13",
            number("ต้นทุน 1,250", "รายได้และต้นทุน 1,250"),
            SUBJECT,
        ),
        ("F14c", number("staff 5", "5 managers or staff"), SUBJECT),
        (
            "F13c",
            number("cost 1,250", "revenue or cost 1,250"),
            SUBJECT,
        ),
        (
            "U01",
            number("Entity B revenue 1,250", "Entity B, Entity A revenue 1,250"),
            SUBJECT,
        ),
        (
            "same",
            number("revenue and cost 1,250", "revenue and cost 1,250"),
            NUM,
        ),
    ]);
}

#[test]
fn coordinator_after_a_figure_is_not_joint() {
    run(vec![
        // Held since round 6: every word of the segment is in scope, the other figure's too, so
        // a claim that wants one figure out of a list must name the whole segment.
        (
            "A",
            number("revenue 1,250", "cost 900, revenue 1,250"),
            HELD,
        ),
        ("B", number("managers 3", "5 staff and 3 managers"), HELD),
        ("C", number("staff 5", "5 staff and 3 managers"), HELD),
    ]);
}

#[test]
fn unseparated_gap_is_disputed_on_the_far_side() {
    run(vec![
        (
            "F19",
            number(
                "Revenue was 1,250 baht in Europe",
                "Global revenue 1,250 baht Europe revenue 900 baht in FY2026",
            ),
            SUBJECT,
        ),
        (
            "TH-F19",
            number(
                "รายได้ 1,250 บาท ยุโรป",
                "รายได้ทั่วโลก 1,250 บาท ยุโรป รายได้ 900 บาท",
            ),
            SUBJECT,
        ),
        (
            "lead",
            number(
                "Global revenue 1,250 baht",
                "Global revenue 1,250 baht Europe revenue 900 baht in FY2026",
            ),
            // Held since round 6: the words after the figure, and the figure glued to them,
            // are in its segment.
            HELD,
        ),
    ]);
}

#[test]
fn label_value_colon() {
    run(vec![
        (
            "T03a",
            date(
                "Annual general meeting: October 1, 2025.",
                "Annual general meeting: October 1, 2025.",
            ),
            DATE,
        ),
        (
            "T03b",
            date("วันประชุม: วันที่ 1 ตุลาคม 2568", "วันประชุม: วันที่ 1 ตุลาคม 2568"),
            DATE,
        ),
        (
            "T06a",
            number(
                "Total revenue: THB 1,250 million.",
                "Total revenue: THB 1,250 million.",
            ),
            NUM,
        ),
        (
            "T06b",
            number(
                "revenue 1,250 baht",
                "(1) Revenue 1,250 baht: costs unchanged",
            ),
            // Held since round 6: the `(1)` is a figure glued to the label.
            HELD,
        ),
    ]);
}

#[test]
fn colon_needs_a_scanner_value() {
    run(vec![
        (
            "F29",
            number(
                "revenue 1,250 baht",
                "Revenue unchanged: May expenses reached 1,250 baht",
            ),
            SUBJECT,
        ),
        (
            "T03c",
            date("meeting: October 1, 2025", "meeting: October 1, 2025"),
            DATE,
        ),
    ]);
}

#[test]
fn ownership_is_claim_independent() {
    // The same figure of the same block, asked for by two claims, is judged on the same
    // owned spans: a claim that holds a Thai space reaches the label only by reproducing it.
    let block = "ยอดขายคงที่ เงินเดือน 1,250";
    run(vec![
        // Held since round 6: `ยอดขายคงที่` is a word of the segment the claim does not state.
        ("near", number("เงินเดือน 1,250", block), HELD),
        ("far", number("ยอดขาย 1,250", block), SUBJECT),
        ("both", number("ยอดขายคงที่ เงินเดือน 1,250", block), NUM),
    ]);
}

#[test]
fn sign_pairs_classify_before_joint_labels() {
    run(vec![
        // Held by the founder ruling of 2026-12-17: a sign pair's other word reads only in
        // brackets beside the claim word.
        ("T24", number("profit 1,250", "profit or loss 1,250"), HELD),
        ("slash", number("profit 1,250", "profit/loss 1,250"), HELD),
        ("thai", number("กำไร 1,250", "กำไร/ขาดทุน 1,250"), HELD),
        (
            "second",
            number("loss 1,250", "profit or loss 1,250"),
            Want::Held("sign_differs"),
        ),
        (
            "comma",
            number("loss 1,250", "profit, loss 1,250"),
            Want::Held("sign_differs"),
        ),
        ("U04", number("loss 1,250", "profit; loss 1,250"), HELD),
    ]);
}

#[test]
fn other_claim_segment_must_be_contiguous() {
    run(vec![
        (
            "F05d",
            number(
                "Revenue grew! Operating costs 1,250 baht",
                "Revenue fell! Operating costs 1,250 baht; payroll grew.",
            ),
            Want::Held("number_ambiguous"),
        ),
        (
            "T04a",
            number(
                "Operating costs 1,250 baht",
                "Revenue grew! Operating costs 1,250 baht",
            ),
            // Held since round 6: the `!` is a mark no rule reads.
            Want::Held("number_ambiguous"),
        ),
    ]);
}

#[test]
fn mixed_gap_is_disputed() {
    run(vec![(
        "F19b",
        number(
            "costs 900 baht in Europe",
            "Global revenue 1,250 baht in Europe 900 baht costs",
        ),
        SUBJECT,
    )]);
}

#[test]
fn quote_must_hold_the_whole_value() {
    run(vec![
        (
            "F31",
            number_in("margin 2.5", "margin 2.5", "margin 2.5 pp"),
            Want::Held("quote_cuts_number"),
        ),
        (
            "whole",
            number_in("margin 2.5 pp", "margin 2.5 pp", "margin 2.5 pp"),
            NUM,
        ),
    ]);
}

#[test]
fn a_post_after_a_space_needs_contiguity() {
    run(vec![
        (
            "F17",
            number(
                "รายได้ 1,250 ล้านบาท เพิ่มขึ้น",
                "รายได้ 1,250 ล้านบาท ค่าใช้จ่ายเพิ่มขึ้น",
            ),
            SUBJECT,
        ),
        (
            "F18",
            number(
                "รายได้ปี 2567 1,250 ล้านบาท",
                "รายได้ 1,250 ล้านบาท ค่าใช้จ่ายปี 2567",
            ),
            SUBJECT,
        ),
        ("F24", number("staff 5", "5 managers staff"), SUBJECT),
        (
            "same",
            number("รายได้ 1,250 ล้านบาท เพิ่มขึ้น", "รายได้ 1,250 ล้านบาท เพิ่มขึ้น"),
            NUM,
        ),
        ("value first", number("revenue 1,300", "1,300 revenue"), NUM),
    ]);
}

#[test]
fn a_joint_label_is_the_whole_list() {
    let text = "A, B and C revenue 1,250";
    run(vec![
        ("list", number("B and C revenue 1,250", text), SUBJECT),
        ("whole", number("A, B and C revenue 1,250", text), NUM),
        ("alone", number("C revenue 1,250", text), SUBJECT),
    ]);
}

#[test]
fn a_sign_pair_is_the_two_words_beside_the_coordinator() {
    run(vec![
        (
            "not a pair",
            number(
                "operating expenses 1,250",
                "other income and operating expenses 1,250",
            ),
            SUBJECT,
        ),
        (
            "joint",
            number(
                "other income and operating expenses 1,250",
                "other income and operating expenses 1,250",
            ),
            NUM,
        ),
        (
            "pair",
            number("net profit 1,250", "net profit or loss 1,250"),
            HELD,
        ),
    ]);
}

#[test]
fn post_words_start_at_the_figure_in_both_layouts() {
    run(vec![
        // A source laid out "figure label": the label starts right after the value (R6c).
        ("F24", number("staff 5", "5 managers staff"), SUBJECT),
        // A source laid out "label figure" keeps the base's post-word check: the claim's words
        // after the figure start at the figure's unit end, so words in between hold it.
        (
            "label first",
            number(
                "revenue 1,250 baht in Europe",
                "revenue 1,250 baht last year in Europe",
            ),
            SUBJECT,
        ),
        (
            "label first, words right after",
            number(
                "revenue 1,250 baht in Europe",
                "revenue 1,250 baht in Europe",
            ),
            NUM,
        ),
    ]);
}

#[test]
fn explicit_minus_on_a_profit_loss_label_is_the_loss() {
    run(vec![
        // T09a, T09b: the sign is read first, the rounding at the claim's precision after.
        (
            "T09a",
            number(
                "net loss 1.25 billion baht",
                "net profit (loss) \u{2212}1,254 million baht",
            ),
            NUM,
        ),
        (
            "T09b",
            number(
                "ขาดทุนสุทธิ 1.25 พันล้านบาท",
                "กำไร (ขาดทุน) สุทธิ \u{2212}1,254 ล้านบาท",
            ),
            NUM,
        ),
        // The same size, no rounding.
        (
            "exact",
            number("net loss 1,254", "net profit (loss) \u{2212}1,254"),
            NUM,
        ),
        // A figure that is no loss at the claim's precision stays different.
        (
            "other size",
            number(
                "net loss 1.30 billion baht",
                "net profit (loss) \u{2212}1,254 million baht",
            ),
            Want::Fails("number_mismatch"),
        ),
    ]);
}

#[test]
fn minus_and_brackets_together_stay_open() {
    run(vec![(
        "minus and brackets",
        number("net loss 1,254", "net profit (loss) \u{2212}(1,254)"),
        Want::Held("number_ambiguous"),
    )]);
}

#[test]
fn same_fact_conflict_holds_open() {
    run(vec![
        // F30: one label, one (absent) period, two values.
        (
            "F30",
            number("revenue 1,250", "revenue 1,250; revenue 1,300"),
            Want::Held("number_ambiguous"),
        ),
        // Another label is another fact.
        (
            "other label",
            number("revenue 1,250", "revenue 1,250; cost 1,300"),
            NUM,
        ),
    ]);
}

#[test]
fn distinguishing_period_picks_one() {
    run(vec![
        // T29
        (
            "T29",
            number(
                "revenue 1,250 in FY2025",
                "revenue 1,250 in FY2025; revenue 1,300 in FY2026",
            ),
            NUM,
        ),
        (
            "T29 other year",
            number(
                "revenue 1,300 in FY2026",
                "revenue 1,250 in FY2025; revenue 1,300 in FY2026",
            ),
            NUM,
        ),
    ]);
}

/// The detail of the `Supported` number check of a claim, if there is one.
fn supported_detail(c: &ClaimInput) -> Option<Value> {
    check_claim(c, &scan_ctx())
        .into_iter()
        .find(|o| o.method == CheckMethod::Number && o.verdict == CheckVerdict::Supported)
        .map(|o| o.detail)
}

#[test]
fn a_sign_failure_makes_a_candidate_ineligible() {
    // The first `outflow 1,250` belongs to the pair `inflow or outflow`: it names the other
    // sign, so the second figure is the match.
    let block = "inflow or outflow 1,250; outflow 1,250";
    let end = block.chars().count() as u64;
    let c = number("outflow 1,250", block);
    run(vec![("pair then plain", c.clone(), NUM)]);
    let detail = supported_detail(&c).expect("a supported number check");
    assert_eq!(detail["owner"]["value"], json!([end - 5, end]));
    // Alone, the pair still names the other sign.
    run(vec![(
        "pair only",
        number("outflow 1,250", "inflow or outflow 1,250"),
        Want::Held("sign_differs"),
    )]);
}

#[test]
fn the_owner_detail_names_the_label_and_post_spans() {
    // The label is `revenue ` (0..8), the figure with its unit 8..21, the post `in 2024`.
    let text = "revenue 1,250 million in 2024";
    let c = number(text, text);
    let owner = supported_detail(&c).expect("supported")["owner"].clone();
    assert_eq!(owner["value"], json!([8, 21]));
    assert_eq!(owner["label"], json!([0, 8]));
    assert_eq!(owner["post"], json!([21, 29]));
    assert!(supported_detail(&c).unwrap().get("origin").is_none());
}

#[test]
fn a_cell_match_records_its_origin_and_a_null_owner() {
    let cell = row(number_cell("1250"), "revenue");
    let c = claim(
        ClaimKind::Number,
        "revenue 1,250",
        vec![cell_quoting("1,250", cell)],
    );
    let detail = supported_detail(&c).expect("a supported number check");
    assert_eq!(detail["origin"], json!("cell"));
    assert_eq!(detail["owner"], Value::Null);
}

#[test]
fn an_ineligible_match_records_no_owner() {
    // The figure meets the subject but is joined to another by `or`: the check is held and
    // names no owner.
    let c = number("revenue 1,250", "revenue 1,250 or 1,300");
    let detail = supported_detail(&c).expect("a supported number check");
    assert!(detail.get("owner").is_none(), "{detail}");
    run(vec![("joined", c, Want::Joined("alternative"))]);
}

#[test]
fn first_eligible_candidate_wins() {
    // T15: a joined figure comes before or after the standalone one; T30: a comparator or a
    // sign failure comes first. The owner is always the standalone figure (the claim itself may
    // stay held on the other figure's comparator, T30a: this test reads the number check only).
    let blocks = [
        (
            "revenue 1,250",
            "revenue 1,250 to 1,300; revenue 1,250",
            (32, 37),
        ),
        (
            "revenue 1,250",
            "revenue 1,250; revenue 1,250 to 1,300",
            (8, 13),
        ),
        (
            "revenue 1,250",
            "cost 1,250 or 1,300; revenue 1,250",
            (29, 34),
        ),
        (
            "revenue 1,250",
            "revenue 1,250; cost 1,250 or 1,300",
            (8, 13),
        ),
        (
            "revenue 1,250",
            "revenue at least 1,250; revenue 1,250",
            (32, 37),
        ),
        ("revenue 1,250", "loss (1,250); revenue 1,250", (22, 27)),
        (
            "outflow 1,250",
            "inflow or outflow 1,250; outflow 1,250",
            (33, 38),
        ),
    ];
    for (claim_text, block, (s, e)) in blocks {
        let c = number(claim_text, block);
        let detail = supported_detail(&c).unwrap_or_else(|| panic!("no pass for {block:?}"));
        assert_eq!(detail["owner"]["value"], json!([s, e]), "{block}");
    }
}

#[test]
fn only_a_sign_pair_bracket_joins_thai_runs() {
    run(vec![
        // A sign pair in brackets reads as one run (T09b).
        (
            "sign pair bracket",
            number("กำไรขาดทุนสุทธิ 1,254", "กำไร (ขาดทุน) สุทธิ 1,254"),
            NUM,
        ),
        // The pair in the other order bridges too.
        (
            "loss first",
            number("ขาดทุนกำไรสุทธิ 1,254", "ขาดทุน (กำไร) สุทธิ 1,254"),
            NUM,
        ),
        // Any other bracketed word keeps the runs apart.
        (
            "note bracket",
            number("ยอดขายหมายเหตุสุทธิ 1,254", "ยอดขาย (หมายเหตุ) สุทธิ 1,254"),
            SUBJECT,
        ),
    ]);
}

#[test]
fn deadline_in_another_clause_does_not_contradict() {
    // F15: a deadline is not a fact about the meeting.
    run(vec![
        (
            "F15",
            date(
                "Meeting 1 October 2025",
                "Meeting postponed; deadline 2 October 2025",
            ),
            SUBJECT,
        ),
        (
            "F15 thai",
            date("สัมมนา 1 ต.ค. 2568", "สัมมนาเลื่อน; กำหนดส่ง 2 ต.ค. 2568"),
            SUBJECT,
        ),
    ]);
}

#[test]
fn a_differing_date_in_a_cell_fact_contradicts_through_that_fact_only() {
    // The row header's date is not a fact about the quote's subject.
    let on = |quote: &str, header: &str| {
        cell_quoting(quote, row(facts(CellKind::Text, Some(quote)), header))
    };
    let dated = |text: &str, r| claim(ClaimKind::Date, text, vec![r]);
    run(vec![
        (
            "C1",
            dated(
                "Meeting 1 October 2025",
                on("Meeting", "Deadline 2 October 2025"),
            ),
            SUBJECT,
        ),
        (
            "C1 thai",
            dated("สัมมนา 1 ต.ค. 2568", on("สัมมนา", "กำหนดส่ง 2 ต.ค. 2568")),
            SUBJECT,
        ),
        // The header's own words are the claim's subject: still a contradiction.
        (
            "C2",
            dated(
                "Meeting 1 October 2025",
                on("Venue Hall", "Meeting 2 October 2025"),
            ),
            Want::Fails("date_mismatch"),
        ),
    ]);
}

#[test]
fn a_date_claim_without_subject_words_never_contradicts() {
    run(vec![
        (
            "N1",
            date("1 October 2025", "Meeting 2 October 2025"),
            SUBJECT,
        ),
        ("N1 thai", date("1 ต.ค. 2568", "ประชุม 2 ต.ค. 2568"), SUBJECT),
        (
            "X1",
            date("on 1 October 2025", "Meeting 2 October 2025"),
            SUBJECT,
        ),
        (
            "X2",
            date("the 1 October 2025", "Meeting 2 October 2025"),
            SUBJECT,
        ),
        ("X3", date("1 October 2025", "2 October 2025"), SUBJECT),
        ("X4", date("วันที่ 1 ต.ค. 2568", "ประชุม 2 ต.ค. 2568"), SUBJECT),
        (
            "X5",
            date("1 October 2025", "meeting; 2 October 2025"),
            SUBJECT,
        ),
        (
            "X6",
            date("by 1 October 2025", "Meeting 2 October 2025"),
            SUBJECT,
        ),
        (
            "X7",
            date("Date: 1 October 2025", "Meeting 2 October 2025"),
            SUBJECT,
        ),
        (
            "X8",
            date("on 1 October 2025", "date 2 October 2025"),
            SUBJECT,
        ),
    ]);
}

#[test]
fn same_event_other_date_still_fails() {
    // X01: the other date is the meeting's own.
    run(vec![
        (
            "X01",
            date("Meeting 1 October 2025", "Meeting 2 October 2025"),
            Want::Fails("date_mismatch"),
        ),
        (
            "X01 thai",
            date("ประชุม 1 ต.ค. 2568", "ประชุม 2 ต.ค. 2568"),
            Want::Fails("date_mismatch"),
        ),
    ]);
}

#[test]
fn period_attaches_to_its_own_figure() {
    run(vec![
        // T08b
        (
            "T08b",
            number(
                "revenue 1,250 in FY2026",
                "costs 900; revenue 1,250 in FY2026",
            ),
            NUM,
        ),
        (
            "F18",
            number(
                "รายได้ปี 2567 1,250 ล้านบาท",
                "รายได้ 1,250 ล้านบาท ค่าใช้จ่ายปี 2567",
            ),
            SUBJECT,
        ),
        (
            "F18b",
            number(
                "revenue 1,250 in FY2026",
                "revenue 1,250; costs 900 in FY2026",
            ),
            SUBJECT,
        ),
        (
            "T25",
            number(
                "รายได้ปี 2567 1,250 ล้านบาท",
                "รายได้ปี 2567 1,250 ล้านบาท ค่าใช้จ่าย 900 ล้านบาท",
            ),
            // Held by the founder ruling of 2026-12-17: `ค่าใช้จ่าย` is a sign pair's other word.
            HELD,
        ),
    ]);
}

#[test]
fn period_of_another_figure_does_not_contradict() {
    run(vec![(
        "other figure's period",
        number(
            "revenue 1,250 in FY2025",
            "revenue 1,250; costs 900 in FY2026",
        ),
        SUBJECT,
    )]);
}

#[test]
fn a_supported_date_records_its_owner_spans() {
    let c = super::harness::date("meeting 1 October 2025", "meeting 1 October 2025");
    let all = katwork::evidence::verify::check_claim(&c, &katwork::evidence::scan_ctx());
    let date = all
        .iter()
        .find(|o| o.method == katwork::evidence::verify::CheckMethod::Date)
        .expect("a date check");
    assert_eq!(date.detail["owner"]["value"], serde_json::json!([8, 22]));
    assert_eq!(date.detail["owner"]["label"], serde_json::json!([0, 8]));
    assert!(date.detail["owner"]["post"].is_null());
}

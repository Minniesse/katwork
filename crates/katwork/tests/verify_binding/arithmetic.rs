//! Arithmetic reads the bound reading of each operand (R13): standalone operands, the subject of
//! the operand's own clause, typed results, validated direction.
use super::cases::cases;
use super::harness::{Case, Want, derived, meets, q};
use katwork::evidence::claim::DeriveOp;
use katwork::evidence::scan_ctx;
use katwork::evidence::verify::check_claim;
use katwork::evidence::verify::{Basis, CheckMethod};

const ARITH: Want = Want::Pass(CheckMethod::Arithmetic, Basis::Derived);

/// Every corpus row with one of these ids meets its want.
fn rows_meet(ids: &[&str]) {
    let all = cases();
    let failures: Vec<String> = ids
        .iter()
        .filter_map(|id| {
            let case = all
                .iter()
                .find(|c| c.id == *id)
                .unwrap_or_else(|| panic!("{id} is no corpus row"));
            meets(case).err()
        })
        .collect();
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

fn rows(rows: Vec<(&str, Vec<&str>, DeriveOp, &str, Want)>) {
    let failures: Vec<String> = rows
        .into_iter()
        .filter_map(|(id, refs, op, text, want)| {
            meets(&Case {
                id: id.into(),
                claim: derived(text, op, refs.into_iter().map(q).collect()),
                want,
                owner_value: None,
            })
            .err()
        })
        .collect();
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn operand_cut_from_a_range_is_not_standalone() {
    rows_meet(&["F01", "TH-F01"]);
}

#[test]
fn operand_subject_is_its_own_clause() {
    rows_meet(&["F02", "TH-F02", "T11a", "T11b"]);
}

#[test]
fn percent_change_is_a_relative_percent() {
    rows_meet(&["F03", "TH-F03", "T12a", "T12b"]);
}

#[test]
fn direction_word_must_match_the_change() {
    rows_meet(&["F04a", "F04b", "T13a", "T13b", "T27", "T28"]);
}

#[test]
fn percent_level_difference_in_points() {
    rows_meet(&["T26"]);
    rows(vec![
        (
            "a fall in points over a rise contradicts",
            vec!["margin 10%", "margin 15%"],
            DeriveOp::Difference,
            "margin decreased 5 pp",
            Want::Fails("arithmetic_mismatch"),
        ),
        (
            "a rise in points",
            vec!["margin 10%", "margin 15%"],
            DeriveOp::Difference,
            "margin increased 5 pp",
            ARITH,
        ),
    ]);
}

#[test]
fn operand_dimensions_must_match() {
    rows_meet(&["F33", "F32"]);
    rows(vec![
        (
            "a unitless claim against a points result",
            vec!["margin 2.5 pp", "margin 2.5 pp"],
            DeriveOp::Sum,
            "margin total 5",
            Want::Held("scale_unstated"),
        ),
        (
            "a points claim against a points result",
            vec!["margin 2.5 pp", "margin 2.5 pp"],
            DeriveOp::Sum,
            "margin total 5 pp",
            ARITH,
        ),
        (
            "a points claim against a percent result",
            vec!["margin 2.5%", "margin 2.5%"],
            DeriveOp::Sum,
            "margin total 5 pp",
            Want::Held("operand_units_differ"),
        ),
    ]);
}

#[test]
fn arithmetic_detail_names_each_operands_owner() {
    let c = derived(
        "revenue total 30",
        DeriveOp::Sum,
        vec![q("revenue 10"), q("revenue 20")],
    );
    let all = check_claim(&c, &scan_ctx());
    let arithmetic = all
        .iter()
        .find(|o| o.method == CheckMethod::Arithmetic)
        .expect("an arithmetic check");
    let owners = &arithmetic.detail["operand_owners"];
    assert_eq!(owners.as_array().map(Vec::len), Some(2), "{owners}");
    assert_eq!(owners[0]["value"], serde_json::json!([8, 10]));
    assert_eq!(owners[0]["label"], serde_json::json!([0, 8]));
    assert_eq!(owners[1]["value"], serde_json::json!([8, 10]));
    // The compared values keep their key.
    assert_eq!(
        arithmetic.detail["operands"],
        serde_json::json!(["10", "20"])
    );
}

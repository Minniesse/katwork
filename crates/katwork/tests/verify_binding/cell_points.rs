//! A number cell counts points when its display or its active format section says so (R18).
use super::harness::{Case, Want, cell_quoting, claim, fmt, meets, number_cell, row};
use katwork::docs::CellFacts;
use katwork::evidence::claim::ClaimKind;
use katwork::evidence::verify::{Basis, CheckMethod, ClaimInput};

const NUM: Want = Want::Pass(CheckMethod::Number, Basis::Exact);
const OPEN: Want = Want::Held("scale_unstated");

fn cell(displayed: Option<&str>, format: Option<&str>) -> CellFacts {
    let mut c = row(number_cell("2.5"), "margin change");
    c.displayed = displayed.map(Into::into);
    match format {
        Some(f) => fmt(c, f),
        None => c,
    }
}

fn claimed(text: &str, c: CellFacts) -> ClaimInput {
    claim(ClaimKind::Number, text, vec![cell_quoting("2.5 pp", c)])
}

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
fn display_only_witness() {
    run(vec![
        (
            "pp",
            claimed("margin change 2.5 pp", cell(Some("2.5 pp"), None)),
            NUM,
        ),
        (
            "scalar claim",
            claimed("margin change 2.5", cell(Some("2.5 pp"), None)),
            OPEN,
        ),
    ]);
}

#[test]
fn format_only_witness() {
    // A missing display is no witness: the format alone says points.
    run(vec![
        (
            "pp",
            claimed("margin change 2.5 pp", cell(None, Some("0.0 \"pp\""))),
            NUM,
        ),
        (
            "scalar claim",
            claimed("margin change 2.5", cell(None, Some("0.0 \"pp\""))),
            OPEN,
        ),
    ]);
}

#[test]
fn inactive_section_is_a_decoy() {
    // 2.5 takes the first section, which has no literal: the cell is a scalar.
    let decoy = "0.0;0.0 \"pp\";0.0 \"bps\"";
    run(vec![
        (
            "points claim",
            claimed("margin change 2.5 pp", cell(None, Some(decoy))),
            OPEN,
        ),
        (
            "scalar claim",
            claimed("margin change 2.5", cell(None, Some(decoy))),
            NUM,
        ),
    ]);
}

#[test]
fn witnesses_conflict_both_ways() {
    run(vec![
        (
            "display pp, format bps",
            claimed(
                "margin change 2.5 pp",
                cell(Some("2.5 pp"), Some("0.0 \"bps\"")),
            ),
            OPEN,
        ),
        (
            "display bps, format pp",
            claimed(
                "margin change 2.5 bps",
                cell(Some("2.5 bps"), Some("0.0 \"pp\"")),
            ),
            OPEN,
        ),
    ]);
}

#[test]
fn an_accounting_negative_section_still_shows_points() {
    // `(0.0) "pp"` leaves `) pp` after the digits: the closing bracket is no unit.
    let mut c = row(number_cell("-2.5"), "margin change");
    c.displayed = Some("(2.5) pp".into());
    let c = fmt(c, "0.0 \"pp\";(0.0) \"pp\"");
    let on = |text: &str| {
        claim(
            ClaimKind::Number,
            text,
            vec![cell_quoting("(2.5) pp", c.clone())],
        )
    };
    run(vec![
        ("scalar claim", on("margin change -2.5"), OPEN),
        ("points claim", on("margin change -2.5 pp"), NUM),
    ]);
}

#[test]
fn an_unreadable_active_layout_is_no_scalar() {
    // `0.0E+00 "pp"` renders nothing KatWork reads: the unit is unresolved, so a scalar claim
    // and a points claim are both held, with or without a display.
    let sci = "0.0E+00 \"pp\"";
    run(vec![
        (
            "no display, scalar claim",
            claimed("margin change 2.5", cell(None, Some(sci))),
            OPEN,
        ),
        (
            "no display, points claim",
            claimed("margin change 2.5 pp", cell(None, Some(sci))),
            OPEN,
        ),
        (
            "display shows the exponent, scalar claim",
            claimed("margin change 2.5", cell(Some("2.5E+00 pp"), Some(sci))),
            OPEN,
        ),
        (
            "a currency-bracket literal is a literal too",
            claimed("margin change 2.5", cell(None, Some("0.0E+00[$pp]"))),
            OPEN,
        ),
        // A format with no literal that could be a unit is still a scalar.
        (
            "General is a scalar",
            claimed("margin change 2.5", cell(None, Some("General"))),
            NUM,
        ),
        (
            "an exponent without a literal is a scalar",
            claimed("margin change 2.5", cell(None, Some("0.0E+00"))),
            NUM,
        ),
    ]);
}

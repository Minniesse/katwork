//! Claims that must never pass (review of PR #361, round 5). A figure passes only when every
//! word of its owned label and headers, and every mark at its edges, is positively classified:
//! a metric, unit, period or sign, or an entity that is the claim's. A claim that names no
//! entity does not match a figure that names one; initials and names with a digit are part of
//! the name; a scan that ends before a boundary holds. Controls beside them still pass.
use super::false_passes::{never_passes, passes};
use super::harness::{derived, number, q};
use katwork::evidence::claim::DeriveOp;

fn change(text: &str, from: &str, to: &str) -> katwork::evidence::verify::ClaimInput {
    derived(text, DeriveOp::PercentChange, vec![q(from), q(to)])
}

#[test]
fn a_claim_without_an_entity_does_not_match_a_named_figure() {
    for source in [
        "Papua New Guinea revenue 50",
        "Europe revenue 50; Asia revenue 60",
        "Guinea revenue 50",
        "Acme revenue 50",
    ] {
        never_passes(source, &number("revenue 50", source));
    }
    passes("unscoped", number("revenue 50", "revenue 50"));
    passes(
        "named both",
        number("Guinea revenue 50", "Guinea revenue 50"),
    );
}

#[test]
fn dotted_initials_are_part_of_the_name() {
    for (claim, source) in [
        ("Ireland revenue 50", "N. Ireland revenue 50"),
        ("Korea revenue 50", "S. Korea revenue 50"),
        ("N. Ireland revenue 50", "Ireland revenue 50"),
    ] {
        never_passes(source, &number(claim, source));
    }
    passes(
        "initials both",
        number("N. Ireland revenue 50", "N. Ireland revenue 50"),
    );
}

#[test]
fn names_with_a_digit_are_part_of_the_name() {
    never_passes("g7 g20", &change("increased 50%", "G7 10", "G20 15"));
    never_passes(
        "g7 g20 revenue",
        &change("revenue increased 50%", "G7 revenue 10", "G20 revenue 15"),
    );
    passes(
        "one group",
        change("G7 revenue increased 50%", "G7 revenue 10", "G7 revenue 15"),
    );
    // A period code is no name.
    passes(
        "periods",
        change("revenue increased 50%", "Q1 revenue 10", "Q2 revenue 15"),
    );
}

#[test]
fn lowercase_scope_of_operands_is_compared() {
    for (from, to) in [
        ("acme revenue 10", "globex revenue 15"),
        ("acme revenue 10", "revenue 15"),
        (
            "\u{0e1a}\u{0e23}\u{0e34}\u{0e29}\u{0e31}\u{0e17} revenue 10",
            "globex revenue 15",
        ),
    ] {
        never_passes(from, &change("revenue increased 50%", from, to));
    }
    passes(
        "one scope",
        change(
            "acme revenue increased 50%",
            "acme revenue 10",
            "acme revenue 15",
        ),
    );
}

#[test]
fn operators_at_the_edge_of_a_figure_hold() {
    for (claim, source) in [
        ("sales 50 baht", "sales ^50 baht"),
        ("sales 50", "sales ~50"),
        ("sales 50", "sales *50"),
        ("sales 50", "sales #50"),
        ("sales 50", "sales 50^"),
    ] {
        never_passes(source, &number(claim, source));
    }
    for text in ["sales increased ^50%", "sales increased ~50%"] {
        never_passes(text, &change(text, "sales 10", "sales 15"));
    }
    passes("plain", number("sales 50 baht", "sales: 50 baht"));
}

#[test]
fn a_scan_that_ends_before_a_boundary_holds() {
    never_passes(
        "long tail",
        &number(
            "sales 50 baht",
            "sales 50 baht as of close on the last trading day \u{2212}",
        ),
    );
    passes(
        "tail ends",
        number("sales 50 baht", "sales 50 baht as of close."),
    );
    passes(
        "tail comma",
        number("sales 50 baht", "sales 50 baht as of close, audited"),
    );
}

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
    // Held since round 6: `Q1` and `Q2` are codes the claim does not state.
    never_passes(
        "periods",
        &change("revenue increased 50%", "Q1 revenue 10", "Q2 revenue 15"),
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
    // Held since round 6: the words of the tail are words the claim does not state.
    never_passes(
        "tail ends, unstated",
        &number("sales 50 baht", "sales 50 baht as of close."),
    );
    passes(
        "tail ends",
        number("sales 50 baht as of close", "sales 50 baht as of close."),
    );
    passes(
        "tail comma",
        number(
            "sales 50 baht as of close, audited",
            "sales 50 baht as of close, audited",
        ),
    );
}

#[test]
fn names_that_look_like_other_words_are_names() {
    for (claim, source) in [
        ("Smith revenue 50", "April Smith revenue 50"),
        ("revenue 50", "June revenue 50"),
        ("revenue 50", "3M revenue 50"),
        ("sales 50", "7UP sales 50"),
        ("revenue 50", "eBay revenue 50"),
        ("revenue 50", "iPhone revenue 50"),
        ("revenue 50", "revenue 50 (France)"),
    ] {
        never_passes(source, &number(claim, source));
    }
    for text in ["April Smith revenue 50", "eBay revenue 50"] {
        passes(text, number(text, text));
    }
    // Pinned known false holds, never to be deleted: the claim side drops a code (`3M`, `7UP`)
    // from the claim's subject, so the claim cannot state it and the figure holds. Held by
    // design under the founder ruling of 2026-12-16: more false holds, no wrong pass.
    // `revenue 50 (France)` holds too: the claim's own bracketed note is not a word of its subject.
    for text in ["3M revenue 50", "7UP sales 50", "revenue 50 (France)"] {
        never_passes(text, &number(text, text));
    }
}

#[test]
fn approximation_and_footnote_marks_hold() {
    for tail in [
        "circa", "(approx)", "(est.)", "approx.", "\u{2020}", "\u{2021}", "\u{a7}", "\u{b6}",
    ] {
        let source = format!("sales 50 baht {tail}");
        never_passes(&source, &number("sales 50 baht", &source));
    }
    // Held since round 6: `audited` is a word the claim does not state.
    never_passes(
        "a word after the figure, unstated",
        &number("sales 50 baht", "sales 50 baht (audited)"),
    );
    // The claim that states the bracketed word is held too (the post ends at the bracket).
    never_passes(
        "a bracketed word after the figure, stated",
        &number("sales 50 baht (audited)", "sales 50 baht (audited)"),
    );
    passes(
        "a word after the figure, stated",
        number("sales 50 baht audited", "sales 50 baht audited"),
    );
}

#[test]
fn a_mark_before_a_long_label_holds() {
    // The scan before a figure ends at a recognised boundary too, or it holds.
    let source = "sales \u{2212} as of close on the last trading day of the month 50";
    never_passes(source, &number("sales 50", source));
    // The same with no mark at all: a label that has not reached a boundary within the stretch.
    let long =
        "sales as of the close of business on the last trading day of the reporting month 50";
    never_passes(long, &number("sales 50", long));
}

#[test]
fn full_width_operators_and_ellipses_beside_a_figure_hold() {
    for (claim, source) in [
        ("sales 50", "sales \u{ff3e}50"),
        ("sales 50", "sales \u{ff0a}50"),
        ("sales 50", "sales 50\u{ff0a}"),
        ("sales 50", "sales \u{ff5e}50"),
        ("sales 50", "sales \u{ff03}50"),
        ("sales 50 baht", "sales \u{2026}50 baht"),
    ] {
        never_passes(source, &number(claim, source));
    }
    never_passes(
        "operand",
        &change("revenue increased 50%", "revenue \u{ff3e}10", "revenue 15"),
    );
}

#[test]
fn a_scan_beyond_the_stretch_holds_and_other_clauses_are_no_scope() {
    // The tail is longer than the stretch, so no sign is found and no boundary is reached.
    let tail =
        "as of the close of business on the last trading day of the reporting month".repeat(2);
    let source = format!("sales 50 baht {tail} \u{2212}");
    never_passes("beyond", &number("sales 50 baht", &source));
    // Held since round 6: the second clause of an operand is a figureless segment the claim does
    // not state, and it is in the operand's scope.
    never_passes(
        "other clause",
        &derived(
            "revenue total 30",
            DeriveOp::Sum,
            vec![q("revenue 10; Cost unchanged"), q("revenue 20")],
        ),
    );
}

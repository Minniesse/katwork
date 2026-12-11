//! Claims that must never pass (review of PR #361, round 2): each is held or contradicted, and
//! no figure check is `Supported`. Controls beside them still pass.
use super::false_passes::{never_passes, passes};
use super::harness::{derived, number_in, q};
use katwork::evidence::claim::DeriveOp;

#[test]
fn a_points_suffix_ends_at_a_boundary_after_a_long_gap() {
    let total = |src: &str| {
        derived(
            "margin total 10 points",
            DeriveOp::Sum,
            vec![q(src), q(src)],
        )
    };
    let gap = " ".repeat(42);
    for word in ["pointsman", "ppm", "pointless"] {
        let src = format!("margin 5{gap}{word}");
        never_passes(&src, &total(&src));
    }
    passes(
        "control: a complete suffix after a long gap",
        total(&format!("margin 5{gap}points")),
    );
}

#[test]
fn a_clipped_quote_keeps_the_blocks_points_reading() {
    never_passes(
        "quote ends inside pointsman",
        &number_in("margin 5 points", "margin 5 points", "margin 5 pointsman"),
    );
    passes(
        "control: a quote of a complete suffix",
        number_in("margin 5 points", "margin 5 points", "margin 5 points."),
    );
}

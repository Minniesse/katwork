//! Claims that must never pass (review of PR #361, round 2): each is held or contradicted, and
//! no figure check is `Supported`. Controls beside them still pass.
use super::false_passes::{never_passes, passes};
use super::harness::{
    Case, Want, cell_quoting, claim, derived, fmt, meets, number, number_cell, number_in, q, row,
};
use katwork::evidence::claim::{ClaimKind, DeriveOp};
use katwork::evidence::verify::{Basis, CheckMethod, RefQuality, ResolvedRef};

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

#[test]
fn a_spaced_sign_is_read_before_the_direction_is_compared() {
    let change = |text: &str| {
        derived(
            text,
            DeriveOp::PercentChange,
            vec![q("sales 10"), q("sales 15")],
        )
    };
    for sign in ["\u{2212}", "-", "\u{2013}", "\u{ff0d}"] {
        for gap in [" ", "  ", ""] {
            let text = format!("sales increased {sign}{gap}50%");
            never_passes(&text, &change(&text));
        }
    }
    // The same signs after a decrease word read as the change's own sign.
    let fall = |text: &str| {
        derived(
            text,
            DeriveOp::PercentChange,
            vec![q("sales 10"), q("sales 5")],
        )
    };
    passes(
        "control: decreased, spaced minus",
        fall("sales decreased \u{2212} 50%"),
    );
    passes("control: plain increase", change("sales increased 50%"));
}

#[test]
fn a_zero_change_has_no_direction() {
    let flat = |text: &str| {
        derived(
            text,
            DeriveOp::PercentChange,
            vec![q("sales 10"), q("sales 10")],
        )
    };
    for text in ["sales increased 0%", "sales decreased 0%", "sales rose 0%"] {
        never_passes(text, &flat(text));
    }
    passes("control: an unsigned zero change", flat("sales 0%"));
}

#[test]
fn an_operand_without_a_unit_is_no_unit_to_borrow() {
    let total = |a: &str, b: &str, text: &str| derived(text, DeriveOp::Sum, vec![q(a), q(b)]);
    for (a, b) in [
        ("revenue 10 baht", "revenue 20"),
        ("revenue 10", "revenue 20 baht"),
    ] {
        never_passes(a, &total(a, b, "revenue total 30 baht"));
    }
    passes(
        "control: both operands state the unit",
        total(
            "revenue 10 baht",
            "revenue 20 baht",
            "revenue total 30 baht",
        ),
    );
    passes(
        "control: no operand states one",
        total("revenue 10", "revenue 20", "revenue total 30"),
    );
}

fn cell_claim(text: &str, quote: &str, format: &str) -> Case {
    let c = fmt(row(number_cell("2.5"), "margin change"), format);
    let mut c = c;
    c.displayed = None;
    Case {
        id: format!("{text} / {quote} / {format}"),
        claim: claim(ClaimKind::Number, text, vec![cell_quoting(quote, c)]),
        want: Want::Held("scale_unstated"),
        owner_value: None,
    }
}

#[test]
fn an_unquoted_unit_in_an_unreadable_format_is_no_scalar() {
    // The literal is typed without quotes: the active section still shows `pp` after the
    // number, so the cell is not a bare scalar.
    for format in ["0.0E+00 pp", "0.0E+00 ppt", "0.0E+00 \\p\\p"] {
        for (text, quote) in [
            ("margin change 2.5", "2.5"),
            ("margin change 2.5 pp", "2.5"),
        ] {
            let case = cell_claim(text, quote, format);
            meets(&case).unwrap();
        }
    }
    // An exponent alone states nothing; the other section's literal is no decoy for 2.5.
    let mut plain = cell_claim("margin change 2.5", "2.5", "0.0E+00");
    plain.want = Want::Pass(CheckMethod::Number, Basis::Exact);
    meets(&plain).unwrap();
    let mut decoy = cell_claim("margin change 2.5", "2.5", "0.0E+00;0.0E+00 pp");
    decoy.want = Want::Pass(CheckMethod::Number, Basis::Exact);
    meets(&decoy).unwrap();
}

#[test]
fn an_alternative_about_the_fact_holds_whichever_branch_agrees() {
    for (source, why) in [
        ("revenue 1,300 or 1,400; revenue 1,250", "alternative first"),
        ("revenue 1,250; revenue 1,300 or 1,250", "a branch agrees"),
        (
            "revenue 1,250;  revenue  1,300  or  1,400",
            "extra white space",
        ),
        ("revenue 1,250; revenue 1,300 หรือ 1,400", "a Thai joiner"),
        (
            "revenue \u{ff11},\u{ff12}\u{ff15}\u{ff10}; revenue 1,300 or 1,400",
            "full-width digits",
        ),
        (
            "revenue 1,250 as reported; revenue 1,300 or 1,400 as announced",
            "post words",
        ),
    ] {
        never_passes(why, &number("revenue 1250", source));
    }
    // A Thai claim and source, and a range or a list that is not an alternative.
    never_passes(
        "Thai",
        &number("รายได้ 1,250", "รายได้ 1,250; รายได้ 1,300 หรือ 1,400"),
    );
    passes(
        "T15a: a range with its own reading beside it",
        number("revenue 1,250", "revenue 1,250 to 1,300; revenue 1,250"),
    );
    passes(
        "control: another fact's alternative",
        number("revenue 1250", "revenue 1,250; cost 1,300 or 1,400"),
    );
}

#[test]
fn a_narrow_quote_keeps_the_blocks_conflicting_reading() {
    for block in [
        "revenue 1,250; revenue 1,300",
        "revenue 1,300; revenue 1,250",
        "revenue 1,250; revenue 1,300 or 1,400",
    ] {
        never_passes(block, &number_in("revenue 1,250", "revenue 1,250", block));
    }
    passes(
        "control: a narrow quote of a block with one reading",
        number_in(
            "revenue 1,250",
            "revenue 1,250",
            "revenue 1,250; cost 1,300",
        ),
    );
}

#[test]
fn readings_of_another_entity_are_other_facts() {
    // a claim that names no entity does not match a figure that names one.
    never_passes(
        "two entities",
        &number("revenue 1250", "Europe revenue 1250; Asia revenue 1300"),
    );
    never_passes(
        "two entities, reversed",
        &number("revenue 1250", "Asia revenue 1300; Europe revenue 1250"),
    );
    passes(
        "the claim names the entity",
        number(
            "Europe revenue 1250",
            "Europe revenue 1250; Asia revenue 1300",
        ),
    );
    never_passes(
        "one entity, two values",
        &number("revenue 1250", "Europe revenue 1250; Europe revenue 1300"),
    );
    never_passes(
        "no entity, two values",
        &number("revenue 1250", "revenue 1250; revenue 1300"),
    );
}

#[test]
fn the_variants_of_each_rule_hold_too() {
    let pct =
        |text: &str, a: &str, b: &str| derived(text, DeriveOp::PercentChange, vec![q(a), q(b)]);
    let total = |text: &str, a: &str, b: &str| derived(text, DeriveOp::Sum, vec![q(a), q(b)]);
    // Spaced signs: Thai direction word, wide spaces, another order of operands.
    for text in [
        "ยอดขายเพิ่มขึ้น \u{2212} 50%",
        "ยอดขายเพิ่มขึ้น\u{3000}-\u{3000}50%",
    ] {
        never_passes(text, &pct(text, "ยอดขาย 10", "ยอดขาย 15"));
    }
    never_passes(
        "reversed operands",
        &pct("sales increased \u{2212} 50%", "sales 15", "sales 10"),
    );
    // A zero change: full-width digits and a signed zero.
    for text in [
        "sales increased \u{ff10}%",
        "sales increased -0%",
        "sales decreased +0%",
    ] {
        never_passes(text, &pct(text, "sales 10", "sales 10"));
    }
    // A borrowed unit: Thai unit word, currency sign, a difference.
    never_passes(
        "Thai unit",
        &total("รายได้รวม 30 บาท", "รายได้ 10 บาท", "รายได้ 20"),
    );
    never_passes(
        "currency sign",
        &total("revenue total 30 ฿", "revenue ฿10", "revenue 20"),
    );
    never_passes(
        "a difference",
        &derived(
            "revenue difference 10 baht",
            DeriveOp::Difference,
            vec![q("revenue 30 baht"), q("revenue 20")],
        ),
    );
    // A suffix that ends in a wide space run or a full-width letter is no points word.
    let wide = "\u{3000}".repeat(30);
    for src in [
        format!("margin 5{wide}pointsman"),
        format!("margin 5{}จุดหมาย", " ".repeat(60)),
        "margin 5 points\u{ff38}".to_owned(),
    ] {
        never_passes(
            &src,
            &total("margin total 10 points", &src, "margin 5 points"),
        );
    }
    // Readings the claim does not tell apart by capitals stay one fact (Thai names).
    never_passes(
        "Thai entities",
        &number("รายได้ 1,250", "รายได้ 1,250; รายได้ 1,300"),
    );
    // A narrow quote of Thai or full-width text keeps the block's other reading.
    never_passes(
        "Thai narrow quote",
        &number_in("รายได้ 1,250", "รายได้ 1,250", "รายได้ 1,250; รายได้ 1,300"),
    );
    never_passes(
        "full-width narrow quote",
        &number_in(
            "revenue 1250",
            "revenue \u{ff11},\u{ff12}\u{ff15}\u{ff10}",
            "revenue \u{ff11},\u{ff12}\u{ff15}\u{ff10}; revenue \u{ff11},\u{ff13}\u{ff10}\u{ff10}",
        ),
    );
}

#[test]
fn a_true_minus_with_a_gap_is_the_claims_sign_whatever_the_verb() {
    let pct = |text: &str| {
        derived(
            text,
            DeriveOp::PercentChange,
            vec![q("sales 10"), q("sales 15")],
        )
    };
    for text in [
        "sales changed \u{2212} 50%",
        "sales went up \u{2212} 50%",
        "sales increased \u{2012} 50%",
        "sales increased \u{fe63} 50%",
    ] {
        never_passes(text, &pct(text));
    }
    never_passes(
        "a difference",
        &derived(
            "revenue rose \u{2212} 10",
            DeriveOp::Difference,
            vec![q("revenue 10"), q("revenue 20")],
        ),
    );
    // A hyphen before a size is a dash in a claim with no direction word.
    passes(
        "control: a dash before a total",
        derived(
            "revenue total - 30",
            DeriveOp::Sum,
            vec![q("revenue 10"), q("revenue 20")],
        ),
    );
}

#[test]
fn a_capitalised_modifier_is_no_other_entity() {
    for source in [
        "revenue 1,250. Announced revenue 1,300",
        "Revenue 1,250; Reported revenue 1,300",
        "Reported revenue 1,250; revenue 1,300",
    ] {
        never_passes(source, &number("revenue 1250", source));
    }
}

#[test]
fn a_figure_clipped_from_a_relocated_quote_keeps_the_blocks_suffix() {
    // The quote's space is a no-break space in the block: the quote is relocated by its key.
    let relocated = ResolvedRef::Ok {
        exact: "margin 5 points".into(),
        block_text: "margin 5\u{a0}pointsman".into(),
        quote_start: 0,
        quote_end: 15,
        unit_context: None,
        cell: None,
        sheet: None,
        quality: RefQuality::Full,
    };
    never_passes(
        "relocated quote",
        &claim(ClaimKind::Number, "margin 5 points", vec![relocated]),
    );
}

#[test]
fn a_change_or_share_never_borrows_a_unit_either() {
    for (op, text) in [
        (DeriveOp::PercentChange, "revenue increased 100%"),
        (DeriveOp::Share, "revenue share 50%"),
        (DeriveOp::Ratio, "revenue ratio 0.5"),
    ] {
        never_passes(
            text,
            &derived(text, op, vec![q("revenue 10 baht"), q("revenue 20")]),
        );
    }
    passes(
        "control: both operands state the unit",
        derived(
            "revenue increased 100%",
            DeriveOp::PercentChange,
            vec![q("revenue 10 baht"), q("revenue 20 baht")],
        ),
    );
}

#[test]
fn two_modifiers_are_no_two_entities() {
    for source in [
        "Reported revenue 1,250. Announced revenue 1,300",
        "Revised revenue 1,250; Original revenue 1,300",
        "Audited revenue 1,250; Preliminary revenue 1,300",
        "Quarterly revenue 1,250; Annual revenue 1,300",
        "Restated revenue 1,250; Originally reported revenue 1,300",
    ] {
        never_passes(source, &number("revenue 1250", source));
    }
    // Names of places and organisations are entities.
    never_passes(
        "places (round 5: the claim names none)",
        &number("revenue 1250", "Europe revenue 1250; Asia revenue 1300"),
    );
}

#[test]
fn every_minus_sign_the_normaliser_knows_is_one() {
    for sign in ["\u{2796}", "\u{2d7}", "\u{2010}", "\u{2011}"] {
        let text = format!("sales increased {sign} 50%");
        never_passes(
            &text,
            &derived(
                &text,
                DeriveOp::PercentChange,
                vec![q("sales 10"), q("sales 15")],
            ),
        );
    }
}

#[test]
fn a_points_word_is_not_the_start_of_a_hyphenated_compound() {
    let total = |src: &str| {
        derived(
            "margin total 10 points",
            DeriveOp::Sum,
            vec![q(src), q(src)],
        )
    };
    for src in [
        "margin 5 point-of-sale",
        "margin 5 pp-m",
        "margin 5 pts-based",
    ] {
        never_passes(src, &total(src));
    }
    passes(
        "control: a points word before a full stop and a comma",
        total("margin 5 points, in 2025"),
    );
}

#[test]
fn status_words_are_no_entities() {
    for source in [
        "Old revenue 1,250; New revenue 1,300",
        "Initial revenue 1,250; Latest revenue 1,300",
        "Draft revenue 1,250; Budget revenue 1,300",
        "Forecast revenue 1,250; Actual revenue 1,300",
    ] {
        never_passes(source, &number("revenue 1250", source));
    }
}

#[test]
fn an_invisible_character_does_not_hide_a_sign() {
    for gap in ["\u{200b}", "\u{2060}", "\u{ad}", "\u{feff}", " \u{200b} "] {
        for text in [
            format!("sales increased \u{2212}{gap}50%"),
            format!("ยอดขายเพิ่มขึ้น \u{2212}{gap}50%"),
        ] {
            let (a, b) = if text.starts_with("ยอด") {
                ("ยอดขาย 10", "ยอดขาย 15")
            } else {
                ("sales 10", "sales 15")
            };
            never_passes(
                &text,
                &derived(&text, DeriveOp::PercentChange, vec![q(a), q(b)]),
            );
        }
    }
}

#[test]
fn a_sentence_opening_word_is_no_entity() {
    for source in [
        "The revenue was 1,250. Our revenue was 1,300",
        "Then revenue was 1,250. This revenue was 1,300",
        "Its revenue was 1,250; Their revenue was 1,300",
        "In revenue 1,250. However revenue 1,300",
    ] {
        never_passes(source, &number("revenue 1250", source));
    }
}

#[test]
fn every_plus_sign_and_bidi_mark_is_read() {
    for sign in ["\u{2795}", "\u{fe62}", "\u{ff0b}"] {
        for gap in [
            "",
            "\u{202a}",
            "\u{202e}",
            "\u{2060}",
            "\u{2063}",
            "\u{2064}",
            "\u{2065}",
            "\u{2066}",
            "\u{2069}",
            "\u{206f}",
            "\u{17b4}",
            "\u{fff0}",
            "\u{1bca0}",
            "\u{1d173}",
            "\u{e0001}",
            "\u{61c}",
            "\u{34f}",
            "\u{180b}",
            "\u{fe0f}",
            "\u{fff9}",
        ] {
            let text = format!("sales decreased {sign}{gap}50%");
            never_passes(
                &text,
                &derived(
                    &text,
                    DeriveOp::PercentChange,
                    vec![q("sales 10"), q("sales 5")],
                ),
            );
        }
    }
}

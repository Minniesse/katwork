//! Claims that must never pass (review of PR #361, round 4). The rules are structural: a figure's
//! sign is resolved only from marks classified as a sign, a unit, a bracket or punctuation, and
//! across the whole run of gaps; a matched figure and every operand have compatible entities; a
//! relative change or share is stated in percent. Controls beside them still pass.
use super::false_passes::{never_passes, passes};
use super::harness::{cell_quoting, claim, derived, number, number_cell, q, row};
use katwork::evidence::claim::ClaimKind;
use katwork::evidence::claim::DeriveOp;

fn change(text: &str, from: &str, to: &str) -> katwork::evidence::verify::ClaimInput {
    derived(text, DeriveOp::PercentChange, vec![q(from), q(to)])
}

fn rise(text: &str) -> katwork::evidence::verify::ClaimInput {
    change(text, "sales 10", "sales 15")
}

#[test]
fn a_sign_word_holds_the_sign() {
    // Thai minus and negative words, in Thai and ASCII digits.
    for run in [
        "\u{0e25}\u{0e1a} \u{0e55}\u{0e50}%",
        "\u{0e15}\u{0e34}\u{0e14}\u{0e25}\u{0e1a} \u{0e55}\u{0e50}%",
        "\u{0e25}\u{0e1a} 50%",
        "\u{0e25}\u{0e1a}50%",
    ] {
        let text = format!("\u{0e22}\u{0e2d}\u{0e14}\u{0e02}\u{0e32}\u{0e22} {run}");
        let claim = change(
            &text,
            "\u{0e22}\u{0e2d}\u{0e14}\u{0e02}\u{0e32}\u{0e22} 10",
            "\u{0e22}\u{0e2d}\u{0e14}\u{0e02}\u{0e32}\u{0e22} 15",
        );
        never_passes(&text, &claim);
    }
    for text in [
        "sales minus 50%",
        "sales negative 50%",
        "sales Minus 50%",
        "sales NEGATIVE 50%",
    ] {
        never_passes(text, &rise(text));
    }
}

/// Characters that no rule classifies as a sign, a unit, a bracket or punctuation: math
/// operators, arrows, technical, geometric and dingbat symbols.
fn symbols() -> Vec<char> {
    [
        0x2190..0x2300,
        0x2300..0x2400,
        0x25a0..0x2600,
        0x2600..0x2700,
        0x2700..0x27c0,
        0x2a00..0x2b00,
        0x2200..0x2300,
        0x2b00..0x2c00,
    ]
    .into_iter()
    .flatten()
    .filter_map(char::from_u32)
    .filter(|c| !c.is_alphanumeric())
    .filter(|c| {
        !matches!(
            c,
            '\u{2212}'
                | '\u{2213}'
                | '\u{2238}'
                | '\u{2795}'
                | '\u{2796}'
                | '\u{2a29}'
                | '\u{2a2a}'
                | '\u{2a2c}'
        )
    })
    .collect()
}

#[test]
fn an_unclassified_mark_beside_a_figure_holds() {
    // The case of the review, exactly.
    never_passes(
        "sales 50 baht",
        &number("sales 50 baht", "sales \u{2a2b}50 baht"),
    );
    never_passes(
        "sales 50 baht",
        &number("sales \u{2a2b}50 baht", "sales 50 baht"),
    );
    never_passes("U+2A2B", &rise("sales increased \u{2a2b}50%"));
    for c in symbols() {
        let (before, after) = (format!("sales {c}50 baht"), format!("sales 50 baht {c}"));
        never_passes(&before, &number("sales 50 baht", &before));
        never_passes(&after, &number("sales 50 baht", &after));
        let text = format!("sales increased {c} 50%");
        never_passes(&text, &rise(&text));
    }
    passes("control: no mark", number("sales 50 baht", "sales 50 baht"));
    passes(
        "control: a unit symbol",
        number("sales 50 baht", "sales \u{e3f}50 baht"),
    );
}

#[test]
fn the_whole_gap_run_is_skipped_on_both_sides() {
    for gap in [" ", "\u{2800}", "\u{200b}", "\u{3164}"] {
        for n in [7, 8, 9, 32, 200] {
            let run = gap.repeat(n);
            for text in [
                format!("sales increased \u{2212}{run}50%"),
                format!("sales increased 50%{run}\u{2212}"),
                format!("sales increased 50 %{run}\u{2212}"),
            ] {
                never_passes(&text, &rise(&text));
            }
        }
    }
}

#[test]
fn the_information_separators_are_gaps() {
    for gap in ['\u{1c}', '\u{1d}', '\u{1e}', '\u{1f}'] {
        for text in [
            format!("sales increased \u{2212}{gap}50%"),
            format!("sales increased -{gap}{gap}50%"),
            format!("sales increased 50%{gap}\u{2212}"),
        ] {
            never_passes(&text, &rise(&text));
        }
        never_passes(
            "number",
            &number("sales 50 baht", &format!("sales \u{2212}{gap}50 baht")),
        );
    }
}

#[test]
fn a_matched_figure_and_every_operand_have_compatible_entities() {
    never_passes(
        "Guinea",
        &number("Guinea revenue 50", "Papua New Guinea revenue 50"),
    );
    never_passes(
        "Guinea",
        &number("Guinea revenue 50", "Revenue of Papua New Guinea 50"),
    );
    never_passes(
        "France and Germany",
        &change(
            "revenue increased 50%",
            "France revenue 10",
            "Germany revenue 15",
        ),
    );
    never_passes(
        "France and Germany",
        &change(
            "revenue increased 50%",
            "revenue France 10",
            "revenue Germany 15",
        ),
    );
    passes(
        "control: same entity",
        number("Guinea revenue 50", "Guinea revenue 50"),
    );
    passes(
        "control: same entity in both operands",
        change(
            "France revenue increased 50%",
            "France revenue 10",
            "France revenue 15",
        ),
    );
    // Held since round 6: `Q1` and `Q2` are codes the claim does not state.
    never_passes(
        "periods the claim does not state",
        &change("revenue increased 50%", "Q1 revenue 10", "Q2 revenue 15"),
    );
}

#[test]
fn a_relative_change_and_a_share_are_stated_in_percent() {
    never_passes("increase", &rise("sales increased 50"));
    never_passes(
        "decrease",
        &change("sales decreased 50", "sales 10", "sales 5"),
    );
    never_passes(
        "share",
        &derived(
            "sales share 50",
            DeriveOp::Share,
            vec![q("sales 5"), q("sales 10")],
        ),
    );
    passes("control: percent", rise("sales increased 50%"));
    passes(
        "control: share in percent",
        derived(
            "sales share 50%",
            DeriveOp::Share,
            vec![q("sales 5"), q("sales 10")],
        ),
    );
}

#[test]
fn variants_of_the_round4_rules_hold() {
    // Sign words and unclassified marks, in claims and in sources.
    for text in [
        "sales increased \u{2a2b} 50%",
        "sales increased 50% \u{2a2b}",
        "sales increased \u{2192}50%",
        "sales increased \u{274c}50%",
        "sales increased \u{25b3}50%",
        "sales increased 50\u{2a2b}%",
        "sales increased (minus) 50%",
        "sales increased minus-50%",
        "sales increased NEGATIVE\u{3000}50%",
        "sales increased \u{0e15}\u{0e34}\u{0e14}\u{0e25}\u{0e1a}50%",
        "sales increased \u{0e25}\u{0e1a}\u{0e50}%",
    ] {
        never_passes(text, &rise(text));
    }
    for src in [
        "sales \u{2a2b} 50 baht",
        "sales negative 50 baht",
        "sales \u{0e25}\u{0e1a} 50 baht",
        "sales 50 baht \u{2a2b}",
        "sales 50 baht \u{2262}",
        "sales \u{2216}50 baht",
    ] {
        never_passes(src, &number("sales 50 baht", src));
    }
    // Gap runs of any length and mix, either side.
    let mix = "\u{1c}\u{2800}\u{200b}\u{3164} \u{1f}".repeat(9);
    for text in [
        format!("sales increased \u{2212}{mix}50%"),
        format!("sales increased 50%{mix}\u{2212}"),
        format!("sales increased 50 %{mix}\u{ff0d}"),
    ] {
        never_passes(&text, &rise(&text));
    }
    // Entities that overlap by a word.
    for (claim, src) in [
        ("Korea revenue 50", "South Korea revenue 50"),
        ("Dakota revenue 50", "North Dakota revenue 50"),
        ("Congo revenue 50", "Republic of Congo revenue 50"),
        ("Kong revenue 50", "Hong Kong revenue 50"),
        ("York revenue 50", "New York revenue 50"),
        ("Guinea revenue 50", "Papua New Guinea: revenue 50"),
    ] {
        never_passes(src, &number(claim, src));
    }
    for (from, to) in [
        ("Tokyo sales 10", "Osaka sales 15"),
        ("sales Tokyo 10", "sales Osaka 15"),
        ("Acme sales 10", "sales 15"),
    ] {
        never_passes(to, &change("sales increased 50%", from, to));
    }
    // Relative changes and shares without a percent unit.
    for text in [
        "sales rose 50",
        "sales grew 50",
        "sales share 0.5",
        "sales up 50",
    ] {
        never_passes(text, &rise(text));
    }
    never_passes(
        "share",
        &derived(
            "sales share 50",
            DeriveOp::Share,
            vec![q("sales 5"), q("sales 10")],
        ),
    );
}

#[test]
fn only_marks_a_rule_reads_stand_beside_a_figure() {
    // Review of 8980f70: marks that look like punctuation but are signs, operators, dashes or
    // combining marks set apart from the letter they belong to.
    for c in [
        '\u{d7}', '\u{f7}', '\u{ffe2}', '\u{ffe4}', '\u{2053}', '\u{301c}', '\u{ff5e}', '\u{2022}',
        '\u{2027}', '\u{2044}', '\u{204e}', '\u{320}', '\u{336}', '\u{335}', '\u{305}', '\u{332}',
    ] {
        let (before, after) = (format!("sales {c}50 baht"), format!("sales 50 baht {c}"));
        never_passes(&before, &number("sales 50 baht", &before));
        never_passes(&after, &number("sales 50 baht", &after));
        let text = format!("sales increased {c}50%");
        never_passes(&text, &rise(&text));
    }
    // Held since round 6: the word after the figure is a word the claim does not state.
    never_passes(
        "an accented word after the figure",
        &number("sales 50 baht", "sales 50 baht cafe\u{301}"),
    );
    passes(
        "control: an accent on its letter",
        number("sales 50 baht cafe\u{301}", "sales 50 baht cafe\u{301}"),
    );
    passes(
        "control: an accent before the figure",
        number("cafe\u{301} sales 50 baht", "cafe\u{301} sales 50 baht"),
    );
}

#[test]
fn entities_in_capitals_or_in_brackets_are_entities() {
    never_passes(
        "capitals",
        &change(
            "revenue increased 50%",
            "FRANCE revenue 10",
            "GERMANY revenue 15",
        ),
    );
    never_passes(
        "capitals",
        &derived(
            "revenue share 50%",
            DeriveOp::Share,
            vec![q("FRANCE revenue 5"), q("GERMANY revenue 10")],
        ),
    );
    never_passes(
        "brackets",
        &change(
            "revenue increased 50%",
            "revenue 10 (France)",
            "revenue 15 (Germany)",
        ),
    );
    never_passes(
        "capitals",
        &number("Guinea revenue 50", "PAPUA NEW GUINEA revenue 50"),
    );
    passes(
        "control: the same acronym in both, stated by the claim",
        change(
            "NASA revenue increased 50%",
            "NASA revenue 10",
            "NASA revenue 15",
        ),
    );
    // Held by the founder ruling of 2026-12-17: a currency word reads only at its figure, so
    // `THB` before a label is no acronym the operands share.
    never_passes(
        "a currency word before the label in both",
        &change("revenue increased 50%", "THB revenue 10", "THB revenue 15"),
    );
}

#[test]
fn a_sign_after_a_long_unit_and_partial_entities_hold() {
    // Review of 0bf6d9c: the stretch after a figure is a few words, not eight characters.
    for src in [
        "sales 50 kilograms \u{2212}",
        "sales 50 baht per kilogram \u{2212}",
        "sales 50 kilograms \u{2a2b}",
        "sales 50 kilograms per cubic metre \u{2a2b}",
    ] {
        let claim = src.rsplit_once(' ').map_or(src, |(head, _)| head);
        never_passes(src, &number(claim, src));
    }
    // A claim that names part of an operand's entity, or of a region the figure also names.
    never_passes(
        "operands",
        &change(
            "Guinea revenue increased 50%",
            "Papua New Guinea revenue 10",
            "Papua New Guinea revenue 15",
        ),
    );
    never_passes(
        "operands",
        &derived(
            "Guinea sales share 50%",
            DeriveOp::Share,
            vec![
                q("Papua New Guinea sales 5"),
                q("Papua New Guinea sales 10"),
            ],
        ),
    );
    never_passes(
        "Asia Europe",
        &number("Europe revenue 50", "Asia Europe revenue 50"),
    );
    never_passes(
        "Europe Asia",
        &number("Europe revenue 50", "Europe revenue 50 Asia"),
    );
    never_passes(
        "capitals",
        &number("GUINEA revenue 50", "Papua New Guinea revenue 50"),
    );
    passes(
        "control: the same region",
        number("Europe revenue 50", "Europe revenue 50"),
    );
    passes(
        "control: the same entity in both operands",
        change(
            "Guinea revenue increased 50%",
            "Guinea revenue 10",
            "Guinea revenue 15",
        ),
    );
}

#[test]
fn cells_have_entities_and_a_mark_before_a_qualifier_word_holds() {
    // Review of e6b1e00: a cell's row header is its entity; a sign or mark across a word.
    let cell = |shown: &str, header: &str| cell_quoting(shown, row(number_cell(shown), header));
    never_passes(
        "cells",
        &derived(
            "revenue increased 50%",
            DeriveOp::PercentChange,
            vec![cell("10", "France revenue"), cell("15", "Germany revenue")],
        ),
    );
    never_passes(
        "cells",
        &derived(
            "Guinea revenue increased 50%",
            DeriveOp::PercentChange,
            vec![
                cell("10", "Guinea revenue"),
                cell("15", "Papua New Guinea revenue"),
            ],
        ),
    );
    never_passes(
        "cell",
        &claim(
            ClaimKind::Number,
            "Guinea revenue 50",
            vec![cell("50", "Papua New Guinea revenue")],
        ),
    );
    passes(
        "control: a cell of the claim's entity",
        claim(
            ClaimKind::Number,
            "Guinea revenue 50",
            vec![cell("50", "Guinea revenue")],
        ),
    );
    for src in [
        "sales \u{2212} about 50",
        "sales \u{2a2b} about 50",
        "sales \u{2212} at least 50",
        "sales \u{2a2b} roughly 50",
        "sales \u{2212} 50 baht",
    ] {
        let claim = src.replace(" \u{2212}", "").replace(" \u{2a2b}", "");
        never_passes(src, &number(&claim, src));
    }
}

#[test]
fn a_minus_behind_a_plus_short_capitals_and_a_trailing_dash_hold() {
    // Review of 677d285: signs further back than the one on the figure, short entities in
    // capitals, a dash after the figure across a gap.
    for src in [
        "sales \u{2212}~+50 baht",
        "sales \u{2212} ~ +50 baht",
        "sales \u{2212} reported +50 baht",
        "sales \u{2212}#+50 baht",
        "sales - ~+50 baht",
        "sales 50 baht -",
        "sales 50 baht \u{2013}",
        "sales 50 baht   -",
    ] {
        let claim = "sales 50 baht";
        never_passes(src, &number(claim, src));
    }
    for text in [
        "sales increased \u{2212}~+50%",
        "sales increased \u{2212}*+50%",
        "sales increased \u{2212}\u{2018}+50%",
        "sales increased 50% -",
        "sales increased 50%  \u{2013}",
    ] {
        never_passes(text, &rise(text));
    }
    never_passes(
        "operand",
        &change("sales increased 50%", "sales 10 -", "sales 15"),
    );
    for (claim, src) in [
        ("US revenue 50", "US Virgin Islands revenue 50"),
        ("UK revenue 50", "UK Overseas Territories revenue 50"),
        ("USA revenue 50", "USA Today revenue 50"),
        ("UAE revenue 50", "UAE Dubai revenue 50"),
    ] {
        never_passes(src, &number(claim, src));
    }
    never_passes(
        "operands",
        &change(
            "US sales increased 50%",
            "US Virgin Islands sales 10",
            "US Virgin Islands sales 15",
        ),
    );
    // Held since round 6: `total` is a word the claim does not state.
    never_passes(
        "a word before a currency code",
        &number("Revenue: THB 1,250", "Total revenue: THB 1,250"),
    );
    passes(
        "control: a currency code",
        number("Total revenue: THB 1,250", "Total revenue: THB 1,250"),
    );
    passes(
        "control: an acronym entity",
        number("US revenue 50", "US revenue 50"),
    );
    // Held since round 6: `audited` is a word the claim does not state.
    never_passes(
        "a dash before unstated text",
        &number("sales 50 baht", "sales 50 baht - audited"),
    );
    // The claim that states the word after the dash is held too (the post ends at the dash).
    never_passes(
        "a dash before stated text",
        &number("sales 50 baht - audited", "sales 50 baht - audited"),
    );
}

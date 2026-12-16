//! Claims that must never pass (review of PR #361, round 3): the sign of a figure is bound once,
//! from the whole run of sign characters and gaps before it, and an identity nobody resolved
//! holds. Each claim is held or contradicted, and no figure check is `Supported`; controls
//! beside them still pass.
use super::false_passes::{never_passes, passes};
use super::harness::{Case, Want, derived, meets, number, q};
use katwork::evidence::claim::DeriveOp;

/// Every code point the sign gap accepts that is no white space: the normaliser's invisible
/// code points, the Hangul fillers and the Braille blank.
const GAPS: [&str; 9] = [
    "\u{115f}", "\u{1160}", "\u{3164}", "\u{ffa0}", "\u{2800}", "\u{200b}", "\u{ad}", "\u{feff}",
    "\u{2060}",
];

fn change(text: &str, from: &str, to: &str) -> katwork::evidence::verify::ClaimInput {
    derived(text, DeriveOp::PercentChange, vec![q(from), q(to)])
}

fn rise(text: &str) -> katwork::evidence::verify::ClaimInput {
    change(text, "sales 10", "sales 15")
}

fn fall(text: &str) -> katwork::evidence::verify::ClaimInput {
    change(text, "sales 10", "sales 5")
}

#[test]
fn a_minus_across_any_gap_is_a_minus() {
    for gap in GAPS {
        for (word, digits) in [
            ("sales increased", "50"),
            ("sales increased", "\u{ff15}\u{ff10}"),
            ("sales increased", "\u{0e55}\u{0e50}"),
        ] {
            for run in [
                format!("\u{2212} {gap} {digits}%"),
                format!("\u{2212}{gap}{digits}%"),
                format!("- {gap} {digits}%"),
                format!("\u{ff0d} {gap} {digits}%"),
            ] {
                let text = format!("{word} {run}");
                never_passes(&text, &rise(&text));
            }
        }
    }
}

#[test]
fn opposing_or_repeated_signs_hold_as_direction() {
    for run in [
        "\u{2212} + 50%",
        "+ \u{2212} 50%",
        "\u{2212} \u{ff0b} \u{ff15}\u{ff10}%",
        "\u{ff0b} \u{ff0d} 50%",
        "\u{2212}\u{2212} 50%",
        "++ 50%",
        "+ + 50%",
        "- \u{200b} + \u{0e55}\u{0e50}%",
    ] {
        for text in [
            format!("sales increased {run}"),
            format!("sales decreased {run}"),
            format!("sales {run}"),
        ] {
            never_passes(&text, &rise(&text));
            never_passes(&text, &fall(&text));
        }
    }
    // The cases of the review, exactly.
    never_passes(
        "increased minus plus",
        &rise("sales increased \u{2212} + \u{ff15}\u{ff10}%"),
    );
    never_passes(
        "decreased plus minus",
        &fall("sales decreased \u{ff0b} \u{ff0d} \u{ff15}\u{ff10}%"),
    );
}

#[test]
fn one_sign_is_one_sign() {
    passes("increase, plus", rise("sales increased + 50%"));
    passes(
        "increase, plus across a gap",
        rise("sales increased +\u{3164} 50%"),
    );
    passes("decrease, minus", fall("sales decreased \u{2212} 50%"));
    passes(
        "decrease, minus across a gap",
        fall("sales decreased \u{2212}\u{2800} 50%"),
    );
    passes(
        "decrease, minus, Thai digits",
        fall("sales decreased \u{2212} \u{0e55}\u{0e50}%"),
    );
}

#[test]
fn number_comparison_reads_a_spaced_minus() {
    let sources = [
        "sales \u{2212} 50 baht",
        "sales \u{2212} \u{ff15}\u{ff10} baht",
        "sales \u{2212}\u{3164}50 baht",
        "sales \u{ff0d}\u{2800}50 baht",
    ];
    for src in sources {
        never_passes(src, &number("sales 50 baht", src));
        never_passes(src, &number("sales \u{ff15}\u{ff10} baht", src));
    }
    // Neither side's sign is dropped, in either direction.
    never_passes(
        "unsigned source",
        &number("sales \u{2212} \u{ff15}\u{ff10} baht", "sales 50 baht"),
    );
    never_passes(
        "thai",
        &number("รายได้ 50 บาท", "รายได้ \u{2212} \u{0e55}\u{0e50} บาท"),
    );
    never_passes(
        "thai reversed",
        &number("รายได้ \u{2212} \u{0e55}\u{0e50} บาท", "รายได้ 50 บาท"),
    );
    passes(
        "control: the same sign on both sides",
        number(
            "sales \u{2212} 50 baht",
            "sales \u{2212} \u{ff15}\u{ff10} baht",
        ),
    );
    passes(
        "control: a minus and a scanned minus",
        number("sales -50 baht", "sales \u{2212} 50 baht"),
    );
    passes(
        "control: no sign",
        number("sales 50 baht", "sales \u{ff15}\u{ff10} baht"),
    );
}

#[test]
fn a_minus_beside_brackets_is_read_across_any_gap() {
    let loss = |src: &str| number("net loss 1,254", src);
    for gap in [
        " ",
        "\u{200b}",
        "\u{3164}",
        "\u{2800}",
        " \u{115f} ",
        "\u{1160}",
    ] {
        let src = format!("net profit (loss) \u{2212}{gap}(1,254)");
        never_passes(&src, &loss(&src));
        let thai = format!("กำไร (ขาดทุน) \u{2212}{gap}(\u{0e51},\u{0e52}\u{0e55}\u{0e54})");
        never_passes(&thai, &number("ขาดทุน 1,254", &thai));
    }
    // Bracket and minus both apply: held as the adjacent form is.
    let case = Case {
        id: "spaced minus and brackets".into(),
        claim: loss("net profit (loss) \u{2212} (1,254)"),
        want: Want::Held("number_ambiguous"),
        owner_value: None,
    };
    assert_eq!(meets(&case), Ok(()));
    passes(
        "control: brackets alone",
        number("net loss 1,254", "net profit (loss) (1,254)"),
    );
}

#[test]
fn an_unknown_capitalised_word_leaves_the_identity_open() {
    for src in [
        "Provisional revenue 1,250; Definitive revenue 1,300",
        "Definitive revenue 1,300; Provisional revenue 1,250",
        "Seasonal revenue 1,250; Pilot revenue 1,300",
        "Europe revenue 1,250; Pilot revenue 1,300",
        "Pilot revenue 1,300; Europe revenue 1,250",
        "Provisional revenue 1,250; Asia revenue 1,300",
    ] {
        never_passes(src, &number("revenue 1250", src));
        never_passes(
            src,
            &number("revenue \u{ff11}\u{ff12}\u{ff15}\u{ff10}", src),
        );
    }
    never_passes(
        "two known entities (round 5: the claim names none)",
        &number("revenue 1250", "Europe revenue 1250; Asia revenue 1300"),
    );
    passes(
        "control: the claim names it",
        number(
            "Pilot revenue 1250",
            "Pilot revenue 1250; Europe revenue 1300",
        ),
    );
}

#[test]
fn variants_of_the_sign_rule_hold() {
    let signs = [
        "sales decreased \u{2212} + 50%",
        "sales decreased + \u{2212} 50%",
        "sales increased - \u{2212} 50%",
        "sales increased \u{3000}\u{2212}\u{3000}\u{2003}50%",
        "sales increased \u{2212}\u{200e}\u{200f}50%",
        "sales increased \u{2212}\t50%",
        "sales increased \u{2212}\n50%",
        "sales increased \u{2212}\u{a0}50%",
        "sales increased \u{2212}\u{115f}\u{1160}\u{3164}\u{ffa0}\u{2800}50%",
        "sales increased \u{2212}\u{e0001}50%",
        "sales increased \u{2796} \u{3164} 50%",
        "sales increased \u{2212} \u{ff0b} \u{0e55}\u{0e50}%",
    ];
    for text in signs {
        never_passes(text, &rise(text));
        never_passes(text, &fall(text));
    }
    for src in [
        "sales \u{2212}(50) baht",
        "sales \u{2212}\u{3164}(50) baht",
        "sales + (50) baht",
        "sales + 50 baht",
        "sales \u{2212} \u{2212} 50 baht",
        "sales \u{2212}\u{2212}50 baht",
        "sales \u{2212} -50 baht",
        "sales \u{ff0b} \u{ff0d}\u{ff15}\u{ff10} baht",
        "sales + \u{2212} 50 baht",
    ] {
        for claim in ["sales 50 baht", "sales -50 baht", "sales (50) baht"] {
            if src == "sales + 50 baht" && claim == "sales 50 baht" {
                continue;
            }
            never_passes(&format!("{claim} / {src}"), &number(claim, src));
        }
    }
}

#[test]
fn variants_of_the_identity_rule_hold() {
    for src in [
        "Unaudited revenue 1,250; Audited revenue 1,300",
        "Q1 revenue 1,250; Q2 revenue 1,300",
        "Group revenue 1,250; Segment revenue 1,300",
        "Revenue (Thailand) 1,250; Revenue (Vietnam) 1,300",
        "revenue 1,250 Provisional; revenue 1,300 Final",
        "FY2025 revenue 1,250; FY2026 revenue 1,300",
        "Europe revenue 1,250; Europe Pilot revenue 1,300",
        "provisional revenue 1,250; definitive revenue 1,300",
        "Asia revenue 1,250; revenue 1,300",
        "revenue 1,250; Asia revenue 1,300",
        "\u{ff30}rovisional revenue 1,250; \u{ff24}efinitive revenue 1,300",
        "PROVISIONAL revenue 1,250; DEFINITIVE revenue 1,300",
        "Europe Pilot revenue 1,250; Asia revenue 1,300",
        "รายได้เบื้องต้น 1,250; รายได้สุดท้าย 1,300",
        "europe revenue 1,250; asia revenue 1,300",
    ] {
        never_passes(src, &number("revenue 1250", src));
        never_passes(src, &number("revenue 1250", &src.replace("; ", ". ")));
    }
}

#[test]
fn more_variants_of_the_sign_rule_hold() {
    for text in [
        "\u{2212} + 50% sales increased",
        "sales: \u{2212} \u{200b} + 50% increase",
        "sales increased by \u{2212} + 50%",
        "sales increased by + \u{2212} \u{0e55}\u{0e50}%",
        "sales rose \u{2212}\u{2212}\u{ff15}\u{ff10}%",
    ] {
        never_passes(text, &rise(text));
    }
    for text in [
        "sales decreased by \u{ff0b} \u{3164} \u{ff0d} 50%",
        "sales fell + \u{2212} \u{ff15}\u{ff10}%",
    ] {
        never_passes(text, &fall(text));
    }
    for (claim, src) in [
        ("sales 50 baht", "sales: \u{2212}\u{3000}50 baht"),
        ("sales \u{2212} 50 baht", "sales: 50 baht"),
        (
            "sales \u{2212}\u{3164}\u{ff15}\u{ff10} baht",
            "sales: \u{ff15}\u{ff10} baht",
        ),
        ("sales 50 baht", "sales minus \u{2212} 50 baht"),
        ("sales 50 baht", "sales ติดลบ + 50 baht"),
        ("sales 50 baht", "sales (50) \u{2212} baht"),
    ] {
        never_passes(src, &number(claim, src));
    }
}

#[test]
fn a_figure_with_no_trustworthy_sign_is_another_reading() {
    for src in [
        "cost 1,250; cost \u{2212} + 1,250",
        "cost \u{2212} + 1,250; cost 1,250",
        "cost 1,250; cost \u{2212}\u{3164}\u{2212} 1,250",
        "cost 1,250; cost \u{2212}(1,250)",
        "cost 1,250; cost + (1,250)",
        "cost \u{ff11},\u{ff12}\u{ff15}\u{ff10}; cost \u{2212} + \u{ff11},\u{ff12}\u{ff15}\u{ff10}",
    ] {
        never_passes(src, &number("cost 1,250", src));
        never_passes(src, &number("cost 1,250", &src.replace("; ", ". ")));
    }
    passes(
        "control: one reading",
        number("cost 1,250", "cost 1,250; price 7"),
    );
}

#[test]
fn every_sign_character_is_read_and_a_sign_apart_from_its_figure_holds() {
    // Superscript, subscript and variant minus and plus signs, the plus-minus signs, other dashes.
    for sign in [
        "\u{207b}", "\u{208b}", "\u{2052}", "\u{2213}", "\u{b1}", "\u{207a}", "\u{208a}",
        "\u{fb29}", "\u{2014}", "\u{2015}", "\u{2043}", "\u{1806}", "\u{2e3a}", "\u{fe58}",
    ] {
        for gap in ["", " "] {
            let text = format!("sales increased {sign}{gap}50%");
            let plus = matches!(sign, "\u{207a}" | "\u{208a}" | "\u{fb29}");
            // A plus agrees with an increase; against a decrease it does not.
            let text = if plus {
                text.replace("increased", "decreased")
            } else {
                text
            };
            never_passes(&text, &if plus { fall(&text) } else { rise(&text) });
            let long = matches!(
                sign,
                "\u{2014}" | "\u{2015}" | "\u{2043}" | "\u{1806}" | "\u{2e3a}" | "\u{fe58}"
            );
            if plus || (long && gap == " ") {
                continue; // a plus states the figure's own sign; a spaced long dash is a separator
            }
            let src = format!("sales {sign}{gap}50 baht");
            never_passes(&src, &number("sales 50 baht", &src));
            let block = format!("cost 1,250; cost {sign}{gap}1,250");
            never_passes(&block, &number("cost 1,250", &block));
        }
    }
    // A spaced hyphen or dash before a size is a sign or a separator: held either way.
    for dash in ["-", "\u{2013}", "\u{2010}", "\u{fe63}"] {
        let src = format!("sales {dash} 50 baht");
        never_passes(&src, &number("sales 50 baht", &src));
        let block = format!("cost {dash} 1,250; cost 1,250");
        never_passes(&block, &number("cost 1,250", &block));
    }
    // Something other than a gap between the sign and the figure.
    for text in [
        "sales increased \u{2212} ~50%",
        "sales increased \u{2212}\u{20ac}50%",
        "sales increased \u{2212} \u{201c}50\u{201d}%",
    ] {
        never_passes(text, &rise(text));
    }
    never_passes("decreased plus tilde", &fall("sales decreased + ~50%"));
    for src in [
        "sales \u{2212}\u{20ac}50 baht",
        "sales \u{2212}\u{201c}50\u{201d} baht",
        "cost 1,250; cost \u{2212} ~1,250",
    ] {
        never_passes(src, &number("sales 50 baht", src));
        never_passes(src, &number("cost 1,250", src));
    }
    // A minus after the figure (an accounting format) is a sign too.
    for src in [
        "cost 1,250; cost 1,250\u{2212}",
        "cost 1,250; cost 1,250\u{ff0d}",
    ] {
        never_passes(src, &number("cost 1,250", src));
    }
    never_passes("trailing minus", &rise("sales increased 50\u{2212}%"));
    passes(
        "control: a plain figure",
        number("cost 1,250", "cost 1,250; price 7."),
    );
    passes(
        "control: a points suffix",
        number("margin 2.5 pp", "margin 2.5 pp."),
    );
}

#[test]
fn regions_that_overlap_are_not_different_entities() {
    for src in [
        "Europe revenue 1,250; EMEA revenue 1,300",
        "America revenue 1,250; Americas revenue 1,300",
        "APAC revenue 1,300; Asia revenue 1,250",
    ] {
        never_passes(src, &number("revenue 1250", src));
    }
}

#[test]
fn a_sign_before_a_unit_word_or_after_a_unit_holds() {
    for (claim, src) in [
        ("sales USD 50", "sales \u{2212}USD 50"),
        ("sales USD 50", "sales -USD 50"),
        ("sales THB 50", "sales \u{2212} THB 50"),
        ("sales Baht 50", "sales \u{2212}Baht 50"),
        ("sales 50 baht", "sales 50 baht\u{2212}"),
        ("sales 50 baht", "sales 50 baht \u{2212}"),
        ("sales 50 baht", "sales 50 baht \u{ff0d}"),
        ("sales 1,250.00", "sales 1,250.00-"),
        ("sales 50%", "sales 50 % \u{2212}"),
        ("รายได้ 50 บาท", "รายได้ 50 บาท \u{2212}"),
        (
            "sales \u{ff15}\u{ff10} baht",
            "sales \u{ff15}\u{ff10} baht \u{2212}",
        ),
    ] {
        never_passes(src, &number(claim, src));
    }
    never_passes(
        "trailing minus after a percent sign",
        &rise("sales increased 50 % \u{2212}"),
    );
    never_passes(
        "minus before a unit word",
        &rise("sales increased \u{2212} USD 50%"),
    );
}

#[test]
fn a_minus_between_two_figures_is_no_sign() {
    for src in [
        "cost 1,250 \u{2212} 300",
        "cost 1,250\u{2212}300",
        "cost 1,250 \u{ff0d} 300",
    ] {
        never_passes(src, &number("cost \u{2212}300", src));
    }
    passes(
        "control: an em dash label",
        number("revenue 1,250", "revenue \u{2014} 1,250"),
    );
}

#[test]
fn a_period_code_is_no_figure_before_a_minus() {
    for code in ["Q3", "H1", "FY2026", "Q3-24"] {
        let src = format!("sales {code} \u{2212} 50 baht");
        never_passes(&src, &number(&format!("sales {code} 50 baht"), &src));
        let text = format!("sales {code} \u{2212} 50%");
        never_passes(&text, &rise(&text.replace(code, "")));
        let op = derived(
            &text,
            DeriveOp::PercentChange,
            vec![
                q(&format!("sales {code} 10")),
                q(&format!("sales {code} 15")),
            ],
        );
        never_passes(&text, &op);
    }
    never_passes(
        "thai",
        &number("รายได้ Q3 50 บาท", "รายได้ Q3 \u{2212} \u{0e55}\u{0e50} บาท"),
    );
}

#[test]
fn more_minus_and_plus_characters_are_read() {
    for sign in ["\u{2d6}", "\u{2a2a}", "\u{2238}", "\u{2a29}", "\u{2a2c}"] {
        let plus = sign == "\u{2d6}";
        let text = format!("sales decreased {sign}50%");
        if plus {
            never_passes(&text, &fall(&text));
        } else {
            let text = text.replace("decreased", "increased");
            never_passes(&text, &rise(&text));
        }
    }
}

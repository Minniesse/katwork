use rust_decimal::Decimal;

use super::{Decision, Per, Qty, decide};

fn qty(value: i64, ambiguous: bool, index: usize) -> Qty {
    Qty {
        raw: Decimal::from(value),
        effective: Decimal::from(value),
        scale: 0,
        unit: None,
        exp: Some(0),
        raw_exp: Some(0),
        ambiguous,
        index: Some(index),
        per: Per::Unit,
        flipped: false,
        doubly_negative: false,
        sign: None,
        sign_held: false,
    }
}

#[test]
fn decide_skips_an_ambiguous_first_equal() {
    let claim = qty(1250, false, 0);
    // The first equal figure is ambiguous, the second is plain: the second decides.
    let sources = [qty(1250, true, 1), qty(1250, false, 2)];
    assert!(matches!(decide(&claim, &sources, false), Decision::Equal));
    // Only ambiguous equal figures: held open.
    let sources = [qty(1250, true, 1), qty(900, false, 2), qty(1250, true, 3)];
    assert!(matches!(
        decide(&claim, &sources, false),
        Decision::Open("number_ambiguous")
    ));
}

/// 200 generated mixes of qualifiers and figures: `pair` and `qualifier::pair_with_numbers` give
/// what the pairing before the merge gave.
#[test]
fn pairing_equals_the_reference_on_generated_mixes() {
    use super::super::qualifier;
    use super::pair;
    use crate::evidence::scan_ctx;
    let parts = [
        "revenue",
        "at least",
        "not",
        "1,250",
        "2.5%",
        "and",
        "\u{e3f}300",
        "no more than",
        "ไม่เกิน",
        "ขั้นต่ำ",
        "or",
        "10 baht",
        "-5",
        "3 million",
        "about",
        "(40)",
        "in 2025",
    ];
    let ctx = scan_ctx();
    let mut seed = 7_u64;
    let mut next = |bound: usize| {
        seed = seed
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (seed >> 33) as usize % bound
    };
    for round in 0..200 {
        let words: Vec<&str> = (0..6 + next(9)).map(|_| parts[next(parts.len())]).collect();
        let text = words.join(" ");
        let spans = qualifier::spans(&text);
        let numbers = katwork_thai::find_numbers(&text, &ctx).expect("scannable");
        assert_eq!(
            pair(&spans, &numbers),
            pair_reference(&spans, &numbers),
            "round {round}: {text:?}"
        );
        let paired = qualifier::pair_with_numbers(&text, &ctx).expect("scannable");
        let reference = pair_reference(&spans, &numbers);
        let got: Vec<_> = paired.iter().map(|(q, i)| (q.meaning, *i)).collect();
        assert_eq!(got, reference, "round {round}: {text:?}");
    }
}

/// The pairing `pair` replaced, kept to check the replacement against it.
fn pair_reference(
    spans: &[super::Qualifier],
    numbers: &[katwork_thai::Found<katwork_thai::Number>],
) -> Vec<(super::Meaning, Option<usize>)> {
    spans
        .iter()
        .map(|q| {
            let next = numbers.iter().position(|n| {
                n.value.role == katwork_thai::NumberRole::Quantity && n.start >= q.end
            });
            (q.meaning, next)
        })
        .collect()
}

/// The names stored in check details never change with a rename of the variant.
#[test]
fn per_names_are_the_stored_ones() {
    assert_eq!(Per::Unit.name(), "unit");
    assert_eq!(Per::Points.name(), "points");
    assert_eq!(Per::Basis.name(), "basis_points");
}

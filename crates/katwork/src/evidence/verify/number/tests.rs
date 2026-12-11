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

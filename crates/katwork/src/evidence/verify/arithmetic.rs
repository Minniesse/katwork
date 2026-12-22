//! A derived figure: one aggregate comparison of the claim's value with the operation over its
//! cited operands, in `Decimal`, never operand-by-operand equality.
use std::collections::BTreeSet;

use katwork_thai::{Ctx, Unit};
use rust_decimal::Decimal;
use serde_json::{Value, json};

use super::bind::Group;
use super::bind::sign::Sign;
use super::number::{self, ClaimSide, Compared, Per, Qty, round_to, settle, stopped};
use super::scan::{self, Scan};
use super::subject::{self, OP_WORDS, Source};
use super::{
    Basis, CheckMethod, CheckOutcome, CheckVerdict, ClaimInput, MAX_FIGURE_REFS, ordinal,
    resolve::is_resolved,
};
use crate::evidence::claim::{Derive, DeriveOp};

/// Words saying the change went up or down: a decrease word makes the claim's value negative.
const INCREASE: &[&str] = &["เพิ่มขึ้น", "increase", "increased", "rose", "grew"];
const DECREASE: &[&str] = &["ลดลง", "decrease", "decreased", "fell", "declined"];

/// The operands in `args` order (a, b): `sum` of all; `difference` = a − b; `ratio` = a ÷ b;
/// `share` = a ÷ b × 100; `percent_change` = (b − a) ÷ a × 100. `Err` for a division by zero (or an overflow).
fn compute(op: DeriveOp, values: &[Decimal]) -> Result<Decimal, &'static str> {
    let overflow = "arithmetic_mismatch";
    let pair = || match values {
        [a, b] => Ok((*a, *b)),
        _ => Err("operand_missing"),
    };
    let divide = |n: Decimal, d: Decimal| {
        if d.is_zero() {
            Err("division_by_zero")
        } else {
            n.checked_div(d).ok_or(overflow)
        }
    };
    let hundred = |v: Decimal| v.checked_mul(Decimal::ONE_HUNDRED).ok_or(overflow);
    match op {
        DeriveOp::Sum => values
            .iter()
            .try_fold(Decimal::ZERO, |acc, v| acc.checked_add(*v))
            .ok_or(overflow),
        DeriveOp::Difference => {
            let (a, b) = pair()?;
            a.checked_sub(b).ok_or(overflow)
        }
        DeriveOp::Ratio => {
            let (a, b) = pair()?;
            divide(a, b)
        }
        DeriveOp::Share => {
            let (a, b) = pair()?;
            hundred(divide(a, b)?)
        }
        DeriveOp::PercentChange => {
            let (a, b) = pair()?;
            hundred(divide(b.checked_sub(a).ok_or(overflow)?, a)?)
        }
    }
}

/// The `Arithmetic` check of a derived claim, plus a `Qualifier` check per operand whose fields
/// hold other negations or comparators than the claim. Each operand ref must resolve with full
/// quality and yield exactly one quantity, and no ref may be named twice (`operand_missing`);
/// their explicit units must agree with each other and with the claim (`operand_units_differ`).
/// The result, compared at the claim's precision, is `Supported`, `Derived`, or `Contradicted`,
/// `arithmetic_mismatch`; it is held open when only one side states a scale (`scale_unstated`),
/// when it matches only with the operands swapped (`operand_order`), or when it differs only in
/// sign from a claim with no direction word. The subject rule, the operation's own words left out
/// of the claim's, reads every operand on its own for a sum and their union otherwise (a change
/// spans two periods); a missed subject holds the check open.
pub(super) fn check(
    claim: &ClaimInput,
    side: &ClaimSide,
    derive: &Derive,
    ctx: &Ctx,
) -> Vec<CheckOutcome> {
    let open =
        |code: &'static str, detail| vec![stopped((CheckMethod::Arithmetic, code, detail), None)];
    let Some((_, value)) = &side.figure else {
        return vec![];
    };
    // The claim's signs bound once (`− 50%`, `− + 50%`): conflicting ones state no direction.
    if value.sign_held {
        return open("arithmetic_mismatch", json!({"reason": "direction"}));
    }
    // A claim figure the scanner read with another reading (a Thai sign word) has no direction.
    // (A lone dash only marks the figure ambiguous for a source, which keeps its own reading.)
    if value.ambiguous && value.sign != Some(Sign::Dash) {
        return open("number_ambiguous", json!({"reason": "claim_figure"}));
    }
    let distinct: BTreeSet<u8> = derive.args.iter().copied().collect();
    if distinct.len() != derive.args.len() {
        return open("operand_missing", json!({"reason": "repeated_operand"}));
    }
    if distinct.len() > MAX_FIGURE_REFS {
        return open("too_many_refs", json!({"operands": distinct.len()}));
    }
    let mut scans: Vec<Scan> = Vec::new();
    let mut sources: Vec<Source> = Vec::new();
    let mut operands: Vec<Qty> = Vec::new();
    let mut unread: Option<(u8, Value)> = None;
    for &arg in &derive.args {
        let index = usize::from(arg);
        let Some(r) = claim.refs.get(index).filter(|r| is_resolved(r)) else {
            return open("operand_missing", json!({"arg": arg}));
        };
        let scan = match scan::read(ordinal(index), r, CheckMethod::Arithmetic, ctx) {
            Ok(scan) => scan,
            Err((_, code, detail)) => return open(code, detail),
        };
        let found = match number::quantities(&scan, CheckMethod::Arithmetic) {
            Ok(found) => found,
            Err((_, code, detail)) => return open(code, detail),
        };
        let [qty] = found.as_slice() else {
            return open(
                "operand_missing",
                json!({"arg": arg, "quantities": found.len()}),
            );
        };
        // A unit text whose scale no reading reads leaves the operand's size open.
        if scan.scale_unread && qty.scale == 0 {
            return open(
                "scale_unstated",
                json!({"arg": arg, "reason": "unit_text_unread"}),
            );
        }
        // A figure with another reading (`(10)` read as 10 or -10) is not an operand to compute.
        if qty.ambiguous {
            return open("number_ambiguous", json!({"arg": arg}));
        }
        // The subject an operand holds is what its own anchor owns, never the rest of the quote
        // (a cell's value, which has no anchor, reads the whole ref).
        let source = match qty.index {
            None => scan.source.clone(),
            Some(at) => {
                let Some(sides) = scan.part(at) else {
                    return open(
                        "subject_not_in_source",
                        json!({"arg": arg, "reason": "figure_not_located"}),
                    );
                };
                // A figure cut from a range, a product or an alternative is no operand.
                if sides.group != Group::Standalone {
                    return open(
                        "operand_missing",
                        json!({"arg": arg, "reason": "not_standalone"}),
                    );
                }
                let owned: Vec<String> = [sides.label, sides.figure]
                    .into_iter()
                    .flatten()
                    .map(|span| scan.text(span))
                    .collect();
                let owned = if owned.is_empty() {
                    vec![scan.text(sides.own)]
                } else {
                    owned
                };

                let fields: Vec<(&str, bool)> = owned.iter().map(|t| (t.as_str(), true)).collect();
                let Ok(mut source) = Source::read(&fields, ctx) else {
                    return open("text_too_long", json!({"arg": arg}));
                };
                source.extend(scan.headers.clone());
                source
            }
        };
        operands.push(qty.clone());
        // Every word of the operand's scope is read, or the claim stays open.
        if unread.is_none() {
            unread = side
                .subject
                .unread(
                    &scan.scope(qty.index, ctx),
                    derive.op == DeriveOp::PercentChange,
                )
                .map(|why| (arg, why));
        }
        sources.push(source);
        scans.push(scan);
    }
    let mut out: Vec<CheckOutcome> = Vec::new();
    let mut units: Vec<_> = operands.iter().filter_map(|q| q.unit.as_ref()).collect();
    units.dedup();
    // The claim's unit: a sum or a difference keeps the operands' unit, a share or a percent
    // change is a percent, a ratio has none.
    let expected = match derive.op {
        DeriveOp::Sum | DeriveOp::Difference => units.first().copied(),
        DeriveOp::Share | DeriveOp::PercentChange => Some(&Unit::Percent),
        DeriveOp::Ratio => None,
    };
    // A relative change or a share is a percent: a bare number is also an absolute change.
    if matches!(derive.op, DeriveOp::Share | DeriveOp::PercentChange)
        && value.per == Per::Unit
        && value.unit.is_none()
    {
        return open(
            "operand_units_differ",
            json!({"reason": "percent_unstated"}),
        );
    }
    let claim_unit_differs = value.unit.as_ref().is_some_and(|u| Some(u) != expected);
    // One operand's unit is never lent to another, whatever the operation.
    if !units.is_empty() && operands.iter().any(|q| q.unit.is_none()) {
        let code = if mixed_scales(derive.op, value, &operands) {
            "scale_unstated"
        } else {
            "operand_units_differ"
        };
        return open(code, json!({"reason": "operand_unit_unstated"}));
    }
    if units.len() > 1 || claim_unit_differs {
        return open(
            "operand_units_differ",
            json!({
                "units": units.iter().map(|u| format!("{u:?}")).collect::<Vec<_>>(),
                "claim": value.unit.as_ref().map(|u| format!("{u:?}")),
            }),
        );
    }
    // Operands count the same thing: percent, or points, or basis points.
    let mut pers: Vec<Per> = operands.iter().map(|q| q.per).collect();
    pers.dedup();
    if pers.len() > 1 {
        return open(
            "operand_units_differ",
            json!({"per": pers.iter().map(|p| p.name()).collect::<Vec<_>>()}),
        );
    }
    // What the result counts: a change or a share is a relative percent, a difference of two
    // percent levels stated in points is in points, anything else keeps the operands' count.
    let percent_levels = operands
        .iter()
        .all(|q| q.unit == Some(Unit::Percent) && q.per == Per::Unit);
    let result_per = match derive.op {
        DeriveOp::Share | DeriveOp::PercentChange | DeriveOp::Ratio => Per::Unit,
        DeriveOp::Difference if percent_levels && value.per == Per::Points => Per::Points,
        DeriveOp::Sum | DeriveOp::Difference => operands.first().map_or(Per::Unit, |q| q.per),
    };
    if value.per != result_per {
        // A claim that states no unit against points leaves the scale open.
        let code = if value.per == Per::Unit && value.unit.is_none() {
            "scale_unstated"
        } else {
            "operand_units_differ"
        };
        return open(
            code,
            json!({"claim": value.per.name(), "result": result_per.name()}),
        );
    }
    let values: Vec<Decimal> = operands.iter().map(|q| q.effective).collect();
    let result = match compute(derive.op, &values) {
        Ok(result) => result,
        Err(code) => return open(code, json!({})),
    };
    let decrease = number::has_word(&claim.text, DECREASE);
    let increase = number::has_word(&claim.text, INCREASE);
    // A change over a base below zero moves the other way from its sign: never read.
    if derive.op == DeriveOp::PercentChange && values[0].is_sign_negative() {
        return open("arithmetic_mismatch", json!({"reason": "negative_base"}));
    }
    // The claim's direction words must agree with each other and with its own sign
    // (`increased -50%`, `decreased +50%`): an inconsistent claim is held before comparing.
    if (increase && decrease)
        || (increase && (value.effective.is_sign_negative() || value.sign == Some(Sign::Dash)))
        || (decrease && value.sign == Some(Sign::Plus))
    {
        return open("arithmetic_mismatch", json!({"reason": "direction"}));
    }
    // A change of zero goes neither way: a direction word about it is wrong.
    let mut wrong_way =
        derive.op == DeriveOp::PercentChange && result.is_zero() && (increase || decrease);
    let (claimed, result) = match derive.op {
        // A decrease word gives the change its minus sign.
        DeriveOp::PercentChange if decrease && value.effective.is_sign_positive() => {
            (-value.effective, result)
        }
        // A sum, a ratio or a share has no direction to read.
        DeriveOp::Sum | DeriveOp::Ratio | DeriveOp::Share if increase || decrease => {
            return open("arithmetic_mismatch", json!({"reason": "direction"}));
        }
        // a is the earlier value: a direction word must match the sign of b - a, and the
        // claim then states the size of the change.
        DeriveOp::Difference if increase || decrease => {
            let rose = values[1] > values[0];
            let fell = values[1] < values[0];
            // The size of a change carries no sign of its own beside a direction word.
            if value.effective.is_sign_negative() {
                return open("arithmetic_mismatch", json!({"reason": "direction"}));
            }
            // The change goes the other way from the word: contradicted once the rest binds,
            // that is when the size is the change's size (R13); any other size stays held.
            wrong_way = (increase && !rose) || (decrease && !fell);
            if wrong_way && round_to(result.abs(), value.exp) != Some(value.effective) {
                return open("arithmetic_mismatch", json!({"reason": "direction"}));
            }
            (value.effective, result.abs())
        }
        _ => (value.effective, result),
    };
    let rounded = round_to(result, value.exp);
    let detail = json!({
        "claim": claimed.to_string(),
        "result": result.to_string(),
        "operands": values.iter().map(ToString::to_string).collect::<Vec<_>>(),
        "operand_owners": scans
            .iter()
            .zip(&operands)
            .map(|(scan, qty)| scan.owner_at(qty.index))
            .collect::<Vec<_>>(),
    });
    // The figure's own points word (`5 pp`) is its unit, not a word the operands must hold.
    let words: Vec<_> = side
        .before
        .iter()
        .chain(
            side.after
                .iter()
                .filter(|w| value.per == Per::Unit || w.at >= side.after_from),
        )
        .filter(|w| !OP_WORDS.contains(&w.text.as_str()))
        .cloned()
        .collect();
    let periods = &side.subject.periods;
    // Every operand holds the claim's words; a sum's periods hold for every operand too, a
    // change's or a ratio's may come from the union (it spans two periods).
    let met = if derive.op == DeriveOp::Sum {
        sources
            .iter()
            .try_for_each(|source| subject::check(&words, periods, source, false))
    } else {
        sources
            .iter()
            .try_for_each(|source| subject::check(&words, &[], source, false))
            .and_then(|()| {
                let mut union = Source::default();
                for source in &sources {
                    union.extend(source.clone());
                }
                subject::check(&[], periods, &union, false)
            })
    }
    // An operand's other subject leaves the result open, never contradicted.
    .map_err(|mut miss| {
        miss.verdict = CheckVerdict::Inconclusive;
        miss
    });
    let qualified = !side.counts.is_empty() || scans.iter().any(|s| !s.counts.is_empty());
    for scan in &scans {
        out.extend(number::field_qualifiers(&side.counts, scan));
    }
    // A claim of one significant digit against a result it does not equal exactly.
    let coarse = number::digits(value.raw) < 10 && result != claimed;
    let first = if wrong_way {
        settle(
            Compared::Differs("arithmetic_mismatch", qualified),
            met,
            CheckMethod::Arithmetic,
            None,
            detail,
        )
    } else if rounded == Some(claimed) && coarse {
        stopped((CheckMethod::Arithmetic, "precision_differs", detail), None)
    } else if rounded == Some(claimed) {
        settle(
            Compared::Equal(Basis::Derived),
            met,
            CheckMethod::Arithmetic,
            None,
            detail,
        )
    } else if mixed_scales(derive.op, value, &operands) {
        stopped((CheckMethod::Arithmetic, "scale_unstated", detail), None)
    } else if swapped(derive.op, &values).and_then(|r| round_to(r, value.exp)) == Some(claimed) {
        stopped((CheckMethod::Arithmetic, "operand_order", detail), None)
    } else if !increase && !decrease && rounded.map(|r| -r) == Some(claimed) {
        stopped(
            (CheckMethod::Arithmetic, "arithmetic_mismatch", detail),
            None,
        )
    } else {
        settle(
            Compared::Differs("arithmetic_mismatch", qualified),
            met,
            CheckMethod::Arithmetic,
            None,
            detail,
        )
    };
    // A word of an operand the claim does not state leaves a result neither supported nor
    // contradicted: `France 10` and `Germany 15` are no change. A hold already in `first`
    // keeps its own code.
    if let Some((arg, why)) = unread
        && matches!(
            first.verdict,
            CheckVerdict::Supported | CheckVerdict::Contradicted
        )
    {
        // After the qualifier checks, so a qualifier hold keeps its own roll-up code.
        out.extend(open(
            "number_ambiguous",
            json!({"reason": "operand_entities", "arg": arg, "unread": why}),
        ));
        return out;
    }
    out.insert(0, first);
    out
}

/// Only one side states a scale: some operands do and others do not, or (for a sum or a
/// difference, whose result keeps the operands' scale) the claim does and no operand does, or
/// the reverse. In a ratio, a share or a change the operands' scales cancel.
fn mixed_scales(op: DeriveOp, claim: &Qty, operands: &[Qty]) -> bool {
    let stated: BTreeSet<bool> = operands.iter().map(|q| q.scale > 0).collect();
    let keeps_scale = matches!(op, DeriveOp::Sum | DeriveOp::Difference);
    stated.len() > 1 || (keeps_scale && stated.first().is_some_and(|s| *s != (claim.scale > 0)))
}

/// The result with the two operands swapped, for an operation whose order matters.
fn swapped(op: DeriveOp, values: &[Decimal]) -> Option<Decimal> {
    match (op, values) {
        (DeriveOp::Sum, _) => None,
        (_, [a, b]) => compute(op, &[*b, *a]).ok(),
        _ => None,
    }
}

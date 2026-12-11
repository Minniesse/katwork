//! The date check: a claim's date against the dates of a ref, compared by meaning, a
//! date-formatted cell read from its serial.
use katwork_thai::{Ctx, DateValue, Era, Flags, Found, PeriodCmp, find_dates};
use serde_json::json;

use super::cell::{self, CellValue};
use super::number::{ClaimSide, Compared, field_qualifiers, settle, stopped};
use super::scan::Scan;
use super::subject::{self, Against, MIN_CONF, Miss, Source};
use super::{Basis, CheckMethod, CheckOutcome, CheckVerdict};

/// The date check of a claim whose text holds dates and no quantity, against one read ref,
/// plus a `Qualifier` check when the ref's fields hold other negations or comparators than the
/// claim. A claim with more than one date is `date_ambiguous` (the crate reads none of them with
/// full confidence). A date that matches is bound to the field it was read from: the claim's
/// words must be in that field (a cell's serial date belongs to the whole ref).
pub(super) fn check(claim: &ClaimSide, scan: &Scan, ctx: &Ctx) -> Vec<CheckOutcome> {
    let at = Some(scan.ordinal);
    let open = |code: &'static str, detail| stopped((CheckMethod::Date, code, detail), at);
    let mut dates = scan.source.dates.clone();
    // The quote of a date cell is its serial; its day comes from the serial.
    let serial = match scan.cell.map(cell::value) {
        Some(CellValue::Date(Some(date))) => Some(cell_date(date)),
        _ => None,
    };
    if let Some(day) = &serial {
        dates.push((day.clone(), true));
    }
    let subject = claim.subject;
    let [date] = subject.periods.as_slice() else {
        return vec![open(
            "date_ambiguous",
            json!({"dates": subject.periods.len()}),
        )];
    };
    let detail = json!({"claim": date.raw});
    let met = || subject::check_date(&subject.words, &[], &scan.source, true);
    let same = |d: &Found<DateValue>| {
        d.conf >= MIN_CONF && subject::compare(&date.value, &d.value) == PeriodCmp::Same
    };
    // Whether the claim's words are in the clause of one date of the quote (its owned sides),
    // with the cell facts in `lent` lending theirs. `None` when the date has no sides to read.
    let owned = |d: &Found<DateValue>, lent: &[(&str, bool)]| -> Option<Result<(), Miss>> {
        let (from, to) = (d.start as usize, d.end as usize);
        let sides = scan.date_sides(from, to - from)?;
        let sides = sides.under(claim.through);
        if scan.unreproduced(claim, &sides, ctx) != (false, false) {
            return None;
        }
        // By side, as a figure is read: the claim's words before its date in the date's label
        // side, its words after in its date side.
        let text = |span: Option<(usize, usize)>| span.map(|s| scan.text(s));
        let (label, after) = (text(sides.label), text(sides.figure));
        let own = scan.text(sides.own);
        let before_side = label
            .clone()
            .or_else(|| after.clone())
            .unwrap_or_else(|| own.clone());
        let after_side = after.or(label).unwrap_or(own);
        let read = |t: &str| {
            let mut fields = vec![(t, true)];
            fields.extend(lent.iter().copied());
            Source::read(&fields, ctx)
        };
        if claim.before.is_empty() && claim.after.is_empty() {
            return Some(Err(Miss {
                verdict: CheckVerdict::Inconclusive,
                code: "subject_not_in_source",
                detail: json!({"reason": "claim_has_no_subject"}),
            }));
        }
        match (read(&before_side), read(&after_side)) {
            (Ok(b), Ok(a)) => Some(
                subject::check_date(&claim.before, &[], &b, false)
                    .and_then(|()| subject::check_date(&claim.after, &[], &a, false)),
            ),
            _ => None,
        }
    };
    // The cell facts that carry no date but those `keep` accepts lend the quote their words.
    let lent = |keep: &dyn Fn(&Found<DateValue>) -> bool,
                field_dates: &[Vec<Found<DateValue>>]|
     -> Vec<(&str, bool)> {
        scan.fields
            .iter()
            .enumerate()
            .filter(|(j, _)| *j > 0 && field_dates[*j].iter().all(keep))
            .map(|(_, f)| *f)
            .collect()
    };
    let bound = || -> Result<(), Miss> {
        let mut result = Err(Miss {
            verdict: CheckVerdict::Inconclusive,
            code: "subject_not_in_source",
            detail: json!({"reason": "date_not_bound"}),
        });
        if serial.as_ref().is_some_and(same) {
            result = met();
        }
        // Each field's own dates; a cell fact with a date of its own that is not the claim's
        // lends the quote no words.
        let field_dates: Vec<Vec<Found<DateValue>>> = scan
            .fields
            .iter()
            .enumerate()
            .map(|(k, (text, _))| {
                if k == 0 {
                    scan.dates.clone()
                } else {
                    find_dates(text, ctx).unwrap_or_default()
                }
            })
            .collect();
        for (k, (text, strong)) in scan.fields.iter().enumerate() {
            if result.is_ok() {
                break;
            }
            if !field_dates[k].iter().any(same) {
                continue;
            }
            if k == 0 {
                // A date in the quote takes the words of its own clause of the block, and of
                // every cell fact that carries no other date.
                let lent = lent(&same, &field_dates);
                for d in scan.dates.iter().filter(|d| same(d)) {
                    if let Some(read) = owned(d, &lent) {
                        result = read;
                    }
                    if result.is_ok() {
                        break;
                    }
                }
            } else if let Ok(own) = Source::read(&[(text, *strong)], ctx) {
                result = subject::check_date(&subject.words, &[], &own, true);
            }
        }
        result
    };
    // A different date contradicts the claim only as a fact about the claim's subject: the
    // differing reading's own spans hold the claim's words (the clause of the quote, or the
    // header fact it was read from; a deadline in another clause is not a fact about the
    // meeting). A cell's serial belongs to the whole cell. A claim with no subject words never
    // contradicts.
    let contradicted = || -> Result<(), Miss> {
        let differs = |d: &Found<DateValue>| {
            d.conf >= MIN_CONF && subject::compare(&date.value, &d.value) == PeriodCmp::Different
        };
        if claim.before.is_empty() && claim.after.is_empty() {
            return Err(Miss {
                verdict: CheckVerdict::Inconclusive,
                code: "subject_not_in_source",
                detail: json!({"reason": "claim_has_no_subject"}),
            });
        }
        let own: Vec<&Found<DateValue>> = scan.dates.iter().filter(|d| differs(d)).collect();
        let not_bound = || Miss {
            verdict: CheckVerdict::Inconclusive,
            code: "subject_not_in_source",
            detail: json!({"reason": "date_not_bound"}),
        };
        if own.is_empty() {
            // A cell's serial is a fact about the whole cell; a date in a header fact is a fact
            // about that header only.
            if serial.as_ref().is_some_and(differs) {
                return met();
            }
            let mut result = Err(not_bound());
            for (text, strong) in scan.fields.iter().skip(1) {
                if !strong
                    || !find_dates(text, ctx)
                        .unwrap_or_default()
                        .iter()
                        .any(differs)
                {
                    continue;
                }
                if let Ok(own) = Source::read(&[(text, *strong)], ctx) {
                    result = subject::check_date(&subject.words, &[], &own, true);
                }
                if result.is_ok() {
                    break;
                }
            }
            return result;
        }
        let field_dates: Vec<Vec<Found<DateValue>>> = scan
            .fields
            .iter()
            .enumerate()
            .map(|(k, (text, _))| {
                if k == 0 {
                    scan.dates.clone()
                } else {
                    find_dates(text, ctx).unwrap_or_default()
                }
            })
            .collect();
        let lent = lent(&differs, &field_dates);
        let mut result = Err(Miss {
            verdict: CheckVerdict::Inconclusive,
            code: "subject_not_in_source",
            detail: json!({"reason": "date_not_bound"}),
        });
        for d in own {
            if let Some(read) = owned(d, &lent) {
                result = read;
            }
            if result.is_ok() {
                break;
            }
        }
        result
    };
    let qualified = !claim.counts.is_empty() || !scan.counts.is_empty();
    let first = match subject::against(date, &dates) {
        Against::Same => settle(
            Compared::Equal(Basis::Exact),
            bound(),
            CheckMethod::Date,
            at,
            detail,
        ),
        Against::Different => settle(
            Compared::Differs("date_mismatch", qualified),
            contradicted(),
            CheckMethod::Date,
            at,
            detail,
        ),
        Against::LowConf => open("date_ambiguous", detail),
        Against::KindDiffers => open("period_kind_differs", detail),
        Against::Ambiguous => open("period_ambiguous", detail),
        Against::Several | Against::Absent => CheckOutcome {
            verdict: CheckVerdict::Unsupported,
            ..open("date_not_in_source", detail)
        },
    };
    let mut out = vec![first];
    out.extend(field_qualifiers(&claim.counts, scan));
    out
}

/// A day read from a cell's serial: exact, era-free.
fn cell_date(date: chrono::NaiveDate) -> Found<DateValue> {
    Found {
        start: 0,
        end: 0,
        raw: date.to_string(),
        value: DateValue::Day { date, era: Era::Ce },
        alts: vec![],
        conf: 1.0,
        flags: Flags::default(),
    }
}

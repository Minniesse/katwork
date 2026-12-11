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
    let met = || subject::check(&subject.words, &[], &scan.source, true);
    let same = |d: &Found<DateValue>| {
        d.conf >= MIN_CONF && subject::compare(&date.value, &d.value) == PeriodCmp::Same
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
                let lent: Vec<(&str, bool)> = scan
                    .fields
                    .iter()
                    .enumerate()
                    .filter(|(j, _)| *j > 0 && field_dates[*j].iter().all(same))
                    .map(|(_, f)| *f)
                    .collect();
                for d in scan.dates.iter().filter(|d| same(d)) {
                    let (from, to) = (d.start as usize, d.end as usize);
                    let Some(sides) = scan.date_sides(from, to - from, claim.through) else {
                        continue;
                    };
                    // A claim that holds a weak separator reaches a label across it only as the
                    // source has the words (as a figure's label is read).
                    if claim.through.label()
                        && sides.label.is_some_and(|(from, _)| {
                            !subject::word_key(&scan.text((from, sides.own.0)), ctx)
                                .ends_with(&claim.before_key)
                        })
                    {
                        continue;
                    }
                    // By side, as a figure is read: the claim's words before its date in the
                    // date's label side, its words after in its date side.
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
                    result = if claim.before.is_empty() && claim.after.is_empty() {
                        Err(Miss {
                            verdict: CheckVerdict::Inconclusive,
                            code: "subject_not_in_source",
                            detail: json!({"reason": "claim_has_no_subject"}),
                        })
                    } else {
                        match (read(&before_side), read(&after_side)) {
                            (Ok(b), Ok(a)) => subject::check(&claim.before, &[], &b, false)
                                .and_then(|()| subject::check(&claim.after, &[], &a, false)),
                            _ => continue,
                        }
                    };
                    if result.is_ok() {
                        break;
                    }
                }
            } else if let Ok(own) = Source::read(&[(text, *strong)], ctx) {
                result = subject::check(&subject.words, &[], &own, true);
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
            met(),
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

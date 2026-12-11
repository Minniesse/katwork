//! The number check: a claim's single quantity against a ref's quantities, its scale and unit
//! read from the figure, the cell's format, its header unit or the block's unit context.
use std::collections::BTreeMap;

use katwork_thai::{Ctx, Flags, Found, Number, NumberRole, TooLong, Unit, find_numbers, match_key};
use rust_decimal::{Decimal, RoundingStrategy};
use serde_json::{Value, json};

use super::bind::{self, steps};
use super::cell::{self, CellValue};
use super::qualifier::{self, Meaning, Qualifier};
use super::scan::{Scan, Sides, Through};
use super::subject::{self, MIN_CONF, RunEnd, Source, Subject};
use super::{Basis, CheckMethod, CheckOutcome, CheckVerdict, ResolvedRef};
use crate::docs::{CellFacts, numfmt};
use crate::evidence::instruction::instruction_like;

/// A quantity as the comparisons read it.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Qty {
    /// The figure as written or shown, before its scale.
    pub raw: Decimal,
    pub effective: Decimal,
    pub scale: u8,
    pub unit: Option<Unit>,
    /// The power of ten of the last digit the figure states; `None` for a cell's stored value.
    pub exp: Option<i64>,
    /// The power of ten of the last digit of `raw`.
    pub raw_exp: Option<i64>,
    /// Read below the clean-paragraph confidence with another reading beside it.
    pub ambiguous: bool,
    /// Its index in `find_numbers` of the quote, for pairing comparators with it.
    pub index: Option<usize>,
    /// Percentage points or basis points, not a percent.
    pub per: Per,
    /// Read as a loss on a "profit (loss)" line: its sign was turned.
    pub flipped: bool,
    /// Written with an explicit minus and with brackets (`−(1,254)`): no label reads its sign.
    pub doubly_negative: bool,
    /// Written with an explicit plus (`+50%`).
    pub plus: bool,
}

impl Qty {
    /// A figure `find_numbers` read; a figure stating neither scale nor unit takes the
    /// context's (`header_unit`, else `unit_context`). `None` when the scaled value does not fit
    /// in a `Decimal`: never compared at a wrong scale. `text` is the text it was read from.
    pub fn read(
        n: &Found<Number>,
        index: Option<usize>,
        context: &Context,
        text: &[char],
    ) -> Option<Qty> {
        let v = &n.value;
        let (scale, unit) = match (v.scale.0, &v.unit, context) {
            (0, None, Some((scale, unit))) => (*scale, unit.clone()),
            _ => (v.scale.0, v.unit.clone()),
        };
        let decimals = i64::from(v.decimals);
        Some(Qty {
            raw: v.value,
            effective: scaled(v.value, scale)?,
            scale,
            unit,
            exp: Some(i64::from(scale) - decimals),
            raw_exp: Some(-decimals),
            ambiguous: n.conf < MIN_CONF && !n.alts.is_empty(),
            index,
            per: per_after(text, n.end as usize),
            flipped: false,
            // The scanner reads `−(1,254)` as one bracketed figure; the minus stands just before it.
            doubly_negative: n.flags.contains(Flags::PAREN_NEGATIVE)
                && n.start
                    .checked_sub(1)
                    .and_then(|before| text.get(before as usize))
                    .is_some_and(|c| matches!(c, '-' | '\u{2212}' | '\u{2013}')),
            plus: n
                .start
                .checked_sub(1)
                .and_then(|before| text.get(before as usize))
                .is_some_and(|c| *c == '+'),
        })
    }
}

/// What a figure counts when a word after it says: percentage points or basis points, or the
/// figure's own unit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Per {
    Unit,
    /// `points`, `pts`, `pt`, `pp`, `ppt`, `pct pts`, `percentage points`, `จุด`.
    Points,
    /// `bp`, `bps`, `basis points`.
    Basis,
}

impl Per {
    /// A stable name for stored details.
    pub(super) fn name(self) -> &'static str {
        match self {
            Per::Unit => "unit",
            Per::Points => "points",
            Per::Basis => "basis_points",
        }
    }
}

/// What follows the figure ending at `end`: a percent sign or word, then a `-` or spaces, may
/// stand between it and the word (`2.5%-pts`, `2.5 percent points`).
fn per_after(text: &[char], end: usize) -> Per {
    steps(48);
    let mut rest: String = text
        .get(end..)
        .unwrap_or_default()
        .iter()
        .take(48)
        .collect::<String>()
        .to_lowercase();
    let trim = |r: &str| {
        r.trim_start_matches(|c: char| c.is_whitespace() || c == '-')
            .to_owned()
    };
    rest = trim(&rest);
    for unit in ["%", "percent", "per cent", "pct", "เปอร์เซ็นต์", "เปอร์เซนต์"]
    {
        if let Some(after) = rest.strip_prefix(unit) {
            rest = trim(after);
            break;
        }
    }
    let word = |w: &str| {
        rest.strip_prefix(w)
            .is_some_and(|after| after.chars().next().is_none_or(|c| !c.is_alphanumeric()))
    };
    if word("bp") || word("bps") || rest.starts_with("basis point") {
        Per::Basis
    } else if rest.starts_with("จุด")
        || rest.starts_with("point")
        || rest.starts_with("percentage point")
        || ["pp", "ppt", "pt", "pts"].iter().any(|w| word(w))
    {
        Per::Points
    } else {
        Per::Unit
    }
}

/// What a number cell counts, from its two witnesses: the text it displays after the number and
/// the literal its active format section shows after it. A missing witness says nothing; one
/// that names points or basis points decides, and two that name different ones conflict.
fn cell_per(cell: Option<&CellFacts>) -> Result<Per, Value> {
    let Some(cell) = cell else {
        return Ok(Per::Unit);
    };
    let display = cell.displayed.as_deref().map(|shown| {
        let chars: Vec<char> = shown.chars().collect();
        let digits = |c: &char| c.is_ascii_digit() || matches!(c, '.' | ',');
        let start = chars.iter().position(char::is_ascii_digit).unwrap_or(0);
        let run = chars[start..].iter().take_while(|c| digits(c)).count();
        let end = start
            + chars[start..start + run]
                .iter()
                .rposition(char::is_ascii_digit)
                .map_or(0, |at| at + 1);
        // A closing bracket of an accounting negative (`(2.5) pp`) is no unit.
        let closing = chars[end..]
            .iter()
            .take_while(|c| matches!(c, ')' | ']'))
            .count();
        per_after(&chars, end + closing)
    });
    let layout = cell.cached.as_deref().zip(cell.number_format.as_deref());
    let format = layout
        .and_then(|(cached, format)| numfmt::suffix(cached, format))
        .map(|suffix| {
            let chars: Vec<char> = suffix.trim_start_matches([')', ']']).chars().collect();
            per_after(&chars, 0)
        });
    // A layout KatWork cannot read, with a literal that could state the unit, is no scalar: the
    // unit stays unresolved unless the display already names points or basis points.
    let unreadable = format.is_none() && layout.is_some_and(|(_, f)| numfmt::has_literal(f));
    if unreadable && display.unwrap_or(Per::Unit) == Per::Unit {
        return Err(json!({"reason": "cell_format_unreadable"}));
    }
    match (display.unwrap_or(Per::Unit), format.unwrap_or(Per::Unit)) {
        (a, b) if a == b => Ok(a),
        (Per::Unit, b) => Ok(b),
        (a, Per::Unit) => Ok(a),
        (a, b) => {
            Err(json!({"reason": "cell_per_conflict", "display": a.name(), "format": b.name()}))
        }
    }
}

/// `value` × 10^`scale`.
fn scaled(value: Decimal, scale: u8) -> Option<Decimal> {
    (0..scale).try_fold(value, |v, _| v.checked_mul(Decimal::TEN))
}

/// The scale and unit a cell's header unit (else the block's unit context) states, read as
/// the XLSX reader read it: the text after `1 ` gives `1` a scale or a unit. A text that
/// `instruction_like` flags states nothing.
pub(super) type Context = Option<(u8, Option<Unit>)>;

pub(super) fn context(r: &ResolvedRef, ctx: &Ctx) -> Context {
    let ResolvedRef::Ok {
        unit_context, cell, ..
    } = r
    else {
        return None;
    };
    let read = |text: &str| -> Context {
        if instruction_like(text).is_some() {
            return None;
        }
        let found = find_numbers(&format!("1 {}", text.trim()), ctx).ok()?;
        found
            .iter()
            .find(|n| n.start == 0 && (n.value.scale.0 > 0 || n.value.unit.is_some()))
            .map(|n| (n.value.scale.0, n.value.unit.clone()))
    };
    let header = cell
        .as_ref()
        .and_then(|c| c.header_unit.as_deref())
        .and_then(read);
    header.or_else(|| {
        unit_context.as_deref().and_then(|text| {
            let after = text.split_once(':').map_or(text, |(_, after)| after);
            read(after)
        })
    })
}

/// Scale words a unit text may state that `find_numbers` does not read after `1` ("in
/// thousands", "(Millions of Baht)", "THB thousands", "Unit: millions").
const SCALE_WORDS: &[&str] = &[
    "thousand",
    "thousands",
    "million",
    "millions",
    "billion",
    "billions",
    "mn",
    "bn",
    "000",
];

/// Whether the ref states a scale that no reading could read: its context read nothing, and its
/// header unit, unit context or row or column header (each not instruction-like) holds a scale
/// word. Its figures are then held open (`scale_unstated`).
pub(super) fn scale_unread(r: &ResolvedRef, context: &Context) -> bool {
    let ResolvedRef::Ok {
        unit_context, cell, ..
    } = r
    else {
        return false;
    };
    if context.is_some() {
        return false;
    }
    let mut texts: Vec<&str> = unit_context.iter().map(String::as_str).collect();
    if let Some(cell) = cell {
        for text in [&cell.header_unit, &cell.row_header, &cell.col_header] {
            texts.extend(text.as_deref());
        }
    }
    texts
        .into_iter()
        .filter(|t| instruction_like(t).is_none())
        .any(|t| has_word(t, SCALE_WORDS))
}

/// Why a ref yields no quantities to compare, as a check code.
pub(super) type Stop = (CheckMethod, &'static str, Value);

/// A ref's quantities: a `Number` cell's value, else the `Quantity` figures of the quote (a
/// `Bool`, `Error` or date cell has none). An amount in words is never one of them; one that
/// disagrees with the figure it restates makes the quote ambiguous (`amount_words_mismatch`).
pub(super) fn quantities(scan: &Scan, method: CheckMethod) -> Result<Vec<Qty>, Stop> {
    let context = &scan.context;
    match scan.cell.map(cell::value) {
        Some(CellValue::Number {
            value,
            percent,
            thousands,
        }) => {
            let unit = if percent {
                Some(Unit::Percent)
            } else {
                context.as_ref().and_then(|(_, unit)| unit.clone())
            };
            let per = match cell_per(scan.cell) {
                Ok(per) => per,
                Err(detail) => return Err((method, "scale_unstated", detail)),
            };
            let cell_qty = |raw, effective, scale| Qty {
                raw,
                effective,
                scale,
                unit: unit.clone(),
                exp: None,
                raw_exp: None,
                ambiguous: false,
                index: None,
                per,
                flipped: false,
                doubly_negative: false,
                plus: false,
            };
            let qty = if thousands > 0 {
                // The format shows the value in thousands, millions...: that is its stated scale.
                let scale = u8::try_from(thousands * 3).unwrap_or(u8::MAX);
                let shown =
                    (0..thousands).try_fold(value, |v, _| v.checked_div(Decimal::ONE_THOUSAND));
                let Some(shown) = shown else {
                    return Ok(vec![]);
                };
                cell_qty(shown, value, scale)
            } else {
                let scale = context.as_ref().map_or(0, |(scale, _)| *scale);
                // A value too large for its scale is not a quantity to compare.
                let Some(effective) = scaled(value, scale) else {
                    return Ok(vec![]);
                };
                cell_qty(value, effective, scale)
            };
            return Ok(vec![qty]);
        }
        Some(CellValue::Date(_) | CellValue::Nothing) => return Ok(vec![]),
        Some(CellValue::Quote) | None => {}
    }
    if let Some(words) = words_disagree(&scan.numbers) {
        return Err((method, "amount_words_mismatch", words));
    }
    steps(scan.numbers.len());
    Ok(counted(&scan.numbers)
        .filter_map(|(i, n)| Qty::read(n, Some(i), context, &scan.quote_chars))
        .collect())
}

pub(super) fn too_long(method: CheckMethod) -> impl Fn(TooLong) -> Stop {
    move |e| {
        (
            method,
            "text_too_long",
            json!({"code_points": e.code_points}),
        )
    }
}

/// The figures of a text that count among its quantities, with their indexes: every `Quantity`
/// that is not an amount in words.
pub(super) fn counted(found: &[Found<Number>]) -> impl Iterator<Item = (usize, &Found<Number>)> {
    found.iter().enumerate().filter(|(_, n)| {
        n.value.role == NumberRole::Quantity && !n.flags.contains(Flags::AMOUNT_IN_WORDS)
    })
}

/// Each amount in words of a text with the figure right before it that it restates.
pub(super) fn amount_words(
    found: &[Found<Number>],
) -> impl Iterator<Item = (&Found<Number>, &Found<Number>)> {
    found
        .iter()
        .enumerate()
        .filter(|(_, n)| n.flags.contains(Flags::AMOUNT_IN_WORDS))
        .filter_map(|(i, words)| {
            let figure = found[..i].iter().rev().find(|n| {
                n.value.role == NumberRole::Quantity && !n.flags.contains(Flags::AMOUNT_IN_WORDS)
            })?;
            Some((figure, words))
        })
}

fn words_disagree(found: &[Found<Number>]) -> Option<Value> {
    amount_words(found)
        .find(|(figure, words)| figure.value.effective() != words.value.effective())
        .map(|(figure, words)| json!({"figure": figure.raw, "words": words.raw}))
}

/// `value` rounded half away from zero to a multiple of 10^`exp` (Excel's rule); unchanged for
/// `None` (an exact value).
pub(super) fn round_to(value: Decimal, exp: Option<i64>) -> Option<Decimal> {
    let Some(exp) = exp else {
        return Some(value);
    };
    let strategy = RoundingStrategy::MidpointAwayFromZero;
    if exp <= 0 {
        let dp = u32::try_from(-exp).ok()?;
        return Some(if dp > 28 {
            value
        } else {
            value.round_dp_with_strategy(dp, strategy)
        });
    }
    let power = scaled(Decimal::ONE, u8::try_from(exp).ok()?)?;
    value
        .checked_div(power)?
        .round_dp_with_strategy(0, strategy)
        .checked_mul(power)
}

/// The significant digits of a value, trailing zeros dropped: 1,250 and 1.25 share them.
pub(super) fn digits(value: Decimal) -> u128 {
    let mut m = value.normalize().mantissa().unsigned_abs();
    while m != 0 && m.is_multiple_of(10) {
        m /= 10;
    }
    m
}

/// How a source quantity stands against the claim's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Rel {
    Equal,
    /// The raw values agree and only one side states the scale or the unit.
    ScaleUnstated,
    /// The claim states a finer value than the source, and they agree at the source's precision.
    PrecisionDiffers,
    UnitMismatch,
    /// The values agree but for their sign.
    SignDiffers,
    Mismatch,
}

fn relate(c: &Qty, s: &Qty) -> Rel {
    let raw_eq = round_to(s.raw, c.raw_exp) == Some(c.raw);
    if c.per != s.per {
        if c.per == Per::Basis || s.per == Per::Basis {
            // Basis points against a percent: another scale.
            return Rel::ScaleUnstated;
        }
        // Percentage points and a percent are other units; the same figure is held open.
        return if raw_eq {
            Rel::ScaleUnstated
        } else {
            Rel::Mismatch
        };
    }
    let units_eq = c.unit == s.unit;
    if units_eq && round_to(s.effective, c.exp) == Some(c.effective) {
        // A claim of one significant digit ("2 พันล้าน") rounds too much of a finer source away.
        let finer = s.exp.is_none_or(|se| c.exp.is_some_and(|ce| se < ce));
        if digits(c.raw) < 10 && finer && s.effective != c.effective {
            return Rel::PrecisionDiffers;
        }
        return Rel::Equal;
    }
    let one_unit = c.unit.is_some() != s.unit.is_some();
    // Exactly one side states a scale.
    let scales_differ = (c.scale == 0) != (s.scale == 0);
    if (scales_differ || one_unit) && (raw_eq || (scales_differ && digits(c.raw) == digits(s.raw)))
    {
        return Rel::ScaleUnstated;
    }
    if units_eq
        && let (Some(ce), Some(se)) = (c.exp, s.exp)
        && se > ce
        && round_to(c.effective, Some(se)) == Some(s.effective)
    {
        return Rel::PrecisionDiffers;
    }
    if c.unit.is_some() && s.unit.is_some() && !units_eq {
        return Rel::UnitMismatch;
    }
    if units_eq && round_to(-s.effective, c.exp) == Some(c.effective) {
        return Rel::SignDiffers;
    }
    Rel::Mismatch
}

/// Words of a gain and of a loss.
const GAIN_WORDS: &[&str] = &["กำไร", "profit", "profits", "income", "gain", "gains"];
const LOSS_WORDS: &[&str] = &["ขาดทุน", "loss", "losses", "deficit"];

/// The equal figures of one quote tried for a part that meets the claim's subject.
const MAX_EQUAL_TRIED: usize = 64;

/// A label in which a gain word stands directly before a bracketed loss word ("กำไร
/// (ขาดทุน)", "profit (loss)", "profit/(loss)", "income (loss)"): on its line a bracketed
/// figure is a loss. The reverse label ("ขาดทุน (กำไร)", "loss (gain)") shows a gain that way.
fn gain_then_loss(text: &str) -> bool {
    labels(text, GAIN_WORDS, LOSS_WORDS)
}

/// A reversed label: a loss word directly before a bracketed gain word, or a bracketed gain word
/// directly before a loss word (`ขาดทุน (กำไร)`, `loss (gain)`, `(กำไร) ขาดทุน`).
fn loss_then_gain(text: &str) -> bool {
    labels(text, LOSS_WORDS, GAIN_WORDS) || {
        let key = label_key(text);
        GAIN_WORDS.iter().any(|gain| {
            LOSS_WORDS
                .iter()
                .any(|loss| at_word_start(&key, &format!("({gain}){loss}")))
        })
    }
}

/// Whether `first`, then an optional `/`, then `second` in brackets occur together in `text`'s
/// match key, the Latin word starting at a word edge ("regain (loss)" is no label).
fn labels(text: &str, first: &[&str], second: &[&str]) -> bool {
    let key = label_key(text);
    first.iter().any(|a| {
        second.iter().any(|b| {
            at_word_start(&key, &format!("{a}({b})")) || at_word_start(&key, &format!("{a}/({b})"))
        })
    })
}

/// `normalize_th(text)` with the spaces beside brackets and slashes removed, so `profit (loss)`
/// and `profit/(loss)` read as `profit(loss)` and `profit/(loss)` while words keep their spaces.
fn label_key(text: &str) -> String {
    let chars: Vec<char> = katwork_thai::normalize_th(text).text.chars().collect();
    let sign = |c: Option<&char>| c.is_some_and(|c| matches!(c, '(' | ')' | '/'));
    chars
        .iter()
        .enumerate()
        .filter(|(i, c)| {
            **c != ' '
                || !(sign(chars.get(i + 1)) || i.checked_sub(1).is_some_and(|p| sign(chars.get(p))))
        })
        .map(|(_, c)| *c)
        .collect()
}

/// `needle` occurs in `key` where the code point before it is not a Latin letter or digit.
fn at_word_start(key: &str, needle: &str) -> bool {
    key.match_indices(needle).any(|(at, _)| {
        key[..at]
            .chars()
            .next_back()
            .is_none_or(|c| !c.is_ascii_alphanumeric())
    })
}

/// The texts of a figure's sides and the figure itself, for the label searches.
fn side_texts(scan: &Scan, sides: &Sides) -> Vec<String> {
    [
        sides.label,
        sides.figure,
        Some(sides.own),
        sides.wide_label,
        sides.wide_figure,
    ]
    .into_iter()
    .flatten()
    .map(|span| scan.text(span))
    .collect()
}

/// The subject rule read by side: the claim's words before its figure in the source figure's
/// label side (its figure side when it has none), its words after in the figure side (or the
/// label side), its periods in both; a claim with no word and no period is never met, and a
/// claim with words only after its figure never meets a figure that has a label side. Returns
/// the texts read, for the label searches.
pub(super) fn by_side(
    claim: &ClaimSide,
    scan: &Scan,
    sides: &Sides,
    periods: &[Found<katwork_thai::DateValue>],
    ctx: &Ctx,
) -> (Result<(), subject::Miss>, Vec<String>) {
    let miss = |code: &'static str, detail| subject::Miss {
        verdict: CheckVerdict::Inconclusive,
        code,
        detail,
    };
    let text = |span: Option<(usize, usize)>| span.map(|s| scan.text(s));
    let (label, figure, own) = (text(sides.label), text(sides.figure), scan.text(sides.own));
    let texts = side_texts(scan, sides);
    if claim.before.is_empty() && claim.after.is_empty() && periods.is_empty() {
        return (
            Err(miss(
                "subject_not_in_source",
                json!({"reason": "claim_has_no_subject"}),
            )),
            texts,
        );
    }
    let read = |t: &str| -> Result<Source, subject::Miss> {
        let mut source =
            Source::read(&[(t, true)], ctx).map_err(|_| miss("text_too_long", json!({})))?;
        source.extend(scan.headers.clone());
        Ok(source)
    };
    // The periods are read in both sides, each scanned on its own (one figure and one date
    // share a side without lowering either's confidence).
    let sides_read: Vec<String> = [label.clone(), figure.clone()]
        .into_iter()
        .flatten()
        .collect();
    let sides_read = if sides_read.is_empty() {
        vec![own.clone()]
    } else {
        sides_read
    };
    let both = || -> Result<Source, subject::Miss> {
        let fields: Vec<(&str, bool)> = sides_read.iter().map(|t| (t.as_str(), true)).collect();
        let mut source =
            Source::read(&fields, ctx).map_err(|_| miss("text_too_long", json!({})))?;
        source.extend(scan.headers.clone());
        Ok(source)
    };
    let before_side = label
        .clone()
        .or_else(|| figure.clone())
        .unwrap_or_else(|| own.clone());
    let after_side = figure
        .clone()
        .or_else(|| label.clone())
        .unwrap_or_else(|| own.clone());
    // A claim whose words all stand after its figure does not meet a source figure that has a
    // label side: the label is the source's subject, and the claim names none.
    let unlabelled = claim.before.is_empty() && !claim.after.is_empty() && label.is_some();
    let (crossed, joint) = scan.unreproduced(claim, sides, ctx);
    let held = |reason: &str| miss("subject_not_in_source", json!({ "reason": reason }));
    let words_met = |before_side: &str, at_value: bool| {
        if !at_value {
            return Err(held("label_not_at_value_start"));
        }
        read(before_side)
            .and_then(|s| subject::check(&claim.before, &[], &s, false))
            .and_then(|()| read(&after_side))
            .and_then(|s| subject::check(&claim.after, &[], &s, false))
            .and_then(|()| both())
            .and_then(|s| subject::check(&[], periods, &s, false))
    };
    let met = if unlabelled || crossed || joint {
        Err(held("claim_has_no_label_for_a_labelled_figure"))
    } else {
        // The claim's words start right after the value, in either layout.
        words_met(
            &before_side,
            (label.is_some() || scan.starts(sides, &claim.before, ctx))
                && scan.starts(sides, &claim.after, ctx),
        )
    };
    // A sign pair is classified before any boundary: a claim word that names the line's other
    // sign is read in the whole label (the caller then reports `sign_differs`).
    let met = match (met, sides.wide_label) {
        (Err(_), Some(wide))
            if !unlabelled
                && !joint
                && !claim.before.is_empty()
                && only_alternative(&claim.subject.words, &texts, ctx) =>
        {
            // The wider label does not lift the claim's words after the value: they must still
            // start at the figure's post (the same check as the ordinary label-first path).
            words_met(&scan.text(wide), scan.starts(sides, &claim.after, ctx))
        }
        (met, _) => met,
    };
    (met, texts)
}

/// Whether a claim word is only the second alternative of a sign pair in `texts` (`profit or
/// loss`, `profit/loss`, `profit and loss`, `กำไรหรือขาดทุน`, `surplus [deficit]`), or is found
/// only inside round brackets (`increase (decrease)`): such a word names the line's other sign.
fn only_alternative(words: &[subject::Term], texts: &[String], ctx: &Ctx) -> bool {
    let claimed: Vec<&str> = words.iter().map(|w| w.text.as_str()).collect();
    let paired = texts.iter().any(|text| {
        let key = match_key(text).text;
        bind::SIGN_PAIRS.iter().any(|(first, second)| {
            claimed.contains(second)
                && !claimed.contains(first)
                && key.contains(first)
                && key.contains(second)
        })
    });
    paired || only_bracketed(words, texts, ctx)
}

/// Whether a claim word is found in `texts` only inside brackets (`increase (decrease)`,
/// `surplus (deficit)`, `รายได้ (ค่าใช้จ่าย)`): such a word names the other sign of the line.
fn only_bracketed(words: &[subject::Term], texts: &[String], ctx: &Ctx) -> bool {
    let mut inside = String::new();
    let mut outside = String::new();
    for text in texts {
        let mut depth = 0usize;
        for c in text.chars() {
            match c {
                '(' => {
                    depth += 1;
                    inside.push(' ');
                    outside.push(' ');
                }
                ')' => {
                    depth = depth.saturating_sub(1);
                    inside.push(' ');
                    outside.push(' ');
                }
                c if depth > 0 => {
                    inside.push(c);
                    outside.push(' ');
                }
                c => {
                    outside.push(c);
                    inside.push(' ');
                }
            }
        }
        inside.push_str(" | ");
        outside.push_str(" | ");
    }
    let (Ok(inside), Ok(outside)) = (
        Source::read(&[(inside.as_str(), true)], ctx),
        Source::read(&[(outside.as_str(), true)], ctx),
    ) else {
        return false;
    };
    words
        .iter()
        .any(|w| inside.has(w, RunEnd::AtRunEnd) && !outside.has(w, RunEnd::AtRunEnd))
}

/// The words that make a sign-only difference a matter of wording ("a loss of 1,250" against
/// "(1,250)"), not a contradiction.
const SIGN_WORDS: &[&str] = &[
    "ขาดทุน",
    "ติดลบ",
    "ลบ",
    "ลดลง",
    "loss",
    "losses",
    "deficit",
    "negative",
    "decrease",
    "decline",
];

/// Whether `text` holds a word of `list`: a Latin word, or a Thai word of at most 3 code
/// points, as a whole word; a longer Thai word inside the text's match key.
pub(super) fn has_word(text: &str, list: &[&str]) -> bool {
    let words = subject::runs(text);
    let key = match_key(text).text;
    list.iter().any(|w| {
        if w.is_ascii() || w.chars().count() <= 3 {
            words.iter().any(|t| t.text == *w)
        } else {
            key.contains(w)
        }
    })
}

/// The comparison's result before the subject rule.
enum Decision {
    Equal,
    /// A contradiction, if the subject agrees and no comparator qualifies the figures.
    Contradicts(&'static str),
    Open(&'static str),
    Absent,
}

fn decide(c: &Qty, sources: &[Qty], sign_words: bool) -> Decision {
    if c.ambiguous {
        return Decision::Open("number_ambiguous");
    }
    // The first equal figure that is not ambiguous decides; equal figures that are all ambiguous
    // hold the claim open.
    let mut equal = sources.iter().filter(|s| relate(c, s) == Rel::Equal);
    if let Some(first) = equal.next() {
        return if !first.ambiguous || equal.any(|s| !s.ambiguous) {
            Decision::Equal
        } else {
            Decision::Open("number_ambiguous")
        };
    }
    let [s] = sources else {
        return Decision::Absent;
    };
    if s.ambiguous {
        return Decision::Open("number_ambiguous");
    }
    match relate(c, s) {
        Rel::Equal => Decision::Equal,
        Rel::ScaleUnstated => Decision::Open("scale_unstated"),
        Rel::PrecisionDiffers => Decision::Open("precision_differs"),
        Rel::UnitMismatch => Decision::Contradicts("unit_mismatch"),
        Rel::SignDiffers if sign_words => Decision::Open("sign_differs"),
        Rel::SignDiffers | Rel::Mismatch => Decision::Contradicts("number_mismatch"),
    }
}

fn outcome(
    method: CheckMethod,
    verdict: CheckVerdict,
    basis: Basis,
    code: &'static str,
    ordinal: Option<u32>,
    detail: Value,
) -> CheckOutcome {
    CheckOutcome {
        method,
        verdict,
        basis,
        code,
        ref_ordinal: ordinal,
        advisory: false,
        detail,
    }
}

pub(super) fn stopped(stop: Stop, ordinal: Option<u32>) -> CheckOutcome {
    let (method, code, detail) = stop;
    outcome(
        method,
        CheckVerdict::Inconclusive,
        Basis::None,
        code,
        ordinal,
        detail,
    )
}

/// A comparison's result: equal (with the basis its support has), or different with the code
/// a contradiction carries and whether a comparator qualifies either side.
pub(super) enum Compared {
    Equal(Basis),
    Differs(&'static str, bool),
}

/// The verdict a comparison gives once the subject rule is applied: an equal figure is
/// `Supported` only when the subject is met (otherwise the subject's own verdict, which may be
/// `period_mismatch`); a differing figure contradicts only when the subject is met and no
/// comparator qualifies either side, and is otherwise held open.
pub(super) fn settle(
    compared: Compared,
    subject: Result<(), subject::Miss>,
    method: CheckMethod,
    ordinal: Option<u32>,
    detail: Value,
) -> CheckOutcome {
    use CheckVerdict::{Contradicted, Inconclusive, Supported};
    let with = |extra: Value| {
        let mut d = detail.clone();
        if let (Some(d), Value::Object(extra)) = (d.as_object_mut(), extra) {
            d.extend(extra);
        }
        d
    };
    match (compared, subject) {
        (Compared::Equal(basis), Ok(())) => {
            outcome(method, Supported, basis, "checked", ordinal, detail)
        }
        (Compared::Equal(_), Err(miss)) => outcome(
            method,
            miss.verdict,
            Basis::None,
            miss.code,
            ordinal,
            with(miss.detail),
        ),
        (_, Err(miss)) => outcome(
            method,
            Inconclusive,
            Basis::None,
            miss.code,
            ordinal,
            with(miss.detail),
        ),
        (Compared::Differs(code, true), Ok(())) => outcome(
            method,
            Inconclusive,
            Basis::None,
            code,
            ordinal,
            with(json!({"reason": "qualified"})),
        ),
        (Compared::Differs(code, false), Ok(())) => {
            outcome(method, Contradicted, Basis::None, code, ordinal, detail)
        }
    }
}

/// Each qualifier of a text with the index (in `numbers`, the text's `find_numbers`) of the
/// first `Quantity` that starts at or after its end, as `qualifier::pair_with_numbers` pairs
/// them.
pub(super) fn pair(
    spans: &[Qualifier],
    numbers: &[Found<Number>],
) -> Vec<(Meaning, Option<usize>)> {
    steps(spans.len() + numbers.len());
    let next = qualifier::first_quantities(spans.iter().map(|q| q.end), numbers);
    spans
        .iter()
        .zip(next)
        .map(|(q, next)| (q.meaning, next))
        .collect()
}

/// The spans that own the figure `s` matched, as offsets in the block clipped to the quote:
/// the figure, the words before it and the words after it. `null` for a cell's value.
pub(super) fn owner(scan: &Scan, s: &Qty) -> Value {
    let Some(sides) = s.index.and_then(|i| scan.part(i)) else {
        return Value::Null;
    };
    owner_of(&sides)
}

/// The owner detail of an anchor's sides.
pub(super) fn owner_of(sides: &Sides) -> Value {
    let span = |span: Option<(usize, usize)>| span.map_or(Value::Null, |(a, b)| json!([a, b]));
    json!({
        "value": [sides.own.0, sides.own.1],
        "label": span(label_span(sides)),
        "post": span(post_span(sides)),
    })
}

/// The words an owned figure has before it: from the start of its label to the figure.
fn label_span(sides: &Sides) -> Option<(usize, usize)> {
    sides.label.map(|(from, _)| (from, sides.own.0))
}

/// The words an owned figure has after it: from the figure to the end of its post.
fn post_span(sides: &Sides) -> Option<(usize, usize)> {
    sides.figure.map(|(_, to)| (sides.own.1, to))
}

/// The comparator meanings that belong to the figure at `index`: those paired with it and those
/// paired with no figure (a postfix comparator such as "or more" pairs with the next figure, so
/// an unpaired one is kept, to fail closed).
fn belonging(paired: &[(Meaning, Option<usize>)], index: usize) -> Vec<Meaning> {
    let mut found: Vec<Meaning> = paired
        .iter()
        .filter(|(_, at)| at.is_none_or(|p| p == index))
        .map(|(m, _)| *m)
        .collect();
    found.sort();
    found
}

fn names(m: &[Meaning]) -> Vec<&'static str> {
    m.iter().map(|m| m.wire()).collect()
}

fn counts_names(counts: &BTreeMap<Meaning, usize>) -> Vec<&'static str> {
    counts
        .iter()
        .flat_map(|(m, n)| std::iter::repeat_n(m.wire(), *n))
        .collect()
}

/// A `Qualifier` check, `qualifier_mismatch`, when the claim and the ref's fields (quote and
/// cell facts) hold a negation or comparator a different number of times.
pub(super) fn field_qualifiers(
    claim: &BTreeMap<Meaning, usize>,
    scan: &Scan,
) -> Option<CheckOutcome> {
    (*claim != scan.counts).then(|| {
        outcome(
            CheckMethod::Qualifier,
            CheckVerdict::Inconclusive,
            Basis::None,
            "qualifier_mismatch",
            Some(scan.ordinal),
            json!({"claim": counts_names(claim), "source": counts_names(&scan.counts)}),
        )
    })
}

/// What every ref of one claim is compared with, read once per claim.
pub(super) struct ClaimSide<'a> {
    pub subject: &'a Subject,
    /// The claim's words before its figure (or date), read in the source figure's label side.
    pub before: Vec<subject::Term>,
    /// The claim's words after it, read in the source figure's figure side.
    pub after: Vec<subject::Term>,
    /// The claim's one quantity and its index in `find_numbers` of the text.
    pub figure: Option<(usize, Qty)>,
    /// How often each negation and comparator occurs in the claim.
    pub counts: BTreeMap<Meaning, usize>,
    /// The comparators that belong to the claim's figure.
    pub comparators: Vec<Meaning>,
    pub sign_words: bool,
    /// The weak separators the claim's words before and after its figure hold.
    pub through: Through,
    /// The claim's text before its figure and after it, as keys of letters and digits only.
    pub before_key: String,
    pub after_key: String,
    /// Where the claim's text after its figure starts: past the figure's unit word and points
    /// suffix (`usize::MAX` when it has no figure or date).
    pub after_from: usize,
    /// A loss word and no gain word.
    pub loss: bool,
}

impl<'a> ClaimSide<'a> {
    pub fn new(
        text: &'a str,
        subject: &'a Subject,
        numbers: &[Found<Number>],
        figure: Option<(usize, Qty)>,
    ) -> ClaimSide<'a> {
        let spans = qualifier::spans(text);
        let mut counts = BTreeMap::new();
        for q in &spans {
            *counts.entry(q.meaning).or_insert(0) += 1;
        }
        let comparators = figure
            .as_ref()
            .map(|(i, _)| belonging(&pair(&spans, numbers), *i))
            .unwrap_or_default();
        // Where the claim's figure (or its one date) stands: words before it and after it.
        let (from, to) = match (&figure, subject.periods.as_slice()) {
            (Some((i, _)), _) => (numbers[*i].start as usize, numbers[*i].end as usize),
            (None, [date]) => (date.start as usize, date.end as usize),
            _ => (usize::MAX, usize::MAX),
        };
        let before: Vec<subject::Term> = subject
            .words
            .iter()
            .filter(|w| w.at < from)
            .cloned()
            .collect();
        let after: Vec<subject::Term> = subject
            .words
            .iter()
            .filter(|w| w.at >= to && to != usize::MAX)
            .cloned()
            .collect();
        // The text after the figure starts past its unit word; after a date, past the date.
        let chars: Vec<char> = text.chars().collect();
        let after_from = figure
            .as_ref()
            .map_or(to, |(i, _)| bind::reach(&chars, &numbers[*i]));
        let through = Through::of(
            &chars.iter().take(from).collect::<String>(),
            &chars.iter().skip(after_from).collect::<String>(),
        );
        let joined = |words: &[subject::Term]| words.iter().map(|w| w.text.as_str()).collect();
        let (before_key, after_key) = (joined(&before), joined(&after));
        ClaimSide {
            subject,
            before,
            after,
            figure,
            counts,
            comparators,
            sign_words: has_word(text, SIGN_WORDS),
            through,
            before_key,
            after_key,
            after_from,
            loss: has_word(text, LOSS_WORDS) && !has_word(text, GAIN_WORDS),
        }
    }
}

/// The number check of the claim's one quantity against one read ref, plus `Qualifier` checks
/// when the ref's fields hold other negations or comparators than the claim, when the figure
/// the claim matched carries other comparators than the claim's, or when a range or a product
/// joins it to another figure.
pub(super) fn check(claim: &ClaimSide, scan: &Scan, ctx: &Ctx) -> Vec<CheckOutcome> {
    let at = Some(scan.ordinal);
    let Some((_, mine)) = &claim.figure else {
        return vec![];
    };
    let sources = match quantities(scan, CheckMethod::Number) {
        Ok(sources) => sources,
        Err(stop) => return vec![stopped(stop, at)],
    };
    if scan.scale_unread && !sources.is_empty() && sources.iter().all(|s| s.scale == 0) {
        return vec![stopped(
            (
                CheckMethod::Number,
                "scale_unstated",
                json!({"reason": "unit_text_unread"}),
            ),
            at,
        )];
    }
    // On a line labelled "profit (loss)", a bracketed figure is the loss a loss claim names.
    // The headers are read once; a figure's own part only when the quote holds such a label,
    // and only for figures of the claim's size, at most MAX_EQUAL_TRIED of them. A reversed
    // label anywhere beside the figure keeps the plain reading.
    let flips = claim.loss && mine.effective.is_sign_positive();
    let headers: String = scan
        .fields
        .iter()
        .skip(1)
        .filter(|(_, strong)| *strong)
        .map(|(text, _)| *text)
        .collect::<Vec<_>>()
        .join(" | ");
    let header_label = flips && gain_then_loss(&headers);
    let header_reversed = flips && loss_then_gain(&headers);
    let quote_label = flips && gain_then_loss(scan.exact);
    let mut looked = 0;
    let mut label_of: std::collections::HashMap<Sides, bool> = std::collections::HashMap::new();
    let mut labelled = |s: &Qty| {
        // The sign is read before the size is compared, and the size at the claim's precision.
        if !flips
            || s.doubly_negative
            || header_reversed
            || round_to(s.effective.abs(), mine.exp) != Some(mine.effective.abs())
        {
            return false;
        }
        let Some(i) = s.index else {
            return header_label || (quote_label && !loss_then_gain(scan.exact));
        };
        if !header_label && !quote_label {
            return false;
        }
        looked += 1;
        if looked > MAX_EQUAL_TRIED {
            return false;
        }
        let Some(sides) = scan.part(i) else {
            return false;
        };
        *label_of.entry(sides).or_insert_with_key(|sides| {
            let texts = side_texts(scan, sides);
            let here = texts.iter().any(|t| gain_then_loss(t));
            let reversed = texts.iter().any(|t| loss_then_gain(t));
            (header_label || here) && !reversed
        })
    };
    let sources: Vec<Qty> = sources
        .into_iter()
        .map(|mut s| {
            if labelled(&s) {
                s.raw = -s.raw;
                s.effective = -s.effective;
                s.flipped = true;
            }
            s
        })
        .collect();
    // The subject rule over a source figure's own part (a cell's value: the whole ref), and
    // whether a range, product or alternative joins it to another figure. Each distinct part is
    // read once (a joined group's figures share theirs); distinct parts cover the quote at most
    // twice, so a ref's parts are read in at most twice its quote's length.
    type Met = (Result<(), subject::Miss>, Vec<String>);
    let mut read_parts: std::collections::HashMap<Sides, Met> = std::collections::HashMap::new();
    let mut part_met = |s: &Qty| -> (Result<(), subject::Miss>, Option<bind::Group>, Vec<String>) {
        let miss = |code: &'static str, detail| subject::Miss {
            verdict: CheckVerdict::Inconclusive,
            code,
            detail,
        };
        match s.index.map(|i| scan.part(i)) {
            None => (
                subject::check(
                    &claim.subject.words,
                    &claim.subject.periods,
                    &scan.source,
                    true,
                ),
                None,
                std::iter::once(scan.exact.to_owned())
                    .chain(std::iter::once(headers.clone()))
                    .collect(),
            ),
            Some(None) => (
                Err(miss(
                    "subject_not_in_source",
                    json!({"reason": "figure_not_located"}),
                )),
                None,
                vec![],
            ),
            Some(Some(sides)) => {
                let sides = sides.under(claim.through);
                let (met, mut texts) = read_parts
                    .entry(sides)
                    .or_insert_with(|| by_side(claim, scan, &sides, &claim.subject.periods, ctx))
                    .clone();
                texts.push(headers.clone());
                (
                    met,
                    (sides.group != bind::Group::Standalone).then_some(sides.group),
                    texts,
                )
            }
        }
    };
    let value = mine.clone();
    let detail = json!({
        "claim": value.effective.to_string(),
        "source": sources.iter().map(|s| s.effective.to_string()).collect::<Vec<_>>(),
    });
    let sign_words = claim.sign_words || has_word(scan.exact, SIGN_WORDS);
    let qualified = !claim.counts.is_empty() || !scan.counts.is_empty();
    let mut out = Vec::new();
    match decide(&value, &sources, sign_words) {
        Decision::Equal => {
            // A value the quote holds more than once: the first equal figure that is eligible is
            // the match (its part meets the subject, nothing joins it, its comparators are the
            // claim's, and it does not name the line's other sign); at most MAX_EQUAL_TRIED are
            // tried.
            let candidates: Vec<&Qty> = sources
                .iter()
                .filter(|s| !s.ambiguous && relate(&value, s) == Rel::Equal)
                .collect();
            // A figure whose subject words are only the second alternative of a sign pair names
            // the line's other sign, so it is no match.
            let names_other_sign = |s: &Qty, met: &Result<(), subject::Miss>, texts: &[String]| {
                met.is_ok()
                    && !s.flipped
                    && s.effective.is_sign_positive()
                    && only_alternative(&claim.subject.words, texts, ctx)
            };
            let mut tried = Vec::new();
            let mut eligible = false;
            for s in candidates.iter().take(MAX_EQUAL_TRIED) {
                let (met, joined, texts) = part_met(s);
                eligible = met.is_ok()
                    && joined.is_none()
                    && !names_other_sign(s, &met, &texts)
                    && s.index
                        .is_none_or(|i| belonging(&scan.paired, i) == claim.comparators);
                tried.push((*s, joined, met, texts));
                if eligible {
                    break;
                }
            }
            // None eligible: what the first figure that meets the subject reports (else the first).
            let found = if eligible {
                tried.len() - 1
            } else {
                tried
                    .iter()
                    .position(|(_, _, met, _)| met.is_ok())
                    .unwrap_or(0)
            };
            if !eligible && candidates.len() > MAX_EQUAL_TRIED && tried.iter().all(|t| t.2.is_err())
            {
                return vec![stopped(
                    (
                        CheckMethod::Number,
                        "number_ambiguous",
                        json!({"reason": "too_many_equal_figures", "equal": candidates.len()}),
                    ),
                    at,
                )];
            }
            if tried.is_empty() {
                return vec![stopped(
                    (CheckMethod::Number, "number_ambiguous", json!({})),
                    at,
                )];
            }
            let (s, joined, met, texts) = tried.swap_remove(found);
            // Two complete readings of the same fact with other values hold the claim open: the
            // same owned label and post, whose own parts meet the claim's subject too.
            if eligible && let Some(i) = s.index {
                let key = |index: usize| -> Option<(String, String)> {
                    let sides = scan.part(index)?;
                    let text = |span: Option<(usize, usize)>| {
                        span.map_or_else(String::new, |span| match_key(&scan.text(span)).text)
                    };
                    Some((text(label_span(&sides)), text(post_span(&sides))))
                };
                let mine_key = key(i);
                let conflict = sources
                    .iter()
                    .filter(|t| !t.ambiguous && relate(&value, t) != Rel::Equal)
                    .filter_map(|t| t.index.map(|j| (t, j)))
                    .take(MAX_EQUAL_TRIED)
                    .any(|(t, j)| {
                        key(j) == mine_key && {
                            let (met, joined, _) = part_met(t);
                            met.is_ok() && joined.is_none()
                        }
                    });
                if conflict {
                    return vec![stopped(
                        (
                            CheckMethod::Number,
                            "number_ambiguous",
                            json!({"reason": "conflicting_readings"}),
                        ),
                        at,
                    )];
                }
            }
            // A word found only in a bracketed alternative names the line's other sign.
            if names_other_sign(s, &met, &texts) {
                return vec![stopped(
                    (
                        CheckMethod::Number,
                        "sign_differs",
                        json!({"reason": "bracketed_alternative"}),
                    ),
                    at,
                )];
            }
            let mut detail = detail;
            if met.is_ok() && eligible {
                detail["owner"] = owner(scan, s);
                if s.index.is_none() {
                    detail["origin"] = json!("cell");
                }
            }
            out.push(settle(
                Compared::Equal(Basis::Exact),
                met,
                CheckMethod::Number,
                at,
                detail,
            ));
            let mismatch = |detail| {
                outcome(
                    CheckMethod::Qualifier,
                    CheckVerdict::Inconclusive,
                    Basis::None,
                    "qualifier_mismatch",
                    at,
                    detail,
                )
            };
            if let Some(group) = joined {
                out.push(mismatch(json!({"reason": match group {
                    bind::Group::Operator => "operator",
                    bind::Group::Alternative => "alternative",
                    _ => "range",
                }})));
            }
            if let Some(i) = s.index {
                let theirs = belonging(&scan.paired, i);
                if claim.comparators != theirs {
                    out.push(mismatch(json!({
                        "claim": names(&claim.comparators),
                        "source": names(&theirs),
                    })));
                }
            }
        }
        Decision::Contradicts(code) => {
            // The one source figure contradicts only through its own part.
            let met = match sources.as_slice() {
                [s] => part_met(s).0,
                _ => subject::check(
                    &claim.subject.words,
                    &claim.subject.periods,
                    &scan.source,
                    true,
                ),
            };
            out.push(settle(
                Compared::Differs(code, qualified),
                met,
                CheckMethod::Number,
                at,
                detail,
            ));
        }
        Decision::Open(code) => out.push(outcome(
            CheckMethod::Number,
            CheckVerdict::Inconclusive,
            Basis::None,
            code,
            at,
            detail,
        )),
        Decision::Absent => out.push(outcome(
            CheckMethod::Number,
            CheckVerdict::Unsupported,
            Basis::None,
            "number_not_in_source",
            at,
            detail,
        )),
    }
    out.extend(field_qualifiers(&claim.counts, scan));
    out
}

#[cfg(test)]
mod tests;

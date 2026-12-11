//! The scale and unit a ref's unit texts state, read once for the ref and not for a claim.
use katwork_thai::{Ctx, Unit, find_numbers};

use crate::evidence::instruction::instruction_like;
use crate::evidence::verify::ResolvedRef;
use crate::evidence::verify::number::has_word;

/// The scale and unit a cell's header unit (else the block's unit context) states, read as
/// the XLSX reader read it: the text after `1 ` gives `1` a scale or a unit. A text that
/// `instruction_like` flags states nothing.
pub(in crate::evidence::verify) type Context = Option<(u8, Option<Unit>)>;

pub(in crate::evidence::verify) fn context(r: &ResolvedRef, ctx: &Ctx) -> Context {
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
pub(in crate::evidence::verify) fn scale_unread(r: &ResolvedRef, context: &Context) -> bool {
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

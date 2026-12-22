//! Refs and cell facts shared by the verifier suites (`verify_numbers`, `verify_probes`,
//! `verify_binding`).
#![allow(dead_code, reason = "Each suite uses some of these")]
use katwork::docs::{CellFacts, CellKind};
use katwork::evidence::verify::{RefQuality, ResolvedRef};

/// A full-quality ref whose quote is the first occurrence of `exact` in `block`.
pub fn in_block(exact: &str, block: &str) -> ResolvedRef {
    let chars: Vec<char> = block.chars().collect();
    let needle: Vec<char> = exact.chars().collect();
    let start = (0..=chars.len().saturating_sub(needle.len()))
        .find(|&i| chars[i..].starts_with(&needle))
        .unwrap_or_else(|| panic!("{exact:?} not in {block:?}"));
    ResolvedRef::Ok {
        exact: exact.into(),
        block_text: block.into(),
        quote_start: start as u32,
        quote_end: (start + needle.len()) as u32,
        unit_context: None,
        cell: None,
        sheet: None,
        quality: RefQuality::Full,
    }
}

/// A full-quality ref that quotes its whole block.
pub fn q(text: &str) -> ResolvedRef {
    in_block(text, text)
}

pub fn facts(kind: CellKind, cached: Option<&str>) -> CellFacts {
    CellFacts {
        kind,
        cached: cached.map(Into::into),
        displayed: cached.map(Into::into),
        formula: None,
        number_format: None,
        date1904: false,
        hidden: false,
        row_header: None,
        col_header: None,
        header_unit: None,
        cache_untrusted: false,
    }
}

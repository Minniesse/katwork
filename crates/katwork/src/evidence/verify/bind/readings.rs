//! Other readings of a figure's fact, from the block alone: which readings are visited once
//! (a group of alternatives is one reading however many figures it holds) and who a reading is
//! about. Nothing here reads a claim.
use std::collections::{BTreeSet, HashSet};
use std::hash::Hash;

use super::Group;

/// Words that name an entity by themselves: a region of the world. A reading tells itself from
/// another by an entity only when each capitalised word it holds (but the claim's own) is
/// listed here; any other capitalised word (`Provisional`, `Pilot`, `FY2026`) leaves who or what
/// the reading is about unresolved. The list grows only where a corpus row pins it.
const PLACES: &[&str] = &[
    "europe",
    "asia",
    "africa",
    "america",
    "oceania",
    "antarctica",
];

/// The capitalised words of some texts, lower-cased: the names they may hold.
pub(in crate::evidence::verify) fn capitalised(
    texts: impl Iterator<Item = String>,
) -> BTreeSet<String> {
    texts
        .flat_map(|t| {
            t.split(|c: char| !c.is_alphanumeric())
                .map(str::to_owned)
                .collect::<Vec<_>>()
        })
        .filter(|w| w.chars().next().is_some_and(char::is_uppercase))
        .map(|w| w.to_lowercase())
        .collect()
}

/// The entity words of some texts: their capitalised words that are no period code (a digit)
/// no acronym or currency code (`THB`, `FY`) and no month.
pub(in crate::evidence::verify) fn entity_words<'a>(
    texts: impl Iterator<Item = &'a str>,
) -> BTreeSet<String> {
    const MONTHS: [&str; 12] = [
        "january",
        "february",
        "march",
        "april",
        "may",
        "june",
        "july",
        "august",
        "september",
        "october",
        "november",
        "december",
    ];
    let words = texts
        .flat_map(|t| t.split(|c: char| !c.is_alphanumeric()))
        .filter(|w| !w.chars().any(char::is_numeric) && w.chars().any(char::is_lowercase));
    capitalised(words.map(str::to_owned))
        .into_iter()
        .filter(|w| !MONTHS.contains(&w.as_str()))
        .collect()
}

/// Whether the claim names part of the figure's entity: a capitalised word of the claim is one of
/// the figure's, and the figure holds another entity word that is no place and no word the
/// claim holds (`Guinea` against `Papua New Guinea`).
pub(in crate::evidence::verify) fn partial(
    claim: &BTreeSet<String>,
    texts: &[String],
    own: impl Fn(&String) -> bool,
) -> bool {
    let figure = entity_words(texts.iter().map(String::as_str));
    let extra = figure.iter().filter(|n| !own(n) && !claim.contains(*n));
    !claim.is_disjoint(&figure) && places(extra.cloned().collect()).is_none()
}

/// Who the figure with these label and post `texts` is about: the places they name, `None` when
/// a capitalised word that is not the claim's is no place.
pub(in crate::evidence::verify) fn identity(
    texts: &[String],
    own: impl Fn(&String) -> bool,
) -> Option<BTreeSet<String>> {
    let names = capitalised(texts.iter().cloned());
    places(names.into_iter().filter(|n| !own(n)).collect())
}

/// The places `names` hold: `None` when any of them is no listed place, the identity then being
/// unresolved.
pub(in crate::evidence::verify) fn places(names: BTreeSet<String>) -> Option<BTreeSet<String>> {
    names
        .iter()
        .all(|n| PLACES.contains(&n.as_str()))
        .then_some(names)
}

/// Whether the readings with the entities `mine` and `theirs` are about different things: both
/// are resolved, both name a place, and no place is shared.
pub(in crate::evidence::verify) fn differ(
    mine: &Option<BTreeSet<String>>,
    theirs: &Option<BTreeSet<String>>,
) -> bool {
    matches!((mine, theirs), (Some(a), Some(b)) if !a.is_empty() && !b.is_empty() && a.is_disjoint(b))
}

/// The readings to visit, each with the reason it holds a match open: a standalone figure is one
/// reading, a group of alternatives is one reading however many figures it holds, and a range or
/// an operator group (read with its group elsewhere) is none.
pub(in crate::evidence::verify) fn visit<S: Copy + Eq + Hash>(
    figures: impl Iterator<Item = (S, Group)>,
) -> Vec<(S, &'static str)> {
    let mut seen = HashSet::new();
    figures
        .filter_map(|(sides, group)| match group {
            Group::Standalone => Some((sides, "conflicting_readings")),
            Group::Alternative if seen.insert(sides) => Some((sides, "alternative")),
            _ => None,
        })
        .collect()
}

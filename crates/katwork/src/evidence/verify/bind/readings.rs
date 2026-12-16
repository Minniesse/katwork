//! Other readings of a figure's fact, from the block alone: which readings are visited once
//! (a group of alternatives is one reading however many figures it holds) and who a reading is
//! about. Nothing here reads a claim.
use std::collections::{BTreeSet, HashSet};
use std::hash::Hash;

use katwork_thai::{Ctx, find_dates};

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

/// The entity words of some texts: their capitalised words that no period binder reads as a
/// date and that are no month. Dotted initials (`N.`) and names with a digit (`G7`) are part of
/// a name. A word in capitals counts when it has `shortest_caps` letters or more (`FRANCE` at 4,
/// `UK` and `THB` at 2).
pub(in crate::evidence::verify) fn entity_words<'a>(
    texts: impl Iterator<Item = &'a str>,
    shortest_caps: usize,
    ctx: &Ctx,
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
    let mut words = Vec::new();
    for text in texts {
        let chars: Vec<char> = text.chars().collect();
        let mut dated = vec![false; chars.len()];
        for d in find_dates(text, ctx).unwrap_or_default() {
            dated
                .iter_mut()
                .take(d.end as usize)
                .skip(d.start as usize)
                .for_each(|c| *c = true);
        }
        let mut i = 0;
        while i < chars.len() {
            if !chars[i].is_alphanumeric() {
                i += 1;
                continue;
            }
            let start = i;
            while i < chars.len() && chars[i].is_alphanumeric() {
                i += 1;
            }
            let word: String = chars[start..i].iter().collect();
            let initial =
                i - start == 1 && chars[start].is_uppercase() && chars.get(i) == Some(&'.');
            let long =
                word.chars().any(char::is_lowercase) || word.chars().count() >= shortest_caps;
            // A code with a digit is a period when the binder reads it as one (`Q1`, given a year).
            let period = word.chars().any(char::is_numeric)
                && find_dates(&format!("{word} 2000"), ctx)
                    .unwrap_or_default()
                    .iter()
                    .any(|d| d.start == 0);
            if !dated[start..i].iter().any(|d| *d) && !period && (initial || long) {
                words.push(word);
            }
        }
    }
    capitalised(words.into_iter())
        .into_iter()
        .filter(|w| !MONTHS.contains(&w.as_str()))
        .collect()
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

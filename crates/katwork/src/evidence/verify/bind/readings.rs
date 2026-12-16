//! Other readings of a figure's fact, from the block alone: which readings are visited once
//! (a group of alternatives is one reading however many figures it holds). Nothing here reads a
//! claim.
use std::collections::HashSet;
use std::hash::Hash;

use super::Group;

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

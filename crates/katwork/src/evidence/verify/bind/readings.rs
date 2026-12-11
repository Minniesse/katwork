//! Other readings of the fact a matched figure states: every other figure of the block, inside
//! the quote or not, that another value reads as the same fact. Each standalone figure is one
//! reading; a group of alternatives (`1,300 or 1,400`) is one reading, visited once, however
//! many figures it holds. Ranges, lists and operator groups are read with their group elsewhere.
use std::collections::{BTreeSet, HashSet};

use serde_json::{Value, json};

use super::{Group, steps};
use crate::evidence::verify::number::Qty;
use crate::evidence::verify::scan::{Scan, Sides};

/// The capitalised words of a reading's own label and post that the claim does not hold
/// (`Europe`, `Asia`): the entity a reading names. A reading with another entity is another
/// fact. Without capitals (Thai text) no entity is told apart and readings stay one fact.
fn entities(scan: &Scan, sides: &Sides, claimed: &impl Fn(&str) -> bool) -> BTreeSet<String> {
    let spans = [
        sides.label.map(|(from, _)| (from, sides.own.0)),
        sides.figure.map(|(_, to)| (sides.own.1, to)),
    ];
    let mut found = BTreeSet::new();
    for span in spans.into_iter().flatten() {
        steps(span.1.saturating_sub(span.0));
        let text = scan.text(span);
        for word in text.split(|c: char| !c.is_alphanumeric()) {
            let lower = word.to_lowercase();
            if word.chars().next().is_some_and(char::is_uppercase) && !claimed(&lower) {
                found.insert(lower);
            }
        }
    }
    found
}

/// Why another reading of the claim's fact holds the match at `chosen` (an index of the quote's
/// figures) open, if one does. `differs` tells a figure of another value, `fits` whether a
/// reading's sides meet the claim's words and periods, `claimed` whether a word is the claim's.
pub(in crate::evidence::verify) fn other(
    scan: &Scan,
    sources: &[Qty],
    chosen: usize,
    differs: impl Fn(&Qty) -> bool,
    mut fits: impl FnMut(&Sides) -> bool,
    claimed: impl Fn(&str) -> bool,
) -> Option<&'static str> {
    let mine = entities(scan, &scan.part(chosen)?, &claimed);
    let outside = scan.outside();
    steps(sources.len() + outside.len());
    let inside = sources
        .iter()
        .filter(|t| t.index != Some(chosen))
        .filter_map(|t| Some((t, scan.part(t.index?)?)));
    let readings = inside.chain(outside.iter().map(|(t, sides)| (t, *sides)));
    // Group membership first: a group is kept once, whatever its figures hold.
    let mut seen = HashSet::new();
    let mut candidates = Vec::new();
    for (_, sides) in readings.filter(|(t, _)| differs(t)) {
        match sides.group {
            Group::Standalone => candidates.push((sides, "conflicting_readings")),
            Group::Alternative if seen.insert(sides) => candidates.push((sides, "alternative")),
            _ => {}
        }
    }
    candidates
        .into_iter()
        .find(|(sides, _)| fits(sides) && entities(scan, sides, &claimed) == mine)
        .map(|(_, reason)| reason)
}

/// The spans that own the figure `s` matched, as offsets in the block clipped to the quote:
/// the figure, the words before it and the words after it. `null` for a cell's value.
pub(in crate::evidence::verify) fn owner(scan: &Scan, s: &Qty) -> Value {
    let Some(sides) = s.index.and_then(|i| scan.part(i)) else {
        return Value::Null;
    };
    owner_of(&sides)
}

/// The owner detail of an anchor's sides.
pub(in crate::evidence::verify) fn owner_of(sides: &Sides) -> Value {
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

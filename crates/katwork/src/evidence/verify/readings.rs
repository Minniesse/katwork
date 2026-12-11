//! Other readings of the fact a matched figure states: every other figure of the block, inside
//! the quote or not, that another value reads as the same fact. Each standalone figure is one
//! reading; a group of alternatives (`1,300 or 1,400`) is one reading, visited once, however
//! many figures it holds. Ranges, lists and operator groups are read with their group elsewhere.
use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap, HashSet};

use katwork_thai::Ctx;
use serde_json::json;

use super::bind::{Group, steps};
use super::number::{ClaimSide, Qty, Stop, by_side};
use super::scan::{Scan, Sides};
use super::{CheckMethod, CheckVerdict, subject};

/// Capitalised words that qualify a figure or only open a sentence (`The`, `Our`, `However`) and
/// name no entity: a status, a period kind or a
/// measure (`Original revenue`, `Net revenue`, `Old revenue`). Past participles, `-ing` forms and adverbs
/// (`Reported`, `Restating`, `Originally`) are read the same way. A word the list lacks reads as an entity, so
/// the list is the gap: it fails open (a claim passes) for a status word it does not hold.
const MODIFIERS: &[&str] = &[
    "original",
    "final",
    "actual",
    "net",
    "gross",
    "total",
    "annual",
    "interim",
    "preliminary",
    "prior",
    "previous",
    "current",
    "adjusted",
    "audited",
    "unaudited",
    "estimated",
    "pro",
    "forma",
    "consolidated",
    "combined",
    "operating",
    "old",
    "new",
    "initial",
    "latest",
    "draft",
    "budget",
    "forecast",
    "plan",
    "target",
    "base",
    "baseline",
    "first",
    "second",
    "third",
    "last",
    "full",
    "half",
    "year",
    "month",
    "quarter",
    "reported",
    "projected",
    "expected",
    "updated",
    "revised",
    "recurring",
    "one",
    "off",
    "core",
    "underlying",
    "headline",
    "basic",
    "diluted",
    "the",
    "a",
    "an",
    "our",
    "its",
    "their",
    "his",
    "her",
    "we",
    "they",
    "it",
    "this",
    "that",
    "these",
    "those",
    "then",
    "there",
    "here",
    "also",
    "however",
    "while",
    "whereas",
    "with",
    "and",
    "but",
    "or",
    "in",
    "on",
    "for",
    "of",
    "at",
    "by",
    "from",
    "to",
    "as",
    "if",
    "so",
    "thus",
    "hence",
    "still",
    "now",
    "today",
    "yesterday",
    "later",
    "earlier",
];

fn modifier(word: &str) -> bool {
    MODIFIERS.contains(&word) || ["ed", "ing", "ly"].iter().any(|end| word.ends_with(end))
}

/// The capitalised words of a reading's own label and post that the claim does not hold
/// (`Europe`, `Asia`): the entity a reading names. Readings that each name an entity, and no
/// entity in common, are other facts; a reading that names none (`Announced revenue` is a
/// modifier, not an entity, to a reader without a lexicon) stays one fact with every other.
/// Without capitals (Thai text) no entity is told apart.
fn entities(scan: &Scan, sides: &Sides, claimed: &impl Fn(&str) -> bool) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    for span in [sides.label_span(), sides.post_span()]
        .into_iter()
        .flatten()
    {
        steps(span.1.saturating_sub(span.0));
        let text = scan.text(span);
        for word in text.split(|c: char| !c.is_alphanumeric()) {
            let lower = word.to_lowercase();
            if word.chars().next().is_some_and(char::is_uppercase)
                && !claimed(&lower)
                && !modifier(&lower)
            {
                found.insert(lower);
            }
        }
    }
    found
}

/// Why another reading of the claim's fact holds the match at `chosen` (an index of the quote's
/// figures) open, if one does. `differs` tells a figure of another value, `fits` whether a
/// reading's sides meet the claim's words and periods, `claimed` whether a word is the claim's.
pub(super) fn other(
    scan: &Scan,
    sources: &[Qty],
    chosen: usize,
    differs: impl Fn(&Qty) -> bool,
    mut fits: impl FnMut(&Sides) -> bool,
    claimed: impl Fn(&str) -> bool,
) -> Option<Stop> {
    let mine = entities(scan, &scan.part(chosen)?, &claimed);
    let outside: Vec<(Qty, Sides)> = scan
        .outside()
        .into_iter()
        .filter_map(|(n, sides)| {
            Some((Qty::read(n, None, &scan.context, (scan.block(), 0))?, sides))
        })
        .collect();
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
    // Another entity is another fact only when both readings name one and the two differ.
    let same_entity = |theirs: &BTreeSet<String>| {
        mine.is_empty() || theirs.is_empty() || !mine.is_disjoint(theirs)
    };
    candidates
        .into_iter()
        .find(|(sides, _)| fits(sides) && same_entity(&entities(scan, sides, &claimed)))
        .map(|(_, reason)| {
            (
                CheckMethod::Number,
                "number_ambiguous",
                json!({ "reason": reason }),
            )
        })
}

/// The subject rule over a source figure's own part (a cell's value: the whole ref), and
/// whether a range, product or alternative joins it to another figure. Each distinct part is
/// read once (a joined group's figures share theirs); distinct parts cover the quote at most
/// twice, so a ref's parts are read in at most twice its quote's length.
pub(super) struct Parts<'a> {
    claim: &'a ClaimSide<'a>,
    scan: &'a Scan<'a>,
    ctx: &'a Ctx,
    headers: &'a str,
    read: RefCell<HashMap<Sides, Met>>,
}

type Met = (Result<(), subject::Miss>, Vec<String>);

impl<'a> Parts<'a> {
    pub fn new(
        claim: &'a ClaimSide<'a>,
        scan: &'a Scan<'a>,
        ctx: &'a Ctx,
        headers: &'a str,
    ) -> Self {
        Parts {
            claim,
            scan,
            ctx,
            headers,
            read: RefCell::default(),
        }
    }

    /// The part read by side, once (`sides` already as the claim's weak separators read them).
    fn met(&self, sides: Sides) -> Met {
        self.read
            .borrow_mut()
            .entry(sides)
            .or_insert_with(|| {
                by_side(
                    self.claim,
                    self.scan,
                    &sides,
                    &self.claim.subject.periods,
                    self.ctx,
                )
            })
            .clone()
    }

    /// Whether a reading's own part meets the claim's words and periods.
    pub fn fits(&self, sides: &Sides) -> bool {
        self.met(sides.under(self.claim.through)).0.is_ok()
    }

    /// What the figure `s` meets: its subject result, the group that joins it (`None` when
    /// standalone), and the texts read.
    pub fn of(&self, s: &Qty) -> (Result<(), subject::Miss>, Option<Group>, Vec<String>) {
        let (claim, scan) = (self.claim, self.scan);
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
                vec![scan.exact.to_owned(), self.headers.to_owned()],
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
                let (met, mut texts) = self.met(sides);
                texts.push(self.headers.to_owned());
                (
                    met,
                    (sides.group != Group::Standalone).then_some(sides.group),
                    texts,
                )
            }
        }
    }
}

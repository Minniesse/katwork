//! Gaps and weak separators: where a clause ends between two figures, and which words each
//! figure's label side and figure side hold.
use super::{Bindings, Figure, Group, find_words};
use crate::evidence::verify::subject;

/// Which weak separators (a comma, `and`, `และ`) the claim's own words before its figure hold,
/// as a bit set: the label side runs back past such a separator only then (`selling and
/// administrative expenses 1,250`); otherwise it starts after it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::evidence::verify) struct Through(u8);

const COMMA: u8 = 1;
const AND: u8 = 2;
const AND_THAI: u8 = 4;
/// The set a source's own clause reading uses (dates, the source's other labels): every weak
/// separator ends a clause only between two figures.
pub(in crate::evidence::verify) const THROUGH_ALL: Through = Through(7);

impl Through {
    /// The weak separators in `before`, the claim's text before its figure.
    pub fn of(before: &str) -> Through {
        let lower = before.to_lowercase();
        let chars: Vec<char> = lower.chars().collect();
        let and = chars.windows(3).enumerate().any(|(i, w)| {
            w == ['a', 'n', 'd']
                && i.checked_sub(1)
                    .and_then(|p| chars.get(p))
                    .is_none_or(|c| !c.is_alphanumeric())
                && chars.get(i + 3).is_none_or(|c| !c.is_alphanumeric())
        });
        Through(
            if lower.contains(',') { COMMA } else { 0 }
                | if and { AND } else { 0 }
                | if lower.contains("และ") {
                    AND_THAI
                } else {
                    0
                },
        )
    }

    fn set(self) -> usize {
        usize::from(self.0)
    }
}

/// Separators that end a figure's clause only right after a figure (spaces between): an opening
/// bracket, a spaced dash, ส่วน. Before a figure they label it (`revenue: 1,250`).
const AFTER_FIGURE: &[&str] = &["(", "[", "- ", "– ", "ส่วน"];

/// The two sides of a figure as the layout reads them (see [`Bindings::reading`]), uncut.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::evidence::verify) struct Reading {
    pub label: Option<(usize, usize)>,
    pub figure: Option<(usize, usize)>,
    pub own: (usize, usize),
    /// How a joiner groups the figure with another (`Standalone` when none does).
    pub group: Group,
}

/// The clause separators of a block for each of the eight sets of weak separators a claim's own
/// label holds: strong ones always, weak ones (a comma, and, และ, a space before a Thai word
/// after a figure) only between two figures, and (kinds the claim's label does not hold)
/// wherever they stand, so `property, plant and equipment` and `ค่าใช้จ่ายในการขายและบริหาร` stay
/// one label.
pub(super) fn separator_sets(
    block: &[char],
    covered: &[bool],
    lower: &[char],
    mut strong: Vec<(usize, usize)>,
    figures: &[Figure],
    links: &[Option<Group>],
) -> [Vec<(usize, usize)>; 8] {
    let len = block.len();
    let find = |words: &[&str]| find_words(lower, covered, words);
    let has_words = |from: usize, to: usize| {
        block[from.min(to)..to.min(len)]
            .iter()
            .any(|c| c.is_alphanumeric())
    };
    let mut weak: Vec<(usize, usize, u8)> = block
        .iter()
        .enumerate()
        .filter(|(i, c)| !covered[*i] && **c == ',')
        .map(|(i, _)| (i, i + 1, COMMA))
        .collect();
    weak.extend(find(&["and"]).into_iter().map(|(s, e)| (s, e, AND)));
    weak.extend(find(&["และ"]).into_iter().map(|(s, e)| (s, e, AND_THAI)));
    strong.sort_unstable();
    let strong_ends: Vec<usize> = strong.iter().map(|(_, e)| *e).collect();
    let starts: Vec<usize> = figures.iter().map(|f| f.start).collect();
    let reaches: Vec<usize> = figures.iter().map(|f| f.reach).collect();
    let clause_of = |pos: usize| {
        let i = strong.partition_point(|s| s.0 < pos);
        let from = i.checked_sub(1).map_or(0, |p| strong_ends[p]);
        let to = strong.get(i).map_or(len, |s| s.0);
        (from, to)
    };
    let opens_with_words = |pos: usize| {
        let (from, _) = clause_of(pos);
        let first = starts.partition_point(|s| *s < from);
        let first_start = starts.get(first).copied().unwrap_or(pos).min(pos);
        has_words(from, first_start)
    };
    // Right after a figure, in a clause that opens with words: an opening bracket, a spaced
    // dash and ส่วน end its clause (strong); a space before a Thai word is weak.
    let mut after: Vec<(usize, usize)> = Vec::new();
    for f in figures {
        if !opens_with_words(f.start) {
            continue;
        }
        let mut at = f.reach;
        while block.get(at).is_some_and(|c| *c == ' ') {
            at += 1;
        }
        let spaced = at > f.reach;
        let here = &lower[at.min(len)..];
        if spaced && here.first().is_some_and(|c| subject::is_thai(*c)) {
            weak.push((f.reach, at, 0));
        }
        for word in AFTER_FIGURE {
            let w: Vec<char> = word.chars().collect();
            let needs_space = word.starts_with('-') || word.starts_with('–');
            if here.starts_with(&w) && (spaced || !needs_space) {
                after.push((at, at + w.len()));
            }
        }
    }
    // A weak separator ends a clause with a figure on each side of it in its clause, and
    // (kinds the claim's label does not hold) wherever it stands.
    let between = |s: usize, e: usize| {
        let (from, to) = clause_of(s);
        let left = reaches
            .iter()
            .zip(&starts)
            .any(|(r, st)| *r <= s && *st >= from);
        let right = starts.partition_point(|st| *st < e);
        left && starts.get(right).is_some_and(|st| *st < to)
    };
    let weak_ok: Vec<bool> = weak.iter().map(|(s, e, _)| between(*s, *e)).collect();
    // A range or product between two figures is not a clause break (`ระหว่าง 1,250 และ
    // 1,300`). The joined gaps are sorted and disjoint: each separator is looked up.
    let joined: Vec<(usize, usize)> = (0..figures.len())
        .filter(|k| links[*k].is_some())
        .map(|k| (figures[k].reach, figures[k + 1].start))
        .collect();
    let mut sets: [Vec<(usize, usize)>; 8] = Default::default();
    for (mask, set) in sets.iter_mut().enumerate() {
        let mut kept = strong.clone();
        kept.extend(after.iter().copied());
        kept.extend(
            weak.iter()
                .zip(&weak_ok)
                .filter(|((_, _, kind), ok)| **ok || (*kind != 0 && mask as u8 & kind == 0))
                .map(|((s, e, _), _)| (*s, *e)),
        );
        kept.retain(|(s, _)| {
            let i = joined.partition_point(|(a, _)| a <= s);
            i == 0 || !(joined[i - 1].0..joined[i - 1].1).contains(s)
        });
        kept.sort_unstable();
        let mut separators: Vec<(usize, usize)> = Vec::with_capacity(kept.len());
        for s in kept {
            if separators
                .last()
                .is_none_or(|last: &(usize, usize)| s.0 >= last.1)
            {
                separators.push(s);
            }
        }
        *set = separators;
    }
    sets
}

impl Bindings {
    /// The clause around `pos` under the separators `through` holds: between the separators
    /// before and after it.
    pub(in crate::evidence::verify) fn clause(
        &self,
        len: usize,
        pos: usize,
        through: Through,
    ) -> (usize, usize) {
        let separators = &self.separators[through.set()];
        let i = separators.partition_point(|s| s.0 < pos);
        let from = i.checked_sub(1).map_or(0, |p| separators[p].1);
        let to = separators.get(i).map_or(len, |s| s.0);
        (from, to)
    }

    /// Whether `block[from..to]` holds a letter or a digit.
    pub(in crate::evidence::verify) fn has_words(block: &[char], from: usize, to: usize) -> bool {
        block[from.min(to)..to.min(block.len())]
            .iter()
            .any(|c| c.is_alphanumeric())
    }

    /// How figure `k` joins the next one.
    fn joins_next(&self, k: usize) -> Option<Group> {
        self.anchors[self.figure_anchor[k]].joins_next
    }

    /// A numbered-list marker or a leading percent opening a clause (`1.`, `(1)`, `1)`, `๑.`,
    /// `10% ...`): not one of the clause's figures.
    fn is_marker(&self, block: &[char], k: usize, clause_start: usize) -> bool {
        let f = self.figures[k];
        if Self::has_words(block, clause_start, f.start) {
            return false;
        }
        let after = block.get(f.end).copied();
        let before = block[clause_start..f.start]
            .iter()
            .rev()
            .find(|c| !c.is_whitespace())
            .copied();
        f.percent || matches!(after, Some('.' | ')')) || (before == Some('(') && after == Some(')'))
    }

    /// The two sides of the figure that starts at `start`, as code-point spans of the block. In
    /// its clause (the text between two separators), laid out "label figure" (words before the
    /// first figure, none after the last), the label side runs back to the previous figure; laid
    /// out "figure label", the figure side runs on to the next figure; with words on both sides
    /// of the clause's figures, it has both. A side with no words is `None`. A range, product or
    /// alternative joins its figures into one part. `None` when no figure starts there.
    pub(in crate::evidence::verify) fn reading(
        &self,
        block: &[char],
        start: usize,
        through: Through,
    ) -> Option<Reading> {
        let k = self
            .figures
            .binary_search_by_key(&start, |f| f.start)
            .ok()?;
        let figures = &self.figures;
        let fig = figures[k];
        let (clause_start, clause_end) = self.clause(block.len(), fig.start, through);
        let lo = figures.partition_point(|f| f.start < clause_start);
        let hi = figures.partition_point(|f| f.start < clause_end);
        let mut first = lo;
        if first < hi && first != k && self.is_marker(block, first, clause_start) {
            first += 1;
        }
        // The clause's figures, grouped by joiners.
        let mut groups: Vec<(usize, usize)> = Vec::new();
        for j in first..hi {
            match groups.last_mut() {
                Some(last) if j > first && self.joins_next(j - 1).is_some() => last.1 = j,
                _ => groups.push((j, j)),
            }
        }
        let g = groups.iter().position(|(a, b)| *a <= k && k <= *b)?;
        let (a, b) = groups[g];
        let lead = Self::has_words(block, clause_start, figures[groups[0].0].start);
        let last = groups[groups.len() - 1].1;
        let trail = Self::has_words(block, figures[last].reach, clause_end);
        let previous = g.checked_sub(1).map(|p| figures[groups[p].1].reach);
        let next = groups.get(g + 1).map(|n| figures[n.0].start);
        let label = (previous.unwrap_or(clause_start), figures[b].reach);
        let figure = (figures[a].start, next.unwrap_or(clause_end));
        let (label, figure) = match (lead, trail) {
            (true, false) | (false, false) => (Some(label), None),
            (false, true) => (None, Some(figure)),
            (true, true) => (Some(label), Some(figure)),
        };
        let worded = |span: (usize, usize)| {
            Self::has_words(block, span.0, figures[a].start)
                || Self::has_words(block, figures[b].reach, span.1)
        };
        Some(Reading {
            label: label.filter(|s| worded(*s)),
            figure: figure.filter(|s| worded(*s)),
            own: (figures[a].start, figures[b].reach),
            group: (a..b)
                .find_map(|j| self.joins_next(j))
                .unwrap_or(Group::Standalone),
        })
    }
}

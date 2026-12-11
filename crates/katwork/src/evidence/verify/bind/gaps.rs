//! Gaps and weak separators: where a clause ends between two figures, and which words each
//! figure's label side and figure side hold.
use super::{Bindings, Figure, Group, SIGN_PAIRS, find_words};
use crate::evidence::verify::subject;

/// Which weak separators (a comma, `and`, `และ`, a space between Thai words) the claim's own words
/// hold, as bit sets for the words before its figure (`label`) and after it (`post`): a side runs
/// past such a separator only then (`selling and administrative expenses 1,250`); otherwise it
/// ends there.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::evidence::verify) struct Through {
    label: u8,
    post: u8,
}

const COMMA: u8 = 1;
const AND: u8 = 2;
const AND_THAI: u8 = 4;
const THAI_SPACE: u8 = 8;
const ALL: u8 = 15;
/// The set a source's own clause reading uses (dates, the source's other labels): every weak
/// separator ends a clause only between two figures.
pub(super) const THROUGH_ALL: Through = Through {
    label: ALL,
    post: ALL,
};

/// The weak separators in `text`. `lead`: the text starts right after a figure, so a space
/// before its first Thai word counts too.
fn kinds(text: &str, lead: bool) -> u8 {
    let lower = text.to_lowercase();
    let chars: Vec<char> = lower.chars().collect();
    let word = |c: Option<&char>| c.is_none_or(|c| !c.is_alphanumeric());
    let and = chars.windows(3).enumerate().any(|(i, w)| {
        w == ['a', 'n', 'd']
            && word(i.checked_sub(1).and_then(|p| chars.get(p)))
            && word(chars.get(i + 3))
    });
    let thai_space = chars.iter().enumerate().any(|(i, c)| {
        c.is_whitespace()
            && chars.get(i + 1).is_some_and(|n| subject::is_thai(*n))
            && match chars[..i].iter().rev().find(|c| !c.is_whitespace()) {
                Some(p) => subject::is_thai(*p),
                None => lead,
            }
    });
    let held = |yes: bool, kind: u8| if yes { kind } else { 0 };
    held(lower.contains(','), COMMA)
        | held(and, AND)
        | held(lower.contains("และ"), AND_THAI)
        | held(thai_space, THAI_SPACE)
}

impl Through {
    /// The weak separators in the claim's text before its figure and in its text after it.
    pub fn of(before: &str, after: &str) -> Through {
        Through {
            label: kinds(before, false),
            post: kinds(after, true),
        }
    }

    /// Whether the claim's words before its figure hold a weak separator.
    pub fn label(self) -> bool {
        self.label != 0
    }

    /// Whether the claim's words after its figure hold a weak separator.
    pub fn post(self) -> bool {
        self.post != 0
    }
}

/// Separators that end a figure's clause only right after a figure (spaces between): an opening
/// bracket, a spaced dash, ส่วน. Before a figure they label it (`revenue: 1,250`).
const AFTER_FIGURE: &[&str] = &["(", "[", "- ", "– ", "ส่วน"];

type Span = (usize, usize);

/// The two sides of a figure as the layout reads them (see [`Bindings::reading`]), uncut.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Reading {
    pub label: Option<(usize, usize)>,
    pub figure: Option<(usize, usize)>,
    pub own: (usize, usize),
    /// How a joiner groups the figure with another (`Standalone` when none does).
    pub group: Group,
    /// The gap before the figure when the layout leaves it to the previous figure as well.
    pub label_disputed: Option<(usize, usize)>,
    /// The gap after the figure when the layout leaves it to the next figure as well.
    pub figure_disputed: Option<(usize, usize)>,
    /// Laid out "figure label": no words before the clause's first figure, words after its last.
    pub value_first: bool,
}

/// The clause separators of a block for each of the sixteen sets of weak separators a claim's
/// own words hold: strong ones always, weak ones (a comma, and, และ, a space between Thai words)
/// only between two figures, and (kinds the claim does not hold) wherever they stand, so
/// `property, plant and equipment` and `ค่าใช้จ่ายในการขายและบริหาร` stay one label for a claim
/// that holds them.
pub(super) fn separator_sets(
    block: &[char],
    covered: &[bool],
    lower: &[char],
    mut strong: Vec<(usize, usize)>,
    figures: &[Figure],
    links: &[Option<Group>],
) -> [Vec<(usize, usize)>; 16] {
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
    // A space between two Thai words (the Thai run of a clause has no other word break).
    let mut i = 0;
    while i < len {
        if block[i].is_whitespace() && !covered[i] {
            let end = (i..len).find(|j| !block[*j].is_whitespace()).unwrap_or(len);
            if i > 0
                && subject::is_thai(block[i - 1])
                && block.get(end).is_some_and(|c| subject::is_thai(*c))
                && !covered[i - 1]
                && !covered[end]
            {
                weak.push((i, end, THAI_SPACE));
            }
            i = end;
        } else {
            i += 1;
        }
    }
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
            weak.push((f.reach, at, THAI_SPACE));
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
    let mut sets: [Vec<(usize, usize)>; 16] = Default::default();
    for (mask, set) in sets.iter_mut().enumerate() {
        let mut kept = strong.clone();
        kept.extend(after.iter().copied());
        kept.extend(
            weak.iter()
                .zip(&weak_ok)
                .filter(|((_, _, kind), ok)| **ok || mask as u8 & kind == 0)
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

/// Words that join two label (or post) runs of one gap into a joint label: `revenue and cost`.
const COORDINATORS: &[&str] = &["and", "or", "&", "/", "และ", "หรือ"];

/// The last run of letters and digits in `text`, and the first one.
fn edge_words(text: &str) -> (&str, &str) {
    // Thai tone marks are not alphanumeric, but they belong to the word.
    let word = |c: char| !(c.is_alphanumeric() || subject::is_thai(c));
    let mut words = text.split(word).filter(|w| !w.is_empty());
    let first = words.next().unwrap_or_default();
    (words.next_back().unwrap_or(first), first)
}

/// Whether the words beside a coordinator name the two signs of one line (`profit or loss`).
fn sign_pair(left: &str, right: &str) -> bool {
    let (left, _) = edge_words(left);
    let (_, right) = edge_words(right);
    SIGN_PAIRS.iter().any(|(a, b)| {
        (left.contains(a) && right.contains(b)) || (left.contains(b) && right.contains(a))
    })
}

/// Whether the words at `a` and `b` (offsets from `from`) both start with a capital, or both do
/// not: the items of one comma list are written alike (`Laos, Peru and Chad`), a leading phrase
/// is not (`In Thailand, revenue and cost`).
fn same_case(block: &[char], from: usize, a: usize, b: usize) -> bool {
    let capital = |at: usize| {
        block[from + at..]
            .iter()
            .find(|c| c.is_alphabetic())
            .is_some_and(|c| c.is_uppercase())
    };
    capital(a) == capital(b)
}

/// The joint run in the gap `(from, to)` of `block`: a coordinator with words on both sides that is
/// no sign pair (`profit or loss` names the two signs of one line and is classified first; only
/// the two words beside the coordinator count), as the start of the word before it and the end of
/// the word after it. The coordinator nearest the figure is taken (`last`: the gap lies before
/// the figure), else the first. In a gap before the figure, a comma list the coordinator closes
/// is joint whole: `A, B and C revenue` starts at `A`.
pub(super) fn joint(
    block: &[char],
    lower: &[char],
    (from, to): (usize, usize),
    last: bool,
) -> Option<(usize, usize)> {
    let (from, to) = (from.min(to), to.min(block.len()));
    let slice = &lower[from..to];
    let mut found = find_words(slice, &vec![false; slice.len()], COORDINATORS);
    found.sort_unstable();
    let words = |a: usize, b: usize| Bindings::has_words(block, from + a, from + b);
    let text = |a: usize, b: usize| slice[a..b].iter().collect::<String>();
    let ok = |(s, e): &(usize, usize)| {
        words(0, *s) && words(*e, slice.len()) && !sign_pair(&text(0, *s), &text(*e, slice.len()))
    };
    let (s, e) = if last {
        found.into_iter().rev().find(ok)?
    } else {
        found.into_iter().find(ok)?
    };
    let word = |c: &char| c.is_alphanumeric() || subject::is_thai(*c);
    let mut left = slice[..s].iter().rposition(word).map_or(0, |end| {
        slice[..=end]
            .iter()
            .rposition(|c| !word(c))
            .map_or(0, |p| p + 1)
    });
    // The items before a comma: each runs back to the comma before it.
    if last {
        while let Some(comma) = slice[..left].iter().rposition(|c| !c.is_whitespace()) {
            let item = slice[..comma]
                .iter()
                .rposition(|c| *c == ',')
                .map_or(0, |p| p + 1);
            if slice[comma] != ',' || !words(item, comma) || !same_case(block, from, item, left) {
                break;
            }
            left = item
                + slice[item..]
                    .iter()
                    .position(|c| !c.is_whitespace())
                    .unwrap_or(0);
        }
    }
    let right = slice[e..].iter().position(word).map_or(slice.len(), |at| {
        let start = e + at;
        slice[start..]
            .iter()
            .position(|c| !word(c))
            .map_or(slice.len(), |n| start + n)
    });
    Some((from + left, from + right))
}

impl Bindings {
    /// The clause around `pos` under the weak separators `mask` holds: between the separators
    /// before and after it.
    fn clause(&self, len: usize, pos: usize, mask: u8) -> (usize, usize) {
        let separators = &self.separators[usize::from(mask)];
        let i = separators.partition_point(|s| s.0 < pos);
        let from = i.checked_sub(1).map_or(0, |p| separators[p].1);
        let to = separators.get(i).map_or(len, |s| s.0);
        (from, to)
    }

    /// Whether `block[from..to]` holds a letter or a digit.
    pub(super) fn has_words(block: &[char], from: usize, to: usize) -> bool {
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

    /// The two sides of the figure that starts at `start`, as code-point spans of the block, read
    /// under the weak separators `through` holds (its label set for the label side, its post set
    /// for the figure side). In its clause (the text between two separators), laid out "label
    /// figure" (words before the first figure, none after the last), the label side runs back to
    /// the previous figure; laid out "figure label", the figure side runs on to the next figure;
    /// with words on both sides of the clause's figures, both layouts fit, and a gap between two
    /// figures (no separator in it) belongs to neither side: it is disputed. A side with no words
    /// is `None`. A range, product or alternative joins its figures into one part. `None` when no
    /// figure starts there.
    pub(super) fn reading(
        &self,
        block: &[char],
        start: usize,
        through: Through,
    ) -> Option<Reading> {
        let mut read = self.read_under(block, start, through.label)?;
        if through.post != through.label {
            let post = self.read_under(block, start, through.post)?;
            (read.figure, read.figure_disputed) = (post.figure, post.figure_disputed);
        }
        Some(read)
    }

    fn read_under(&self, block: &[char], start: usize, mask: u8) -> Option<Reading> {
        let k = self
            .figures
            .binary_search_by_key(&start, |f| f.start)
            .ok()?;
        let figures = &self.figures;
        let fig = figures[k];
        let (clause_start, clause_end) = self.clause(block.len(), fig.start, mask);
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
        let own = (figures[a].start, figures[b].reach);
        let label = (previous.unwrap_or(clause_start), own.1);
        let figure = (own.0, next.unwrap_or(clause_end));
        // A gap shared with a neighbour is the layout's to settle; where both layouts fit, it
        // is settled for neither.
        // A year opening a period (`in 2024 the plant made 350 units`) leaves its following
        // words to the next figure.
        let year = g.checked_sub(1).is_some_and(|p| figures[groups[p].1].year);
        let label_gap = previous.map(|p| (p, own.0)).filter(|_| !year);
        let figure_gap = next.map(|n| (own.1, n));
        let (label, figure, label_disputed, figure_disputed) = match (lead, trail) {
            (true, false) => (Some(label), None, None, figure_gap),
            (false, false) => (Some(label), None, None, None),
            (false, true) => (None, Some(figure), label_gap, None),
            (true, true) => (
                (previous.is_none() || year).then_some(label),
                next.is_none().then_some(figure),
                label_gap,
                figure_gap,
            ),
        };
        let worded = |span: (usize, usize)| {
            Self::has_words(block, span.0, own.0) || Self::has_words(block, own.1, span.1)
        };
        Some(Reading {
            label: label.filter(|s| worded(*s)),
            figure: figure.filter(|s| worded(*s)),
            own,
            group: (a..b)
                .find_map(|j| self.joins_next(j))
                .unwrap_or(Group::Standalone),
            label_disputed: label_disputed.filter(|s| Self::has_words(block, s.0, s.1)),
            figure_disputed: figure_disputed.filter(|s| Self::has_words(block, s.0, s.1)),
            value_first: !lead && trail,
        })
    }

    /// A date's label side (back to its clause's start) and date side (on to its clause's end)
    /// under the weak separators `through` holds, each `None` when it holds no words.
    pub(super) fn date_reading(
        &self,
        block: &[char],
        (pos, end): (usize, usize),
        through: Through,
    ) -> (Option<Span>, Option<Span>) {
        let (from, _) = self.clause(block.len(), pos, through.label);
        let (_, to) = self.clause(block.len(), pos, through.post);
        (
            Self::has_words(block, from, pos).then_some((from, end)),
            Self::has_words(block, end, to).then_some((pos, to)),
        )
    }
}

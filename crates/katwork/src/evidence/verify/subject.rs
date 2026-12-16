//! What a figure or a date is about: the claim's subject words and periods, the source text
//! they are looked up in, and the subject rule a number or date check must meet before it can
//! be `Supported` (ADR-0007: a right number with a wrong entity or period is not support).
use std::collections::{BTreeSet, HashSet};

use katwork_thai::{
    Ctx, DateValue, Found, Number, NumberRole, PeriodCmp, TooLong, compare_periods, find_dates,
    find_numbers, match_key, normalize_th,
};
use serde_json::{Value, json};

use super::bind::scope::{self, Scope, Unread};
use super::bind::{points, readings};
use super::{CheckVerdict, ResolvedRef, qualifier};
use crate::evidence::instruction::instruction_like;

/// Words dropped from a claim's subject, compared whole after `normalize_th`.
pub const STOP_WORDS: &[&str] = &[
    "a",
    "an",
    "the",
    "of",
    "in",
    "on",
    "at",
    "for",
    "to",
    "and",
    "or",
    "is",
    "are",
    "was",
    "were",
    "be",
    "by",
    "with",
    "as",
    "its",
    "their",
    "ของ",
    "ที่",
    "และ",
    "หรือ",
    "ใน",
    "เป็น",
    "คือ",
    "ได้",
    "มี",
    "จาก",
    "โดย",
    "กับ",
    "แก่",
    "แห่ง",
    "ซึ่ง",
    "นั้น",
    "นี้",
    "ว่า",
    "จำนวน",
];

/// An operation's own words, dropped from a derived claim's subject: the operands' sources do
/// not state the total or the change the claim computes.
pub const OP_WORDS: &[&str] = &[
    "รวม",
    "ทั้งหมด",
    "total",
    "sum",
    "ผลต่าง",
    "difference",
    "สัดส่วน",
    "ร้อยละ",
    "share",
    "percent",
    "เพิ่มขึ้น",
    "ลดลง",
    "increase",
    "decrease",
    "change",
    "increased",
    "rose",
    "grew",
    "decreased",
    "fell",
    "declined",
    "ratio",
    "อัตราส่วน",
];

/// The unit words `find_numbers` reads as a figure's unit but leaves outside its span, longest
/// first, with the sides of the figure they are read on: `(word, after, before)`. A claim's
/// `1,250 ล้านบาท` is cut out whole, so `บาท` is not a subject word.
pub const UNIT_WORDS: &[(&str, bool, bool)] = &[
    ("เปอร์เซ็นต์", true, false),
    ("เปอร์เซนต์", true, false),
    ("บาทถ้วน", true, false),
    ("per cent", true, false),
    ("percent", true, false),
    ("ร้อยละ", false, true),
    ("baht", true, false),
    ("บาท", true, false),
    ("THB", true, true),
    ("USD", true, true),
];

/// Nouns that name one of several parallel things, so a letter after one is that thing's
/// identifier (`Entity A`, `Plan b`). A lowercase letter is an identifier only after one of these
/// written with an initial capital; an uppercase letter always is.
const SLOT_NOUNS: &[&str] = &[
    "entity",
    "plan",
    "segment",
    "division",
    "region",
    "unit",
    "group",
    "company",
    "subsidiary",
    "plant",
    "branch",
    "department",
    "class",
    "series",
    "phase",
    "option",
    "site",
    "store",
    "fund",
    "tranche",
    "category",
    "type",
    "project",
    "scenario",
    "product",
    "program",
    "programme",
    "stage",
    "tier",
    "zone",
];

/// Thai words that may stand before a claim's run as a whole run of their own in the source
/// (`บริษัทมีรายได้`): the source run starts with one and the claim's run starts right after it.
/// Words that begin common words (`ที่ดิน`, `ในการ`, `ได้แก่`, `เป็นต้น`) and coordinators are not
/// here.
pub(super) const THAI_PREFIXES: &[&str] = &["บริษัทมี", "มี", "ของ", "จาก", "สำหรับ", "โดย", "ซึ่ง", "ไม่"];

/// A claim's Thai run needs at least this many code points to be anchored to a source run;
/// shorter ones keep the whole-word rule.
const ANCHORED_MIN: usize = 4;

/// Where a claim's Thai run must end in a source run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RunEnd {
    /// Where the source run ends: a figure's subject is the whole word (`รายได้` is not `รายได้สุทธิ`).
    AtRunEnd,
    /// Anywhere: a date's subject may be the start of a longer word.
    Inside,
}

/// The confidence a figure or a date needs on each side (the crate's clean-paragraph rule).
pub(super) const MIN_CONF: f32 = 0.8;

/// One subject word, as `normalize_th` writes it. `alone` is true when whitespace, punctuation,
/// a cut figure or the text's end lies on both sides of it in the claim.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Term {
    pub text: String,
    pub alone: bool,
    /// Where the word starts in the text it was read from, in code points.
    pub at: usize,
    /// Where the word ends in the text it was read from, in code points.
    pub end: usize,
    /// The word was written in capitals, two letters or more (`ON`, `UK`).
    pub caps: bool,
    /// For a small `a` kept as a word, the words on each side of it: it is found where the
    /// source holds the same three words, or a capital `A` standing alone.
    pub around: Option<(String, String)>,
    /// For a slot noun and its letter read as one word (`entity a`), the two as written.
    parts: Vec<String>,
    /// Only spaces and brackets, with at least one bracket, stand between this word and the one
    /// before it, and the two are a sign pair or follow one (`กำไร (ขาดทุน) สุทธิ`): a source reads
    /// such words as one run too.
    bridged: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Subject {
    pub words: Vec<Term>,
    pub periods: Vec<Found<DateValue>>,
    /// The entity words the claim text names (capitalised, no period code or month; a word in
    /// capitals only from four letters).
    names: BTreeSet<String>,
    /// The same with the short acronyms too (`THB`, `UK`).
    acronyms: BTreeSet<String>,
    /// Stop words the claim writes in capitals (`ON`, `IN`): names, not function words.
    caps_stops: BTreeSet<String>,
}

impl Subject {
    fn owns(&self, name: &String) -> bool {
        self.words.iter().any(|t| &t.text == name)
    }

    /// Whether the claim names part of the entity of a figure whose label and post are `texts`,
    /// or none: the figure holds an entity word that is no word of the claim, a listed place
    /// included, and the claim names no entity or one of theirs (`Guinea` against `Papua New
    /// Guinea`; `revenue` against `Europe revenue`).
    pub(super) fn partial(&self, texts: &[String], ctx: &Ctx) -> bool {
        let theirs = readings::entity_words(texts.iter().map(String::as_str), 2, ctx);
        let extra = theirs
            .iter()
            .filter(|n| !self.owns(n) && !self.acronyms.contains(*n) && !is_unit(n, ctx));
        (self.names.is_empty() || !self.names.is_disjoint(&theirs)) && extra.count() > 0
    }

    /// Who the figure with label and post `texts` is about: the places they name that the claim
    /// does not, `None` when a capitalised word of theirs that is not the claim's is no place.
    pub(super) fn identity(&self, texts: &[String]) -> Option<BTreeSet<String>> {
        let names = readings::capitalised(texts.iter().cloned());
        readings::places(names.into_iter().filter(|n| !self.owns(n)).collect())
    }

    /// `None` when every word and mark of `scope` is read against this claim; else the detail of
    /// the first that is not. A word is read when it is a claim word (whole surface, case
    /// folded), the other word of a sign pair the claim names, or, with `order` (the operands of
    /// a change), a word that orders the operands. A Thai cluster is read when it is an exact
    /// concatenation of read pieces.
    pub(super) fn unread(&self, scope: &Scope, order: bool) -> Option<Value> {
        let held = |u: Unread| Some(json!({"reason": "unread", "unread": u.detail()}));
        if let Some(u) = &scope.unread {
            return held(u.clone());
        }
        let claims = |word: &str| self.words.iter().any(|t| t.text == word);
        let claim_thai: Vec<&str> = self
            .words
            .iter()
            .map(|t| t.text.as_str())
            .filter(|t| t.chars().any(is_thai))
            .collect();
        let mut extra: Vec<Vec<char>> = Vec::new();
        for (a, b) in super::bind::SIGN_PAIRS {
            for (word, other) in [(a, b), (b, a)] {
                if word.chars().any(is_thai) && claim_thai.iter().any(|t| t.contains(other)) {
                    extra.push(word.chars().collect());
                }
            }
        }
        if order {
            extra.extend(
                ORDER_WORDS
                    .iter()
                    .filter(|w| w.chars().any(is_thai))
                    .map(|w| w.chars().collect()),
            );
        }
        let claim_runs: Vec<Vec<char>> = claim_thai.iter().map(|t| t.chars().collect()).collect();
        let mut at = 0;
        while at < scope.words.len() {
            let w = &scope.words[at];
            if w.thai {
                let mut end = at + 1;
                while scope.words.get(end).is_some_and(|n| n.joins) {
                    end += 1;
                }
                let (mut cluster, mut starts) = (Vec::new(), Vec::new());
                for run in &scope.words[at..end] {
                    starts.extend((0..run.text.chars().count()).map(|i| i == 0));
                    cluster.extend(run.text.chars());
                }
                if !scope::thai_reads(&cluster, &starts, &claim_runs, &extra) {
                    let text: String = cluster.iter().collect();
                    return held(Unread::Word(text));
                }
                at = end;
                continue;
            }
            let pair = super::bind::SIGN_PAIRS
                .iter()
                .any(|(a, b)| (w.text == *a && claims(b)) || (w.text == *b && claims(a)));
            let read = claims(&w.text)
                || (w.caps && self.caps_stops.contains(&w.text))
                || pair
                || (order && ORDER_WORDS.contains(&w.text.as_str()));
            if !read {
                return held(Unread::Word(w.text.clone()));
            }
            at += 1;
        }
        None
    }

    /// What an operand's texts (its owned label and headers) are about beyond the claim: its
    /// entity words that are no word of the claim, and, when `scope` (a change compares the same
    /// thing at two times), every other word of theirs but the words that order the operands,
    /// whatever its case or script, once periods, figures, units and stop words are cut. `None`
    /// when the text is too long to read.
    pub(super) fn others(
        &self,
        texts: &[String],
        scope: bool,
        ctx: &Ctx,
    ) -> Option<BTreeSet<String>> {
        let mut rest = BTreeSet::new();
        for t in texts {
            let t = without_figures(t, ctx)?;
            rest.extend(readings::entity_words(std::iter::once(t.as_str()), 2, ctx));
            if scope {
                rest.extend(terms(&t, ctx).ok()?.words.into_iter().map(|w| w.text));
            }
        }
        rest.retain(|n| {
            !self.owns(n) && !is_unit(n, ctx) && !(scope && ORDER_WORDS.contains(&n.as_str()))
        });
        Some(rest)
    }
}

/// Words that tell the two operands of a change apart: the earlier and the later reading of one
/// thing. Any other word that differs between them names another scope.
const ORDER_WORDS: &[&str] = &[
    "now",
    "base",
    "current",
    "previous",
    "prior",
    "before",
    "after",
    "new",
    "old",
    "latest",
    "earlier",
    "later",
    "initial",
    "final",
    "opening",
    "closing",
    "start",
    "end",
    "beginning",
    "present",
    "past",
    "baseline",
    "ปัจจุบัน",
    "ก่อน",
    "หลัง",
    "เดิม",
    "ใหม่",
];

/// Whether the scanner reads `word` as a unit or a currency (`THB`) or a points word (`pts`).
fn is_unit(word: &str, ctx: &Ctx) -> bool {
    let chars: Vec<char> = word.chars().collect();
    points::suffix(&chars, 0).is_some_and(|(_, end)| end == chars.len())
        || find_numbers(&format!("1 {word}"), ctx)
            .is_ok_and(|f| f.iter().any(|n| n.value.unit.is_some()))
}

/// `text` with every figure and the points word after it blanked, `None` when it is too long.
fn without_figures(text: &str, ctx: &Ctx) -> Option<String> {
    let mut chars: Vec<char> = text.chars().collect();
    for n in find_numbers(text, ctx).ok()? {
        let end = points::suffix(&chars, n.end as usize).map_or(n.end as usize, |(_, end)| end);
        for c in chars.iter_mut().take(end).skip(n.start as usize) {
            *c = ' ';
        }
    }
    Some(chars.into_iter().collect())
}

/// The subject of a claim text: every date `find_dates` finds is cut out and goes to `periods`;
/// every `Quantity` is cut out with the unit words beside it; the rest is split into runs of
/// Thai and of other letters and digits, and the stop words are dropped. Nothing else is dropped:
/// "B" of "Entity B" and "ข" of "ฝ่าย ข" stay.
pub fn terms(claim_text: &str, ctx: &Ctx) -> Result<Subject, TooLong> {
    let periods = find_dates(claim_text, ctx)?;
    let numbers = find_numbers(claim_text, ctx)?;
    let chars: Vec<char> = claim_text.chars().collect();
    let mut cut = vec![false; chars.len()];
    let mut mark = |start: usize, end: usize| {
        for c in cut.iter_mut().take(end.min(chars.len())).skip(start) {
            *c = true;
        }
    };
    for d in &periods {
        mark(d.start as usize, d.end as usize);
    }
    for n in numbers
        .iter()
        .filter(|n| n.value.role == NumberRole::Quantity)
    {
        let (start, end) = if n.value.unit.is_some() {
            with_unit_words(&chars, n.start as usize, n.end as usize)
        } else {
            (n.start as usize, n.end as usize)
        };
        mark(start, end);
    }
    let rest: String = chars
        .iter()
        .zip(&cut)
        .map(|(c, cut)| if *cut { ' ' } else { *c })
        .collect();
    let all = runs(&rest);
    let caps_stops = all
        .iter()
        .filter(|t| t.caps && STOP_WORDS.contains(&t.text.as_str()))
        .map(|t| t.text.clone())
        .collect();
    // A lowercase `a` between two words may be an entity letter typed small ("plan a budget"):
    // it stays; anywhere else it is the article.
    let between = |i: usize| i > 0 && i + 1 < all.len();
    let words = all
        .iter()
        .enumerate()
        .filter(|(i, t)| !STOP_WORDS.contains(&t.text.as_str()) || (t.text == "a" && between(*i)))
        .map(|(i, t)| {
            let mut t = t.clone();
            if t.text == "a" {
                t.around = Some((all[i - 1].text.clone(), all[i + 1].text.clone()));
            }
            t
        })
        .collect();
    // The words the scanner reads as a unit or currency (`THB`) name no entity.
    let acronyms = readings::entity_words(std::iter::once(claim_text), 2, ctx);
    let names = acronyms
        .iter()
        .filter(|w| !is_unit(w, ctx))
        .cloned()
        .collect();
    Ok(Subject {
        words,
        periods,
        names,
        acronyms,
        caps_stops,
    })
}

/// The words of `text` (see [`terms`]) run together: what two spans are compared on, whatever
/// separates the words and whatever dates, figures and stop words stand between them.
pub(super) fn word_key(text: &str, ctx: &Ctx) -> String {
    // A figure at the end cuts a unit word before it, as the claim's own words were cut.
    terms(&format!("{text} 1"), ctx).map_or_else(
        |_| String::new(),
        |s| s.words.iter().map(|w| w.text.as_str()).collect(),
    )
}

/// Whether the first of `words` (if any) starts the first word of `text`, once its quantities
/// and dates are cut and its stop words dropped: a claim's words after a figure start right
/// after it. A text with no word holds none.
pub(super) fn starts_at(words: &[Term], text: &str, ctx: &Ctx) -> bool {
    let Some(first) = words.first() else {
        return true;
    };
    let Ok(read) = terms(text, ctx) else {
        return false;
    };
    read.words
        .first()
        .is_some_and(|w| w.text.starts_with(&first.text))
}

/// `start..end` widened over one unit word right after it (or, failing that, right before it),
/// across whitespace.
pub(super) fn with_unit_words(chars: &[char], start: usize, end: usize) -> (usize, usize) {
    let after = end
        + chars[end..]
            .iter()
            .take_while(|c| c.is_whitespace())
            .count();
    for (word, is_after, _) in UNIT_WORDS {
        let word: Vec<char> = word.chars().collect();
        if *is_after && word_at(chars, after, &word) {
            return (start, after + word.len());
        }
    }
    let before = start
        - chars[..start]
            .iter()
            .rev()
            .take_while(|c| c.is_whitespace())
            .count();
    for (word, _, is_before) in UNIT_WORDS {
        let word: Vec<char> = word.chars().collect();
        if *is_before && before >= word.len() && word_at(chars, before - word.len(), &word) {
            return (before - word.len(), end);
        }
    }
    (start, end)
}

/// `word` sits at `at` in `chars` (ASCII case ignored); a Latin word must not run on into a
/// letter or a digit on either side.
fn word_at(chars: &[char], at: usize, word: &[char]) -> bool {
    let Some(here) = chars.get(at..at + word.len()) else {
        return false;
    };
    if !here
        .iter()
        .zip(word)
        .all(|(a, b)| a.eq_ignore_ascii_case(b))
    {
        return false;
    }
    let latin = word.first().is_some_and(char::is_ascii_alphabetic);
    let runs_on = |c: Option<&char>| c.is_some_and(|c| c.is_alphanumeric() && !is_thai(*c));
    !latin || !(runs_on(chars.get(at + word.len())) || at > 0 && runs_on(chars.get(at - 1)))
}

/// A Thai letter, vowel or mark (Thai digits are ASCII after `normalize_th`; `฿` is a sign).
pub(super) fn is_thai(c: char) -> bool {
    ('\u{0E01}'..='\u{0E4E}').contains(&c) && c != '\u{0E3F}'
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Class {
    Thai,
    Word,
    Gap,
}

fn class(c: char) -> Class {
    if is_thai(c) {
        Class::Thai
    } else if c.is_alphanumeric() {
        Class::Word
    } else {
        Class::Gap
    }
}

/// How one run of `runs` was written, for pairing a slot noun with its letter.
struct Shape {
    /// The run's end in the normalized chars.
    end: usize,
    /// It starts with a capital.
    capital: bool,
    /// It is a single capital letter.
    upper_letter: bool,
    /// Every char as written is ASCII.
    ascii: bool,
}

/// `chars` with each hyphen between two letters made a letter, so it joins one word on both
/// sides (`cost-center`).
fn join_hyphens(chars: &[char]) -> Vec<Class> {
    (0..chars.len())
        .map(|i| {
            let letter = |at: Option<usize>| {
                at.and_then(|at| chars.get(at))
                    .is_some_and(|c| c.is_alphabetic() && !is_thai(*c))
            };
            // `profit-or-loss` is a pair of words, not one.
            let coordinator = |from: usize, to: usize| {
                let word: String = chars[from.min(to)..to]
                    .iter()
                    .collect::<String>()
                    .to_lowercase();
                super::bind::COORDINATORS.contains(&word.as_str())
            };
            let before = chars[..i]
                .iter()
                .rposition(|c| !c.is_alphabetic())
                .map_or(0, |p| p + 1);
            let after = (i + 1..chars.len())
                .find(|j| !chars[*j].is_alphabetic())
                .unwrap_or(chars.len());
            // An apostrophe between two letters belongs to the word (`acme's`).
            let apostrophe = matches!(chars[i], '\'' | '\u{2019}')
                && letter(i.checked_sub(1))
                && letter(Some(i + 1));
            if apostrophe
                || (chars[i] == '-'
                    && letter(i.checked_sub(1))
                    && letter(Some(i + 1))
                    && !coordinator(before, i)
                    && !coordinator(i + 1, after))
            {
                Class::Word
            } else {
                class(chars[i])
            }
        })
        .collect()
}

/// `normalize_th(text)` split into runs of Thai and of other letters and digits (a hyphen
/// between two letters is part of a run); a Thai run is `alone` when a gap or an end lies on
/// both sides of it. A capital `A` standing alone stays `A` (an entity letter, as in "Entity A"),
/// so the article `a` can be a stop word. A slot noun and the letter right after it are one run
/// (`entity a`), see [`SLOT_NOUNS`].
pub(super) fn runs(text: &str) -> Vec<Term> {
    let normalized = normalize_th(text);
    let original: Vec<char> = text.chars().collect();
    let chars: Vec<char> = normalized.text.chars().collect();
    let classes = join_hyphens(&chars);
    // How each run was written: its text and whether it starts with a capital.
    let written = |start: usize, end: usize| -> Vec<char> {
        let range = normalized.source_range(start, end);
        original
            .get(range.start as usize..range.end as usize)
            .unwrap_or_default()
            .to_vec()
    };
    let mut out: Vec<Term> = Vec::new();
    let mut shape: Vec<Shape> = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let kind = classes[i];
        let start = i;
        while i < chars.len() && classes[i] == kind {
            i += 1;
        }
        if kind == Class::Gap {
            continue;
        }
        let gap = |at: Option<&char>| at.is_none_or(|c| class(*c) == Class::Gap);
        let alone = gap(start.checked_sub(1).and_then(|p| chars.get(p))) && gap(chars.get(i));
        let mut text: String = chars[start..i].iter().collect();
        let range = normalized.source_range(start, i);
        let (at, end) = (range.start as usize, range.end as usize);
        let how = written(start, i);
        let letters = how.iter().filter(|c| c.is_alphabetic()).count();
        let caps = letters >= 2
            && how
                .iter()
                .filter(|c| c.is_alphabetic())
                .all(|c| c.is_uppercase());
        let capital = how.first().is_some_and(|c| c.is_uppercase());
        let upper_letter = how.len() == 1 && capital;
        // A letter written in another script or width (`Ａ`) is not the identifier it folds to.
        let ascii = how.iter().all(char::is_ascii);
        if text == "a" && upper_letter {
            text = "A".into();
        }
        let between = &chars[shape.last().map_or(start, |p| p.end)..start];
        let pair = |a: &str, b: &str| {
            let (a, b) = (match_key(a).text, match_key(b).text);
            super::bind::is_sign_pair(&a, &b, |text, word| text == word)
        };
        // Only a sign pair written with brackets bridges (`กำไร (ขาดทุน) สุทธิ`): the word after
        // the pair's second word joins it too.
        let bridged = !shape.is_empty()
            && between.iter().any(|c| matches!(c, '(' | ')' | '[' | ']'))
            && between
                .iter()
                .all(|c| c.is_whitespace() || matches!(c, '(' | ')' | '[' | ']'))
            && match out.as_slice() {
                [.., first, last] if last.bridged && pair(&first.text, &last.text) => true,
                [.., last] => pair(&last.text, &text),
                [] => false,
            };
        shape.push(Shape {
            end: i,
            capital,
            upper_letter,
            ascii,
        });
        out.push(Term {
            text,
            alone,
            at,
            end,
            caps,
            around: None,
            parts: Vec::new(),
            bridged,
        });
    }
    // A slot noun and its letter, with nothing but spaces between, are one word.
    let mut merged: Vec<Term> = Vec::with_capacity(out.len());
    let mut at = 0;
    while at < out.len() {
        let letter = out.get(at + 1).filter(|next| {
            let end = shape[at].end;
            let single = next.text.chars().count() == 1
                && next.text.chars().all(|c| c.is_ascii_alphabetic());
            let next_start = chars[end..]
                .iter()
                .position(|c| class(*c) != Class::Gap)
                .map(|n| end + n);
            single
                && next_start.is_some_and(|n| chars[end..n].iter().all(|c| c.is_whitespace()))
                && shape[at].ascii
                && shape[at + 1].ascii
                && (shape[at + 1].upper_letter || shape[at].capital)
        });
        if SLOT_NOUNS.contains(&out[at].text.as_str())
            && let Some(letter) = letter
        {
            let mut term = out[at].clone();
            term.end = letter.end;
            term.parts = vec![term.text.clone(), letter.text.clone()];
            term.text = format!("{} {}", term.text, letter.text.to_lowercase());
            term.alone = false;
            merged.push(term);
            at += 2;
        } else {
            merged.push(out[at].clone());
            at += 1;
        }
    }
    merged
}

/// The texts of a ref a subject is looked up in, each with whether a date in it may contradict
/// a claim: the quote and the cell's row and column headers may; the header unit, the sheet name
/// and the unit context may only agree. A cell fact that `instruction_like` flags is left out.
pub(super) fn fields<'a>(r: &'a ResolvedRef) -> Vec<(&'a str, bool)> {
    let ResolvedRef::Ok {
        exact,
        unit_context,
        cell,
        sheet,
        ..
    } = r
    else {
        return vec![];
    };
    let mut out = vec![(exact.as_str(), true)];
    let mut push = |text: &'a Option<String>, strong: bool| {
        if let Some(text) = text.as_deref().filter(|t| instruction_like(t).is_none()) {
            out.push((text, strong));
        }
    };
    if let Some(cell) = cell {
        push(&cell.row_header, true);
        push(&cell.col_header, true);
        push(&cell.header_unit, false);
    }
    push(sheet, false);
    push(unit_context, false);
    out
}

/// The cited quote, plus for a cell its row and column headers, its header unit, its sheet
/// name and the unit context, each left out when `instruction_like` flags it; joined by ` | `,
/// which no word or figure reads across.
pub fn source_text(r: &ResolvedRef) -> String {
    fields(r)
        .iter()
        .map(|(text, _)| *text)
        .collect::<Vec<_>>()
        .join(" | ")
}

/// A text's figures and dates, already found.
pub(super) type Scanned<'a> = (&'a [Found<Number>], &'a [Found<DateValue>]);

/// A source as the subject rule reads it: its words with its quantities cut out, and its dates.
#[derive(Clone, Default)]
pub(super) struct Source {
    latin: HashSet<String>,
    /// Each small `a` between two words, with them (`approved a budget`).
    a_between: HashSet<(String, String)>,
    thai: HashSet<String>,
    /// Each Thai run of the source as its match key, with its quantities and dates cut out.
    thai_runs: Vec<String>,
    key: String,
    /// Each date with whether it may contradict (see [`fields`]).
    pub dates: Vec<(Found<DateValue>, bool)>,
}

impl Source {
    /// Each field is scanned on its own, so no figure or date is read across two fields.
    pub fn read(fields: &[(&str, bool)], ctx: &Ctx) -> Result<Source, TooLong> {
        Source::read_with(fields, None, ctx)
    }

    /// [`Source::read`], with the first field's figures and dates already scanned (`first`), so
    /// a quote is scanned once per ref.
    pub fn read_with(
        fields: &[(&str, bool)],
        first: Option<Scanned<'_>>,
        ctx: &Ctx,
    ) -> Result<Source, TooLong> {
        let mut cut_fields = Vec::with_capacity(fields.len());
        let mut run_fields = Vec::with_capacity(fields.len());
        let mut dates = Vec::new();
        for (at, (text, strong)) in fields.iter().enumerate() {
            let scanned;
            let (numbers, found_dates) = match first.filter(|_| at == 0) {
                Some(first) => first,
                None => {
                    scanned = (find_numbers(text, ctx)?, find_dates(text, ctx)?);
                    (scanned.0.as_slice(), scanned.1.as_slice())
                }
            };
            dates.extend(found_dates.iter().cloned().map(|d| (d, *strong)));
            let mut chars: Vec<char> = text.chars().collect();
            for n in numbers
                .iter()
                .filter(|n| n.value.role == NumberRole::Quantity)
            {
                let end = (n.end as usize).min(chars.len());
                for c in &mut chars[(n.start as usize).min(end)..end] {
                    *c = ' ';
                }
            }
            cut_fields.push(chars.iter().collect::<String>());
            // A figure's unit words and the opener of a range end a Thai run too (`รายได้ระหว่าง
            // 1,250 บาท และ 1,300 บาท`), as does a date with its marker (`ยอดขายปี 2567`).
            let opener: Vec<char> = "ระหว่าง".chars().collect();
            let text_chars: Vec<char> = text.chars().collect();
            for n in numbers
                .iter()
                .filter(|n| n.value.role == NumberRole::Quantity)
            {
                let end = (n.end as usize).min(text_chars.len());
                let start = (n.start as usize).min(end);
                let (lead, reach) = if n.value.unit.is_some() {
                    with_unit_words(&text_chars, start, end)
                } else {
                    (start, end)
                };
                let before = text_chars[..lead]
                    .iter()
                    .rposition(|c| !c.is_whitespace())
                    .map_or(0, |p| p + 1);
                let from = if before >= opener.len()
                    && text_chars[before - opener.len()..before] == opener[..]
                {
                    before - opener.len()
                } else {
                    lead
                };
                for c in &mut chars[from..reach] {
                    *c = ' ';
                }
            }
            for d in found_dates {
                let end = (d.end as usize).min(chars.len());
                for c in &mut chars[(d.start as usize).min(end)..end] {
                    *c = ' ';
                }
            }
            run_fields.push(chars.into_iter().collect::<String>());
        }
        let joined = cut_fields.join(" | ");
        let mut latin = HashSet::new();
        let mut thai = HashSet::new();
        let mut a_between = HashSet::new();
        let all = runs(&joined);
        for (i, t) in all.iter().enumerate() {
            if t.text == "a" && i > 0 && i + 1 < all.len() {
                a_between.insert((all[i - 1].text.clone(), all[i + 1].text.clone()));
            }
            if t.text.starts_with(is_thai) {
                thai.insert(t.text.clone());
            } else {
                latin.insert(t.text.clone());
                latin.extend(t.parts.iter().cloned());
            }
        }
        // Each Thai run as its match key, and the runs a bracket bridges read as one run too.
        let mut thai_runs: Vec<String> = Vec::new();
        let mut chain: Vec<String> = Vec::new();
        for t in runs(&run_fields.join(" | ")) {
            if !t.text.starts_with(is_thai) {
                chain.clear();
                continue;
            }
            let key = match_key(&t.text).text;
            if !t.bridged {
                chain.clear();
            }
            // Every stretch of whole runs up to this one, from each run of the chain.
            for from in 0..chain.len() {
                thai_runs.push(format!("{}{key}", chain[from..].concat()));
            }
            thai_runs.push(key.clone());
            chain.push(key);
            // Bracketed runs in a row are a handful at most; the cap keeps a long list linear.
            if chain.len() > 4 {
                chain.remove(0);
            }
        }
        Ok(Source {
            latin,
            a_between,
            thai,
            thai_runs,
            key: match_key(&joined).text,
            dates,
        })
    }

    /// The source joined with another (a derived claim reads the union of its operands).
    pub fn extend(&mut self, other: Source) {
        self.latin.extend(other.latin);
        self.a_between.extend(other.a_between);
        self.thai.extend(other.thai);
        self.thai_runs.extend(other.thai_runs);
        self.key.push('|');
        self.key.push_str(&other.key);
        self.dates.extend(other.dates);
    }

    /// A Latin or digit word equals a whole such word of the source; a Thai word of at most 3
    /// code points that stood alone equals a whole Thai run; a shorter one that did not occurs
    /// in the source's match key; a longer one is anchored in a source run (see
    /// [`Source::anchored`]), at its end too for [`RunEnd::AtRunEnd`].
    pub(super) fn has(&self, term: &Term, end: RunEnd) -> bool {
        if term.text == "a" {
            // A small `a` kept as an entity letter matches only a capital `A` standing alone: a
            // source's article is not it.
            return self.latin.contains("A")
                || term
                    .around
                    .as_ref()
                    .is_some_and(|around| self.a_between.contains(around));
        }
        if !term.text.starts_with(is_thai) {
            return self.latin.contains(&term.text);
        }
        let key = match_key(&term.text).text;
        if term.alone && term.text.chars().count() <= 3 {
            self.thai.contains(&term.text)
        } else if key.chars().count() >= ANCHORED_MIN {
            self.anchored(&key, end)
        } else {
            self.key.contains(&key)
        }
    }

    /// The match key `claim` of a claim's Thai run lies in one source run, starting where the run
    /// starts or right after a whole-run prefix of [`THAI_PREFIXES`], and, for [`RunEnd::AtRunEnd`], ending
    /// where the run ends. Runs and keys are the keyed text, never the raw characters. Two things
    /// inside a run are boundaries too: the coordinator of a Thai sign pair
    /// (`กำไรหรือขาดทุน`: either word stands alone) and a qualifier (`งบประมาณไม่เกิน`,
    /// `ไม่ได้ประชุม`).
    fn anchored(&self, claim: &str, run_end: RunEnd) -> bool {
        self.thai_runs.iter().any(|run| {
            let (starts, stops) = sign_pair_bounds(run);
            run.match_indices(claim).any(|(at, _)| {
                let end = at + claim.len();
                // A qualifier ends right before the claim's run, or before `ได้` after it
                // (`ไม่ได้ประชุม`).
                let negated = |head: &str| {
                    let n = head.chars().count();
                    qualifier::spans(head).iter().any(|q| q.end as usize == n)
                };
                let start = at == 0
                    || starts.contains(&at)
                    || THAI_PREFIXES
                        .iter()
                        .any(|prefix| match_key(prefix).text == run[..at])
                    || negated(&run[..at])
                    || run[..at]
                        .strip_suffix(&match_key("ได้").text)
                        .is_some_and(negated);
                let stop = end == run.len()
                    || stops.contains(&end)
                    || qualifier::spans(&run[end..]).iter().any(|q| q.start == 0);
                start && (run_end == RunEnd::Inside || stop)
            })
        })
    }
}

/// Where the words of each Thai sign pair written as one run (`กำไรหรือขาดทุน`) start and end
/// inside `run` (a match key): the first word ends at one place, the second starts at another.
fn sign_pair_bounds(run: &str) -> (Vec<usize>, Vec<usize>) {
    let (mut starts, mut stops) = (Vec::new(), Vec::new());
    for (first, second) in super::bind::SIGN_PAIRS
        .iter()
        .filter(|(a, _)| a.starts_with(is_thai))
    {
        let (first, second) = (match_key(first).text, match_key(second).text);
        for coordinator in super::bind::COORDINATORS
            .iter()
            .filter(|c| c.starts_with(is_thai))
        {
            let coordinator = match_key(coordinator).text;
            let pair = format!("{first}{coordinator}{second}");
            for (at, _) in run.match_indices(&pair) {
                stops.push(at + first.len());
                starts.push(at + first.len() + coordinator.len());
            }
        }
    }
    (starts, stops)
}

/// How a date or period of a claim stands against a source's dates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Against {
    Same,
    /// The claim's or a comparable source date was read below [`MIN_CONF`].
    LowConf,
    /// The source's one comparable date, from a field that may contradict, is another one.
    Different,
    /// Several comparable dates and none the same, or a different one from a field that may
    /// only agree.
    Several,
    KindDiffers,
    Ambiguous,
    /// No comparable source date.
    Absent,
}

/// Months a period spans, for the dates whose granularity `compare_periods` does not tell apart:
/// a quarter and a fiscal year are both `Period`s.
fn months(v: &DateValue) -> Option<i32> {
    use chrono::Datelike;
    match v {
        DateValue::Year { .. } => Some(12),
        DateValue::Period { start, end, .. } => {
            Some((end.year() - start.year()) * 12 + end.month() as i32 - start.month() as i32 + 1)
        }
        _ => None,
    }
}

/// `compare_periods`, with periods of different lengths (a quarter and a year) incomparable.
pub(super) fn compare(a: &DateValue, b: &DateValue) -> PeriodCmp {
    match (months(a), months(b)) {
        (Some(x), Some(y)) if x != y => PeriodCmp::Incomparable,
        _ => compare_periods(a, b),
    }
}

/// The first rule that applies: a source date read with [`MIN_CONF`] that is the same; a claim
/// date or a comparable source date read below it; one comparable date, from a field that may
/// contradict, that is different; a kind that differs; an ambiguous kind; several (or only
/// weak) different dates; none comparable.
pub(super) fn against(claim: &Found<DateValue>, source: &[(Found<DateValue>, bool)]) -> Against {
    if claim.conf < MIN_CONF {
        return Against::LowConf;
    }
    let comparable: Vec<(PeriodCmp, &Found<DateValue>, bool)> = source
        .iter()
        .map(|(d, strong)| (compare(&claim.value, &d.value), d, *strong))
        .filter(|(cmp, _, _)| *cmp != PeriodCmp::Incomparable)
        .collect();
    if comparable
        .iter()
        .any(|(cmp, d, _)| *cmp == PeriodCmp::Same && d.conf >= MIN_CONF)
    {
        return Against::Same;
    }
    if comparable.iter().any(|(_, d, _)| d.conf < MIN_CONF) {
        return Against::LowConf;
    }
    let any = |want: PeriodCmp| comparable.iter().any(|(cmp, _, _)| *cmp == want);
    match comparable.as_slice() {
        [] => Against::Absent,
        [(PeriodCmp::Different, _, true)] => Against::Different,
        _ if any(PeriodCmp::KindDiffers) => Against::KindDiffers,
        _ if any(PeriodCmp::Ambiguous) => Against::Ambiguous,
        _ => Against::Several,
    }
}

/// Why the subject rule failed: the verdict and code a check gives in place of `Supported`.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Miss {
    pub verdict: CheckVerdict,
    pub code: &'static str,
    pub detail: Value,
}

fn miss(verdict: CheckVerdict, code: &'static str, detail: Value) -> Miss {
    Miss {
        verdict,
        code,
        detail,
    }
}

/// The subject rule: every word is in the source, then every period agrees with it. A subject
/// with no word and no period is never met (`bare` is false only for a derived claim, whose
/// operation is its subject): a bare figure says nothing to check the source's subject against.
pub(super) fn check(
    words: &[Term],
    periods: &[Found<DateValue>],
    source: &Source,
    bare_fails: bool,
) -> Result<(), Miss> {
    check_ends(words, periods, source, bare_fails, RunEnd::AtRunEnd)
}

/// [`check`] for a date's subject: a Thai word may end inside a source run (`ประชุม` in
/// `ประชุมใหญ่`).
pub(super) fn check_date(
    words: &[Term],
    periods: &[Found<DateValue>],
    source: &Source,
    bare_fails: bool,
) -> Result<(), Miss> {
    check_ends(words, periods, source, bare_fails, RunEnd::Inside)
}

fn check_ends(
    words: &[Term],
    periods: &[Found<DateValue>],
    source: &Source,
    bare_fails: bool,
    end: RunEnd,
) -> Result<(), Miss> {
    use CheckVerdict::{Contradicted, Inconclusive};
    if bare_fails && words.is_empty() && periods.is_empty() {
        return Err(miss(
            Inconclusive,
            "subject_not_in_source",
            json!({"reason": "claim_has_no_subject"}),
        ));
    }
    if let Some(word) = words.iter().find(|w| !source.has(w, end)) {
        return Err(miss(
            Inconclusive,
            "subject_not_in_source",
            json!({"missing": word.text}),
        ));
    }
    for period in periods {
        let detail = json!({"period": period.raw});
        let fail = match against(period, &source.dates) {
            Against::Same => continue,
            Against::LowConf => miss(Inconclusive, "date_ambiguous", detail),
            Against::Different => miss(Contradicted, "period_mismatch", detail),
            Against::KindDiffers => miss(Inconclusive, "period_kind_differs", detail),
            Against::Ambiguous | Against::Several => miss(Inconclusive, "period_ambiguous", detail),
            Against::Absent => miss(Inconclusive, "subject_not_in_source", detail),
        };
        return Err(fail);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::evidence::claim::ClaimKind;
    use crate::evidence::verify::{CheckMethod, ClaimInput, RefQuality, ResolvedRef, check_claim};

    fn words(text: &str) -> Vec<String> {
        let ctx = crate::evidence::scan_ctx();
        terms(text, &ctx)
            .unwrap()
            .words
            .into_iter()
            .map(|t| t.text)
            .collect()
    }

    #[test]
    fn figures_dates_and_unit_words_are_cut_and_short_words_stay() {
        assert_eq!(words("รายได้รวม 1,250 ล้านบาท"), ["รายได้รวม"]);
        assert_eq!(
            words("Entity B revenue 1,250 baht"),
            ["entity b", "revenue"]
        );
        assert_eq!(
            words("ฝ่าย ข งบประมาณ 1,250 ล้านบาท"),
            ["ฝ่าย", "ข", "งบประมาณ"]
        );
        assert_eq!(words("รายได้ปี 2567 1,250 ล้านบาท"), ["รายได้"]);
        assert_eq!(words("growth of USD 12 in the year"), ["growth", "year"]);
        assert_eq!(words("ร้อยละ 5 ของรายได้"), ["ของรายได้"]);
        // An ordinal is a word, not a cut figure.
        assert_eq!(words("วาระที่ 3 งบ 1,250 บาท"), ["วาระที่", "3", "งบ"]);
        // A unit word glued to another word is not cut from it.
        assert_eq!(words("12 bahtwise"), ["bahtwise"]);
    }

    /// Every unit word reads as the unit of a figure on each side it is listed for, so the cut
    /// never removes a word `find_numbers` did not count as the figure's unit.
    #[test]
    fn unit_words_round_trip_through_find_numbers() {
        let ctx = crate::evidence::scan_ctx();
        for (word, after, before) in UNIT_WORDS {
            let mut texts = vec![];
            if *after {
                texts.push(format!("1 {word}"));
            }
            if *before {
                texts.push(format!("{word} 1"));
            }
            for text in texts {
                let found = find_numbers(&text, &ctx).unwrap();
                assert!(
                    found.iter().any(|n| n.value.unit.is_some()
                        && n.raw == "1"
                        && n.value.role == NumberRole::Quantity),
                    "{text:?}: {found:?}"
                );
            }
        }
    }

    /// A claim of `kind` quoted against `source`, whole: whether a check of `method` is
    /// `Supported`.
    fn supported(kind: ClaimKind, method: CheckMethod, claim: &str, source: &str) -> bool {
        let input = ClaimInput {
            kind,
            text: claim.into(),
            cited: true,
            derive: None,
            refs: vec![ResolvedRef::Ok {
                exact: source.into(),
                block_text: source.into(),
                quote_start: 0,
                quote_end: source.chars().count() as u32,
                unit_context: None,
                cell: None,
                sheet: None,
                quality: RefQuality::Full,
            }],
        };
        check_claim(&input, &crate::evidence::scan_ctx())
            .iter()
            .any(|o| o.method == method && o.verdict == CheckVerdict::Supported)
    }

    fn number_passes(claim: &str, source: &str) -> bool {
        supported(ClaimKind::Number, CheckMethod::Number, claim, source)
    }

    fn date_passes(claim: &str, source: &str) -> bool {
        supported(ClaimKind::Date, CheckMethod::Date, claim, source)
    }

    #[test]
    fn thai_run_start_is_anchored() {
        // F28a, F28b: a short run inside a longer word is another word.
        assert!(!number_passes("ทุน 1,250", "ขาดทุน 1,250"));
        assert!(!number_passes("ทุน 1,250", "ต้นทุน 1,250"));
        // T09b: the claim's run stands across the bracketed sign pair of the source.
        assert!(number_passes(
            "ขาดทุนสุทธิ 1.25 พันล้านบาท",
            "กำไร (ขาดทุน) สุทธิ \u{2212}1,254 ล้านบาท"
        ));
        // F28c, F28d: a claim run inside a source run, not at its start, is another word.
        assert!(!number_passes("บริหาร 1,250", "ค่าใช้จ่ายการบริหาร 1,250"));
        assert!(!number_passes("ดิน 1,250", "ที่ดิน 1,250"));
        // T19, and a closed list of whole-run prefixes: `ของ` yes, `ที่` (it begins `ที่ดิน`) no.
        assert!(number_passes(
            "รายได้ 1,250 ล้านบาท",
            "บริษัทมีรายได้ 1,250 ล้านบาท"
        ));
        assert!(number_passes("รายได้ 1,250", "ของรายได้ 1,250"));
        assert!(!number_passes("รายได้ 1,250", "ที่รายได้ 1,250"));
    }

    #[test]
    fn thai_metric_end_is_anchored_date_end_is_not() {
        // F12a, F12b: a figure's subject ends where the source's run ends.
        assert!(!number_passes("รายได้ 1,250", "รายได้สุทธิ 1,250"));
        assert!(!number_passes("กำไร 1,250", "กำไรขั้นต้น 1,250"));
        // A date reading ends a run, with its marker.
        assert!(number_passes("ยอดขาย 1,250", "ยอดขายปี 2567 1,250"));
        // T22: a date's subject may end inside a source run.
        assert!(date_passes("ประชุม 1 ต.ค. 2568", "ประชุมใหญ่ 1 ต.ค. 2568"));
    }

    #[test]
    fn thai_anchor_reads_the_keyed_text() {
        // #240: the writer's logical mark order passes against the typed order.
        assert!(number_passes(
            "ค่าน\u{0E49}\u{0E33} 12.5 บาท",
            "ค่าน\u{0E33}\u{0E49} 12.5 บาท"
        ));
        assert!(number_passes(
            "ค่าน\u{0E33}\u{0E49} 12.5 บาท",
            "บริษัทมีค่าน\u{0E49}\u{0E33} 12.5 บาท"
        ));
    }

    #[test]
    fn hyphen_joins_a_compound() {
        assert_eq!(words("cost-center 1,250"), ["cost-center"]);
        // F13a: a word inside a compound is not the compound.
        assert!(!number_passes("cost 1,250", "cost-center 1,250"));
        assert!(number_passes("cost-center 1,250", "cost-center 1,250"));
        // A hyphen between figures is a range, not a compound.
        assert_eq!(words("revenue 1,250-1,300"), ["revenue"]);
    }

    #[test]
    fn lowercase_letter_is_an_entity_only_after_a_capitalised_slot_noun() {
        assert_eq!(
            words("Entity a revenue 1,250 baht"),
            ["entity a", "revenue"]
        );
        assert_eq!(
            words("Entity A revenue 1,250 baht"),
            ["entity a", "revenue"]
        );
        // T16b, T16d.
        assert!(number_passes(
            "Entity a revenue 1,250 baht",
            "Entity A revenue 1,250 baht"
        ));
        assert!(number_passes(
            "Entity a revenue 1,250 baht",
            "Entity a revenue 1,250 baht"
        ));
        // F21: a lowercase `a` after a lowercase noun in the source is the article.
        assert!(!number_passes(
            "Entity a revenue was 1,250 baht",
            "For our only operating entity a revenue figure of 1,250 baht was reported (Entity B)."
        ));
        // T21: a capitalised word that is no slot noun leaves `a` the article.
        assert!(number_passes(
            "Sales a year earlier were 1,250 million baht",
            "Sales a year earlier were 1,250 million baht"
        ));
    }

    #[test]
    fn a_capitalised_word_that_is_no_slot_noun_does_not_take_the_article() {
        // The token boundary itself: `Sales` and the article `a` stay two words, so no word
        // `sales a` exists (a self-quote cannot show this: both sides would form the same one).
        assert_eq!(
            words("Sales a year earlier were 1,250 million baht"),
            ["sales", "a", "year", "earlier"]
        );
        // A slot noun does take its letter.
        assert_eq!(words("Entity a revenue 1,250 baht")[0], "entity a");
        // The article on the source's side only: the claim's words are all in the source.
        assert!(number_passes(
            "Sales year earlier were 1,250 million baht",
            "Sales a year earlier were 1,250 million baht"
        ));
    }

    #[test]
    fn slot_letter_pairs_within_one_span() {
        // F21b: `Entity` and `A` stand apart in the source; the claim's token is the pair.
        assert!(!number_passes(
            "Entity A revenue 1,250",
            "Entity B Plan A revenue 1,250"
        ));
        // A capitalised `Plan` the claim lacks beside its `Entity` is a partial entity.
        assert!(!number_passes(
            "Entity A revenue 1,250",
            "Plan B Entity A revenue 1,250"
        ));
        // (`plan`, not `Plan`: a capitalised word the claim lacks beside the claim's `Entity`
        // is a partial entity since round 4; this row tests the letter pairing only.)
        // Held since round 6: `plan B` is a word of the segment the claim does not state.
        assert!(!number_passes(
            "Entity A revenue 1,250",
            "plan B Entity A revenue 1,250"
        ));
    }

    #[test]
    fn function_word_list_has_no_coordinators() {
        for word in [
            "และ",
            "หรือ",
            "ที่",
            "ใน",
            "ได้",
            "กับ",
            "เป็น",
            "คือ",
            "ว่า",
            "ด้วย",
        ] {
            assert!(!THAI_PREFIXES.contains(&word), "{word}");
        }
        assert!(THAI_PREFIXES.iter().all(|p| p.chars().count() >= 2));
    }
}

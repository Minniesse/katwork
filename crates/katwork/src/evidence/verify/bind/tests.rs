use katwork_thai::{DateValue, Found, Number, find_dates, find_numbers};

use super::lexicon::Place;
use super::{Anchor, Bindings, Group, Kind, Side, bind, scope};
use crate::evidence::claim::ClaimKind;
use crate::evidence::scan_ctx;
use crate::evidence::verify::scan::{self, PARTS, Sides};
use crate::evidence::verify::{
    CheckMethod, CheckVerdict, ClaimInput, RefQuality, ResolvedRef, check_claim,
};

/// The hard segments of `text`, as text.
fn segments(text: &str) -> Vec<String> {
    let ctx = scan_ctx();
    let block: Vec<char> = text.chars().collect();
    let numbers = find_numbers(text, &ctx).expect("scannable");
    let dates = find_dates(text, &ctx).expect("scannable");
    bind(&block, &numbers, &dates)
        .segments
        .iter()
        .map(|(s, e)| block[*s..*e].iter().collect())
        .collect()
}

#[test]
fn segments_end_at_bang_question_and_standalone_paiyannoi() {
    for text in [
        "Revenue grew! Operating costs 1,250 baht",
        "Revenue grew? Operating costs 1,250 baht",
        "รายได้เติบโต ฯ ค่าใช้จ่าย 1,250 บาท",
    ] {
        let got = segments(text);
        assert_eq!(got.len(), 2, "{text:?} gave {got:?}");
        assert!(got[1].contains("1,250"), "{text:?} gave {got:?}");
        assert!(!got[0].contains("1,250"), "{text:?} gave {got:?}");
    }
}

#[test]
fn attached_paiyannoi_and_etc_are_not_boundaries() {
    for text in ["กรุงเทพฯ รายได้ 1,250", "ก ข ฯลฯ 1,250"] {
        assert_eq!(segments(text).len(), 1, "{text:?}");
    }
}

#[test]
fn abbreviation_dots_stay_inside() {
    for text in ["e.g. revenue 1,250", "No. 5 revenue 1,250"] {
        assert_eq!(segments(text).len(), 1, "{text:?}");
    }
}

/// The group of each figure of `text`, by start.
fn groups(text: &str) -> Vec<Group> {
    let ctx = scan_ctx();
    let block: Vec<char> = text.chars().collect();
    let numbers = find_numbers(text, &ctx).expect("scannable");
    let dates = find_dates(text, &ctx).expect("scannable");
    bind(&block, &numbers, &dates)
        .anchors
        .iter()
        .filter(|a| matches!(a.kind, Kind::Figure { .. }))
        .map(|a| a.group)
        .collect()
}

#[test]
fn joiners_group_unit_bearing_operands() {
    for text in [
        "revenue 1,250 baht + 300 baht",
        "revenue 1,250 baht \u{2212} 300 baht",
        "revenue 1,250 baht \u{2212}300 baht",
        "รายได้ 1,250 บาท + 300 บาท",
        "revenue 1,250 baht multiplied with 300 baht",
        "revenue 1,250 baht added to 300 baht",
        "รายได้ 1,250 บาท บวกกับ 300 บาท",
        "รายได้ 1,250 บาท หารด้วย 300 บาท",
        "revenue 1,250 multiplied with 2",
        "revenue 1,250 added to 1,300",
        "รายได้ 1,250 หารด้วย 2",
    ] {
        assert_eq!(groups(text), [Group::Operator; 2], "{text:?}");
    }
    for text in [
        "revenue between THB 1,250 and 1,300 baht",
        "revenue between 1,250 baht and 1,300 baht",
        "รายได้ระหว่าง 1,250 บาท และ 1,300 บาท",
        "revenue 1,250 to 1,300",
    ] {
        assert_eq!(groups(text), [Group::Range; 2], "{text:?}");
    }
    for text in ["รายได้ 1,250 หรือ 1,300", "revenue 1,250 or 1,300"] {
        assert_eq!(groups(text), [Group::Alternative; 2], "{text:?}");
    }
}

#[test]
fn a_list_is_not_a_group() {
    for text in [
        "total 3,450 and 200",
        "revenue 1,250 cost 1,300",
        "revenue 1,250, cost 1,300",
    ] {
        assert_eq!(groups(text), [Group::Standalone; 2], "{text:?}");
    }
}

/// The bindings of `text`, with its code points.
fn read(text: &str) -> (Vec<char>, Bindings) {
    let ctx = scan_ctx();
    let block: Vec<char> = text.chars().collect();
    let numbers = find_numbers(text, &ctx).expect("scannable");
    let dates = find_dates(text, &ctx).expect("scannable");
    let bindings = bind(&block, &numbers, &dates);
    (block, bindings)
}

/// The text of an owned or disputed side.
fn side_text(block: &[char], side: Side) -> Option<String> {
    match side {
        Side::Owned((s, e)) | Side::Disputed((s, e)) => {
            Some(block[s..e].iter().collect::<String>().trim().to_owned())
        }
        Side::Empty => None,
    }
}

/// The segments of `text` that hold something (a closing full stop leaves an empty one).
fn filled(text: &str) -> Vec<String> {
    segments(text)
        .into_iter()
        .filter(|s| !s.trim().is_empty())
        .collect()
}

/// The last anchor of `text`.
fn last(text: &str) -> (Vec<char>, Anchor) {
    let (block, bindings) = read(text);
    let anchor = bindings.anchors.last().cloned().expect("an anchor");
    (block, anchor)
}

#[test]
fn thai_space_bounds_the_near_label() {
    for (text, near) in [
        ("รายได้คงที่ ค่าใช้จ่าย 1,250", "ค่าใช้จ่าย"),
        ("สัมมนาเลื่อน ประชุม 1 ต.ค. 2568", "ประชุม"),
        ("ยอดขาย 350 ล้านบาท ประชุม 1 ต.ค. 2568", "ประชุม"),
    ] {
        let (block, anchor) = last(text);
        assert_eq!(
            side_text(&block, anchor.label).as_deref(),
            Some(near),
            "{text:?}"
        );
        assert_eq!(anchor.label_reach, Some(0), "{text:?}");
    }
}

#[test]
fn spaced_entity_label_reaches_by_contiguity() {
    let (block, anchor) = last("ฝ่าย ข งบประมาณ 1,250 ล้านบาท");
    assert_eq!(side_text(&block, anchor.label).as_deref(), Some("งบประมาณ"));
    assert_eq!(anchor.label_reach, Some(0));
    assert!(!anchor.joint_label);
}

#[test]
fn coordinator_inside_one_gap_is_a_joint_label() {
    let (block, anchor) = last("revenue and cost 1,250");
    assert!(anchor.joint_label && !anchor.joint_post);
    assert_eq!(side_text(&block, anchor.label).as_deref(), Some("cost"));
    assert_eq!(anchor.label_reach, Some(0));
    let (block, anchor) = last("5 managers or staff");
    assert!(anchor.joint_post && !anchor.joint_label);
    assert_eq!(
        side_text(&block, anchor.post).as_deref(),
        Some("managers or staff")
    );
    // A comma alone joins nothing: the label after it is the near label.
    let (block, anchor) = last("Entity B, Entity A revenue 1,250");
    assert!(!anchor.joint_label);
    assert_eq!(
        side_text(&block, anchor.label).as_deref(),
        Some("Entity A revenue")
    );
    assert_eq!(anchor.label_reach, Some(0));
}

#[test]
fn coordinator_after_a_figure_is_not_joint() {
    for text in [
        "cost 900, revenue 1,250",
        "cost 900 and revenue 1,250",
        "5 staff and 3 managers",
    ] {
        let (_, bindings) = read(text);
        assert!(
            bindings
                .anchors
                .iter()
                .all(|a| !a.joint_label && !a.joint_post),
            "{text:?}"
        );
    }
}

#[test]
fn unseparated_gap_is_disputed_on_the_far_side() {
    let (block, bindings) = read("Global revenue 1,250 baht Europe revenue 900 baht in FY2026");
    let figures: Vec<&Anchor> = bindings
        .anchors
        .iter()
        .filter(|a| matches!(a.kind, Kind::Figure { .. }))
        .collect();
    let [first, second] = &figures[..] else {
        panic!("two figures");
    };
    assert_eq!(
        side_text(&block, first.label).as_deref(),
        Some("Global revenue")
    );
    assert!(matches!(first.post, Side::Disputed(_)));
    assert!(matches!(second.label, Side::Disputed(_)));
    assert_eq!(side_text(&block, second.post).as_deref(), Some("in FY2026"));
    // A layout with words only before the figures settles the gap on the label side.
    let (block, bindings) = read("revenue 1,250 baht cost 900 baht");
    let figures: Vec<&Anchor> = bindings
        .anchors
        .iter()
        .filter(|a| matches!(a.kind, Kind::Figure { .. }))
        .collect();
    let [first, second] = &figures[..] else {
        panic!("two figures");
    };
    assert_eq!(side_text(&block, second.label).as_deref(), Some("cost"));
    assert!(matches!(first.post, Side::Disputed(_)));
}

#[test]
fn label_value_colon() {
    for text in [
        "Annual general meeting: October 1, 2025.",
        "วันประชุม: วันที่ 1 ตุลาคม 2568",
        "Total revenue: THB 1,250 million.",
        "revenue: 1,250",
    ] {
        assert_eq!(filled(text).len(), 1, "{text:?}");
    }
    // A colon after the value ends the clause.
    assert_eq!(filled("(1) Revenue 1,250 baht: costs unchanged").len(), 2);
}

#[test]
fn colon_needs_a_scanner_value() {
    for text in [
        "Revenue unchanged: May expenses reached 1,250 baht",
        "seminar: meeting 1 October 2025",
    ] {
        assert_eq!(filled(text).len(), 2, "{text:?}");
    }
}

/// A quote of the whole of `block`, as a claim cites it.
fn whole(block: &str) -> ResolvedRef {
    ResolvedRef::Ok {
        exact: block.into(),
        block_text: block.into(),
        quote_start: 0,
        quote_end: block.chars().count() as u32,
        unit_context: None,
        cell: None,
        sheet: None,
        quality: RefQuality::Full,
    }
}

/// Whether `claim` (a number claim against `block`) has a `Supported` number check, and every
/// `Sides` the verifier read for the block's figures while it checked it.
fn judged(claim: &str, block: &str) -> (bool, Vec<Sides>) {
    PARTS.with(|parts| parts.borrow_mut().clear());
    let input = ClaimInput {
        kind: ClaimKind::Number,
        text: claim.into(),
        cited: true,
        derive: None,
        refs: vec![whole(block)],
    };
    let outcomes = check_claim(&input, &scan_ctx());
    let supported = outcomes
        .iter()
        .any(|o| o.method == CheckMethod::Number && o.verdict == CheckVerdict::Supported);
    let mut read = PARTS.with(|parts| parts.take());
    read.dedup();
    (supported, read)
}

#[test]
fn ownership_is_claim_independent() {
    // `bind` takes the block and its scanner output, nothing else.
    type Binder = fn(&[char], &[Found<Number>], &[Found<DateValue>]) -> Bindings;
    let _: Binder = bind;
    let text = "รายได้คงที่ เงินเดือน 1,250; cost 900 and revenue 1,300";
    assert_eq!(read(text).1, read(text).1);
    // Claims that hold weak separators, and claims that hold none, are judged on the same
    // sides of the same figure: ownership is read once from the block.
    for (block, figure, claims) in [
        (
            "Global revenue 1,250 baht Europe revenue 900 baht in FY2026",
            "1,250",
            [
                // Round 5: a claim that names no entity does not win a figure whose label names one.
                ("revenue 1,250 baht", false),
                // Round 6: the words of the other figure in the segment are in scope too.
                ("Global revenue 1,250 baht", false),
                ("Revenue, Global revenue 1,250 baht", false),
                ("Revenue was 1,250 baht in Europe", false),
            ],
        ),
        (
            "ยอดขายคงที่ เงินเดือน 1,250",
            "1,250",
            [
                // Round 6: `ยอดขายคงที่` is a word of the segment the claim does not state.
                ("เงินเดือน 1,250", false),
                ("ยอดขายคงที่ เงินเดือน 1,250", true),
                ("ยอดขาย 1,250", false),
                ("ยอดขายคงที่, เงินเดือน 1,250", true),
            ],
        ),
    ] {
        let ctx = scan_ctx();
        let cited = whole(block);
        let scan = scan::read(1, &cited, CheckMethod::Number, &ctx).expect("readable");
        let index = scan
            .numbers
            .iter()
            .position(|n| n.raw.starts_with(figure))
            .expect("the figure");
        PARTS.with(|parts| parts.borrow_mut().clear());
        let owned = scan.part(index).expect("owned sides");
        for (claim, wins) in claims {
            let (supported, sides) = judged(claim, block);
            assert_eq!(supported, wins, "{claim:?} against {block:?}");
            // Other figures are read too (a rival reading of the same fact); this figure always
            // has the same sides.
            let mine: Vec<Sides> = sides.into_iter().filter(|s| s.own == owned.own).collect();
            assert!(
                !mine.is_empty() && mine.iter().all(|s| *s == owned),
                "{claim:?} against {block:?}"
            );
        }
    }
}

#[test]
fn sign_pairs_classify_before_joint_labels() {
    assert!(super::SIGN_PAIRS.contains(&("profit", "loss")));
    for text in [
        "profit or loss 1,250",
        "profit/loss 1,250",
        "profit and loss 1,250",
        "กำไร/ขาดทุน 1,250",
        "surplus or deficit 1,250",
    ] {
        let (_, anchor) = last(text);
        assert!(!anchor.joint_label, "{text:?}");
    }
    let (_, anchor) = last("revenue or cost 1,250");
    assert!(anchor.joint_label);
}

#[test]
fn joint_label_is_the_whole_list() {
    let (block, anchor) = last("A, B and C revenue 1,250");
    assert!(anchor.joint_label);
    assert_eq!(anchor.joint_from, Some(0), "{block:?}");
    // A comma list with no coordinator joins nothing.
    let (_, anchor) = last("A, B, C revenue 1,250");
    assert!(!anchor.joint_label);
}

#[test]
fn sign_pair_reads_the_words_beside_the_coordinator() {
    let (_, anchor) = last("other income and operating expenses 1,250");
    assert!(anchor.joint_label);
    for text in [
        "net profit or loss 1,250",
        "other income and expenses 1,250",
        "รายได้/ค่าใช้จ่าย 1,250",
        "เพิ่มขึ้นหรือลดลง 1,250",
        "ยอด รายได้ / ค่าใช้จ่าย 1,250",
    ] {
        let (_, anchor) = last(text);
        assert!(!anchor.joint_label, "{text:?}");
    }
}

#[test]
fn value_first_label_must_start_at_the_value() {
    let input = ClaimInput {
        kind: ClaimKind::Number,
        text: "staff 5".into(),
        cited: true,
        derive: None,
        refs: vec![whole("5 managers staff")],
    };
    let outcomes = check_claim(&input, &scan_ctx());
    assert!(
        outcomes
            .iter()
            .any(|o| o.detail["reason"] == "label_not_at_value_start"),
        "{outcomes:?}"
    );
}

/// A ref quoting `exact` where it first stands in `block`.
fn quoting(exact: &str, block: &str) -> ResolvedRef {
    let start = block.find(exact).expect("quote in block");
    let from = block[..start].chars().count() as u32;
    ResolvedRef::Ok {
        exact: exact.into(),
        block_text: block.into(),
        quote_start: from,
        quote_end: from + exact.chars().count() as u32,
        unit_context: None,
        cell: None,
        sheet: None,
        quality: RefQuality::Full,
    }
}

/// The visits `check_claim` made for one claim, and its roll-up.
fn work(kind: ClaimKind, claim: &str, r: ResolvedRef) -> (u64, String) {
    let input = ClaimInput {
        kind,
        text: claim.into(),
        cited: true,
        derive: None,
        refs: vec![r],
    };
    super::STEPS.with(|steps| steps.set(0));
    let all = check_claim(&input, &scan_ctx());
    let (status, code) = crate::evidence::verify::roll_up(true, &all);
    (
        super::STEPS.with(std::cell::Cell::get),
        format!("{status:?} {code}"),
    )
}

/// (name, one repetition, claim kind, claim, narrowed quote, roll-up at every size, text before
/// the repetitions)
type Shape = (
    &'static str,
    &'static str,
    ClaimKind,
    &'static str,
    Option<&'static str>,
    &'static str,
    &'static str,
);

#[test]
fn work_is_linear() {
    let shapes: [Shape; 16] = [
        (
            "P01",
            "margin 2.5 pp.",
            ClaimKind::Number,
            "margin 2.5 pp",
            None,
            "Passed checked",
            "",
        ),
        (
            "P02",
            "rate at least 2.5%.",
            ClaimKind::Number,
            "rate at least 2.5%",
            None,
            "Unverified qualifier_mismatch",
            "",
        ),
        (
            "P03a",
            "x 1 and",
            ClaimKind::Number,
            "x 1",
            None,
            "Passed checked",
            "",
        ),
        (
            "P03b",
            "profit or loss x 1",
            ClaimKind::Number,
            "loss 1",
            None,
            "Unverified sign_differs",
            "",
        ),
        (
            "P04",
            "revenue 1,250 baht in FY2026; meeting 1 October 2025,",
            ClaimKind::Date,
            "meeting 1 October 2025",
            None,
            "Unverified date_ambiguous",
            "",
        ),
        (
            "P05",
            "rate at least 2.5%.",
            ClaimKind::Number,
            "rate at least 2.5%",
            Some("rate at least 2.5%"),
            "Unverified qualifier_mismatch",
            "",
        ),
        // A standalone match, then one long joined group of other readings of the same fact.
        (
            "P07",
            "2 or",
            ClaimKind::Number,
            "cost 1",
            None,
            "Unverified number_ambiguous",
            "cost 1; cost",
        ),
        // The same, the group being another fact's (its label does not meet the claim).
        (
            "P09",
            "2 or",
            ClaimKind::Number,
            "cost 1",
            None,
            "Passed checked",
            "cost 1; price",
        ),
        // A narrowed quote of the match; the block holds many other readings of the fact.
        (
            "P08",
            "cost 2;",
            ClaimKind::Number,
            "cost 1",
            Some("cost 1"),
            "Unverified number_ambiguous",
            "cost 1;",
        ),
        // Every figure after a long run of signs and gaps (the sign run is read once per figure).
        (
            "P10",
            "cost \u{2212} \u{3164} \u{2800} \u{200b} + 1;",
            ClaimKind::Number,
            "cost 1",
            None,
            "Unverified number_ambiguous",
            "cost 1;",
        ),
        // Readings whose identity is unresolved (each opens with a word that names no place).
        (
            "P11",
            "Pilot cost 2;",
            ClaimKind::Number,
            "cost 1",
            None,
            "Unverified number_ambiguous",
            "Europe cost 1;",
        ),
        // Every figure followed by a long gap run, a mark and a minus (the gap run is skipped
        // once per figure, and a mark no rule classifies holds it).
        (
            "P12",
            "cost 1 \u{3164}\u{3164}\u{2800}\u{200b} \u{2a2b} \u{2212};",
            ClaimKind::Number,
            "cost 1",
            None,
            "Unverified number_ambiguous",
            "cost 1;",
        ),
        // One figureless heading segment, then many figure lines: the heading is read once per
        // scan, never once per figure.
        (
            "P13",
            "\nrevenue 1,250",
            ClaimKind::Number,
            "revenue 1,250",
            Some("revenue 1,250"),
            "Unverified number_ambiguous",
            "France",
        ),
        // One long Thai run of read pieces after the figure: the split of a cluster into pieces
        // is bounded work, never a backtracking search.
        (
            "P14",
            "รายได้",
            ClaimKind::Number,
            "รายได้ 1",
            None,
            "Passed checked",
            "รายได้ 1;",
        ),
        // Many bracketed sign pairs in one Thai cluster: only the first pair is tried, so the
        // cluster's split stays bounded work.
        (
            "P15",
            "กำไร (ขาดทุน)",
            ClaimKind::Number,
            "กำไร 1",
            None,
            "Unverified number_ambiguous",
            "กำไร 1;",
        ),
        // One long joined series: every figure shares one group.
        (
            "P06",
            "1 or",
            ClaimKind::Number,
            "cost 1",
            None,
            "Unverified number_ambiguous",
            "",
        ),
    ];
    let mut failures = Vec::new();
    for (name, unit, kind, claim, narrow, verdict, prefix) in shapes {
        let base = 12_500 / (unit.chars().count() + 1);
        let mut previous: Option<u64> = None;
        for doubling in 0..4 {
            let series = vec![unit; base << doubling].join(" ");
            let block = if prefix.is_empty() {
                series
            } else {
                format!("{prefix} {series}")
            };
            let size = block.chars().count() as u64;
            let r = match narrow {
                Some(exact) => quoting(exact, &block),
                None => whole(&block),
            };
            let (steps, got) = work(kind, claim, r);
            eprintln!("{name} at {size}: {steps} steps");
            if got != verdict {
                failures.push(format!(
                    "{name} at {size}: roll-up {got:?}, want {verdict:?}"
                ));
            }
            if steps > 64 * size {
                failures.push(format!(
                    "{name} at {size}: {steps} steps, ceiling {}",
                    64 * size
                ));
            }
            if let Some(before) = previous
                && steps as f64 > 2.2 * before as f64
            {
                failures.push(format!("{name} at {size}: {steps} steps after {before}"));
            }
            previous = Some(steps);
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

fn joins(text: &str) -> Vec<(String, bool)> {
    let chars: Vec<char> = text.chars().collect();
    let mut scope = scope::Scope::default();
    scope::read_text(&chars, &vec![true; chars.len()], Place::Scope, &mut scope);
    scope.words.into_iter().map(|w| (w.text, w.joins)).collect()
}

#[test]
fn thai_runs_join_across_gaps_and_brackets_only() {
    assert_eq!(
        joins("ราย ได้"),
        [("ราย".into(), false), ("ได้".into(), true)]
    );
    assert_eq!(
        joins("ราย (ได้)"),
        [("ราย".into(), false), ("ได้".into(), true)]
    );
    // A word of another script between them keeps them apart.
    assert_eq!(
        joins("ราย of ได้"),
        [("ราย".into(), false), ("ได้".into(), false)]
    );
}

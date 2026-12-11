use katwork_thai::{DateValue, Found, Number, find_dates, find_numbers};

use super::{Anchor, Bindings, Group, Kind, Side, bind};
use crate::evidence::scan_ctx;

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

#[test]
fn ownership_is_claim_independent() {
    // `bind` takes the block and its scanner output, nothing else.
    type Binder = fn(&[char], &[Found<Number>], &[Found<DateValue>]) -> Bindings;
    let _: Binder = bind;
    let text = "รายได้คงที่ เงินเดือน 1,250; cost 900 and revenue 1,300";
    assert_eq!(read(text).1, read(text).1);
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

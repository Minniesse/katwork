use katwork_thai::{find_dates, find_numbers};

use super::{Group, Kind, bind};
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

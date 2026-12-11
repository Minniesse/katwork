use katwork_thai::{find_dates, find_numbers};

use super::bind;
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

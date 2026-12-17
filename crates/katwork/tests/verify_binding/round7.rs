//! Claims that must never pass (review of PR #361, round 7; founder ruling 2026-12-17). A figure
//! passes only when every word of its scope is read, and a word is read only where its kind is
//! read: function words anywhere in the scope; unit, scale and percent words only at the figure
//! or in the unit field applied to it; sign words only when the claim states them. Only holds are
//! added: no wrong pass is accepted.
use super::false_passes::wrong_pass;
use super::round6::change;
use katwork::evidence::verify::ClaimInput;

/// Every row is checked with `never_passes`' condition; all wrong passes are listed at once.
fn none_pass(rows: Vec<(String, ClaimInput)>) {
    let passed: Vec<String> = rows
        .iter()
        .filter_map(|(id, c)| wrong_pass(c).map(|why| format!("{id}: {why}")))
        .collect();
    assert!(
        passed.is_empty(),
        "{} wrong passes:\n{}",
        passed.len(),
        passed.join("\n")
    );
}

fn id(claim: &str, source: &str) -> String {
    format!("{claim} | {source}").replace('\n', "\\n")
}

/// A percent change over two operands.
fn pc(claim: &str, from: &str, to: &str) -> (String, ClaimInput) {
    (
        id(claim, &format!("{from} -> {to}")),
        change(claim, from, to),
    )
}

#[test]
fn round6_regressions_hold() {
    // Round 6 let these pass: a sign or scale word of an operand was read against nothing.
    // They hold again with the sign words (slice C) and the scale words (slice A).
    none_pass(vec![
        pc("revenue increased 50%", "revenue loss 10", "revenue 15"),
        pc("revenue increased 50%", "revenue losses 10", "revenue 15"),
        pc(
            "revenue increased 50%",
            "revenue (millions) 10",
            "revenue 15",
        ),
        pc("revenue increased 50%", "revenue 10", "revenue decrease 15"),
        pc("รายได้เพิ่มขึ้น 50%", "รายได้ (ล้าน) 10", "รายได้ 15"),
        pc("รายได้เพิ่มขึ้น 50%", "รายได้ 10", "รายได้ ลดลง 15"),
    ]);
}

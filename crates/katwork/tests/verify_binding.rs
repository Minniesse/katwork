//! The claim-binding corpus (issue #171). Every row runs through `check_claim` and `roll_up` with
//! `scan_ctx()`. `PENDING` lists the rows the verifier does not meet yet; each code commit removes
//! the ids it fixes, and the list is empty at merge.
#[path = "verify_binding/arithmetic.rs"]
mod arithmetic;
#[path = "verify_binding/cases.rs"]
mod cases;
#[path = "verify_binding/cell_points.rs"]
mod cell_points;
#[path = "verify_binding/false_passes.rs"]
mod false_passes;
#[path = "verify_binding/harness.rs"]
mod harness;
#[path = "verify_binding/ownership.rs"]
mod ownership;
#[path = "verify_binding/round2.rs"]
mod round2;
#[path = "verify_binding/round3.rs"]
mod round3;
#[path = "verify_binding/round4.rs"]
mod round4;
#[path = "verify_binding/round5.rs"]
mod round5;
#[path = "verify_binding/round6.rs"]
mod round6;
#[path = "verify_binding/round7.rs"]
mod round7;

use std::collections::BTreeSet;

use cases::{PENDING, cases};
use harness::{meets, unknown_codes};

#[test]
fn corpus_rows_meet_their_want() {
    let pending: BTreeSet<&str> = PENDING.iter().copied().collect();
    let failures: Vec<String> = cases()
        .iter()
        .filter(|c| !pending.contains(c.id.as_str()))
        .filter_map(|c| meets(c).err())
        .collect();
    assert!(
        failures.is_empty(),
        "{} rows miss their want:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

#[test]
fn pending_rows_are_still_red() {
    let all = cases();
    let green: Vec<&str> = PENDING
        .iter()
        .copied()
        .filter(|id| {
            let case = all
                .iter()
                .find(|c| c.id == *id)
                .unwrap_or_else(|| panic!("{id} is no corpus row"));
            meets(case).is_ok()
        })
        .collect();
    assert!(
        green.is_empty(),
        "these pending rows pass now; remove them from PENDING: {green:?}"
    );
}

#[test]
fn every_id_is_unique_and_pending_ids_exist() {
    let all = cases();
    let ids: BTreeSet<&str> = all.iter().map(|c| c.id.as_str()).collect();
    assert_eq!(ids.len(), all.len(), "duplicate corpus id");
    let pending: BTreeSet<&str> = PENDING.iter().copied().collect();
    assert_eq!(pending.len(), PENDING.len(), "duplicate pending id");
    for id in PENDING {
        assert!(ids.contains(id), "pending id {id} is no corpus row");
    }
}

#[test]
fn every_code_is_known() {
    for case in cases() {
        let unknown = unknown_codes(&case.claim);
        assert!(unknown.is_empty(), "{}: unknown codes {unknown:?}", case.id);
    }
}

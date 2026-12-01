//! The pure report: statuses, counts, the deletion override and what a ref shows.
use std::collections::BTreeSet;

use katwork::{
    evidence::{
        claim::ClaimKind,
        report::{self, ClaimResult, RefResult, ReportArtifact},
        scan_ctx,
        verify::{
            Basis, CheckMethod, CheckOutcome, CheckVerdict, ClaimInput, ClaimStatus, RefQuality,
            ResolvedRef, check_claim,
        },
    },
    ids::*,
};
use serde_json::json;

fn ok(exact: &str, quality: RefQuality) -> ResolvedRef {
    ResolvedRef::Ok {
        exact: exact.into(),
        block_text: exact.into(),
        quote_start: 0,
        quote_end: u32::try_from(exact.chars().count()).unwrap(),
        unit_context: None,
        cell: None,
        sheet: None,
        quality,
    }
}

fn artifact() -> ReportArtifact {
    ReportArtifact {
        id: ArtifactId::new(),
        name: "out.docx".into(),
        version: 1,
        sha256: "00".into(),
        gridcraft_check: None,
    }
}

fn ref_result(file: ArtifactId, ordinal: u32) -> RefResult {
    RefResult {
        citation_id: CitationId::new(),
        display: format!("f{ordinal} · ¶ 1"),
        file_id: file,
        version: 1,
        sha256: "ab".into(),
        exact: Some("quote".into()),
        generated: false,
        hidden: false,
        instruction_like: false,
        reason: None,
        deleted: false,
    }
}

fn claim(ordinal: u32, status: ClaimStatus, code: &'static str) -> ClaimResult {
    ClaimResult {
        claim_id: ClaimId::new(),
        ordinal,
        kind: ClaimKind::Number,
        text: format!("claim {ordinal}"),
        location: format!("block:{ordinal}"),
        cited: code != "uncited",
        status,
        code,
        flags: vec![],
        checks: vec![],
        refs: vec![],
    }
}

fn check(
    method: CheckMethod,
    verdict: CheckVerdict,
    code: &'static str,
    at: Option<u32>,
) -> CheckOutcome {
    CheckOutcome {
        method,
        verdict,
        basis: Basis::Exact,
        code,
        ref_ordinal: at,
        advisory: false,
        detail: json!({}),
    }
}

/// Whether any object inside `value` has a key `name`.
fn has_key(value: &serde_json::Value, name: &str) -> bool {
    match value {
        serde_json::Value::Object(map) => {
            map.contains_key(name) || map.values().any(|v| has_key(v, name))
        }
        serde_json::Value::Array(items) => items.iter().any(|v| has_key(v, name)),
        _ => false,
    }
}

#[test]
fn report_carries_checks_and_flags() {
    let input = ClaimInput {
        kind: ClaimKind::Number,
        text: "revenue 1,250".into(),
        cited: true,
        derive: None,
        refs: vec![ok("revenue", RefQuality::Full)],
    };
    let mut checks = check_claim(&input, &scan_ctx());
    let (s0, c0, f0) = report::settle(true, &checks);
    assert_eq!(s0, ClaimStatus::Unverified, "{checks:?}");
    checks.push(CheckOutcome {
        method: CheckMethod::Judge,
        verdict: CheckVerdict::Contradicted,
        basis: Basis::Judged,
        code: "judge_contradicted",
        ref_ordinal: None,
        advisory: true,
        detail: json!({}),
    });
    let (s1, c1, f1) = report::settle(true, &checks);
    assert_eq!((s1, c1), (s0, c0));
    assert!(f0.is_empty());
    assert_eq!(f1, ["ai_possible_mismatch"]);
    let mut result = claim(1, s1, c1);
    result.flags = f1;
    result.checks = checks;
    let (report, _) = report::build(EvidenceReportId::new(), artifact(), &[result]);
    let shown = &report.claims[0];
    assert!(shown.checks.last().unwrap().advisory);
    assert_eq!(shown.flags, ["ai_possible_mismatch"]);
    let json = serde_json::to_string(&report).unwrap();
    assert_eq!(json.matches("ai_possible_mismatch").count(), 1);
    assert!(
        !has_key(&serde_json::to_value(&report).unwrap(), "judge"),
        "{json}"
    );
}

#[test]
fn report_counts_and_missing_follow_the_claims() {
    let claims = [
        claim(0, ClaimStatus::Passed, "checked"),
        claim(1, ClaimStatus::Failed, "number_mismatch"),
        claim(2, ClaimStatus::Unverified, "uncited"),
        claim(3, ClaimStatus::Unverified, "claim_cap"),
        claim(4, ClaimStatus::Unverified, "source_deleted"),
    ];
    let id = EvidenceReportId::new();
    let (report, counts) = report::build(id, artifact(), &claims);
    assert_eq!((counts.passed, counts.failed, counts.unverified), (1, 1, 3));
    assert_eq!(report.missing, [2, 3, 4]);
    let value = serde_json::to_value(&report).unwrap();
    assert_eq!(value["outcome"], "report");
    assert_eq!(value["reportId"], json!(id));
    assert_eq!(value["verifierVersion"], 1);
    assert!(value["artifact"]["gridcraftCheck"].is_null());
    assert_eq!(value["claims"][1]["status"], "failed");
}

#[test]
fn deleted_source_overrides_a_live_contradiction() {
    let (a, b, c) = (ArtifactId::new(), ArtifactId::new(), ArtifactId::new());
    let mut claim = claim(1, ClaimStatus::Failed, "number_mismatch");
    claim.refs = vec![ref_result(a, 0), ref_result(b, 1)];
    claim.refs[1].hidden = true;
    claim.refs[1].instruction_like = true;
    claim.checks = vec![check(
        CheckMethod::Number,
        CheckVerdict::Contradicted,
        "number_mismatch",
        Some(0),
    )];
    assert_eq!(report::settle(true, &claim.checks).0, ClaimStatus::Failed);

    let mut other = claim.clone();
    assert!(!report::redact_deleted(&mut other, &BTreeSet::from([c])));
    assert_eq!(other, claim);

    assert!(report::redact_deleted(&mut claim, &BTreeSet::from([b])));
    assert_eq!(claim.text, "[deleted]");
    assert_eq!(
        (claim.status, claim.code),
        (ClaimStatus::Unverified, "source_deleted")
    );
    assert!(claim.flags.is_empty());
    assert_eq!(claim.checks.len(), 1);
    let only = &claim.checks[0];
    assert_eq!(
        (
            only.method,
            only.verdict,
            only.code,
            only.ref_ordinal,
            only.advisory
        ),
        (
            CheckMethod::Resolve,
            CheckVerdict::Inconclusive,
            "source_deleted",
            Some(1),
            false
        )
    );
    assert_eq!(only.detail, json!({"redacted": true}));
    assert!(claim.refs.iter().all(|r| r.exact.is_none()));
    assert_eq!(claim.refs[1].display, "");
    assert_eq!(claim.refs[1].reason, Some("source_deleted"));
    assert!(claim.refs[1].deleted && !claim.refs[0].deleted);
    assert!(!claim.refs[1].hidden && !claim.refs[1].instruction_like);
    assert_ne!(claim.refs[0].display, "");
    assert!(
        serde_json::to_value(&claim.refs[0])
            .unwrap()
            .get("deleted")
            .is_none()
    );
    assert_eq!(
        serde_json::to_value(&claim.refs[1]).unwrap()["deleted"],
        true
    );
    assert_eq!(
        report::settle(true, &claim.checks),
        (ClaimStatus::Unverified, "source_deleted", vec![])
    );
}

#[test]
fn ref_views_hide_quotes_of_hidden_stale_and_deleted_refs() {
    let q = |quality| report::ref_view(&ok("x", quality));
    let quote = || Some("x".to_owned());
    assert_eq!(q(RefQuality::Full), (quote(), false, false, None));
    assert_eq!(
        q(RefQuality::Generated),
        (quote(), false, false, Some("source_generated"))
    );
    assert_eq!(
        q(RefQuality::InstructionLike),
        (quote(), false, true, Some("instruction_like_source"))
    );
    assert_eq!(
        q(RefQuality::SuspectLayer("x")),
        (quote(), false, false, Some("suspect_text_layer"))
    );
    assert_eq!(
        q(RefQuality::Hidden),
        (None, true, false, Some("hidden_source"))
    );
    assert_eq!(
        q(RefQuality::Deleted),
        (None, false, false, Some("source_deleted"))
    );
    assert_eq!(
        report::ref_view(&ResolvedRef::Stale { code: "stale" }),
        (None, false, false, Some("stale"))
    );
}

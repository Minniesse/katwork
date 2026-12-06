//! The evidence report a verification pass builds from records (SP2a Task 12): one entry per
//! claim with its status, checks and refs. Code builds every field; the claim text is the only
//! text from a model. The structs here are pure data and the functions pure, so a test can run
//! them without a database.
use std::collections::BTreeSet;

use serde::Serialize;

use super::{
    claim::ClaimKind,
    verify::{
        Basis, CheckMethod, CheckOutcome, CheckVerdict, ClaimStatus, RefQuality, ResolvedRef,
        VERIFIER_VERSION, flags, roll_up,
    },
};
use crate::{
    artifacts::GridcraftCheck,
    ids::{ArtifactId, CitationId, ClaimId, EvidenceReportId},
};

/// The first claims of a version, in ordinal order, that a pass compares; the rest are
/// `claim_cap` (a founder decision of 2026-12-02).
pub const MAX_CHECKED_CLAIMS: usize = 500;
/// What a claim citing a deleted file shows in place of its text.
pub const DELETED_TEXT: &str = "[deleted]";

/// A claim's ref as the report shows it. Deleted, hidden and stale refs show no quote, only a
/// safe locator (`display`) and the reason.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RefResult {
    pub citation_id: CitationId,
    pub display: String,
    pub file_id: ArtifactId,
    pub version: i32,
    pub sha256: String,
    pub exact: Option<String>,
    pub generated: bool,
    pub hidden: bool,
    pub instruction_like: bool,
    pub reason: Option<&'static str>,
    /// Set on a ref to a deleted source; serialized only when true.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub deleted: bool,
}

/// One claim's outcome in one pass: what is stored and what the report and the tool show.
#[derive(Debug, Clone, PartialEq)]
pub struct ClaimResult {
    pub claim_id: ClaimId,
    pub ordinal: u32,
    pub kind: ClaimKind,
    pub text: String,
    pub location: String,
    pub cited: bool,
    pub status: ClaimStatus,
    pub code: &'static str,
    pub flags: Vec<&'static str>,
    pub checks: Vec<CheckOutcome>,
    pub refs: Vec<RefResult>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EvidenceReport {
    pub outcome: &'static str,
    pub report_id: EvidenceReportId,
    pub artifact: ReportArtifact,
    pub verifier_version: u32,
    pub counts: Counts,
    pub claims: Vec<ReportClaim>,
    pub missing: Vec<u32>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReportArtifact {
    pub id: ArtifactId,
    pub name: String,
    pub version: i32,
    pub sha256: String,
    pub gridcraft_check: Option<GridcraftCheck>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Counts {
    pub passed: u32,
    pub failed: u32,
    pub unverified: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReportClaim {
    pub ordinal: u32,
    pub text: String,
    pub kind: ClaimKind,
    pub status: ClaimStatus,
    pub code: &'static str,
    pub location: String,
    pub flags: Vec<&'static str>,
    pub checks: Vec<ReportCheck>,
    pub refs: Vec<RefResult>,
}

/// A check as the report shows it: no `detail` (the values compared stay in `claim_checks`) and
/// no `judge` until the judge task adds it.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReportCheck {
    pub method: CheckMethod,
    pub verdict: CheckVerdict,
    pub basis: Basis,
    pub code: &'static str,
    pub advisory: bool,
    pub ref_ordinal: Option<u32>,
}

/// A claim's status, code and flags from its checks.
pub fn settle(
    cited: bool,
    checks: &[CheckOutcome],
) -> (ClaimStatus, &'static str, Vec<&'static str>) {
    let (status, code) = roll_up(cited, checks);
    (status, code, flags(checks))
}

/// What a ref shows by its live state: `(exact, hidden, instruction_like, reason)`. Hidden,
/// stale and deleted refs show no quote.
pub fn ref_view(r: &ResolvedRef) -> (Option<String>, bool, bool, Option<&'static str>) {
    let ResolvedRef::Ok { exact, quality, .. } = r else {
        return (None, false, false, Some("stale"));
    };
    let quote = Some(exact.clone());
    match quality {
        RefQuality::Full | RefQuality::Ocr { .. } => (quote, false, false, None),
        RefQuality::Generated => (quote, false, false, Some("source_generated")),
        RefQuality::InstructionLike => (quote, false, true, Some("instruction_like_source")),
        RefQuality::SuspectLayer(_) => (quote, false, false, Some("suspect_text_layer")),
        RefQuality::Hidden => (None, true, false, Some("hidden_source")),
        RefQuality::Deleted => (None, false, false, Some("source_deleted")),
    }
}

/// The status counts of the claims and the ordinals of the unverified ones, in order.
pub fn tally(claims: &[ClaimResult]) -> (Counts, Vec<u32>) {
    let mut counts = Counts {
        passed: 0,
        failed: 0,
        unverified: 0,
    };
    let mut missing = Vec::new();
    for c in claims {
        match c.status {
            ClaimStatus::Passed => counts.passed += 1,
            ClaimStatus::Failed => counts.failed += 1,
            ClaimStatus::Unverified => {
                counts.unverified += 1;
                missing.push(c.ordinal);
            }
        }
    }
    (counts, missing)
}

/// Builds the report and its counts from the claims, in the writer's ordinal order.
pub fn build(
    report_id: EvidenceReportId,
    artifact: ReportArtifact,
    claims: &[ClaimResult],
) -> (EvidenceReport, Counts) {
    let (counts, missing) = tally(claims);
    let claims = claims
        .iter()
        .map(|c| ReportClaim {
            ordinal: c.ordinal,
            text: c.text.clone(),
            kind: c.kind,
            status: c.status,
            code: c.code,
            location: c.location.clone(),
            flags: c.flags.clone(),
            checks: c
                .checks
                .iter()
                .map(|k| ReportCheck {
                    method: k.method,
                    verdict: k.verdict,
                    basis: k.basis,
                    code: k.code,
                    advisory: k.advisory,
                    ref_ordinal: k.ref_ordinal,
                })
                .collect(),
            refs: c.refs.clone(),
        })
        .collect();
    let report = EvidenceReport {
        outcome: "report",
        report_id,
        artifact,
        verifier_version: VERIFIER_VERSION,
        counts,
        claims,
        missing,
    };
    (report, counts)
}

/// A claim with a ref to a deleted source is always `unverified` / `source_deleted`, even when a
/// live ref contradicts it: its text is `[deleted]`, it keeps no flags, its checks are one
/// redacted `Resolve` check per deleted ref, and no ref shows a quote. Returns whether it
/// applied; a claim with no ref to a deleted source is left untouched.
pub fn redact_deleted(claim: &mut ClaimResult, deleted: &BTreeSet<ArtifactId>) -> bool {
    if !claim.refs.iter().any(|r| deleted.contains(&r.file_id)) {
        return false;
    }
    DELETED_TEXT.clone_into(&mut claim.text);
    claim.status = ClaimStatus::Unverified;
    claim.code = "source_deleted";
    claim.flags = vec![];
    claim.checks = claim
        .refs
        .iter()
        .enumerate()
        .filter(|(_, r)| deleted.contains(&r.file_id))
        .map(|(i, _)| CheckOutcome {
            method: CheckMethod::Resolve,
            verdict: CheckVerdict::Inconclusive,
            basis: Basis::None,
            code: "source_deleted",
            ref_ordinal: Some(u32::try_from(i).unwrap_or(u32::MAX)),
            advisory: false,
            detail: serde_json::json!({"redacted": true}),
        })
        .collect();
    for r in &mut claim.refs {
        r.exact = None;
        if deleted.contains(&r.file_id) {
            r.display.clear();
            // Nothing classified from deleted text survives, whenever the file was deleted.
            r.hidden = false;
            r.instruction_like = false;
            r.reason = Some("source_deleted");
            r.deleted = true;
        }
    }
    true
}

/// What the evidence route serves for one file version.
pub enum Latest {
    /// The stored report, as written.
    Report(serde_json::Value),
    /// The newest pass could not run.
    Unavailable { code: String },
}

/// The newest row of version `version` of `artifact_id`, in record order. A missing row, a
/// version of another workspace, and a deleted file are `NotFound`.
pub async fn latest(
    pool: &sqlx::PgPool,
    tenant: &crate::tenancy::Tenant,
    artifact_id: ArtifactId,
    version: i32,
) -> Result<Latest, crate::error::KatError> {
    let row: Option<(String, Option<String>, Option<serde_json::Value>)> =
        crate::db::guarded(pool, async |conn| {
            Ok(sqlx::query_as(
                "SELECT e.outcome, e.code, e.report FROM evidence_reports e
                 JOIN artifact_versions v ON v.id = e.artifact_version_id AND v.workspace_id = e.workspace_id
                 JOIN artifacts a ON a.id = v.artifact_id AND a.workspace_id = v.workspace_id
                 WHERE e.workspace_id = $1 AND a.id = $2 AND v.version = $3 AND a.deleted_at IS NULL
                 ORDER BY e.created_at DESC, e.id DESC LIMIT 1",
            )
            .bind(tenant.workspace_id())
            .bind(artifact_id)
            .bind(version)
            .fetch_optional(conn)
            .await?)
        })
        .await?;
    match row {
        Some((outcome, _, Some(report))) if outcome == "report" => Ok(Latest::Report(report)),
        Some((_, Some(code), _)) => Ok(Latest::Unavailable { code }),
        _ => Err(crate::error::KatError::NotFound),
    }
}

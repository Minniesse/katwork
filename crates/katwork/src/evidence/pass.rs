//! The verification pass (SP2a Task 12): a written output's claims are checked against the
//! sources they cite, by code and never by a model, and the result is appended as one evidence
//! report with every check it ran, or as an explicit `unavailable` outcome.
//!
//! Three steps, then one locked transaction. Step 1 reads the version's claims and refs with no
//! lock. Step 2 reads each needed source's bytes, extracts them once and binds every ref to the
//! fresh block. Steps 3 and 4 are pure: `check_claim` and `roll_up`. The transaction locks the
//! output and every cited source `FOR SHARE` in one ascending pass (the artifact lock contract),
//! rechecks each source's deletion and Space under that lock, redacts every claim that cites a
//! deleted source, and only then inserts, so a pass racing a deletion stores no text of the file.
use std::{collections::BTreeSet, time::Duration};

use sqlx::{Connection, PgConnection, PgPool};
use tokio_util::sync::CancellationToken;

use crate::{
    agent::ExtractFn,
    artifacts::{BlobStore, store},
    db,
    docs::DocPool,
    error::KatError,
    events::{EvidenceEvent, EvidenceOutcomeKind},
    fence::{self, Fence},
    ids::{ArtifactId, ArtifactVersionId, ClaimCheckId, EvidenceReportId, JobId, RunId, SpaceId},
    tenancy::Tenant,
};

use super::{
    report::{self, ClaimResult, Counts, MAX_CHECKED_CLAIMS, RefResult, ReportArtifact},
    scan_ctx,
    verify::{CheckOutcome, ClaimInput, ResolvedRef, VERIFIER_VERSION, check_claim},
};

mod bind;
mod load;

use load::Loaded;

/// How much of the run's deadline `verify_run` holds back for recording an unavailable outcome:
/// this, or a quarter of what is left, whichever is smaller.
const BOOKKEEPING_RESERVE: Duration = Duration::from_secs(2);

/// What a pass needs. `deadline` bounds the blob reads, the pool's work and the locked
/// transaction's lock waits (R3); `extract` is the document reader.
#[derive(Clone, Copy)]
pub struct PassEnv<'a> {
    pub pool: &'a PgPool,
    pub tenant: &'a Tenant,
    pub blobs: &'a dyn BlobStore,
    pub docs: &'a DocPool,
    pub extract: &'a ExtractFn,
    pub fence: Option<Fence>,
    pub run_id: Option<RunId>,
    pub job_id: Option<JobId>,
    pub lock_timeout: Duration,
    pub cancel: &'a CancellationToken,
    pub deadline: Option<tokio::time::Instant>,
    /// The Space the output belongs to: the load leaves out a source of any other Space, so its
    /// text and bytes are never opened. `None` only for a pass with no Space to name.
    pub space_id: Option<SpaceId>,
    /// The most bytes of block text one pass may hold at once across every bound ref; more is
    /// `VerificationUnavailable`, so memory is bounded however many refs cite one large block.
    pub bound_bytes: u64,
    /// The identity of this attempt's row: the report and its `unavailable` fallback share it, so
    /// the primary key lets only one of them exist. `None` draws a fresh one.
    pub attempt: Option<EvidenceReportId>,
}

/// A stored row's outcome, counts and id.
type Prior = (
    String,
    Option<i32>,
    Option<i32>,
    Option<i32>,
    EvidenceReportId,
);

/// The default of `PassEnv::bound_bytes`.
pub const DEFAULT_BOUND_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq)]
pub struct EvidenceSummary {
    pub report_id: EvidenceReportId,
    pub artifact_id: ArtifactId,
    pub artifact_version_id: ArtifactVersionId,
    pub version: i32,
    pub name: String,
    pub passed: u32,
    pub failed: u32,
    pub unverified: u32,
}

#[derive(Debug, Clone, PartialEq)]
pub enum EvidenceOutcome {
    Report(EvidenceSummary),
    Unavailable {
        artifact_id: ArtifactId,
        artifact_version_id: ArtifactVersionId,
        version: i32,
        name: String,
        code: &'static str,
    },
}

impl EvidenceOutcome {
    /// The output version this outcome is about.
    pub fn version_id(&self) -> ArtifactVersionId {
        match self {
            Self::Report(s) => s.artifact_version_id,
            Self::Unavailable {
                artifact_version_id,
                ..
            } => *artifact_version_id,
        }
    }

    /// The `katwork.evidence` event: `reportId` and the counts exactly for a report, `code`
    /// exactly for an unavailable outcome.
    pub fn event(&self, run_id: RunId, job_id: JobId) -> EvidenceEvent {
        match self {
            Self::Report(s) => EvidenceEvent {
                run_id,
                job_id,
                outcome: EvidenceOutcomeKind::Report,
                artifact_id: s.artifact_id,
                artifact_version_id: s.artifact_version_id,
                version: s.version,
                name: s.name.clone(),
                report_id: Some(s.report_id),
                passed: Some(s.passed),
                failed: Some(s.failed),
                unverified: Some(s.unverified),
                code: None,
            },
            Self::Unavailable {
                artifact_id,
                artifact_version_id,
                version,
                name,
                code,
            } => EvidenceEvent {
                run_id,
                job_id,
                outcome: EvidenceOutcomeKind::Unavailable,
                artifact_id: *artifact_id,
                artifact_version_id: *artifact_version_id,
                version: *version,
                name: name.clone(),
                report_id: None,
                passed: None,
                failed: None,
                unverified: None,
                code: Some((*code).to_owned()),
            },
        }
    }
}

/// What `check_artifact` shows: every claim's result after the locked recheck, and the target's
/// Space.
pub struct Checked {
    pub target_space: SpaceId,
    pub claims: Vec<ClaimResult>,
    pub counts: Counts,
}

/// Steps 1 to 4: the claims' results before the locked recheck.
async fn prepare(
    env: &PassEnv<'_>,
    version: ArtifactVersionId,
) -> Result<(Loaded, Vec<ClaimResult>), KatError> {
    let loaded = load::load(env.pool, env.tenant, env.space_id, env.bound_bytes, version).await?;
    let expected = env.space_id.unwrap_or(loaded.target.space_id);
    let bound = bind::bind(env, expected, &loaded.claims).await?;
    let claims = results(env, &loaded, bound)?;
    Ok((loaded, claims))
}

fn results(
    env: &PassEnv<'_>,
    loaded: &Loaded,
    bound: Vec<Vec<ResolvedRef>>,
) -> Result<Vec<ClaimResult>, KatError> {
    let ctx = scan_ctx();
    let mut bound = bound.into_iter();
    let mut out = Vec::with_capacity(loaded.claims.len());
    for (i, claim) in loaded.claims.iter().enumerate() {
        // Cooperative deadline check: the comparison runs outside the transaction.
        if i % 16 == 0
            && env
                .deadline
                .is_some_and(|d| tokio::time::Instant::now() >= d)
        {
            return Err(KatError::VerificationUnavailable);
        }
        out.push({
            let admitted = i < MAX_CHECKED_CLAIMS;
            let resolved = if admitted {
                bound.next().unwrap_or_default()
            } else {
                vec![]
            };
            let refs: Vec<RefResult> = claim
                .refs
                .iter()
                .enumerate()
                .map(|(k, lr)| {
                    let (exact, hidden, instruction_like, reason) = match resolved.get(k) {
                        Some(r) => report::ref_view(r),
                        None => (None, false, false, Some("claim_cap")),
                    };
                    RefResult {
                        citation_id: lr.citation_id,
                        display: lr.display.clone(),
                        file_id: lr.source_artifact_id,
                        version: lr.source_version,
                        sha256: lr.source_sha256.clone(),
                        exact,
                        generated: lr.source_role == "output",
                        hidden,
                        instruction_like,
                        reason,
                        deleted: false,
                    }
                })
                .collect();
            let (checks, status, code, flags) = if admitted {
                let input = ClaimInput {
                    kind: claim.kind,
                    text: claim.text.clone(),
                    cited: claim.cited,
                    derive: claim.derive.clone(),
                    refs: resolved,
                };
                let checks = check_claim(&input, &ctx);
                let (status, code, flags) = report::settle(claim.cited, &checks);
                (checks, status, code, flags)
            } else {
                (
                    vec![],
                    super::verify::ClaimStatus::Unverified,
                    "claim_cap",
                    vec![],
                )
            };
            ClaimResult {
                claim_id: claim.id,
                ordinal: claim.ordinal,
                kind: claim.kind,
                text: claim.text.clone(),
                location: claim.location.clone(),
                cited: claim.cited,
                status,
                code,
                flags,
                checks,
                refs,
            }
        });
    }
    Ok(out)
}

/// The locked recheck, inside the caller's transaction: locks the target and every cited source,
/// refuses a missing or deleted target (`NotFound`) and a source that is missing or in another
/// Space (`VerificationUnavailable`), and redacts every claim that cites a deleted source,
/// whenever it was deleted. Returns the target's Space.
async fn finalize_on(
    conn: &mut PgConnection,
    env: &PassEnv<'_>,
    loaded: &Loaded,
    claims: &mut [ClaimResult],
) -> Result<SpaceId, KatError> {
    let target = loaded.target.artifact_id;
    let mut ids: BTreeSet<ArtifactId> = BTreeSet::from([target]);
    let mut deleted_at_read: BTreeSet<ArtifactId> = BTreeSet::new();
    for r in loaded.claims.iter().flat_map(|c| &c.refs) {
        ids.insert(r.source_artifact_id);
        if r.source_deleted {
            deleted_at_read.insert(r.source_artifact_id);
        }
    }
    let ids: Vec<ArtifactId> = ids.into_iter().collect();
    let locked = store::lock_for_pass_on(conn, env.tenant, &ids).await?;
    // The Space this pass is authorized for: the one the caller named, else the target's own at
    // load. The target and every source must still be in it under the lock.
    let expected = env.space_id.unwrap_or(loaded.target.space_id);
    let own = match locked.get(&target) {
        Some(row) if !row.deleted && row.space_id == expected => *row,
        Some(row) if !row.deleted => return Err(KatError::VerificationUnavailable),
        _ => return Err(KatError::NotFound),
    };
    let mut deleted = deleted_at_read;
    for id in ids.iter().filter(|id| **id != target) {
        let row = locked.get(id).ok_or(KatError::VerificationUnavailable)?;
        if row.space_id != expected {
            return Err(KatError::VerificationUnavailable);
        }
        if row.deleted {
            deleted.insert(*id);
        }
    }
    for claim in claims.iter_mut() {
        report::redact_deleted(claim, &deleted);
    }
    Ok(own.space_id)
}

/// The lease and the cancellation token, read after the last statement that can wait and before
/// a commit: a pass or an `unavailable` record that lost either writes nothing.
async fn authority(conn: &mut PgConnection, env: &PassEnv<'_>) -> Result<(), KatError> {
    if let Some(f) = &env.fence {
        fence::check(conn, f).await?;
    }
    if env.cancel.is_cancelled() {
        return Err(KatError::VerificationUnavailable);
    }
    Ok(())
}

/// Runs `work` under the pass deadline: a pass that outlives it is `VerificationUnavailable`,
/// whoever calls it.
async fn within<T>(
    env: &PassEnv<'_>,
    work: impl std::future::Future<Output = Result<T, KatError>>,
) -> Result<T, KatError> {
    match env.deadline {
        Some(at) => tokio::time::timeout_at(at, work)
            .await
            .unwrap_or(Err(KatError::VerificationUnavailable)),
        None => work.await,
    }
}

/// A pass: appends one report and its checks, or fails with nothing stored. It stops at
/// `env.deadline`, in its CPU work and its SQL alike.
pub async fn verify_version(
    env: &PassEnv<'_>,
    version: ArtifactVersionId,
) -> Result<EvidenceSummary, KatError> {
    within(env, verify_inner(env, version)).await
}

async fn verify_inner(
    env: &PassEnv<'_>,
    version: ArtifactVersionId,
) -> Result<EvidenceSummary, KatError> {
    let (loaded, mut claims) = prepare(env, version).await?;
    let report_id = env.attempt.unwrap_or_default();
    let counts = db::guarded(env.pool, async |conn| {
        let mut tx = conn.begin().await?;
        db::set_lock_timeout(&mut tx, env.lock_timeout).await?;
        if let Some(f) = &env.fence {
            fence::check(&mut tx, f).await?;
        }
        finalize_on(&mut tx, env, &loaded, &mut claims).await?;
        // The lock waits may have outlived the lease.
        if let Some(f) = &env.fence {
            fence::check(&mut tx, f).await?;
        }
        if env.cancel.is_cancelled() {
            return Err(KatError::VerificationUnavailable);
        }
        let t = &loaded.target;
        let (report, counts) = report::build(
            report_id,
            ReportArtifact {
                id: t.artifact_id,
                name: t.name.clone(),
                version: t.version,
                sha256: t.sha256.clone(),
                gridcraft_check: t.gridcraft_check,
            },
            &claims,
        );
        let json = serde_json::to_string(&report).map_err(|_| KatError::VerificationUnavailable)?;
        // The report is held once more as text: it is part of the pass's byte bound.
        if u64::try_from(json.len()).unwrap_or(u64::MAX) > env.bound_bytes {
            return Err(KatError::VerificationUnavailable);
        }
        sqlx::query(
            "INSERT INTO evidence_reports (id, workspace_id, artifact_version_id, job_id, run_id,
                 outcome, code, verifier_version, passed, failed, unverified, report)
             VALUES ($1, $2, $3, $4, $5, 'report', NULL, $6, $7, $8, $9, $10::jsonb)",
        )
        .bind(report_id)
        .bind(env.tenant.workspace_id())
        .bind(version)
        .bind(env.job_id)
        .bind(env.run_id)
        .bind(i32::try_from(VERIFIER_VERSION).unwrap_or(i32::MAX))
        .bind(i32::try_from(counts.passed).unwrap_or(i32::MAX))
        .bind(i32::try_from(counts.failed).unwrap_or(i32::MAX))
        .bind(i32::try_from(counts.unverified).unwrap_or(i32::MAX))
        .bind(json)
        .execute(&mut *tx)
        .await?;
        insert_checks(&mut tx, env, report_id, &claims).await?;
        // After the last statement that can wait: the lease and the token once more.
        authority(&mut tx, env).await?;
        tx.commit().await?;
        Ok(counts)
    })
    .await?;
    Ok(EvidenceSummary {
        report_id,
        artifact_id: loaded.target.artifact_id,
        artifact_version_id: version,
        version: loaded.target.version,
        name: loaded.target.name,
        passed: counts.passed,
        failed: counts.failed,
        unverified: counts.unverified,
    })
}

/// `U+0000` is not allowed in a JSONB string; the values compared never hold it.
fn scrub(value: &mut serde_json::Value) {
    match value {
        serde_json::Value::String(s) if s.contains('\0') => *s = s.replace('\0', "\u{FFFD}"),
        serde_json::Value::Array(items) => items.iter_mut().for_each(scrub),
        serde_json::Value::Object(map) => map.values_mut().for_each(scrub),
        _ => {}
    }
}

async fn insert_checks(
    conn: &mut PgConnection,
    env: &PassEnv<'_>,
    report_id: EvidenceReportId,
    claims: &[ClaimResult],
) -> Result<(), KatError> {
    let checks: Vec<(&ClaimResult, &CheckOutcome)> = claims
        .iter()
        .flat_map(|c| c.checks.iter().map(move |k| (c, k)))
        .collect();
    if checks.is_empty() {
        return Ok(());
    }
    let details: Vec<String> = checks
        .iter()
        .map(|(_, k)| {
            let mut detail = k.detail.clone();
            scrub(&mut detail);
            serde_json::to_string(&detail).unwrap_or_else(|_| "{}".into())
        })
        .collect();
    sqlx::query(
        "INSERT INTO claim_checks (id, workspace_id, report_id, claim_id, ref_ordinal, method,
             verdict, basis, code, detail, origin, advisory, verifier_version)
         SELECT u.id, $1, $2, u.claim_id, u.ref_ordinal, u.method, u.verdict, u.basis, u.code,
                u.detail::jsonb, 'harness', u.advisory, $3
         FROM UNNEST($4::uuid[], $5::uuid[], $6::int[], $7::text[], $8::text[], $9::text[],
                     $10::text[], $11::text[], $12::bool[])
              AS u(id, claim_id, ref_ordinal, method, verdict, basis, code, detail, advisory)",
    )
    .bind(env.tenant.workspace_id())
    .bind(report_id)
    .bind(i32::try_from(VERIFIER_VERSION).unwrap_or(i32::MAX))
    .bind(
        checks
            .iter()
            .map(|_| ClaimCheckId::new().0)
            .collect::<Vec<_>>(),
    )
    .bind(checks.iter().map(|(c, _)| c.claim_id.0).collect::<Vec<_>>())
    .bind(
        checks
            .iter()
            .map(|(_, k)| k.ref_ordinal.map(|o| i32::try_from(o).unwrap_or(i32::MAX)))
            .collect::<Vec<_>>(),
    )
    .bind(
        checks
            .iter()
            .map(|(_, k)| k.method.wire())
            .collect::<Vec<_>>(),
    )
    .bind(
        checks
            .iter()
            .map(|(_, k)| k.verdict.wire())
            .collect::<Vec<_>>(),
    )
    .bind(
        checks
            .iter()
            .map(|(_, k)| k.basis.wire())
            .collect::<Vec<_>>(),
    )
    .bind(checks.iter().map(|(_, k)| k.code).collect::<Vec<_>>())
    .bind(details)
    .bind(checks.iter().map(|(_, k)| k.advisory).collect::<Vec<_>>())
    .execute(conn)
    .await?;
    Ok(())
}

/// `check_artifact`'s pass: steps 1 to 4 and the locked recheck, storing nothing.
pub async fn check_only(
    env: &PassEnv<'_>,
    version: ArtifactVersionId,
) -> Result<Checked, KatError> {
    within(env, check_inner(env, version)).await
}

async fn check_inner(env: &PassEnv<'_>, version: ArtifactVersionId) -> Result<Checked, KatError> {
    let (loaded, mut claims) = prepare(env, version).await?;
    let target_space = db::guarded(env.pool, async |conn| {
        let mut tx = conn.begin().await?;
        db::set_lock_timeout(&mut tx, env.lock_timeout).await?;
        let space = finalize_on(&mut tx, env, &loaded, &mut claims).await?;
        drop(tx); // rolls back: nothing was written
        Ok(space)
    })
    .await?;
    let (counts, _) = report::tally(&claims);
    Ok(Checked {
        target_space,
        claims,
        counts,
    })
}

/// Appends the explicit `unavailable` outcome for a version whose pass failed, under the
/// attempt's own id (`env.attempt`): the primary key serializes it with the pass's report, so one
/// attempt never has both rows. Whichever committed first wins, and its outcome is returned. After
/// the lock wait and again before the commit it rechecks the lease, the cancellation token and
/// the Space; a commit whose answer is lost is resolved by reading the attempt's row back.
pub async fn record_unavailable(
    env: &PassEnv<'_>,
    version: ArtifactVersionId,
) -> Result<EvidenceOutcome, KatError> {
    let attempt = env.attempt.unwrap_or_default();
    let code = "verification_unavailable";
    db::guarded(env.pool, async |conn| {
        let mut tx = conn.begin().await?;
        db::set_lock_timeout(&mut tx, env.lock_timeout).await?;
        test_hooks::record_attempt(&mut tx, env.deadline).await;
        if let Some(f) = &env.fence {
            fence::check(&mut tx, f).await?;
        }
        let target = load::read_target(&mut tx, env.tenant, env.space_id, version).await?;
        let locked = store::lock_for_pass_on(&mut tx, env.tenant, &[target.artifact_id]).await?;
        match locked.get(&target.artifact_id) {
            Some(row) if !row.deleted && env.space_id.is_none_or(|s| s == row.space_id) => {}
            _ => return Err(KatError::NotFound),
        }
        // The lock wait may have outlived the lease, or the run may have been cancelled.
        authority(&mut tx, env).await?;
        let outcome = |row: &Prior| {
            let n = |v: Option<i32>| u32::try_from(v.unwrap_or(0)).unwrap_or(0);
            if row.0 == "report" {
                EvidenceOutcome::Report(EvidenceSummary {
                    report_id: row.4,
                    artifact_id: target.artifact_id,
                    artifact_version_id: version,
                    version: target.version,
                    name: target.name.clone(),
                    passed: n(row.1),
                    failed: n(row.2),
                    unverified: n(row.3),
                })
            } else {
                EvidenceOutcome::Unavailable {
                    artifact_id: target.artifact_id,
                    artifact_version_id: version,
                    version: target.version,
                    name: target.name.clone(),
                    code,
                }
            }
        };
        // A row this run already committed for the version (a pass whose COMMIT was
        // acknowledged late) is the outcome; no second row is appended.
        if let Some(run) = env.run_id {
            let existing: Option<Prior> =
                sqlx::query_as(
                    "SELECT outcome, passed, failed, unverified, id FROM evidence_reports
                     WHERE workspace_id = $1 AND run_id = $2 AND artifact_version_id = $3
                     ORDER BY created_at DESC, id DESC LIMIT 1",
                )
                .bind(env.tenant.workspace_id())
                .bind(run)
                .bind(version)
                .fetch_optional(&mut *tx)
                .await?;
            if let Some(row) = existing {
                return Ok(outcome(&row));
            }
        }
        // The same id as the pass's report: an in-flight pass makes this wait for its end.
        let inserted = sqlx::query(
            "INSERT INTO evidence_reports (id, workspace_id, artifact_version_id, job_id, run_id,
                 outcome, code, verifier_version)
             VALUES ($1, $2, $3, $4, $5, 'unavailable', $6, $7)
             ON CONFLICT (id) DO NOTHING",
        )
        .bind(attempt)
        .bind(env.tenant.workspace_id())
        .bind(version)
        .bind(env.job_id)
        .bind(env.run_id)
        .bind(code)
        .bind(i32::try_from(VERIFIER_VERSION).unwrap_or(i32::MAX))
        .execute(&mut *tx)
        .await?;
        if inserted.rows_affected() == 0 {
            let row: Prior =
                sqlx::query_as(
                    "SELECT outcome, passed, failed, unverified, id FROM evidence_reports
                     WHERE workspace_id = $1 AND id = $2",
                )
                .bind(env.tenant.workspace_id())
                .bind(attempt)
                .fetch_one(&mut *tx)
                .await?;
            return Ok(outcome(&row));
        }
        authority(&mut tx, env).await?;
        let written = EvidenceOutcome::Unavailable {
            artifact_id: target.artifact_id,
            artifact_version_id: version,
            version: target.version,
            name: target.name.clone(),
            code,
        };
        match tx.commit().await {
            Ok(()) => Ok(written),
            // The answer to COMMIT was lost: read the attempt's own row back.
            Err(_) => {
                let committed = db::guarded(env.pool, async |c| {
                    Ok(sqlx::query_scalar::<_, bool>(
                        "SELECT EXISTS (SELECT 1 FROM evidence_reports WHERE workspace_id = $1 AND id = $2)",
                    )
                    .bind(env.tenant.workspace_id())
                    .bind(attempt)
                    .fetch_one(c)
                    .await?)
                })
                .await
                .unwrap_or(false);
                if committed {
                    Ok(written)
                } else {
                    Err(KatError::VerificationUnavailable)
                }
            }
        }
    })
    .await
}

/// The latest version of each artifact the run wrote.
pub async fn run_outputs(
    pool: &PgPool,
    tenant: &Tenant,
    run_id: RunId,
) -> Result<Vec<ArtifactVersionId>, KatError> {
    test_hooks::fault(tenant, test_hooks::Fault::Discovery)?;
    db::guarded(pool, async |conn| {
        Ok(sqlx::query_scalar(
            "SELECT DISTINCT ON (artifact_id) id FROM artifact_versions
             WHERE workspace_id = $1 AND run_id = $2 ORDER BY artifact_id, version DESC",
        )
        .bind(tenant.workspace_id())
        .bind(run_id)
        .fetch_all(conn)
        .await?)
    })
    .await
}

/// `verify_run_checked`'s outcomes alone.
pub async fn verify_run(
    env: &PassEnv<'_>,
    run_id: RunId,
) -> Result<Vec<EvidenceOutcome>, KatError> {
    verify_run_checked(env, run_id).await
}

/// A pass over each artifact the run wrote, inside one verification window that ends at
/// `env.deadline`, discovery of the outputs included: each output gets an equal share of what is
/// left, less a bookkeeping reserve so a timed-out pass can still record why. A pass that cannot
/// finish records `unavailable`; if that fails too, the output is left without an outcome here
/// and conclusion, which lists the run's outputs in its own fenced transaction, records and
/// publishes `unavailable` for it. A version deleted meanwhile records nothing. The only error is
/// `LeaseLost`.
pub async fn verify_run_checked(
    env: &PassEnv<'_>,
    run_id: RunId,
) -> Result<Vec<EvidenceOutcome>, KatError> {
    let listing = async {
        tokio::select! {
            biased;
            () = env.cancel.cancelled() => Err(KatError::VerificationUnavailable),
            listed = within(env, run_outputs(env.pool, env.tenant, run_id)) => listed,
        }
    };
    let versions = match listing.await {
        Ok(versions) => versions,
        Err(e) => {
            tracing::warn!(code = e.code(), "evidence_outputs_unreadable");
            return Ok(vec![]);
        }
    };
    let total = versions.len();
    let mut outcomes = Vec::new();
    for (k, version) in versions.into_iter().enumerate() {
        if env.cancel.is_cancelled() {
            break;
        }
        let (pass_deadline, slot_end) = match env.deadline {
            Some(d) => {
                let now = tokio::time::Instant::now();
                let left = d.saturating_duration_since(now);
                let slice = left / u32::try_from(total - k).unwrap_or(u32::MAX).max(1);
                (
                    Some(now + slice - BOOKKEEPING_RESERVE.min(slice / 4)),
                    Some(now + slice),
                )
            }
            None => (None, None),
        };
        // One identity for this output's report and its fallback.
        let attempt = Some(EvidenceReportId::new());
        let pass_env = PassEnv {
            deadline: pass_deadline,
            attempt,
            ..*env
        };
        let error = match verify_version(&pass_env, version).await {
            Ok(summary) => {
                outcomes.push(EvidenceOutcome::Report(summary));
                continue;
            }
            Err(KatError::NotFound) => continue,
            Err(KatError::LeaseLost) => return Err(KatError::LeaseLost),
            Err(_) if env.cancel.is_cancelled() => break,
            Err(e) => e,
        };
        tracing::warn!(code = error.code(), "evidence_pass_unavailable");
        let record_env = PassEnv {
            deadline: slot_end,
            attempt,
            ..*env
        };
        match within(&record_env, record_unavailable(&record_env, version)).await {
            Ok(outcome) => outcomes.push(outcome),
            Err(KatError::LeaseLost) => return Err(KatError::LeaseLost),
            Err(e) => tracing::warn!(code = e.code(), "evidence_unavailable_unrecorded"),
        }
    }
    Ok(outcomes)
}

/// Pause points for race tests, as `store::test_hooks` does for the artifact lock.
#[doc(hidden)]
pub mod test_hooks {
    use std::{future::Future, sync::Arc};

    use tokio::sync::Notify;

    /// `reached` is notified at the pause point, which then waits for `release`.
    #[derive(Clone)]
    pub struct Gate {
        pub reached: Arc<Notify>,
        pub release: Arc<Notify>,
    }

    tokio::task_local! {
        static AFTER_STEP_1: Gate;
        static AFTER_STEP_2: Gate;
    }

    /// Runs `fut` with a pause after step 1 (the claims and refs read), for it alone.
    #[doc(hidden)]
    pub async fn pause_after_step_1<F: Future>(gate: Gate, fut: F) -> F::Output {
        AFTER_STEP_1.scope(gate, fut).await
    }

    /// What the `unavailable` write reports when it starts: the deadline it was given and the
    /// backend its transaction runs on.
    #[doc(hidden)]
    #[derive(Clone, Copy, Debug)]
    pub struct RecordAttempt {
        pub deadline: Option<tokio::time::Instant>,
        pub backend_pid: i32,
    }

    #[derive(Clone)]
    struct RecordObserver {
        tx: tokio::sync::mpsc::UnboundedSender<RecordAttempt>,
        /// Called in the poll that reports, then the write waits forever.
        freeze: Option<fn()>,
    }

    tokio::task_local! {
        static RECORD_OBSERVER: RecordObserver;
    }

    /// Runs `fut` with the `unavailable` write reporting its start to `tx`, for it alone. Without
    /// it the report is skipped, so nothing changes for a caller that does not observe.
    #[doc(hidden)]
    pub async fn observe_record_attempts<F: Future>(
        tx: tokio::sync::mpsc::UnboundedSender<RecordAttempt>,
        fut: F,
    ) -> F::Output {
        RECORD_OBSERVER
            .scope(RecordObserver { tx, freeze: None }, fut)
            .await
    }

    /// As `observe_record_attempts`, and the write then calls `freeze` and waits forever, all in
    /// the poll that reports. A test passes `tokio::time::pause` there, so its paused clock sees
    /// only the deadline that bounds the record, whatever the host does after the report. The
    /// test resumes the clock.
    #[doc(hidden)]
    pub async fn freeze_at_record_attempts<F: Future>(
        tx: tokio::sync::mpsc::UnboundedSender<RecordAttempt>,
        freeze: fn(),
        fut: F,
    ) -> F::Output {
        RECORD_OBSERVER
            .scope(
                RecordObserver {
                    tx,
                    freeze: Some(freeze),
                },
                fut,
            )
            .await
    }

    /// Without an observer this returns at once: no statement, no wait. With one it names the
    /// backend with a statement of its own, after the write's own statements.
    pub(super) async fn record_attempt(
        conn: &mut sqlx::PgConnection,
        deadline: Option<tokio::time::Instant>,
    ) {
        let Ok(observer) = RECORD_OBSERVER.try_with(Clone::clone) else {
            return;
        };
        let backend_pid = sqlx::query_scalar("SELECT pg_backend_pid()")
            .fetch_one(conn)
            .await
            .expect("the backend pid of an observed record");
        if let Some(freeze) = observer.freeze {
            freeze();
        }
        // A closed channel means the observer is gone; the write goes on regardless.
        let _ = observer.tx.send(RecordAttempt {
            deadline,
            backend_pid,
        });
        if observer.freeze.is_some() {
            std::future::pending::<()>().await;
        }
    }

    /// Runs `fut` with a pause after step 2 (the sources read and bound), for it alone.
    #[doc(hidden)]
    pub async fn pause_after_step_2<F: Future>(gate: Gate, fut: F) -> F::Output {
        AFTER_STEP_2.scope(gate, fut).await
    }

    /// Where a test makes a statement fail, for one workspace.
    #[cfg(feature = "test-support")]
    #[derive(Clone, Copy, PartialEq, Eq)]
    pub enum Fault {
        /// The pass's first read of the claims and refs.
        Load,
        /// The listing of a run's outputs.
        Discovery,
    }

    /// Without the `test-support` feature the points exist and never fire.
    #[cfg(not(feature = "test-support"))]
    #[derive(Clone, Copy, PartialEq, Eq)]
    pub enum Fault {
        Load,
        Discovery,
    }

    #[cfg(feature = "test-support")]
    static FAULTS: std::sync::Mutex<Vec<(crate::ids::WorkspaceId, Fault)>> =
        std::sync::Mutex::new(Vec::new());

    /// Makes `point` fail with a database error for `workspace` only, so tests running in
    /// parallel in their own workspaces never see it.
    #[cfg(feature = "test-support")]
    pub fn fail(workspace: crate::ids::WorkspaceId, point: Fault) {
        FAULTS.lock().expect("faults").push((workspace, point));
    }

    #[cfg(feature = "test-support")]
    pub(super) fn fault(
        tenant: &crate::tenancy::Tenant,
        point: Fault,
    ) -> Result<(), crate::error::KatError> {
        let hit = FAULTS
            .lock()
            .expect("faults")
            .iter()
            .any(|(w, p)| *w == tenant.workspace_id() && *p == point);
        if hit {
            return Err(sqlx::Error::Protocol("injected fault".into()).into());
        }
        Ok(())
    }

    #[cfg(not(feature = "test-support"))]
    pub(super) fn fault(
        _: &crate::tenancy::Tenant,
        _: Fault,
    ) -> Result<(), crate::error::KatError> {
        Ok(())
    }

    pub(super) async fn after_step_1() {
        let Ok(gate) = AFTER_STEP_1.try_with(Gate::clone) else {
            return;
        };
        gate.reached.notify_one();
        gate.release.notified().await;
    }

    pub(super) async fn after_step_2() {
        let Ok(gate) = AFTER_STEP_2.try_with(Gate::clone) else {
            return;
        };
        gate.reached.notify_one();
        gate.release.notified().await;
    }
}

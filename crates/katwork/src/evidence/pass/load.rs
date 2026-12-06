//! Step 1 of a pass: the version's claims and refs, read in one short transaction with no locks.
use std::collections::BTreeMap;

use serde_json::{Value, json};
use sqlx::{Connection, PgConnection, PgPool, Row};

use super::test_hooks;
use crate::{
    artifacts::GridcraftCheck,
    db,
    error::KatError,
    evidence::{
        claim::{ClaimKind, Derive},
        source_ref::SourceRef,
    },
    ids::{ArtifactId, ArtifactVersionId, CitationId, ClaimId, SpaceId},
    tenancy::Tenant,
};

pub(super) struct Target {
    pub artifact_id: ArtifactId,
    pub version: i32,
    pub sha256: String,
    pub gridcraft_check: Option<GridcraftCheck>,
    pub name: String,
    pub space_id: SpaceId,
}

pub(super) struct LoadedRef {
    pub citation_id: CitationId,
    /// `None` when the stored JSON no longer parses as a `SourceRef`: the ref is stale.
    pub frozen: Option<SourceRef>,
    pub display: String,
    pub part: String,
    pub block_ordinal: u32,
    pub piece: u32,
    pub extractor: String,
    pub extractor_version: u32,
    pub text_sha256: String,
    pub source_version_id: ArtifactVersionId,
    pub source_artifact_id: ArtifactId,
    pub source_version: i32,
    pub source_sha256: String,
    pub source_bytes: u64,
    pub source_media: String,
    pub source_role: String,
    pub source_deleted: bool,
}

pub(super) struct LoadedClaim {
    pub id: ClaimId,
    pub ordinal: u32,
    pub kind: ClaimKind,
    pub text: String,
    pub location: String,
    pub cited: bool,
    pub derive: Option<Derive>,
    pub refs: Vec<LoadedRef>,
}

pub(super) struct Loaded {
    pub target: Target,
    pub claims: Vec<LoadedClaim>,
}

/// The version and its artifact, with no lock. A missing, foreign or deleted target is `NotFound`.
pub(super) async fn read_target(
    conn: &mut PgConnection,
    tenant: &Tenant,
    space: Option<SpaceId>,
    version: ArtifactVersionId,
) -> Result<Target, KatError> {
    let row = sqlx::query(
        "SELECT v.artifact_id, v.version, v.sha256, v.gridcraft_check, a.name, a.space_id,
                a.deleted_at IS NOT NULL AS deleted
         FROM artifact_versions v
         JOIN artifacts a ON a.id = v.artifact_id AND a.workspace_id = v.workspace_id
         WHERE v.workspace_id = $1 AND v.id = $2 AND ($3::uuid IS NULL OR a.space_id = $3)",
    )
    .bind(tenant.workspace_id())
    .bind(version)
    .bind(space)
    .fetch_optional(conn)
    .await?
    .ok_or(KatError::NotFound)?;
    if row.get::<bool, _>("deleted") {
        return Err(KatError::NotFound);
    }
    Ok(Target {
        artifact_id: row.get("artifact_id"),
        version: row.get("version"),
        sha256: row.get("sha256"),
        gridcraft_check: row.get("gridcraft_check"),
        name: row.get("name"),
        space_id: row.get("space_id"),
    })
}

/// An impossible record shape: fail closed.
fn unavailable<E>(_: E) -> KatError {
    KatError::VerificationUnavailable
}

pub(super) async fn load(
    pool: &PgPool,
    tenant: &Tenant,
    space: Option<SpaceId>,
    bound: u64,
    version: ArtifactVersionId,
) -> Result<Loaded, KatError> {
    super::test_hooks::fault(tenant, super::test_hooks::Fault::Load)?;
    let loaded = db::guarded(pool, async |conn| {
        let mut tx = conn.begin().await?;
        let workspace = tenant.workspace_id();
        let target = read_target(&mut tx, tenant, space, version).await?;
        // The claims' text is counted before any of it is read: a version whose claim text alone
        // would pass the byte bound is refused here, with no row loaded.
        let text_bytes: i64 = sqlx::query_scalar(
            "SELECT COALESCE(sum(octet_length(text)), 0)::bigint
             FROM claims WHERE workspace_id = $1 AND artifact_version_id = $2",
        )
        .bind(workspace)
        .bind(version)
        .fetch_one(&mut *tx)
        .await?;
        if u64::try_from(text_bytes).unwrap_or(u64::MAX) > bound {
            return Err(KatError::VerificationUnavailable);
        }
        let rows = sqlx::query(
            "SELECT id, ordinal, kind, text, location, cited, derive,
                    (SELECT count(*) FROM claim_refs r WHERE r.claim_id = claims.id) AS ref_count
             FROM claims WHERE workspace_id = $1 AND artifact_version_id = $2 ORDER BY ordinal",
        )
        .bind(workspace)
        .bind(version)
        .fetch_all(&mut *tx)
        .await?;
        let mut claims = Vec::with_capacity(rows.len());
        let mut at: BTreeMap<ClaimId, usize> = BTreeMap::new();
        let mut counts: Vec<i64> = Vec::with_capacity(rows.len().min(1 << 16));
        for row in rows {
            let kind: String = row.get("kind");
            let derive: Option<Value> = row.get("derive");
            let ordinal: i32 = row.get("ordinal");
            let id: ClaimId = row.get("id");
            at.insert(id, claims.len());
            counts.push(row.get("ref_count"));
            claims.push(LoadedClaim {
                id,
                ordinal: u32::try_from(ordinal).map_err(unavailable)?,
                kind: serde_json::from_value(json!(kind)).map_err(unavailable)?,
                text: row.get("text"),
                location: row.get("location"),
                cited: row.get("cited"),
                derive: derive
                    .map(serde_json::from_value)
                    .transpose()
                    .map_err(unavailable)?,
                refs: vec![],
            });
        }
        // Only the first claims are compared: a later claim's refs load their locators and
        // sources, never the frozen JSON. A source outside the expected Space is left out, and the
        // count check below fails the pass closed before any of its bytes are opened.
        let cutoff: i64 = claims
            .get(super::MAX_CHECKED_CLAIMS - 1)
            .map_or(i64::MAX, |c| i64::from(c.ordinal));
        // The frozen JSON of the compared refs is counted before any of it is read: a pass whose
        // refs would hold more than its byte bound is refused here, not after decoding them.
        let frozen_bytes: i64 = sqlx::query_scalar(
            "SELECT COALESCE(sum(octet_length(r.source_ref::text)), 0)::bigint
             FROM claim_refs r JOIN claims cl ON cl.id = r.claim_id AND cl.workspace_id = r.workspace_id
             WHERE r.workspace_id = $1 AND cl.artifact_version_id = $2 AND cl.ordinal <= $3",
        )
        .bind(workspace)
        .bind(version)
        .bind(cutoff)
        .fetch_one(&mut *tx)
        .await?;
        if u64::try_from(frozen_bytes.saturating_add(text_bytes)).unwrap_or(u64::MAX) > bound {
            return Err(KatError::VerificationUnavailable);
        }
        let refs = sqlx::query(
            "SELECT r.claim_id, r.ordinal, r.citation_id,
                    CASE WHEN cl.ordinal <= $3 THEN r.source_ref END AS source_ref, c.display,
                    s.part, s.ordinal AS block_ordinal, s.piece, s.extractor, s.extractor_version,
                    s.text_sha256, sv.id AS source_version_id, sv.artifact_id AS source_artifact_id,
                    sv.version AS source_version, sv.sha256 AS source_sha256,
                    sv.bytes AS source_bytes, sv.media_type AS source_media,
                    sa.role AS source_role, sa.deleted_at IS NOT NULL AS source_deleted
             FROM claim_refs r
             JOIN claims cl ON cl.id = r.claim_id AND cl.workspace_id = r.workspace_id
             JOIN citations c ON c.id = r.citation_id AND c.workspace_id = r.workspace_id
             JOIN source_spans s ON s.id = c.span_id AND s.workspace_id = c.workspace_id
             JOIN artifact_versions sv
               ON sv.id = s.artifact_version_id AND sv.workspace_id = s.workspace_id
             JOIN artifacts sa ON sa.id = sv.artifact_id AND sa.workspace_id = sv.workspace_id
             WHERE r.workspace_id = $1 AND cl.artifact_version_id = $2
               AND ($4::uuid IS NULL OR sa.space_id = $4)
             ORDER BY cl.ordinal, r.ordinal",
        )
        .bind(workspace)
        .bind(version)
        .bind(cutoff)
        .bind(space)
        .fetch_all(&mut *tx)
        .await?;
        for row in refs {
            let claim = at
                .get(&row.get::<ClaimId, _>("claim_id"))
                .copied()
                .ok_or(KatError::VerificationUnavailable)?;
            let claim = &mut claims[claim];
            // The ordinals of a claim's refs are exactly 0..n.
            let ordinal: i32 = row.get("ordinal");
            if usize::try_from(ordinal).ok() != Some(claim.refs.len()) {
                return Err(KatError::VerificationUnavailable);
            }
            let frozen: Option<Value> = row.get("source_ref");
            let u = |name: &str| -> Result<u32, KatError> {
                u32::try_from(row.get::<i32, _>(name)).map_err(unavailable)
            };
            claim.refs.push(LoadedRef {
                citation_id: row.get("citation_id"),
                frozen: frozen.and_then(|v| serde_json::from_value(v).ok()),
                display: row.get("display"),
                part: row.get("part"),
                block_ordinal: u("block_ordinal")?,
                piece: u("piece")?,
                extractor: row.get("extractor"),
                extractor_version: u("extractor_version")?,
                text_sha256: row.get("text_sha256"),
                source_version_id: row.get("source_version_id"),
                source_artifact_id: row.get("source_artifact_id"),
                source_version: row.get("source_version"),
                source_sha256: row.get("source_sha256"),
                source_bytes: u64::try_from(row.get::<i64, _>("source_bytes"))
                    .map_err(unavailable)?,
                source_media: row.get("source_media"),
                source_role: row.get("source_role"),
                source_deleted: row.get("source_deleted"),
            });
        }
        for (claim, expected) in claims.iter().zip(counts) {
            if i64::try_from(claim.refs.len()).ok() != Some(expected) {
                return Err(KatError::VerificationUnavailable);
            }
        }
        tx.commit().await?;
        Ok(Loaded { target, claims })
    })
    .await?;
    test_hooks::after_step_1().await;
    Ok(loaded)
}

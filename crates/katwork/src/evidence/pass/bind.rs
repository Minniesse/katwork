//! Step 2 of a pass: each needed source version is read from its blob, extracted once, and every
//! ref to it is bound to the fresh block and given its live quality. Nothing is cached: a warm
//! `read_file` cache never masks a tampered blob.
use std::collections::{BTreeMap, HashMap};

use super::{
    PassEnv,
    load::{LoadedClaim, LoadedRef},
    test_hooks,
};
use crate::{
    artifacts::{BlobRef, MediaType},
    db,
    docs::{Extracted, Locator},
    error::KatError,
    evidence::{
        instruction::block_instruction_like,
        report::MAX_CHECKED_CLAIMS,
        source_ref::{SourceRef, suspect_reason},
        span::{self, BlockKey},
        verify::{RefQuality, ResolvedRef, relocate},
    },
    ids::{ArtifactVersionId, SpaceId},
};

const STALE: ResolvedRef = ResolvedRef::Stale { code: "stale" };

fn deleted_ref() -> ResolvedRef {
    ResolvedRef::Ok {
        exact: String::new(),
        block_text: String::new(),
        quote_start: 0,
        quote_end: 0,
        unit_context: None,
        cell: None,
        sheet: None,
        quality: RefQuality::Deleted,
    }
}

/// The refs of the first claims, bound: `result[claim][ref]`. A source deleted at step 1 is never
/// read; a ref that cannot be bound is stale.
pub(super) async fn bind(
    env: &PassEnv<'_>,
    expected: SpaceId,
    claims: &[LoadedClaim],
) -> Result<Vec<Vec<ResolvedRef>>, KatError> {
    let admitted = &claims[..claims.len().min(MAX_CHECKED_CLAIMS)];
    let mut bound: Vec<Vec<ResolvedRef>> = admitted
        .iter()
        .map(|c| {
            c.refs
                .iter()
                .map(|r| {
                    if r.source_deleted {
                        deleted_ref()
                    } else {
                        STALE
                    }
                })
                .collect()
        })
        .collect();
    // Source versions in ascending id, each with the refs (claim, ref) that need it.
    let mut needed: BTreeMap<ArtifactVersionId, Vec<(usize, usize)>> = BTreeMap::new();
    for (c, claim) in admitted.iter().enumerate() {
        for (r, lr) in claim.refs.iter().enumerate() {
            if !lr.source_deleted && lr.frozen.is_some() {
                needed.entry(lr.source_version_id).or_default().push((c, r));
            }
        }
    }
    let mut spent: u64 = 0;
    for (_, at) in needed {
        let first = &admitted[at[0].0].refs[at[0].1];
        if env.cancel.is_cancelled() {
            return Err(KatError::VerificationUnavailable);
        }
        // A source deleted since step 1 is never read; the locked recheck redacts its claims.
        if deleted_now(env, first, expected).await? {
            for (c, r) in at {
                bound[c][r] = deleted_ref();
            }
            continue;
        }
        let extracted = match extract_source(env, first).await {
            Ok(Some(extracted)) => extracted,
            Ok(None) => continue, // missing or corrupt bytes: every ref to it stays stale
            Err(e) => {
                // A source deleted while it was being read or parsed is a tombstone, not a
                // failed pass: its claims are redacted under the lock.
                if deleted_now(env, first, expected).await.unwrap_or(false) {
                    for (c, r) in at {
                        bound[c][r] = deleted_ref();
                    }
                    continue;
                }
                return Err(e);
            }
        };
        let mut index: HashMap<BlockKey, usize> = HashMap::new();
        let mut duplicate = false;
        for (i, block) in extracted.blocks.iter().enumerate() {
            duplicate |= index.insert(span::block_key(block), i).is_some();
        }
        if duplicate {
            continue;
        }
        for (c, r) in at {
            let lr = &admitted[c].refs[r];
            if let Some(resolved) = bind_ref(lr, &extracted, &index) {
                if let ResolvedRef::Ok {
                    exact, block_text, ..
                } = &resolved
                {
                    // Every ref holds its own copy of its block: the total is bounded here,
                    // however many refs cite one large block.
                    spent = spent.saturating_add((exact.len() + block_text.len()) as u64);
                    if spent > env.bound_bytes {
                        return Err(KatError::VerificationUnavailable);
                    }
                }
                bound[c][r] = resolved;
            }
        }
    }
    test_hooks::after_step_2().await;
    Ok(bound)
}

/// Whether the source's artifact has been deleted since step 1 (an unlocked read). A source that
/// has left the authorized Space is never opened: the pass fails closed.
async fn deleted_now(
    env: &PassEnv<'_>,
    lr: &LoadedRef,
    expected: SpaceId,
) -> Result<bool, KatError> {
    let row: Option<(bool, SpaceId)> = db::guarded(env.pool, async |conn| {
        Ok(sqlx::query_as(
            "SELECT deleted_at IS NOT NULL, space_id FROM artifacts WHERE workspace_id = $1 AND id = $2",
        )
        .bind(env.tenant.workspace_id())
        .bind(lr.source_artifact_id)
        .fetch_optional(conn)
        .await?)
    })
    .await?;
    match row {
        None => Ok(true),
        Some((true, _)) => Ok(true),
        Some((false, space)) if space == expected => Ok(false),
        Some(_) => Err(KatError::VerificationUnavailable),
    }
}

/// Reads and extracts one source version. `Ok(None)` for bytes that are missing or corrupt.
async fn extract_source(env: &PassEnv<'_>, lr: &LoadedRef) -> Result<Option<Extracted>, KatError> {
    let blob = BlobRef {
        workspace_id: env.tenant.workspace_id(),
        sha256: lr.source_sha256.clone(),
        bytes: lr.source_bytes,
    };
    let max = env.docs.limits().max_input_bytes;
    let read = env.blobs.read(&blob, max);
    let read = match env.deadline {
        Some(at) => tokio::time::timeout_at(at, read)
            .await
            .map_err(|_| KatError::VerificationUnavailable)?,
        None => read.await,
    };
    let bytes = match read {
        Ok(bytes) => bytes,
        Err(KatError::BlobCorrupt | KatError::NotFound) => return Ok(None),
        Err(_) => return Err(KatError::VerificationUnavailable),
    };
    let kind = MediaType::from_wire(&lr.source_media)
        .ok_or(KatError::VerificationUnavailable)?
        .kind();
    let extract = env.extract.clone();
    env.docs
        .run(
            env.tenant.workspace_id(),
            env.cancel,
            env.deadline,
            move |l| extract(kind, &bytes, l),
        )
        .await
        .map(Some)
        .map_err(|_| KatError::VerificationUnavailable)
}

/// One ref against the fresh extraction; `None` is stale.
fn bind_ref(
    lr: &LoadedRef,
    extracted: &Extracted,
    index: &HashMap<BlockKey, usize>,
) -> Option<ResolvedRef> {
    let frozen: &SourceRef = lr.frozen.as_ref()?;
    if frozen.sha256 != lr.source_sha256
        || frozen.source != SourceRef::source_uri(lr.source_artifact_id, lr.source_version)
    {
        return None;
    }
    let key = (lr.part.clone(), lr.block_ordinal, lr.piece);
    let block = &extracted.blocks[*index.get(&key)?];
    // After an extractor change the same block key can name another cell or page: the frozen
    // locator must still be the fresh block's own.
    if !frozen.names_block(block) {
        return None;
    }
    let same_name = *extracted.extractor.name == *lr.extractor;
    if same_name && extracted.extractor.version == lr.extractor_version {
        if span::sha256(&block.text) != lr.text_sha256
            || frozen.validate_against(&block.text).is_err()
        {
            return None;
        }
    } else if !same_name || frozen.validate().is_err() {
        return None;
    }
    let (start, end) = relocate(&block.text, frozen).ok()?;
    let exact: String = block
        .text
        .chars()
        .skip(start as usize)
        .take((end - start) as usize)
        .collect();
    let quality = if block.hidden.is_some() {
        RefQuality::Hidden
    } else if lr.source_role == "output" {
        RefQuality::Generated
    } else if block_instruction_like(block).is_some() {
        RefQuality::InstructionLike
    } else if let Some(reason) = suspect_reason(block, span::page_of(extracted, block)) {
        RefQuality::SuspectLayer(reason)
    } else {
        RefQuality::Full
    };
    let sheet = match &block.locator {
        Locator::XlsxCell { sheet, .. } => Some(sheet.to_string()),
        _ => None,
    };
    Some(ResolvedRef::Ok {
        exact,
        block_text: block.text.clone(),
        quote_start: start,
        quote_end: end,
        unit_context: block.unit_context.clone(),
        cell: block.cell.clone(),
        sheet,
        quality,
    })
}

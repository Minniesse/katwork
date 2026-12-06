//! `check_artifact` (SP2a Task 12): a read-only check of one of the Kat's files against the
//! sources its claims cite. It runs the pass's steps and stores nothing, so a Kat can fix a file
//! before it finishes. Its result is data: every string from a file or a claim goes through
//! `page::shown` and every line through `page::line`.
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

use super::{
    pass::{self, Checked, PassEnv},
    report::ClaimResult,
    verify::{CheckMethod, ClaimStatus},
};
use crate::{
    agent::{StopReason, Tool, ToolCtx, ToolDeps, ToolError, ToolOutput},
    artifacts::{
        store,
        tools::{
            from_kat,
            page::{PAGE_SCALARS, line, scalars, shown},
        },
    },
    db,
    error::KatError,
    ids::ArtifactId,
    models::ToolSpec,
    types::SideEffect,
};

pub struct CheckArtifact {
    deps: ToolDeps,
}

impl CheckArtifact {
    pub fn new(deps: ToolDeps) -> Self {
        Self { deps }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CheckArgs {
    file_id: Uuid,
    version: Option<i32>,
}

fn check_args(args: Value) -> Result<CheckArgs, ToolError> {
    let args: CheckArgs = serde_json::from_value(args)
        .map_err(|_| ToolError::InvalidArgs("check_artifact".into()))?;
    if args.version.is_some_and(|v| v < 1) {
        return Err(ToolError::InvalidArgs("check_artifact".into()));
    }
    Ok(args)
}

#[async_trait]
impl Tool for CheckArtifact {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "check_artifact".into(),
            description: "Check the claims of one of your files against the sources they cite, \
                without storing anything. Returns JSON lines: first a header with the counts, \
                then one line per claim that is not passed, in claim order, and last, if the \
                result is full, a line counting the findings left out. Run it before you \
                finish a file."
                .into(),
            parameters: json!({"type":"object","properties":{
                "file_id":{"type":"string","format":"uuid"},
                "version":{"type":"integer","minimum":1}},
                "required":["file_id"],"additionalProperties":false}),
        }
    }

    fn side_effect(&self) -> SideEffect {
        SideEffect::WorkspaceRead
    }

    /// The version row checked, as `read_file` does.
    async fn target_revision(&self, ctx: &ToolCtx, args: &Value) -> Option<String> {
        let args = check_args(args.clone()).ok()?;
        let (_, version) = db::guarded(&ctx.pool, async |conn| {
            store::version_in_space_on(
                conn,
                &ctx.tenant,
                ctx.space_id,
                ArtifactId(args.file_id),
                args.version,
            )
            .await
        })
        .await
        .ok()?;
        Some(version.id.to_string())
    }

    async fn call(&self, ctx: &ToolCtx, args: Value) -> Result<ToolOutput, ToolError> {
        let args = check_args(args)?;
        let (artifact, version) = db::guarded(&ctx.pool, async |conn| {
            store::version_in_space_on(
                conn,
                &ctx.tenant,
                ctx.space_id,
                ArtifactId(args.file_id),
                args.version,
            )
            .await
        })
        .await
        .map_err(from_kat)?;
        let env = PassEnv {
            pool: &ctx.pool,
            tenant: &ctx.tenant,
            blobs: &*self.deps.blobs,
            docs: &self.deps.docs,
            extract: &self.deps.extract,
            fence: None,
            run_id: None,
            job_id: None,
            lock_timeout: ctx.lock_timeout,
            cancel: &ctx.cancel,
            deadline: Some(ctx.deadline),
            space_id: Some(ctx.space_id),
            bound_bytes: pass::DEFAULT_BOUND_BYTES,
            attempt: None,
        };
        let checked = match pass::check_only(&env, version.id).await {
            Ok(checked) => checked,
            Err(KatError::NotFound) => return Err(ToolError::Coded("not_found")),
            Err(KatError::VerificationUnavailable) if ctx.cancel.is_cancelled() => {
                return Err(ToolError::Halted(StopReason::Cancelled));
            }
            Err(e) => return Err(from_kat(e)),
        };
        // The pass locked the file's Space with the rows; another Space's file is not found.
        if checked.target_space != ctx.space_id {
            return Err(ToolError::Coded("not_found"));
        }
        Ok(ToolOutput::Text(finding_lines(
            &artifact.name,
            version.version,
            &checked,
        )))
    }
}

#[derive(Serialize)]
struct Header<'a> {
    kind: &'static str,
    file: &'a str,
    version: i32,
    passed: u32,
    failed: u32,
    unverified: u32,
}

#[derive(Serialize)]
struct Finding<'a> {
    claim: u32,
    status: &'static str,
    code: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    claim_value: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    source_value: Option<&'a str>,
    #[serde(rename = "where", skip_serializing_if = "Option::is_none")]
    place: Option<&'a str>,
}

#[derive(Serialize)]
struct Omitted {
    omitted: usize,
}

/// The values the deciding check compared, as the verifier's decimal strings: a `Number`
/// check's claim and source figures, an `Arithmetic` check's claim and result, a `Date`
/// check's claim. A claim redacted for a deleted source shows none.
fn values(claim: &ClaimResult) -> (Option<String>, Option<String>) {
    if claim.code == "source_deleted" {
        return (None, None);
    }
    let Some(check) = claim
        .checks
        .iter()
        .find(|c| !c.advisory && c.code == claim.code)
    else {
        return (None, None);
    };
    let text = |key: &str| {
        check
            .detail
            .get(key)
            .and_then(Value::as_str)
            .map(str::to_owned)
    };
    match check.method {
        CheckMethod::Number => {
            let source = check
                .detail
                .get("source")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(Value::as_str)
                        .collect::<Vec<_>>()
                        .join(", ")
                });
            (text("claim"), source.filter(|s| !s.is_empty()))
        }
        CheckMethod::Arithmetic => (text("claim"), text("result")),
        CheckMethod::Date => (text("claim"), None),
        _ => (None, None),
    }
}

/// The deciding ref's safe locator, unless its source was deleted.
fn place(claim: &ClaimResult) -> Option<&str> {
    let check = claim
        .checks
        .iter()
        .find(|c| !c.advisory && c.code == claim.code)?;
    let r = claim.refs.get(usize::try_from(check.ref_ordinal?).ok()?)?;
    (r.reason != Some("source_deleted")).then_some(r.display.as_str())
}

/// The header, then one line per claim that is not passed, in claim order, within one page of
/// scalars; findings left out are counted on a last line. A finding is never cut, and a long
/// one stops the loop: a later, shorter one is never shown in its place.
pub fn finding_lines(file: &str, version: i32, checked: &Checked) -> String {
    let (name, _) = shown(file);
    let mut out = line(&Header {
        kind: "check",
        file: &name,
        version,
        passed: checked.counts.passed,
        failed: checked.counts.failed,
        unverified: checked.counts.unverified,
    });
    let findings: Vec<&ClaimResult> = checked
        .claims
        .iter()
        .filter(|c| c.status != ClaimStatus::Passed)
        .collect();
    let mut shown_count = 0;
    for claim in &findings {
        let (claim_value, source_value) = values(claim);
        let claim_value = claim_value.as_deref().map(|v| shown(v).0.into_owned());
        let source_value = source_value.as_deref().map(|v| shown(v).0.into_owned());
        let place = place(claim).map(|v| shown(v).0.into_owned());
        let next = line(&Finding {
            claim: claim.ordinal,
            status: claim.status.wire(),
            code: claim.code,
            claim_value: claim_value.as_deref(),
            source_value: source_value.as_deref(),
            place: place.as_deref(),
        });
        // 24 scalars stay free for the omitted line.
        if scalars(&out) + 1 + scalars(&next) + 24 > PAGE_SCALARS {
            break;
        }
        out.push('\n');
        out.push_str(&next);
        shown_count += 1;
    }
    if findings.len() > shown_count {
        out.push('\n');
        out.push_str(&line(&Omitted {
            omitted: findings.len() - shown_count,
        }));
    }
    out
}

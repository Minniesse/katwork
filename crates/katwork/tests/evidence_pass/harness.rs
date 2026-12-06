//! Shared fixtures of the evidence-pass tests: a fixture run holding a live lease, a core with a
//! blob store, sources minted with fake readers, and DOCX outputs written through the real writer.
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

use katwork::{
    agent::{ExtractFn, Tool, ToolCtx, ToolDeps, ToolOutput},
    artifacts::{ArtifactRole, MediaType, store},
    db,
    docs::{Block, DocLimits, ExtractorId, tools::WriteDocx},
    evidence::{
        citation,
        cite::Cite,
        claim::{self, ClaimKind, NewClaim},
        codes::CODES,
        pass::PassEnv,
        span,
        verify::{Basis, CheckMethod, CheckOutcome, CheckVerdict, flags, roll_up},
    },
    fence::Fence,
    ids::*,
    runtime::Core,
    tenancy::Tenant,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::{Connection, PgPool, Row, postgres::PgRow};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::files::{TestDir, core, extracted, tenant, text_block, tool_ctx, upload};
use crate::support::Fixture;

pub struct Env {
    pub pool: PgPool,
    pub f: Fixture,
    pub tenant: Tenant,
    pub dir: TestDir,
    pub core: Core,
    pub cancel: CancellationToken,
}

/// A source file minted as spans over fake blocks: the fake reader returns `blocks` for exactly
/// the file's bytes.
pub struct Src {
    pub file: store::ArtifactView,
    pub spans: Vec<SpanId>,
    pub bytes: Vec<u8>,
    pub blocks: Vec<Block>,
}

impl Env {
    pub async fn new(pool: PgPool) -> Env {
        let f = Fixture::new(&pool).await;
        f.live_lease(&pool).await;
        let tenant = tenant(&pool, &f).await;
        let dir = TestDir::new();
        let core = core(&pool, &dir, DocLimits::default());
        Env {
            pool,
            f,
            tenant,
            dir,
            core,
            cancel: CancellationToken::new(),
        }
    }

    /// The fixture's run, holding its live lease (epoch 1).
    pub fn ctx(&self) -> ToolCtx {
        ToolCtx {
            lease_epoch: LeaseEpoch(1),
            ..tool_ctx(&self.pool, &self.f, &self.tenant)
        }
    }

    pub fn deps(&self) -> ToolDeps {
        ToolDeps::from_core(&self.core)
    }

    /// A pass env for the fixture's run and job, fenced by its lease, with `extract`.
    pub fn env<'a>(&'a self, extract: &'a ExtractFn) -> PassEnv<'a> {
        PassEnv {
            pool: &self.pool,
            tenant: &self.tenant,
            blobs: &*self.core.blobs,
            docs: &self.core.docs,
            extract,
            fence: Some(Fence {
                task_id: TaskId(self.f.task),
                epoch: LeaseEpoch(1),
            }),
            run_id: Some(RunId(self.f.run)),
            job_id: Some(JobId(self.f.job)),
            lock_timeout: std::time::Duration::from_secs(5),
            cancel: &self.cancel,
            deadline: None,
            space_id: Some(SpaceId(self.f.space)),
            bound_bytes: katwork::evidence::pass::DEFAULT_BOUND_BYTES,
            attempt: None,
        }
    }

    /// `env` without a fence, a job or a run.
    pub fn env_bare<'a>(&'a self, extract: &'a ExtractFn) -> PassEnv<'a> {
        PassEnv {
            fence: None,
            run_id: None,
            job_id: None,
            ..self.env(extract)
        }
    }

    /// A source file of the fixture's Space whose spans cover `blocks`.
    pub async fn src(&self, name: &str, blocks: Vec<Block>) -> Src {
        self.src_with(name, ExtractorId::TEXT, blocks).await
    }

    /// `src`, minted by the reader `extractor`.
    pub async fn src_with(&self, name: &str, extractor: ExtractorId, blocks: Vec<Block>) -> Src {
        let bytes = Uuid::now_v7().as_bytes().to_vec();
        let file = upload(
            &self.pool,
            &*self.core.blobs,
            &self.tenant,
            SpaceId(self.f.space),
            name,
            MediaType::Text,
            &bytes,
        )
        .await;
        let ex = extracted(extractor, blocks.clone());
        let (tenant, version) = (self.tenant.clone(), file.latest.clone());
        let n = blocks.len();
        let spans = db::guarded(&self.pool, async |conn| {
            let mut tx = conn.begin().await?;
            let ids =
                span::mint_on(&mut tx, &tenant, &version, ArtifactRole::Input, &ex, 0..n).await?;
            tx.commit().await?;
            Ok(ids)
        })
        .await
        .unwrap();
        Src {
            file,
            spans,
            bytes,
            blocks,
        }
    }

    /// A citation of `quote` inside `span`.
    pub async fn cite_quote(&self, span: SpanId, quote: &str) -> CitationId {
        let ToolOutput::Text(text) = Cite
            .call(&self.ctx(), json!({"span_id": span, "quote": quote}))
            .await
            .unwrap()
        else {
            panic!("cite never asks");
        };
        let value: Value = serde_json::from_str(&text).unwrap();
        CitationId(value["citation_id"].as_str().unwrap().parse().unwrap())
    }

    /// The blob file of a source's bytes.
    pub fn blob_file(&self, src: &Src) -> std::path::PathBuf {
        let sha = sha_of(&src.bytes);
        self.dir
            .0
            .join("artifacts")
            .join(self.f.workspace.to_string())
            .join("sha256")
            .join(&sha[0..2])
            .join(&sha[2..4])
            .join(&sha)
    }

    /// A pool of one connection on the test database, for cancellation probes.
    pub async fn single(&self) -> PgPool {
        sqlx::postgres::PgPoolOptions::new()
            .max_connections(1)
            .connect_with((*self.pool.connect_options()).clone())
            .await
            .unwrap()
    }

    /// A one-block source of `text`.
    pub async fn text_src(&self, text: &str) -> Src {
        self.src(
            &format!("{}.txt", Uuid::now_v7()),
            vec![text_block(1, text)],
        )
        .await
    }

    /// The citation of the fixture's job over `span`.
    pub async fn cite_span(&self, span: SpanId) -> CitationId {
        let ToolOutput::Text(text) = Cite
            .call(&self.ctx(), json!({"span_id": span}))
            .await
            .unwrap()
        else {
            panic!("cite never asks");
        };
        let value: Value = serde_json::from_str(&text).unwrap();
        CitationId(value["citation_id"].as_str().unwrap().parse().unwrap())
    }

    /// A citation over the first span of a new one-block source of `text`.
    pub async fn cited(&self, text: &str) -> (Src, CitationId) {
        let src = self.text_src(text).await;
        let id = self.cite_span(src.spans[0]).await;
        (src, id)
    }

    /// A DOCX output with one uncited figure in its text: one claim, stored uncited.
    pub async fn output_version(&self) -> ArtifactVersionId {
        self.write_docx_claims("out", json!([])).await
    }

    /// `WriteDocx` of `name` with a paragraph holding an uncited figure and then `claims`, each
    /// an inline claim object. Returns the written version.
    pub async fn write_docx_claims(&self, name: &str, claims: Value) -> ArtifactVersionId {
        self.write_docx_as(&self.ctx(), name, claims).await.0
    }

    pub async fn write_docx_as(
        &self,
        ctx: &ToolCtx,
        name: &str,
        claims: Value,
    ) -> (ArtifactVersionId, ArtifactId) {
        let mut inlines = vec![json!("งบประมาณ 3,450 บาท ")];
        inlines.extend(claims.as_array().cloned().unwrap_or_default());
        self.write_docx_inlines(ctx, name, inlines).await
    }

    /// An output with no figures, so it has no claims at all.
    pub async fn write_docx_without_claims(&self, name: &str) -> ArtifactVersionId {
        self.write_docx_inlines(&self.ctx(), name, vec![json!("ไม่มีตัวเลขในรายงานนี้")])
            .await
            .0
    }

    async fn write_docx_inlines(
        &self,
        ctx: &ToolCtx,
        name: &str,
        inlines: Vec<Value>,
    ) -> (ArtifactVersionId, ArtifactId) {
        let args = json!({"name": name, "content": {"title": "รายงาน",
            "blocks": [{"type": "paragraph", "text": inlines}]}});
        let ToolOutput::Text(text) = WriteDocx::new(self.deps()).call(ctx, args).await.unwrap()
        else {
            panic!("writers never ask");
        };
        let receipt: Value = serde_json::from_str(&text).unwrap();
        let file: Uuid = receipt["file_id"].as_str().unwrap().parse().unwrap();
        let version = sqlx::query_scalar(
            "SELECT id FROM artifact_versions WHERE artifact_id = $1 ORDER BY version DESC LIMIT 1",
        )
        .bind(file)
        .fetch_one(&self.pool)
        .await
        .unwrap();
        (version, ArtifactId(file))
    }

    /// Uploads `bytes` as `name`, reads it with the real reader (which mints its spans), and returns
    /// the file and its spans by block text.
    pub async fn real_src(
        &self,
        name: &str,
        media: MediaType,
        bytes: &[u8],
    ) -> (store::ArtifactView, HashMap<String, SpanId>) {
        let file = upload(
            &self.pool,
            &*self.core.blobs,
            &self.tenant,
            SpaceId(self.f.space),
            name,
            media,
            bytes,
        )
        .await;
        let tool = katwork::artifacts::tools::ReadFile::new(crate::files::deps(&self.core, real()));
        tool.call(&self.ctx(), json!({"file_id": file.id}))
            .await
            .unwrap();
        let rows: Vec<(String, SpanId)> =
            sqlx::query_as("SELECT text, id FROM source_spans WHERE artifact_version_id = $1")
                .bind(file.latest.id)
                .fetch_all(&self.pool)
                .await
                .unwrap();
        (file, rows.into_iter().collect())
    }

    /// A DOCX output whose text holds no figure and no claim.
    pub async fn write_plain(&self, name: &str) -> (ArtifactVersionId, ArtifactId) {
        let args = json!({"name": name, "content": {"title": "รายงาน",
            "blocks": [{"type": "paragraph", "text": ["สวัสดี"]}]}});
        let ToolOutput::Text(text) = WriteDocx::new(self.deps())
            .call(&self.ctx(), args)
            .await
            .unwrap()
        else {
            panic!("writers never ask");
        };
        let receipt: Value = serde_json::from_str(&text).unwrap();
        let file: Uuid = receipt["file_id"].as_str().unwrap().parse().unwrap();
        let version = sqlx::query_scalar(
            "SELECT id FROM artifact_versions WHERE artifact_id = $1 ORDER BY version DESC LIMIT 1",
        )
        .bind(file)
        .fetch_one(&self.pool)
        .await
        .unwrap();
        (version, ArtifactId(file))
    }

    /// Adds `claims` to the output `version` of `artifact`, in one transaction under the artifact
    /// lock, as the writers do.
    pub async fn insert_claims(
        &self,
        version: ArtifactVersionId,
        artifact: ArtifactId,
        claims: Vec<NewClaim>,
    ) {
        let cites: Vec<CitationId> = claims.iter().flat_map(|c| c.cite.clone()).collect();
        let (tenant, job) = (self.tenant.clone(), JobId(self.f.job));
        db::guarded(&self.pool, async |conn| {
            let mut tx = conn.begin().await?;
            let rows = citation::get_for_job_on(&mut tx, &tenant, job, &cites).await?;
            let sources: Vec<ArtifactId> = rows.iter().map(|r| r.artifact_id).collect();
            store::lock_artifacts_on(&mut tx, &tenant, Some(artifact), &sources).await?;
            claim::insert_claims_on(&mut tx, &tenant, version, &claims, &rows).await?;
            tx.commit().await?;
            Ok(())
        })
        .await
        .unwrap();
    }

    /// A new version of the output `file`, written with a plain paragraph and `claims`.
    pub async fn write_docx_version(
        &self,
        file: ArtifactId,
        name: &str,
        claims: Value,
    ) -> ArtifactVersionId {
        let inlines = claims.as_array().cloned().unwrap_or_default();
        let args = json!({"name": name, "file_id": file, "content": {"title": "รายงาน",
            "blocks": [{"type": "paragraph", "text": inlines}]}});
        WriteDocx::new(self.deps())
            .call(&self.ctx(), args)
            .await
            .unwrap();
        sqlx::query_scalar(
            "SELECT id FROM artifact_versions WHERE artifact_id = $1 ORDER BY version DESC LIMIT 1",
        )
        .bind(file)
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }

    /// Another job of the fixture's thread, with a leased task and a running run, and its ctx.
    pub async fn other_job(&self) -> ToolCtx {
        let (message, job, task, run) = (
            Uuid::now_v7(),
            Uuid::now_v7(),
            Uuid::now_v7(),
            Uuid::now_v7(),
        );
        let (f, pool) = (&self.f, &self.pool);
        sqlx::query("INSERT INTO messages (id, workspace_id, thread_id, author_kind, author_user_id, body) VALUES ($1, $2, $3, 'user', $4, 'Again')").bind(message).bind(f.workspace).bind(f.thread).bind(f.user).execute(pool).await.unwrap();
        sqlx::query("INSERT INTO jobs (id, workspace_id, thread_id, request_message_id, requested_by) VALUES ($1, $2, $3, $4, $5)").bind(job).bind(f.workspace).bind(f.thread).bind(message).bind(f.user).execute(pool).await.unwrap();
        sqlx::query("INSERT INTO tasks (id, workspace_id, job_id, kat_id, kat_policy_version, input, state, lease_epoch) VALUES ($1, $2, $3, $4, 1, '{}', 'leased', 1)").bind(task).bind(f.workspace).bind(job).bind(f.kat).execute(pool).await.unwrap();
        sqlx::query("INSERT INTO task_leases (task_id, worker_id, lease_epoch, expires_at) VALUES ($1, 'worker', 1, clock_timestamp() + interval '1 hour')").bind(task).execute(pool).await.unwrap();
        sqlx::query("INSERT INTO runs (id, workspace_id, job_id, task_id, kat_id, kind, lease_epoch, kat_config_hash, state) VALUES ($1, $2, $3, $4, $5, 'initial', 1, 'hash', 'running')").bind(run).bind(f.workspace).bind(job).bind(task).bind(f.kat).execute(pool).await.unwrap();
        ToolCtx {
            job_id: JobId(job),
            task_id: TaskId(task),
            run_id: RunId(run),
            idempotency_key: Uuid::now_v7().to_string(),
            ..self.ctx()
        }
    }

    pub async fn artifact_of(&self, version: ArtifactVersionId) -> ArtifactId {
        sqlx::query_scalar("SELECT artifact_id FROM artifact_versions WHERE id = $1")
            .bind(version)
            .fetch_one(&self.pool)
            .await
            .unwrap()
    }

    pub async fn delete(&self, artifact: ArtifactId) {
        sqlx::query("UPDATE artifacts SET deleted_at = now(), deleted_by = $2 WHERE id = $1")
            .bind(artifact)
            .bind(self.f.user)
            .execute(&self.pool)
            .await
            .unwrap();
    }

    pub async fn rows(&self, table: &str) -> i64 {
        sqlx::query_scalar(sqlx::AssertSqlSafe(format!("SELECT count(*) FROM {table}")))
            .fetch_one(&self.pool)
            .await
            .unwrap()
    }

    /// The `report` of the newest `evidence_reports` row of `version`.
    pub async fn report_json(&self, version: ArtifactVersionId) -> Value {
        sqlx::query_scalar(
            "SELECT report FROM evidence_reports WHERE artifact_version_id = $1
             ORDER BY created_at DESC, id DESC LIMIT 1",
        )
        .bind(version)
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }

    pub async fn checks(&self, report: EvidenceReportId) -> Vec<PgRow> {
        sqlx::query("SELECT * FROM claim_checks WHERE report_id = $1 ORDER BY created_at, id")
            .bind(report)
            .fetch_all(&self.pool)
            .await
            .unwrap()
    }

    /// The `claims` entry of `report` with this ordinal.
    pub fn claim_of(report: &Value, ordinal: u64) -> &Value {
        report["claims"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["ordinal"] == ordinal)
            .unwrap_or_else(|| panic!("no claim {ordinal}"))
    }

    /// The claim of `version` with this text, as `(ordinal, report entry)`.
    pub fn by_text<'a>(report: &'a Value, text: &str) -> &'a Value {
        report["claims"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["text"] == text)
            .unwrap_or_else(|| panic!("no claim with text {text}"))
    }

    /// Asserts the stored statuses replay from the stored checks: a claim with code `claim_cap`
    /// has no stored check; every other claim rolls up and flags from its stored rows.
    pub async fn replay(&self, version: ArtifactVersionId, report: &Value) {
        let id = report["reportId"]
            .as_str()
            .unwrap()
            .parse::<Uuid>()
            .unwrap();
        for claim in report["claims"].as_array().unwrap() {
            let ordinal = claim["ordinal"].as_i64().unwrap() as i32;
            let (claim_id, cited): (Uuid, bool) = sqlx::query_as(
                "SELECT id, cited FROM claims WHERE artifact_version_id = $1 AND ordinal = $2",
            )
            .bind(version)
            .bind(ordinal)
            .fetch_one(&self.pool)
            .await
            .unwrap();
            let rows = sqlx::query(
                "SELECT * FROM claim_checks WHERE report_id = $1 AND claim_id = $2 ORDER BY created_at, id",
            )
            .bind(id)
            .bind(claim_id)
            .fetch_all(&self.pool)
            .await
            .unwrap();
            if claim["code"] == "claim_cap" || claim["code"] == "uncited" && rows.is_empty() {
                assert!(rows.is_empty(), "{claim}");
                continue;
            }
            let checks: Vec<CheckOutcome> = rows.iter().map(outcome).collect();
            let (status, code) = roll_up(cited, &checks);
            assert_eq!(claim["status"], status.wire(), "{claim}");
            assert_eq!(claim["code"], code, "{claim}");
            assert_eq!(claim["flags"], json!(flags(&checks)), "flags of {claim}");
        }
    }
}

fn outcome(row: &PgRow) -> CheckOutcome {
    let method = match row.get::<String, _>("method").as_str() {
        "resolve" => CheckMethod::Resolve,
        "quote" => CheckMethod::Quote,
        "qualifier" => CheckMethod::Qualifier,
        "number" => CheckMethod::Number,
        "date" => CheckMethod::Date,
        "cell" => CheckMethod::Cell,
        "arithmetic" => CheckMethod::Arithmetic,
        "amount_words" => CheckMethod::AmountWords,
        "judge" => CheckMethod::Judge,
        _ => CheckMethod::Human,
    };
    let verdict = match row.get::<String, _>("verdict").as_str() {
        "supported" => CheckVerdict::Supported,
        "unsupported" => CheckVerdict::Unsupported,
        "contradicted" => CheckVerdict::Contradicted,
        _ => CheckVerdict::Inconclusive,
    };
    let basis = match row.get::<String, _>("basis").as_str() {
        "exact" => Basis::Exact,
        "derived" => Basis::Derived,
        "judged" => Basis::Judged,
        _ => Basis::None,
    };
    let code = row.get::<String, _>("code");
    CheckOutcome {
        method,
        verdict,
        basis,
        code: CODES.iter().find(|c| **c == code).expect("a known code"),
        ref_ordinal: row.get::<Option<i32>, _>("ref_ordinal").map(|o| o as u32),
        advisory: row.get("advisory"),
        detail: row.get("detail"),
    }
}

pub fn real() -> ExtractFn {
    Arc::new(katwork::docs::extract)
}

/// `inner`, recording the SHA-256 (hex) of the bytes of each call.
pub fn recording(inner: ExtractFn) -> (ExtractFn, Arc<Mutex<Vec<String>>>) {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    let wrapped: ExtractFn = Arc::new(move |kind, bytes, limits| {
        log.lock()
            .unwrap()
            .push(format!("{:x}", Sha256::digest(bytes)));
        inner(kind, bytes, limits)
    });
    (wrapped, seen)
}

pub fn sha_of(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

/// A fake reader that returns each source's blocks for exactly its bytes, and an error for any
/// other file.
pub fn fake(sources: &[&Src]) -> ExtractFn {
    let map: HashMap<Vec<u8>, Vec<Block>> = sources
        .iter()
        .map(|s| (s.bytes.clone(), s.blocks.clone()))
        .collect();
    Arc::new(move |_, bytes, _| match map.get(bytes) {
        Some(blocks) => Ok(extracted(ExtractorId::TEXT, blocks.clone())),
        None => Err(katwork::docs::DocError::Malformed("unknown file")),
    })
}

/// `fake`, except that any other file is read by the real reader: a worker's writers read their
/// own output back through the same function.
pub fn fake_over_real(sources: &[&Src]) -> ExtractFn {
    let map: HashMap<Vec<u8>, Vec<Block>> = sources
        .iter()
        .map(|s| (s.bytes.clone(), s.blocks.clone()))
        .collect();
    Arc::new(move |kind, bytes, limits| match map.get(bytes) {
        Some(blocks) => Ok(extracted(ExtractorId::TEXT, blocks.clone())),
        None => katwork::docs::extract(kind, bytes, limits),
    })
}

/// A `write_docx` inline claim object.
pub fn claim(text: &str, kind: &str, cite: &[CitationId]) -> Value {
    json!({"claim": {"text": text, "kind": kind, "cite": cite}})
}

/// A stored claim at `block:<ordinal>`: cited exactly when `cite` is not empty.
pub fn new_claim(ordinal: u32, text: &str, cite: &[CitationId]) -> NewClaim {
    NewClaim {
        ordinal,
        kind: if cite.is_empty() {
            ClaimKind::Fact
        } else {
            ClaimKind::Number
        },
        text: text.into(),
        location: format!("block:{ordinal}"),
        cited: !cite.is_empty(),
        derive: None,
        cite: cite.to_vec(),
    }
}

/// Holds an exclusive lock on `table` in a transaction of its own.
pub async fn lock_table(env: &Env, table: &str) -> (sqlx::PgConnection, i32) {
    let mut conn = sqlx::PgConnection::connect_with(&env.pool.connect_options())
        .await
        .unwrap();
    let pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&mut conn)
        .await
        .unwrap();
    sqlx::query("BEGIN").execute(&mut conn).await.unwrap();
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "LOCK TABLE {table} IN ACCESS EXCLUSIVE MODE"
    )))
    .execute(&mut conn)
    .await
    .unwrap();
    (conn, pid)
}

#![allow(dead_code, reason = "Shared by write_docs and typst_report")]
//! The writers' test environment, shared by write_docs and typst_report.
use crate::files::*;
use crate::support::Fixture;
use katwork::{
    agent::{Tool, ToolCtx, ToolDeps, ToolError, ToolOutput},
    artifacts::{
        ArtifactRole, BlobRef, MediaType,
        store::{self, ArtifactView},
    },
    db,
    docs::{
        self, Block, DocLimits, Extracted, ExtractorId, MediaKind,
        package::open_package,
        tools::{WriteDocx, WriteXlsx},
    },
    evidence::{cite::Cite, span},
    ids::*,
    tenancy::Tenant,
};
use serde_json::{Value, json};
use sqlx::{Acquire, PgPool};
use uuid::Uuid;

pub struct Env {
    pub pool: PgPool,
    pub f: Fixture,
    pub tenant: Tenant,
    pub dir: TestDir,
    pub core: katwork::runtime::Core,
}

impl Env {
    pub async fn new(pool: PgPool) -> Env {
        Env::with_limits(pool, DocLimits::default()).await
    }

    /// An environment whose writers run under `limits`.
    pub async fn with_limits(pool: PgPool, limits: DocLimits) -> Env {
        let f = Fixture::new(&pool).await;
        f.live_lease(&pool).await;
        let tenant = tenant(&pool, &f).await;
        let dir = TestDir::new();
        let core = core(&pool, &dir, limits);
        Env {
            pool,
            f,
            tenant,
            dir,
            core,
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

    pub fn docx(&self) -> WriteDocx {
        WriteDocx::new(self.deps())
    }

    pub fn xlsx(&self) -> WriteXlsx {
        WriteXlsx::new(self.deps())
    }

    /// An input of the fixture's Space with `blocks` minted as spans.
    pub async fn minted(&self, blocks: Vec<Block>) -> (ArtifactView, Vec<SpanId>) {
        self.minted_as(&format!("{}.txt", Uuid::now_v7()), blocks)
            .await
    }

    /// `minted`, for a file named `name`: a citation's `display` names its file.
    pub async fn minted_as(&self, name: &str, blocks: Vec<Block>) -> (ArtifactView, Vec<SpanId>) {
        let file = upload(
            &self.pool,
            &*self.core.blobs,
            &self.tenant,
            SpaceId(self.f.space),
            name,
            MediaType::Text,
            Uuid::now_v7().as_bytes(),
        )
        .await;
        let ids = self.mint(&file.latest, ArtifactRole::Input, blocks).await;
        (file, ids)
    }

    pub async fn mint(
        &self,
        version: &store::VersionView,
        role: ArtifactRole,
        blocks: Vec<Block>,
    ) -> Vec<SpanId> {
        let extracted = extracted(ExtractorId::TEXT, blocks);
        let tenant = self.tenant.clone();
        let version = version.clone();
        db::guarded(&self.pool, async |conn| {
            let mut tx = conn.begin().await?;
            let ids = span::mint_on(
                &mut tx,
                &tenant,
                &version,
                role,
                &extracted,
                0..extracted.blocks.len(),
            )
            .await?;
            tx.commit().await?;
            Ok(ids)
        })
        .await
        .unwrap()
    }

    /// A citation, by the fixture's job, of a whole new span over `text`, and its file.
    pub async fn cited(&self, text: &str) -> (ArtifactView, CitationId) {
        let (file, ids) = self.minted(vec![text_block(1, text)]).await;
        (file, self.cite_span(&self.ctx(), ids[0]).await)
    }

    pub async fn cite_span(&self, ctx: &ToolCtx, span: SpanId) -> CitationId {
        let ToolOutput::Text(text) = Cite.call(ctx, json!({"span_id": span})).await.unwrap() else {
            panic!("cite never asks");
        };
        let value: Value = serde_json::from_str(&text).unwrap();
        CitationId(value["citation_id"].as_str().unwrap().parse().unwrap())
    }

    pub async fn count(&self, sql: &str) -> i64 {
        sqlx::query_scalar(sqlx::AssertSqlSafe(sql.to_owned()))
            .fetch_one(&self.pool)
            .await
            .unwrap()
    }

    pub async fn output_versions(&self) -> i64 {
        self.count("SELECT count(*) FROM artifact_versions WHERE run_id IS NOT NULL")
            .await
    }

    pub async fn claims(&self) -> i64 {
        self.count("SELECT count(*) FROM claims").await
    }

    /// Committed blob files of the workspace that no input names.
    pub async fn output_blobs(&self) -> usize {
        fn walk(dir: &std::path::Path) -> usize {
            let Ok(entries) = std::fs::read_dir(dir) else {
                return 0;
            };
            entries
                .flatten()
                .map(|e| {
                    let path = e.path();
                    if path.is_dir() { walk(&path) } else { 1 }
                })
                .sum()
        }
        let files = walk(
            &self
                .dir
                .0
                .join("artifacts")
                .join(self.f.workspace.to_string())
                .join("sha256"),
        );
        let inputs = self
            .count(
                "SELECT count(DISTINCT v.sha256) FROM artifact_versions v
                 JOIN artifacts a ON a.id = v.artifact_id WHERE a.role = 'input'",
            )
            .await;
        files - inputs as usize
    }

    pub async fn delete(&self, artifact: ArtifactId) {
        sqlx::query("UPDATE artifacts SET deleted_at = now(), deleted_by = $2 WHERE id = $1")
            .bind(artifact)
            .bind(self.f.user)
            .execute(&self.pool)
            .await
            .unwrap();
    }

    /// The bytes of `file`'s latest version.
    pub async fn bytes(&self, file: &str) -> Vec<u8> {
        let id = ArtifactId(file.parse().unwrap());
        let (sha256, bytes): (String, i64) = sqlx::query_as(
            "SELECT sha256, bytes FROM artifact_versions WHERE artifact_id = $1
             ORDER BY version DESC LIMIT 1",
        )
        .bind(id)
        .fetch_one(&self.pool)
        .await
        .unwrap();
        self.core
            .blobs
            .read(
                &BlobRef {
                    workspace_id: self.tenant.workspace_id(),
                    sha256,
                    bytes: bytes as u64,
                },
                u64::MAX,
            )
            .await
            .unwrap()
    }

    /// Leaves every XLSX version this test wrote under `target/katwork-outputs/` for the
    /// `xlsx-check` CI job (plan Step 4).
    pub async fn keep_outputs(&self, test: &str) {
        let versions: Vec<(String, i64)> = sqlx::query_as(
            "SELECT sha256, bytes FROM artifact_versions
             WHERE run_id IS NOT NULL AND media_type = 'xlsx' ORDER BY created_at, id",
        )
        .fetch_all(&self.pool)
        .await
        .unwrap();
        assert!(!versions.is_empty(), "{test} wrote no workbook");
        for (index, (sha256, bytes)) in versions.into_iter().enumerate() {
            let bytes = self
                .core
                .blobs
                .read(
                    &BlobRef {
                        workspace_id: self.tenant.workspace_id(),
                        sha256,
                        bytes: bytes as u64,
                    },
                    u64::MAX,
                )
                .await
                .unwrap();
            keep_xlsx(&format!("{test}-{}", index + 1), &bytes);
        }
    }

    /// Stored claims of the output's latest version: (ordinal, kind, text, location, cited).
    pub async fn stored_claims(&self, file: &str) -> Vec<(i32, String, String, String, bool)> {
        sqlx::query_as(
            "SELECT c.ordinal, c.kind, c.text, c.location, c.cited FROM claims c
             JOIN artifact_versions v ON v.id = c.artifact_version_id
             WHERE v.artifact_id = $1
               AND v.version = (SELECT max(version) FROM artifact_versions WHERE artifact_id = $1)
             ORDER BY c.ordinal",
        )
        .bind(Uuid::parse_str(file).unwrap())
        .fetch_all(&self.pool)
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
        let f = &self.f;
        let pool = &self.pool;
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
}

/// `fut`, or a panic after 60 s: a test that waits on a gate or a lock never hangs CI.
pub async fn bounded<T>(fut: impl std::future::Future<Output = T>) -> T {
    tokio::time::timeout(std::time::Duration::from_secs(60), fut)
        .await
        .expect("the test's writers did not finish within 60 s")
}

/// One JSON line.
pub async fn call(tool: &dyn Tool, ctx: &ToolCtx, args: Value) -> Result<Value, ToolError> {
    match tool.call(ctx, args).await? {
        ToolOutput::Text(text) => {
            assert!(!text.contains('\n'), "one line: {text}");
            Ok(serde_json::from_str(&text).unwrap())
        }
        ToolOutput::Ask(_) => panic!("writers never ask"),
    }
}

pub fn code<T: std::fmt::Debug>(result: Result<T, ToolError>) -> &'static str {
    result.unwrap_err().code()
}

pub fn claim(text: &str, kind: &str, cite: &[CitationId]) -> Value {
    json!({"claim": {"text": text, "kind": kind, "cite": cite}})
}

pub fn para(inlines: Vec<Value>) -> Value {
    json!({"type": "paragraph", "text": inlines})
}

pub fn doc_args(name: &str, blocks: Vec<Value>) -> Value {
    json!({"name": name, "content": {"title": "รายงาน", "blocks": blocks}})
}

pub fn file_id(receipt: &Value) -> String {
    receipt["file_id"].as_str().unwrap().to_owned()
}

/// Every part of a package, as text.
pub fn parts(bytes: &[u8]) -> Vec<(String, String)> {
    let package = open_package(bytes, &DocLimits::default()).unwrap();
    package
        .names()
        .filter(|n| !n.ends_with('/'))
        .map(|n| {
            (
                n.to_owned(),
                String::from_utf8_lossy(package.part(n).unwrap()).into_owned(),
            )
        })
        .collect()
}

pub fn read(kind: MediaKind, bytes: &[u8]) -> Extracted {
    docs::extract(kind, bytes, &DocLimits::default()).unwrap()
}

/// Leaves a workbook a test wrote under `target/katwork-outputs/` for the `xlsx-check` CI job.
pub fn keep_xlsx(test: &str, bytes: &[u8]) {
    let target = std::env::var_os("CARGO_TARGET_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target"));
    let dir = target.join("katwork-outputs");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(format!("{test}.xlsx")), bytes).unwrap();
}

pub fn key(text: &str) -> String {
    katwork_thai::match_key(text).text
}

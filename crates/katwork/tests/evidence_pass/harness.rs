//! Shared fixtures of the evidence-pass tests: a fixture run holding a live lease, a core with a
//! blob store, and a DOCX output written through the real writer.
use katwork::{
    agent::{Tool, ToolCtx, ToolDeps, ToolOutput},
    docs::{DocLimits, tools::WriteDocx},
    ids::*,
    runtime::Core,
    tenancy::Tenant,
};
use serde_json::{Value, json};
use sqlx::PgPool;

use crate::files::{TestDir, core, tenant, tool_ctx};
use crate::support::Fixture;

pub struct Env {
    pub pool: PgPool,
    pub f: Fixture,
    pub tenant: Tenant,
    #[allow(dead_code)]
    pub dir: TestDir,
    pub core: Core,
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

    /// A DOCX output with one uncited figure in its text: one claim, stored uncited.
    pub async fn output_version(&self) -> ArtifactVersionId {
        self.write_docx_claims("out", json!([])).await
    }

    /// `WriteDocx` of `name` with a paragraph holding an uncited figure and `claims` as further
    /// inline claim objects. Returns the written version.
    pub async fn write_docx_claims(&self, name: &str, claims: Value) -> ArtifactVersionId {
        let mut inlines = vec![json!("งบประมาณ 3,450 บาท ")];
        inlines.extend(claims.as_array().cloned().unwrap_or_default());
        let args = json!({"name": name, "content": {"title": "รายงาน",
            "blocks": [{"type": "paragraph", "text": inlines}]}});
        let ToolOutput::Text(text) = WriteDocx::new(self.deps())
            .call(&self.ctx(), args)
            .await
            .unwrap()
        else {
            panic!("writers never ask");
        };
        let receipt: Value = serde_json::from_str(&text).unwrap();
        let file = receipt["file_id"].as_str().unwrap().to_owned();
        sqlx::query_scalar(
            "SELECT id FROM artifact_versions WHERE artifact_id = $1::uuid ORDER BY version DESC LIMIT 1",
        )
        .bind(file)
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }
}

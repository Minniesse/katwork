#![allow(
    clippy::disallowed_methods,
    reason = "Test fixtures drain SQL; cancellation probes deliberately drop futures"
)]
//! The evidence route: the newest report of one file version.
#[allow(dead_code)]
mod support;

use std::{net::SocketAddr, sync::Arc, time::Duration};

use axum::{Router, body::Body, extract::ConnectInfo, http::Request, response::Response};
use katwork::{
    auth,
    ids::{ArtifactId, SpaceId, UserId, WorkspaceId},
    runtime::Core,
    tenancy::workspace,
};
use katwork_server::app::{AppState, build_router};
use serde_json::{Value, json};
use sqlx::{PgPool, postgres::PgPoolOptions};
use support::{assert_code, assert_pool_clean, body, cancel_sql};
use tower::ServiceExt;
use uuid::Uuid;

const LOCK: Duration = Duration::from_secs(5);

struct Env {
    app: Router,
    pool: PgPool,
    app_pool: Option<PgPool>,
    workspace: WorkspaceId,
    space: SpaceId,
    user: UserId,
    cookie: String,
}

impl Env {
    async fn new(pool: &PgPool) -> Self {
        Self::build(pool, pool.clone()).await
    }

    /// The app on a pool of one connection, which `drop_during_guarded_statement` needs.
    async fn single(pool: &PgPool) -> Self {
        let single = PgPoolOptions::new()
            .max_connections(1)
            .connect_with((*pool.connect_options()).clone())
            .await
            .unwrap();
        Self::build(pool, single).await
    }

    async fn build(pool: &PgPool, app_pool: PgPool) -> Self {
        let user = UserId::new();
        sqlx::query("INSERT INTO users (id, email, password_hash, display_name, locale) VALUES ($1, $2, $3, 'Person', 'en')")
            .bind(user)
            .bind(format!("{user}@example.test"))
            .bind(Uuid::now_v7().to_string())
            .execute(pool)
            .await
            .unwrap();
        let session = auth::session::create(pool, user, LOCK).await.unwrap();
        let workspace = workspace::create(pool, "Evidence", user, LOCK)
            .await
            .unwrap();
        let space = SpaceId::new();
        sqlx::query("INSERT INTO spaces (id, workspace_id, name, allow_external) VALUES ($1, $2, 'Docs', false)")
            .bind(space)
            .bind(workspace)
            .execute(pool)
            .await
            .unwrap();
        let core = Arc::new(Core::new(app_pool.clone(), Arc::new(support::config(None))));
        Self {
            app: build_router(AppState { core }),
            pool: pool.clone(),
            app_pool: Some(app_pool),
            workspace,
            space,
            user,
            cookie: format!("kw_session={}", session.0),
        }
    }

    /// A text file of the Space with version 1, and the id of that version.
    async fn file(&self) -> (ArtifactId, Uuid) {
        let artifact = ArtifactId::new();
        sqlx::query("INSERT INTO artifacts (id, workspace_id, space_id, name, role, created_by_user) VALUES ($1, $2, $3, 'a.txt', 'input', $4)")
            .bind(artifact)
            .bind(self.workspace)
            .bind(self.space)
            .bind(self.user)
            .execute(&self.pool)
            .await
            .unwrap();
        let version = self.version(artifact, 1).await;
        (artifact, version)
    }

    async fn version(&self, artifact: ArtifactId, version: i32) -> Uuid {
        let id = Uuid::now_v7();
        // Only a run versions a file after its first version; this fixture has no run.
        sqlx::query("ALTER TABLE artifact_versions DROP CONSTRAINT IF EXISTS artifact_versions_run_required_check")
            .execute(&self.pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO artifact_versions (id, workspace_id, artifact_id, version, sha256, bytes, media_type) VALUES ($1, $2, $3, $4, $5, 1, 'text')")
            .bind(id)
            .bind(self.workspace)
            .bind(artifact)
            .bind(version)
            .bind("0".repeat(64))
            .execute(&self.pool)
            .await
            .unwrap();
        id
    }

    /// A stored row for `version`: a report holding `report`, or an unavailable outcome.
    async fn row(&self, version: Uuid, report: Option<Value>, created_at: Option<&str>) -> Uuid {
        let id = Uuid::now_v7();
        let created = created_at.unwrap_or("clock_timestamp()");
        let sql = format!(
            "INSERT INTO evidence_reports (id, workspace_id, artifact_version_id, outcome, code, verifier_version, passed, failed, unverified, report, created_at)
             SELECT $1, $2, $3, CASE WHEN $4::jsonb IS NULL THEN 'unavailable' ELSE 'report' END,
                    CASE WHEN $4::jsonb IS NULL THEN 'verification_unavailable' END, 1,
                    CASE WHEN $4::jsonb IS NULL THEN NULL ELSE 0 END, CASE WHEN $4::jsonb IS NULL THEN NULL ELSE 0 END,
                    CASE WHEN $4::jsonb IS NULL THEN NULL ELSE 0 END, $4::jsonb, {created}"
        );
        sqlx::query(sqlx::AssertSqlSafe(sql))
            .bind(id)
            .bind(self.workspace)
            .bind(version)
            .bind(report.map(|r| r.to_string()))
            .execute(&self.pool)
            .await
            .unwrap();
        id
    }

    fn uri(&self, artifact: ArtifactId, version: i32) -> String {
        format!(
            "/api/workspaces/{}/files/{artifact}/versions/{version}/evidence",
            self.workspace
        )
    }

    async fn get(&self, uri: &str) -> Response {
        send(&self.app, uri, &self.cookie).await
    }
}

async fn send(app: &Router, uri: &str, cookie: &str) -> Response {
    let mut request = Request::get(uri)
        .header("host", "localhost")
        .header("cookie", cookie)
        .body(Body::empty())
        .unwrap();
    request
        .extensions_mut()
        .insert(ConnectInfo("127.0.0.1:7000".parse::<SocketAddr>().unwrap()));
    app.clone().oneshot(request).await.unwrap()
}

async fn ok(response: Response) -> Value {
    assert_eq!(response.status(), 200);
    assert_eq!(response.headers()["cache-control"], "private, no-store");
    body(response).await
}

#[sqlx::test(migrations = "../katwork/migrations")]
async fn evidence_route_returns_the_latest_report(pool: PgPool) {
    let env = Env::new(&pool).await;
    let (artifact, v1) = env.file().await;
    let uri = env.uri(artifact, 1);
    env.row(v1, Some(json!({"outcome": "report", "n": 1})), None)
        .await;
    env.row(v1, Some(json!({"outcome": "report", "n": 2})), None)
        .await;
    assert_eq!(ok(env.get(&uri).await).await["n"], 2);
    env.row(v1, None, None).await;
    assert_eq!(
        ok(env.get(&uri).await).await,
        json!({"outcome": "unavailable", "code": "verification_unavailable"})
    );
    env.row(v1, Some(json!({"outcome": "report", "n": 3})), None)
        .await;
    assert_eq!(ok(env.get(&uri).await).await["n"], 3);
    // Equal timestamps: the larger id wins.
    let at = "'2030-01-01T00:00:00Z'::timestamptz";
    let (a, b) = (
        env.row(v1, Some(json!({"outcome": "report", "n": 4})), Some(at))
            .await,
        env.row(v1, Some(json!({"outcome": "report", "n": 5})), Some(at))
            .await,
    );
    assert!(b > a);
    assert_eq!(ok(env.get(&uri).await).await["n"], 5);
    // Another version of the file has its own row.
    let v2 = env.version(artifact, 2).await;
    env.row(v2, Some(json!({"outcome": "report", "n": 9})), None)
        .await;
    assert_eq!(ok(env.get(&env.uri(artifact, 2)).await).await["n"], 9);
    assert_eq!(ok(env.get(&uri).await).await["n"], 5);
}

#[sqlx::test(migrations = "../katwork/migrations")]
async fn evidence_route_for_another_workspace_is_404(pool: PgPool) {
    let env = Env::new(&pool).await;
    let other = Env::new(&pool).await;
    let (theirs, their_version) = other.file().await;
    other
        .row(their_version, Some(json!({"outcome": "report"})), None)
        .await;
    // A member of this workspace asks, through its own path, for the other workspace's file.
    assert_code(env.get(&env.uri(theirs, 1)).await, 404, "not_found").await;
    // A person who is not a member of the other workspace.
    assert_code(env.get(&other.uri(theirs, 1)).await, 404, "not_found").await;
    // A version with no row, a version that does not exist, and a deleted file with a row.
    let (mine, v1) = env.file().await;
    assert_code(env.get(&env.uri(mine, 1)).await, 404, "not_found").await;
    assert_code(env.get(&env.uri(mine, 7)).await, 404, "not_found").await;
    env.row(v1, Some(json!({"outcome": "report"})), None).await;
    assert_eq!(env.get(&env.uri(mine, 1)).await.status(), 200);
    sqlx::query("UPDATE artifacts SET deleted_at = now(), deleted_by = $2 WHERE id = $1")
        .bind(mine)
        .bind(env.user)
        .execute(&pool)
        .await
        .unwrap();
    assert_code(env.get(&env.uri(mine, 1)).await, 404, "not_found").await;
}

#[sqlx::test(migrations = "../katwork/migrations")]
async fn evidence_route_cancelled_during_its_query_leaves_pool_clean(pool: PgPool) {
    let env = Env::single(&pool).await;
    let (artifact, version) = env.file().await;
    env.row(version, Some(json!({"outcome": "report"})), None)
        .await;
    let uri = env.uri(artifact, 1);
    let app_pool = pool_of(&env).await;
    cancel_sql::drop_during_guarded_statement(&app_pool, "evidence_reports", || env.get(&uri))
        .await;
    assert_pool_clean(&app_pool).await;
    cancel_sql::probe_write(&app_pool).await;
    assert_eq!(env.get(&uri).await.status(), 200);
}

/// The one-connection pool the app was built on.
async fn pool_of(env: &Env) -> PgPool {
    env.app_pool.clone().unwrap()
}

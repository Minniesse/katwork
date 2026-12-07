//! Migration 0014: the append-only trigger and the shape constraints.
use sqlx::PgPool;
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use uuid::Uuid;

use crate::harness::Env;
use crate::support::{Fixture, sqlstate};

async fn insert_report(pool: &PgPool, f: &Fixture, version: Uuid, set: &str) -> sqlx::Result<()> {
    let sql = format!(
        "INSERT INTO evidence_reports (id, workspace_id, artifact_version_id, outcome, code, verifier_version, passed, failed, unverified, report) \
         SELECT gen_random_uuid(), $1::uuid, $2::uuid, {set}"
    );
    sqlx::query(sqlx::AssertSqlSafe(sql))
        .bind(f.workspace)
        .bind(version)
        .execute(pool)
        .await
        .map(|_| ())
}

const REPORT: &str = "'report', NULL, 1, 1, 0, 0, '{}'::jsonb";

async fn check_row(
    pool: &PgPool,
    f: &Fixture,
    report: Uuid,
    claim: Uuid,
    set: &str,
) -> sqlx::Result<()> {
    let sql = format!(
        "INSERT INTO claim_checks (id, workspace_id, report_id, claim_id, method, verdict, basis, code, detail, origin, advisory, verifier_version, \
         judge_provider, judge_model, same_provider, model_call_id, ref_ordinal) \
         SELECT gen_random_uuid(), $1::uuid, $2::uuid, $3::uuid, {set}"
    );
    sqlx::query(sqlx::AssertSqlSafe(sql))
        .bind(f.workspace)
        .bind(report)
        .bind(claim)
        .execute(pool)
        .await
        .map(|_| ())
}

const CHECK: &str = "'resolve', 'inconclusive', 'none', 'c', '{}'::jsonb, 'harness', false, 1, NULL, NULL, NULL, NULL, NULL";

async fn rows(pool: &PgPool, table: &str) -> i64 {
    sqlx::query_scalar(sqlx::AssertSqlSafe(format!("SELECT count(*) FROM {table}")))
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn claim_of(pool: &PgPool, version: Uuid) -> Uuid {
    sqlx::query_scalar("SELECT id FROM claims WHERE artifact_version_id = $1 LIMIT 1")
        .bind(version)
        .fetch_one(pool)
        .await
        .unwrap()
}

#[sqlx::test(migrations = "./migrations")]
async fn claim_checks_and_reports_reject_update_and_delete(
    opts: PgPoolOptions,
    conn: PgConnectOptions,
) {
    let pool = crate::pool::patient(opts, conn).await;
    let env = Env::new(pool.clone()).await;
    let version = env.output_version().await.0;
    insert_report(&pool, &env.f, version, REPORT).await.unwrap();
    let report: Uuid = sqlx::query_scalar("SELECT id FROM evidence_reports")
        .fetch_one(&pool)
        .await
        .unwrap();
    let claim = claim_of(&pool, version).await;
    check_row(&pool, &env.f, report, claim, CHECK)
        .await
        .unwrap();
    for sql in [
        "UPDATE evidence_reports SET code = code",
        "DELETE FROM evidence_reports",
        "UPDATE claim_checks SET code = code",
        "DELETE FROM claim_checks",
    ] {
        sqlstate(sqlx::query(sql).execute(&pool).await.unwrap_err(), "P0001");
    }
    assert_eq!(rows(&pool, "evidence_reports").await, 1);
    assert_eq!(rows(&pool, "claim_checks").await, 1);
}

#[sqlx::test(migrations = "./migrations")]
async fn report_constraints_reject_impossible_rows(opts: PgPoolOptions, conn: PgConnectOptions) {
    let pool = crate::pool::patient(opts, conn).await;
    let env = Env::new(pool.clone()).await;
    let version = env.output_version().await.0;
    let f = &env.f;
    for set in [
        "'report', 'x', 1, 1, 0, 0, '{}'::jsonb",
        "'report', NULL, 1, NULL, 0, 0, '{}'::jsonb",
        "'unavailable', 'c', 1, 0, NULL, NULL, NULL",
        "'unavailable', 'c', 1, NULL, NULL, NULL, '{}'::jsonb",
        "'unavailable', '', 1, NULL, NULL, NULL, NULL",
        "'report', NULL, 1, 1, -1, 0, '{}'::jsonb",
        "'other', NULL, 1, 1, 0, 0, '{}'::jsonb",
        "'report', NULL, 0, 1, 0, 0, '{}'::jsonb",
    ] {
        sqlstate(
            insert_report(&pool, f, version, set).await.unwrap_err(),
            "23514",
        );
    }
    // A job without its run.
    let lonely = sqlx::query(
        "INSERT INTO evidence_reports (id, workspace_id, artifact_version_id, job_id, outcome, verifier_version, passed, failed, unverified, report) \
         VALUES (gen_random_uuid(), $1, $2, $3, 'report', 1, 0, 0, 0, '{}'::jsonb)",
    )
    .bind(f.workspace)
    .bind(version)
    .bind(f.job)
    .execute(&pool)
    .await
    .unwrap_err();
    sqlstate(lonely, "23514");
    // A version of another workspace.
    let foreign = Env::new(pool.clone()).await;
    let theirs = foreign.output_version().await.0;
    sqlstate(
        insert_report(&pool, f, theirs, REPORT).await.unwrap_err(),
        "23503",
    );
    // Controls: Task 30's shape (no job, no run), and an empty report with zero counts.
    insert_report(
        &pool,
        f,
        version,
        "'unavailable', 'verification_unavailable', 1, NULL, NULL, NULL, NULL",
    )
    .await
    .unwrap();
    insert_report(&pool, f, version, "'report', NULL, 1, 0, 0, 0, '{}'::jsonb")
        .await
        .unwrap();

    let report: Uuid = sqlx::query_scalar("SELECT id FROM evidence_reports LIMIT 1")
        .fetch_one(&pool)
        .await
        .unwrap();
    let claim = claim_of(&pool, version).await;
    for set in [
        "'x', 'inconclusive', 'none', 'c', '{}'::jsonb, 'harness', false, 1, NULL, NULL, NULL, NULL, NULL",
        "'resolve', 'x', 'none', 'c', '{}'::jsonb, 'harness', false, 1, NULL, NULL, NULL, NULL, NULL",
        "'resolve', 'inconclusive', 'x', 'c', '{}'::jsonb, 'harness', false, 1, NULL, NULL, NULL, NULL, NULL",
        "'resolve', 'inconclusive', 'none', 'c', '{}'::jsonb, 'model', false, 1, NULL, NULL, NULL, NULL, NULL",
        "'resolve', 'inconclusive', 'none', 'c', '{}'::jsonb, 'harness', false, 1, NULL, NULL, NULL, NULL, -1",
        "'resolve', 'inconclusive', 'none', '', '{}'::jsonb, 'harness', false, 1, NULL, NULL, NULL, NULL, NULL",
        "'resolve', 'inconclusive', 'none', 'c', '{}'::jsonb, 'harness', false, 1, 'p', NULL, NULL, NULL, NULL",
    ] {
        sqlstate(
            check_row(&pool, f, report, claim, set).await.unwrap_err(),
            "23514",
        );
    }
    let foreign_claim = claim_of(&pool, theirs).await;
    sqlstate(
        check_row(&pool, f, report, foreign_claim, CHECK)
            .await
            .unwrap_err(),
        "23503",
    );
    let random_call = "'resolve', 'inconclusive', 'none', 'c', '{}'::jsonb, 'harness', false, 1, NULL, NULL, NULL, gen_random_uuid(), NULL";
    sqlstate(
        check_row(&pool, f, report, claim, random_call)
            .await
            .unwrap_err(),
        "23503",
    );
}

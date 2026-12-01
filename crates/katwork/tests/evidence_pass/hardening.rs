//! Fixes folded in after an independent review of the plan: the Space scope of the load, the
//! locator check after an extractor change, one verification window per run, the unavailable
//! path's rechecks, a fault in output discovery, and the bound on bytes held per pass.
use std::sync::Arc;

use katwork::{
    agent::ExtractFn,
    docs::ExtractorId,
    evidence::pass::{self, EvidenceOutcome},
    ids::*,
};
use serde_json::json;
use sqlx::{Connection, PgPool};
use uuid::Uuid;

use crate::{
    files::{cell_block, extracted, text_block, xlsx_extractor},
    harness::*,
};

const THAI: &str = "รายได้รวม 1,250 ล้านบาท";

async fn simple(env: &Env) -> (Src, ArtifactVersionId) {
    let (src, cite) = env.cited(THAI).await;
    let version = env
        .write_docx_claims("out", json!([claim(THAI, "number", &[cite])]))
        .await;
    (src, version)
}

async fn other_space(env: &Env) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO spaces (id, workspace_id, name, allow_external) SELECT gen_random_uuid(), workspace_id, 'other', false FROM spaces WHERE id = $1 RETURNING id",
    )
    .bind(env.f.space)
    .fetch_one(&env.pool)
    .await
    .unwrap()
}

#[sqlx::test(migrations = "./migrations")]
async fn source_outside_the_space_is_never_opened(pool: PgPool) {
    let env = Env::new(pool).await;
    let (src, version) = simple(&env).await;
    let other = other_space(&env).await;
    sqlx::query("UPDATE artifacts SET space_id = $1 WHERE id = $2")
        .bind(other)
        .bind(src.file.id)
        .execute(&env.pool)
        .await
        .unwrap();
    let (ex, seen) = recording(fake(&[&src]));
    let error = pass::verify_version(&env.env(&ex), version)
        .await
        .unwrap_err();
    assert_eq!(error.code(), "verification_unavailable");
    assert!(seen.lock().unwrap().is_empty(), "the source was read");
    // Nor was its blob opened: the file is gone from disk and the answer is the same.
    std::fs::remove_file(env.blob_file(&src)).unwrap();
    let error = pass::verify_version(&env.env(&ex), version)
        .await
        .unwrap_err();
    assert_eq!(error.code(), "verification_unavailable");
    assert_eq!(env.rows("evidence_reports").await, 0);
}

#[sqlx::test(migrations = "./migrations")]
async fn frozen_locator_must_be_the_fresh_blocks_own(pool: PgPool) {
    let env = Env::new(pool).await;
    let v1 = xlsx_extractor();
    let v2 = ExtractorId {
        name: v1.name.clone(),
        version: 2,
    };
    let src = env
        .src_with("b.txt", v1, vec![cell_block(1, 1, "Budget", 7, 2, "1,250")])
        .await;
    let cite = env.cite_span(src.spans[0]).await;
    let version = env
        .write_docx_claims("out", json!([claim("รายได้ 1,250", "number", &[cite])]))
        .await;
    let with = |row: u32| -> ExtractFn {
        let v2 = v2.clone();
        Arc::new(move |_, _, _| {
            Ok(extracted(
                v2.clone(),
                vec![cell_block(1, 1, "Budget", row, 2, "1,250")],
            ))
        })
    };
    // The same ordinal, the same text, another cell: never support.
    pass::verify_version(&env.env(&with(8)), version)
        .await
        .unwrap();
    let moved = Env::by_text(&env.report_json(version).await, "รายได้ 1,250").clone();
    assert_eq!(
        (&moved["status"], &moved["code"]),
        (&json!("unverified"), &json!("stale")),
        "{moved}"
    );
    // The unchanged cell is still the cell.
    pass::verify_version(&env.env(&with(7)), version)
        .await
        .unwrap();
    let same = Env::by_text(&env.report_json(version).await, "รายได้ 1,250").clone();
    assert_ne!(same["code"], "stale", "{same}");
}

#[sqlx::test(migrations = "./migrations")]
async fn one_slow_output_does_not_starve_the_next(pool: PgPool) {
    let env = Env::new(pool).await;
    let (slow, c1) = env.cited(THAI).await;
    let (quick, c2) = env.cited(THAI).await;
    env.write_docx_claims("a", json!([claim(THAI, "number", &[c1])]))
        .await;
    env.write_docx_claims("b", json!([claim(THAI, "number", &[c2])]))
        .await;
    let slow_bytes = slow.bytes.clone();
    let inner = fake(&[&quick]);
    let ex: ExtractFn = Arc::new(move |kind, bytes, limits| {
        if bytes == slow_bytes.as_slice() {
            loop {
                katwork::docs::deadline::check()?;
                std::thread::yield_now();
            }
        }
        inner(kind, bytes, limits)
    });
    let window = pass::PassEnv {
        deadline: Some(tokio::time::Instant::now() + std::time::Duration::from_secs(10)),
        ..env.env(&ex)
    };
    let outcomes = pass::verify_run(&window, RunId(env.f.run)).await.unwrap();
    assert!(
        matches!(
            outcomes.as_slice(),
            [EvidenceOutcome::Unavailable { name: a, .. }, EvidenceOutcome::Report(b)] if a == "a.docx" && b.name == "b.docx"
        ),
        "{outcomes:?}"
    );
}

/// Holds the output's artifact row, so the unavailable record waits on the lock.
async fn hold(env: &Env, artifact: ArtifactId) -> (sqlx::PgConnection, i32) {
    let mut conn = sqlx::PgConnection::connect_with(&env.pool.connect_options())
        .await
        .unwrap();
    let pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&mut conn)
        .await
        .unwrap();
    sqlx::query("BEGIN").execute(&mut conn).await.unwrap();
    sqlx::query("SELECT id FROM artifacts WHERE id = $1 FOR NO KEY UPDATE")
        .bind(artifact)
        .fetch_all(&mut conn)
        .await
        .unwrap();
    (conn, pid)
}

#[sqlx::test(migrations = "./migrations")]
async fn unavailable_record_rechecks_lease_and_cancellation_after_its_lock_wait(pool: PgPool) {
    let env = Env::new(pool).await;
    let (src, version) = simple(&env).await;
    let ex = fake(&[&src]);
    let artifact = env.artifact_of(version).await;
    // The lease ends while the record waits for the lock.
    let (mut holder, pid) = hold(&env, artifact).await;
    let e = env.env(&ex);
    let record = pass::record_unavailable(&e, version);
    let steal = async {
        crate::support::locks::wait_until_blocked_on(&env.pool, pid, "artifacts").await;
        sqlx::query("UPDATE task_leases SET expires_at = clock_timestamp() - interval '1 second' WHERE task_id = $1")
            .bind(env.f.task)
            .execute(&env.pool)
            .await
            .unwrap();
        sqlx::query("COMMIT").execute(&mut holder).await.unwrap();
    };
    let (result, ()) = tokio::join!(record, steal);
    assert_eq!(result.unwrap_err().code(), "lease_lost");
    assert_eq!(env.rows("evidence_reports").await, 0);
    // Restore the lease; the token is cancelled while the record waits.
    sqlx::query("UPDATE task_leases SET expires_at = clock_timestamp() + interval '1 hour' WHERE task_id = $1")
        .bind(env.f.task)
        .execute(&env.pool)
        .await
        .unwrap();
    let (mut holder, pid) = hold(&env, artifact).await;
    let e = env.env(&ex);
    let record = pass::record_unavailable(&e, version);
    let cancel = async {
        crate::support::locks::wait_until_blocked_on(&env.pool, pid, "artifacts").await;
        env.cancel.cancel();
        sqlx::query("COMMIT").execute(&mut holder).await.unwrap();
    };
    let (result, ()) = tokio::join!(record, cancel);
    assert_eq!(result.unwrap_err().code(), "verification_unavailable");
    assert_eq!(env.rows("evidence_reports").await, 0);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_late_acknowledged_report_is_never_followed_by_unavailable(pool: PgPool) {
    let env = Env::new(pool).await;
    let (src, version) = simple(&env).await;
    let ex = fake(&[&src]);
    let summary = pass::verify_version(&env.env(&ex), version).await.unwrap();
    // The caller never heard of the commit and falls back.
    let outcome = pass::record_unavailable(&env.env(&ex), version)
        .await
        .unwrap();
    assert!(
        matches!(&outcome, EvidenceOutcome::Report(s) if s.report_id == summary.report_id),
        "{outcome:?}"
    );
    assert_eq!(env.rows("evidence_reports").await, 1);
}

#[sqlx::test(migrations = "./migrations")]
async fn many_refs_to_one_large_block_stay_bounded(pool: PgPool) {
    let env = Env::new(pool).await;
    let big = format!("{THAI} {}", "ก".repeat(50_000));
    let src = env.src("big.txt", vec![text_block(1, &big)]).await;
    let cite = env.cite_span(src.spans[0]).await;
    let (version, artifact) = env.write_plain("out").await;
    let claims = (0..20).map(|i| new_claim(i, THAI, &[cite])).collect();
    env.insert_claims(version, artifact, claims).await;
    let (ex, seen) = recording(fake(&[&src]));
    pass::verify_version(&env.env(&ex), version).await.unwrap();
    assert_eq!(
        seen.lock().unwrap().len(),
        1,
        "one extraction for twenty refs"
    );
    let tight = pass::PassEnv {
        bound_bytes: 512 * 1024,
        ..env.env(&ex)
    };
    let error = pass::verify_version(&tight, version).await.unwrap_err();
    assert_eq!(error.code(), "verification_unavailable");
}

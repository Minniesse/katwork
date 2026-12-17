//! The pass over real and fake sources: what it stores, and which claims can never pass.
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use std::sync::Arc;

use katwork::{
    agent::{ExtractFn, Tool},
    docs::ExtractorId,
    evidence::{codes::CODES, pass},
    ids::*,
};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::harness::*;

#[sqlx::test(migrations = "./migrations")]
async fn pass_appends_checks_and_one_report(opts: PgPoolOptions, conn: PgConnectOptions) {
    let pool = crate::pool::patient(opts, conn).await;
    let env = Env::new(pool).await;
    let (a, ca) = env.cited("รายได้รวม 1,250 ล้านบาท").await;
    let (b, cb) = env.cited("total revenue 1,250 million").await;
    let (c, cc) = env.cited("alpha one").await;
    let (d, cd) = env.cited("beta two").await;
    let (hi, lo) = if cc.0 > cd.0 { (cc, cd) } else { (cd, cc) };
    let version = env
        .write_docx_claims(
            "out",
            json!([
                claim("รายได้รวม 1,250 ล้านบาท", "number", &[ca]),
                claim("total revenue 1,300 million", "number", &[cb]),
                claim("alpha and beta", "fact", &[hi, lo]),
            ]),
        )
        .await;
    let ex = fake(&[&a, &b, &c, &d]);
    let summary = pass::verify_version(&env.env(&ex), version).await.unwrap();
    assert_eq!(env.rows("evidence_reports").await, 1);
    let report = env.report_json(version).await;
    let row: (String, Option<Uuid>, Option<Uuid>) =
        sqlx::query_as("SELECT outcome, job_id, run_id FROM evidence_reports")
            .fetch_one(&env.pool)
            .await
            .unwrap();
    assert_eq!(row.0, "report");
    assert_eq!((row.1, row.2), (Some(env.f.job), Some(env.f.run)));
    let shown: i64 = report["claims"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["checks"].as_array().unwrap().len() as i64)
        .sum();
    assert_eq!(env.rows("claim_checks").await, shown);
    for check in env.checks(summary.report_id).await {
        use sqlx::Row;
        let code: String = check.get("code");
        assert!(CODES.contains(&code.as_str()), "{code}");
        let claim: Uuid = check.get("claim_id");
        let owner: Uuid =
            sqlx::query_scalar("SELECT artifact_version_id FROM claims WHERE id = $1")
                .bind(claim)
                .fetch_one(&env.pool)
                .await
                .unwrap();
        assert_eq!(owner, version.0);
    }
    let ordinals: Vec<i64> = report["claims"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["ordinal"].as_i64().unwrap())
        .collect();
    assert_eq!(ordinals, [1, 2, 3, 4]);
    assert_eq!(
        Env::by_text(&report, "รายได้รวม 1,250 ล้านบาท")["status"],
        "passed"
    );
    let failed = Env::by_text(&report, "total revenue 1,300 million");
    assert_eq!(failed["status"], "failed");
    assert_eq!(failed["code"], "number_mismatch");
    let two = Env::by_text(&report, "alpha and beta")["refs"]
        .as_array()
        .unwrap()
        .clone();
    let stored: Vec<Uuid> = sqlx::query_scalar(
        "SELECT r.citation_id FROM claim_refs r JOIN claims c ON c.id = r.claim_id
         WHERE c.artifact_version_id = $1 AND c.text = 'alpha and beta' ORDER BY r.ordinal",
    )
    .bind(version)
    .fetch_all(&env.pool)
    .await
    .unwrap();
    let shown: Vec<Value> = two.iter().map(|r| r["citationId"].clone()).collect();
    assert_eq!(Value::Array(shown), json!(stored));
}

const THAI: &str = "รายได้รวม 1,250 ล้านบาท";

/// The row of `version`'s newest report whose claim has this text.
async fn claim_row(env: &Env, version: ArtifactVersionId, text: &str) -> Value {
    Env::by_text(&env.report_json(version).await, text).clone()
}

#[sqlx::test(migrations = "./migrations")]
async fn report_counts_match_rollup_and_missing_lists_unverified(
    opts: PgPoolOptions,
    conn: PgConnectOptions,
) {
    let pool = crate::pool::patient(opts, conn).await;
    let env = Env::new(pool).await;
    let (a, ca) = env.cited(THAI).await;
    let (b, cb) = env.cited("total revenue 1,250 million").await;
    let version = env
        .write_docx_claims(
            "out",
            json!([
                claim(THAI, "number", &[ca]),
                claim("total revenue 1,300 million", "number", &[cb]),
            ]),
        )
        .await;
    let ex = fake(&[&a, &b]);
    pass::verify_version(&env.env(&ex), version).await.unwrap();
    let report = env.report_json(version).await;
    env.replay(version, &report).await;
    let count = |status: &str| {
        report["claims"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|c| c["status"] == status)
            .count()
    };
    assert_eq!(report["counts"]["passed"], count("passed"));
    assert_eq!(report["counts"]["failed"], count("failed"));
    assert_eq!(report["counts"]["unverified"], count("unverified"));
    let unverified: Vec<&Value> = report["claims"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|c| c["status"] == "unverified")
        .map(|c| &c["ordinal"])
        .collect();
    assert_eq!(report["missing"], json!(unverified));
    assert_eq!(report["missing"], json!([1]));
}

#[sqlx::test(migrations = "./migrations")]
async fn tampered_source_marks_claims_stale(opts: PgPoolOptions, conn: PgConnectOptions) {
    let pool = crate::pool::patient(opts, conn).await;
    let env = Env::new(pool).await;
    let (a_overwrite, c1) = env.cited(THAI).await;
    let (a_append, c2) = env.cited(THAI).await;
    let (a_missing, c3) = env.cited(THAI).await;
    let (b, cb) = env.cited(THAI).await;
    let version = env
        .write_docx_claims(
            "out",
            json!([
                claim(&format!("{THAI} ปีนี้"), "number", &[c1]),
                claim(&format!("{THAI} ปีหน้า"), "fact", &[c1]),
                claim(&format!("{THAI} ปีก่อน"), "fact", &[c2]),
                claim(&format!("{THAI} ปีที่แล้ว"), "fact", &[c3]),
                claim(THAI, "number", &[cb]),
            ]),
        )
        .await;
    let sources = [&a_overwrite, &a_append, &a_missing, &b];
    let ex = fake(&sources);
    // Warm the read cache: the pass never reads it.
    katwork::artifacts::tools::ReadFile::new(crate::files::deps(&env.core, ex.clone()))
        .call(&env.ctx(), json!({"file_id": a_overwrite.file.id}))
        .await
        .unwrap();
    let same_length = vec![b'x'; a_overwrite.bytes.len()];
    std::fs::write(env.blob_file(&a_overwrite), same_length).unwrap();
    let mut longer = a_append.bytes.clone();
    longer.push(b'x');
    std::fs::write(env.blob_file(&a_append), longer).unwrap();
    std::fs::remove_file(env.blob_file(&a_missing)).unwrap();
    pass::verify_version(&env.env(&ex), version).await.unwrap();
    let report = env.report_json(version).await;
    for text in [
        format!("{THAI} ปีนี้"),
        format!("{THAI} ปีหน้า"),
        format!("{THAI} ปีก่อน"),
        format!("{THAI} ปีที่แล้ว"),
    ] {
        let claim = Env::by_text(&report, &text);
        assert_eq!(
            (&claim["status"], &claim["code"]),
            (&json!("unverified"), &json!("stale")),
            "{text}"
        );
        for r in claim["refs"].as_array().unwrap() {
            assert!(r["exact"].is_null(), "{r}");
            assert_eq!(r["reason"], "stale");
        }
    }
    let control = Env::by_text(&report, THAI);
    assert_eq!(control["status"], "passed", "{control}");
    let details: String =
        sqlx::query_scalar("SELECT COALESCE(string_agg(detail::text, ' '), '') FROM claim_checks")
            .fetch_one(&env.pool)
            .await
            .unwrap();
    assert!(!details.contains("1,250"), "{details}");
}

#[sqlx::test(migrations = "./migrations")]
async fn extractor_version_bump_relocates_the_quote(opts: PgPoolOptions, conn: PgConnectOptions) {
    let pool = crate::pool::patient(opts, conn).await;
    let env = Env::new(pool).await;
    let key = "word/document.xml";
    // The context words are function words the verifier reads: any other word of the block's
    // segment would hold the figure (round 6).
    let original = "นี้ รายได้ 1,250 ล้านบาท นั้น";
    let docx = ExtractorId {
        name: "docx-accepted".into(),
        version: 1,
    };
    let src = env
        .src_with(
            "a.docx.txt",
            docx.clone(),
            vec![crate::files::docx_block(key, 3, 0, original)],
        )
        .await;
    let quote = "รายได้ 1,250 ล้านบาท";
    let cite = env.cite_quote(src.spans[0], quote).await;
    let version = env
        .write_docx_claims("out", json!([claim(quote, "number", &[cite])]))
        .await;
    let before: String = sqlx::query_scalar("SELECT source_ref::text FROM claim_refs LIMIT 1")
        .fetch_one(&env.pool)
        .await
        .unwrap();
    let with = |extractor: ExtractorId, part: &str, text: &str| -> ExtractFn {
        let (bytes, part, text) = (src.bytes.clone(), part.to_owned(), text.to_owned());
        Arc::new(move |_, b, _| {
            assert_eq!(b, bytes.as_slice());
            Ok(crate::files::extracted(
                extractor.clone(),
                vec![crate::files::docx_block(&part, 3, 0, &text)],
            ))
        })
    };
    let v2 = ExtractorId {
        name: "docx-accepted".into(),
        version: 2,
    };
    let verdict = |ex: ExtractFn| {
        let (env,) = (&env,);
        async move {
            pass::verify_version(&env.env(&ex), version).await.unwrap();
            claim_row(env, version, quote).await
        }
    };
    let moved = verdict(with(v2.clone(), key, "ที่ นี้ รายได้ 1,250 ล้านบาท นั้น")).await;
    assert_eq!(moved["status"], "passed", "{moved}");
    assert_eq!(moved["refs"][0]["exact"], quote);
    let after: String = sqlx::query_scalar("SELECT source_ref::text FROM claim_refs LIMIT 1")
        .fetch_one(&env.pool)
        .await
        .unwrap();
    assert_eq!(before, after);
    let stale = |claim: &Value| {
        assert_eq!(
            (&claim["status"], &claim["code"]),
            (&json!("unverified"), &json!("stale")),
            "{claim}"
        );
    };
    // (a) the same version: only the text-hash rule catches an appended tail
    stale(&verdict(with(docx.clone(), key, &format!("{original} เพิ่ม"))).await);
    // (b) a newer version where the quote and its context occur twice
    stale(
        &verdict(with(
            v2.clone(),
            key,
            "x นี้ รายได้ 1,250 ล้านบาท นั้น นี้ รายได้ 1,250 ล้านบาท นั้น",
        ))
        .await,
    );
    // (c) the quote edited
    stale(&verdict(with(v2.clone(), key, "ข้อความใหม่ นี้ รายได้ 1,251 ล้านบาท นั้น")).await);
    // (d) the block is somewhere else
    stale(&verdict(with(v2.clone(), "word/header1.xml", original)).await);
    // (e) another reader
    let other = ExtractorId {
        name: "docx-other".into(),
        version: 2,
    };
    stale(&verdict(with(other, key, original)).await);
}

#[sqlx::test(migrations = "./migrations")]
async fn second_pass_appends_and_keeps_the_first(opts: PgPoolOptions, conn: PgConnectOptions) {
    let pool = crate::pool::patient(opts, conn).await;
    let env = Env::new(pool).await;
    let (a, ca) = env.cited(THAI).await;
    let version = env
        .write_docx_claims("out", json!([claim(THAI, "number", &[ca])]))
        .await;
    let ex = fake(&[&a]);
    let first = pass::verify_version(&env.env(&ex), version).await.unwrap();
    let snapshot = |id: EvidenceReportId| {
        let env = &env;
        async move {
            let report: String =
                sqlx::query_scalar("SELECT report::text FROM evidence_reports WHERE id = $1")
                    .bind(id)
                    .fetch_one(&env.pool)
                    .await
                    .unwrap();
            let details: String = sqlx::query_scalar(
                "SELECT COALESCE(string_agg(id::text || detail::text, ',' ORDER BY id), '') FROM claim_checks WHERE report_id = $1",
            )
            .bind(id)
            .fetch_one(&env.pool)
            .await
            .unwrap();
            (report, details)
        }
    };
    let before = snapshot(first.report_id).await;
    let second = pass::verify_version(&env.env(&ex), version).await.unwrap();
    assert_ne!(first.report_id, second.report_id);
    assert_eq!(env.rows("evidence_reports").await, 2);
    assert_eq!(before, snapshot(first.report_id).await);
    let (env1, env2) = (env.env(&ex), env.env(&ex));
    let (x, y) = tokio::join!(
        pass::verify_version(&env1, version),
        pass::verify_version(&env2, version)
    );
    for summary in [x.unwrap(), y.unwrap()] {
        let stored: i64 =
            sqlx::query_scalar("SELECT count(*) FROM claim_checks WHERE report_id = $1")
                .bind(summary.report_id)
                .fetch_one(&env.pool)
                .await
                .unwrap();
        let shown: i64 = sqlx::query_scalar(
            "SELECT COALESCE(sum(jsonb_array_length(c->'checks')), 0)::bigint
             FROM evidence_reports e, jsonb_array_elements(e.report->'claims') c WHERE e.id = $1",
        )
        .bind(summary.report_id)
        .fetch_one(&env.pool)
        .await
        .unwrap();
        assert!(stored > 0);
        assert_eq!(stored, shown);
    }
}

/// A one-source output whose pass is easy to disturb: its claim passes under `fake`.
async fn simple(env: &Env) -> (Src, ArtifactVersionId) {
    let (src, cite) = env.cited(THAI).await;
    let version = env
        .write_docx_claims("out", json!([claim(THAI, "number", &[cite])]))
        .await;
    (src, version)
}

#[sqlx::test(migrations = "./migrations")]
async fn parser_refusal_or_oversize_source_is_unavailable(
    opts: PgPoolOptions,
    conn: PgConnectOptions,
) {
    let pool = crate::pool::patient(opts, conn).await;
    let env = Env::new(pool).await;
    let (src, version) = simple(&env).await;
    let refuse: ExtractFn = Arc::new(|_, _, _| Err(katwork::docs::DocError::Malformed("forced")));
    assert_eq!(
        pass::verify_version(&env.env(&refuse), version)
            .await
            .unwrap_err()
            .code(),
        "verification_unavailable"
    );
    assert_eq!(env.rows("evidence_reports").await, 0);
    let outcomes = pass::verify_run(&env.env(&refuse), RunId(env.f.run))
        .await
        .unwrap();
    assert!(matches!(
        outcomes.as_slice(),
        [pass::EvidenceOutcome::Unavailable {
            code: "verification_unavailable",
            ..
        }]
    ));
    // A source larger than the pool's input limit gives the same.
    let ex = fake(&[&src]);
    let small = katwork::docs::DocPool::new(
        1,
        katwork::docs::DocLimits {
            max_input_bytes: 4,
            ..katwork::docs::DocLimits::default()
        },
    )
    .unwrap();
    let limited = pass::PassEnv {
        docs: &small,
        ..env.env(&ex)
    };
    assert_eq!(
        pass::verify_version(&limited, version)
            .await
            .unwrap_err()
            .code(),
        "verification_unavailable"
    );
    let outcomes = pass::verify_run(&limited, RunId(env.f.run)).await.unwrap();
    assert!(matches!(
        outcomes.as_slice(),
        [pass::EvidenceOutcome::Unavailable { .. }]
    ));
}

#[sqlx::test(migrations = "./migrations")]
async fn reader_timeout_is_unavailable(opts: PgPoolOptions, conn: PgConnectOptions) {
    let pool = crate::pool::patient(opts, conn).await;
    let env = Env::new(pool).await;
    let (src, version) = simple(&env).await;
    // The read's deadline passes after its first check, by count, not by a clock: a loaded host
    // cannot run the pass out of time before the read starts. The pass window stays far off.
    let spin: ExtractFn = Arc::new(|_, _, _| {
        katwork::docs::deadline::expire_after_checks(0);
        loop {
            katwork::docs::deadline::check()?;
            std::thread::yield_now();
        }
    });
    let timed = pass::PassEnv {
        deadline: Some(tokio::time::Instant::now() + std::time::Duration::from_secs(600)),
        ..env.env(&spin)
    };
    let outcomes = pass::verify_run(&timed, RunId(env.f.run)).await.unwrap();
    assert!(
        matches!(
            outcomes.as_slice(),
            [pass::EvidenceOutcome::Unavailable {
                code: "verification_unavailable",
                ..
            }]
        ),
        "{outcomes:?}"
    );
    let kinds: Vec<String> = sqlx::query_scalar("SELECT outcome FROM evidence_reports")
        .fetch_all(&env.pool)
        .await
        .unwrap();
    assert_eq!(kinds, ["unavailable"]);
    let ex = fake(&[&src]);
    pass::verify_version(&env.env(&ex), version).await.unwrap();
    assert_eq!(env.rows("evidence_reports").await, 2);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_pass_deadline_that_has_passed_is_unavailable_and_stores_nothing(
    opts: PgPoolOptions,
    conn: PgConnectOptions,
) {
    let pool = crate::pool::patient(opts, conn).await;
    let env = Env::new(pool).await;
    let (src, version) = simple(&env).await;
    let ex = fake(&[&src]);
    // The deadline is the clock's own now: it has passed before the pass starts, on any host.
    let late = pass::PassEnv {
        deadline: Some(tokio::time::Instant::now()),
        ..env.env(&ex)
    };
    let error = pass::verify_version(&late, version).await.unwrap_err();
    assert_eq!(error.code(), "verification_unavailable");
    assert_eq!(env.rows("evidence_reports").await, 0);
    pass::verify_version(&env.env(&ex), version).await.unwrap();
    assert_eq!(env.rows("evidence_reports").await, 1);
}

#[sqlx::test(migrations = "./migrations")]
async fn check_only_with_a_passed_deadline_is_unavailable_and_stores_nothing(
    opts: PgPoolOptions,
    conn: PgConnectOptions,
) {
    let pool = crate::pool::patient(opts, conn).await;
    let env = Env::new(pool).await;
    // No claims: no source is read and no claim is compared, so only the deadline around the
    // call itself can refuse it.
    let version = env.write_docx_without_claims("plain").await;
    let ex = fake(&[]);
    let late = pass::PassEnv {
        deadline: Some(tokio::time::Instant::now()),
        ..env.env(&ex)
    };
    let error = pass::check_only(&late, version).await.err().unwrap();
    assert_eq!(error.code(), "verification_unavailable");
    assert_eq!(env.rows("evidence_reports").await, 0);
    // The same call with no deadline succeeds, so the refusal was the deadline's.
    assert!(pass::check_only(&env.env(&ex), version).await.is_ok());
    assert_eq!(env.rows("evidence_reports").await, 0);
}

fn gate() -> pass::test_hooks::Gate {
    pass::test_hooks::Gate {
        reached: Arc::new(tokio::sync::Notify::new()),
        release: Arc::new(tokio::sync::Notify::new()),
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn source_moved_to_another_space_is_never_published(
    opts: PgPoolOptions,
    conn: PgConnectOptions,
) {
    let pool = crate::pool::patient(opts, conn).await;
    let env = Env::new(pool).await;
    let (src, version) = simple(&env).await;
    let other: Uuid = sqlx::query_scalar(
        "INSERT INTO spaces (id, workspace_id, name, allow_external) SELECT gen_random_uuid(), workspace_id, 'other', false FROM spaces WHERE id = $1 RETURNING id",
    )
    .bind(env.f.space)
    .fetch_one(&env.pool)
    .await
    .unwrap();
    let ex = fake(&[&src]);
    let g = gate();
    let run = async {
        let e = env.env(&ex);
        pass::test_hooks::pause_after_step_2(g.clone(), pass::verify_version(&e, version)).await
    };
    let mover = async {
        g.reached.notified().await;
        sqlx::query("UPDATE artifacts SET space_id = $1 WHERE id = $2")
            .bind(other)
            .bind(src.file.id)
            .execute(&env.pool)
            .await
            .unwrap();
        g.release.notify_one();
    };
    let (result, ()) = tokio::join!(run, mover);
    assert_eq!(result.unwrap_err().code(), "verification_unavailable");
    assert_eq!(env.rows("evidence_reports").await, 0);
    // The read-only check refuses the same way.
    let tool = katwork::evidence::check_tool::CheckArtifact::new(crate::files::deps(&env.core, ex));
    let error = tool
        .call(
            &env.ctx(),
            json!({"file_id": env.artifact_of(version).await}),
        )
        .await
        .err()
        .unwrap();
    assert!(
        matches!(error, katwork::agent::ToolError::Failed(ref code) if code == "verification_unavailable"),
        "{error:?}"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn verification_after_lease_loss_writes_nothing(opts: PgPoolOptions, conn: PgConnectOptions) {
    let pool = crate::pool::patient(opts, conn).await;
    let env = Env::new(pool).await;
    let (src, version) = simple(&env).await;
    let ex = fake(&[&src]);
    let expire = || async {
        sqlx::query("UPDATE task_leases SET expires_at = clock_timestamp() - interval '1 second' WHERE task_id = $1")
            .bind(env.f.task)
            .execute(&env.pool)
            .await
            .unwrap();
    };
    // (a) the lease ends after the sources were read
    let g = gate();
    let run = async {
        let e = env.env(&ex);
        pass::test_hooks::pause_after_step_2(g.clone(), pass::verify_version(&e, version)).await
    };
    let steal = async {
        g.reached.notified().await;
        expire().await;
        g.release.notify_one();
    };
    let (result, ()) = tokio::join!(run, steal);
    assert_eq!(result.unwrap_err().code(), "lease_lost");
    // (c) and (d): the recording and the run's pass fence too
    let e = env.env(&ex);
    assert_eq!(
        pass::record_unavailable(&e, version)
            .await
            .unwrap_err()
            .code(),
        "lease_lost"
    );
    assert_eq!(
        pass::verify_run(&e, RunId(env.f.run))
            .await
            .unwrap_err()
            .code(),
        "lease_lost"
    );
    assert_eq!(env.rows("evidence_reports").await, 0);
    assert_eq!(env.rows("claim_checks").await, 0);
}

#[sqlx::test(migrations = "./migrations")]
async fn verification_after_lease_loss_during_the_lock_wait_writes_nothing(
    opts: PgPoolOptions,
    conn: PgConnectOptions,
) {
    let pool = crate::pool::patient(opts, conn).await;
    let env = Env::new(pool).await;
    let (src, version) = simple(&env).await;
    let ex = fake(&[&src]);
    let (mut holder, pid) = {
        use sqlx::Connection;
        let mut conn = sqlx::PgConnection::connect_with(&env.pool.connect_options())
            .await
            .unwrap();
        let pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
            .fetch_one(&mut conn)
            .await
            .unwrap();
        (conn, pid)
    };
    {
        use sqlx::Connection;
        let mut tx = holder.begin().await.unwrap();
        sqlx::query("SELECT id FROM artifacts WHERE id = $1 FOR NO KEY UPDATE")
            .bind(src.file.id)
            .fetch_all(&mut *tx)
            .await
            .unwrap();
        let mut e = env.env(&ex);
        // The steal is ordered by the lock tables, not by time: a lock wait that ends first
        // would answer `busy` on a slow runner.
        e.lock_timeout = std::time::Duration::from_secs(600);
        let run = pass::verify_version(&e, version);
        let steal = async {
            crate::support::locks::wait_until_blocked_on(&env.pool, pid, "artifacts").await;
            sqlx::query("UPDATE task_leases SET expires_at = clock_timestamp() - interval '1 second' WHERE task_id = $1")
                .bind(env.f.task)
                .execute(&env.pool)
                .await
                .unwrap();
            tx.commit().await.unwrap();
        };
        let (result, ()) = tokio::join!(run, steal);
        assert_eq!(result.unwrap_err().code(), "lease_lost");
    }
    assert_eq!(env.rows("evidence_reports").await, 0);
}

#[sqlx::test(migrations = "./migrations")]
async fn verification_cancelled_during_its_insert_leaves_pool_clean(
    opts: PgPoolOptions,
    conn: PgConnectOptions,
) {
    let pool = crate::pool::patient(opts, conn).await;
    let env = Env::new(pool).await;
    let (src, version) = simple(&env).await;
    let ex = fake(&[&src]);
    let single = env.single().await;
    for table in ["evidence_reports", "claim_checks"] {
        let e = pass::PassEnv {
            pool: &single,
            ..env.env(&ex)
        };
        crate::support::cancel_sql::drop_during_guarded_statement(&single, table, || {
            pass::verify_version(&e, version)
        })
        .await;
        assert_eq!(env.rows("evidence_reports").await, 0, "{table}");
        assert_eq!(env.rows("claim_checks").await, 0, "{table}");
        crate::support::assert_pool_clean(&single).await;
        crate::support::cancel_sql::probe_write(&single).await;
    }
    let e = pass::PassEnv {
        pool: &single,
        ..env.env(&ex)
    };
    pass::verify_version(&e, version).await.unwrap();
}

// ---- A claim reordered by the writers still matches its citation (#240 Done line) ----

/// The source is typed `น` SARA AM tone mark (the order a typist or phone produces), and so is
/// the claim; the writer stores the claim with the tone mark first. The pass must still read
/// the claim back from the file and pass it against the unchanged source.
async fn reordered_claim_passes(write: &str, pool: sqlx::PgPool) {
    let typed = "ค่าน\u{0E33}\u{0E49} 12.5 บาท";
    let logical = "ค่าน\u{0E49}\u{0E33} 12.5 บาท";
    let dir = crate::files::TestDir::new();
    let f = crate::support::Fixture::new(&pool).await;
    f.live_lease(&pool).await;
    let tenant = crate::files::tenant(&pool, &f).await;
    let limits = katwork::docs::DocLimits {
        call_timeout: std::time::Duration::from_secs(1_800),
        ..katwork::docs::DocLimits::default()
    };
    let core = crate::files::core(&pool, &dir, limits);
    let env = Env {
        pool,
        f,
        tenant,
        dir,
        core,
        cancel: tokio_util::sync::CancellationToken::new(),
    };
    let (src, cite) = env.cited(typed).await;
    let ctx = katwork::agent::ToolCtx {
        deadline: tokio::time::Instant::now() + std::time::Duration::from_secs(1_800),
        ..env.ctx()
    };
    let claim = claim(typed, "number", &[cite]);
    let (tool, args): (Box<dyn Tool>, Value) = match write {
        "docx" => (
            Box::new(katwork::docs::tools::WriteDocx::new(env.deps())),
            json!({"name": "o", "content": {"blocks": [{"type": "paragraph", "text": [claim]}]}}),
        ),
        "xlsx" => (
            Box::new(katwork::docs::tools::WriteXlsx::new(env.deps())),
            json!({"name": "o", "sheets": [{"name": "S", "rows": [[claim]]}]}),
        ),
        _ => (
            Box::new(katwork::docs::tools::WritePdfReport::new(env.deps())),
            json!({"name": "o", "content": {"blocks": [{"type": "paragraph", "text": [claim]}]}}),
        ),
    };
    let katwork::agent::ToolOutput::Text(receipt) = tool.call(&ctx, args).await.unwrap() else {
        panic!("writers never ask");
    };
    let receipt: Value = serde_json::from_str(&receipt).unwrap();
    let file: Uuid = receipt["file_id"].as_str().unwrap().parse().unwrap();
    let version: Uuid = sqlx::query_scalar(
        "SELECT id FROM artifact_versions WHERE artifact_id = $1 ORDER BY version DESC LIMIT 1",
    )
    .bind(file)
    .fetch_one(&env.pool)
    .await
    .unwrap();
    let ex = fake_over_real(&[&src]);
    pass::verify_version(&env.env(&ex), ArtifactVersionId(version))
        .await
        .unwrap();
    let report = env.report_json(ArtifactVersionId(version)).await;
    let c = Env::by_text(&report, logical);
    assert_eq!(c["status"], "passed", "{write}: {c}");
}

#[sqlx::test(migrations = "./migrations")]
async fn a_reordered_claim_in_a_docx_matches_its_citation(
    opts: PgPoolOptions,
    conn: PgConnectOptions,
) {
    reordered_claim_passes("docx", crate::pool::patient(opts, conn).await).await;
}

#[sqlx::test(migrations = "./migrations")]
async fn a_reordered_claim_in_an_xlsx_matches_its_citation(
    opts: PgPoolOptions,
    conn: PgConnectOptions,
) {
    reordered_claim_passes("xlsx", crate::pool::patient(opts, conn).await).await;
}

#[sqlx::test(migrations = "./migrations")]
async fn a_reordered_claim_in_a_pdf_report_matches_its_citation(
    opts: PgPoolOptions,
    conn: PgConnectOptions,
) {
    reordered_claim_passes("pdf", crate::pool::patient(opts, conn).await).await;
}

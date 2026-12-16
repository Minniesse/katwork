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
use sqlx::{
    Connection,
    postgres::{PgConnectOptions, PgPoolOptions},
};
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

/// The test's pool, from the shared helper, wrapped in its `Env`.
async fn patient(opts: PgPoolOptions, conn: PgConnectOptions) -> Env {
    Env::new(crate::pool::patient(opts, conn).await).await
}

/// Closes the test's pool, which waits for every connection to come back. A connection a pass
/// leaked would hang the test until the job timeout; this fails it with the cause instead.
async fn close(env: &Env) {
    tokio::time::timeout(std::time::Duration::from_secs(60), env.pool.close())
        .await
        .expect("a pool connection was never returned (a pass leaked it)");
}

#[sqlx::test(migrations = "./migrations")]
async fn source_outside_the_space_is_never_opened(opts: PgPoolOptions, conn: PgConnectOptions) {
    let pool = crate::pool::patient(opts, conn).await;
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
async fn frozen_locator_must_be_the_fresh_blocks_own(opts: PgPoolOptions, conn: PgConnectOptions) {
    let pool = crate::pool::patient(opts, conn).await;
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
async fn one_slow_output_does_not_starve_the_next(opts: PgPoolOptions, conn: PgConnectOptions) {
    let env = patient(opts, conn).await;
    let (slow, c1) = env.cited(THAI).await;
    let (quick, c2) = env.cited(THAI).await;
    let first = env
        .write_docx_claims("a", json!([claim(THAI, "number", &[c1])]))
        .await;
    env.write_docx_claims("b", json!([claim(THAI, "number", &[c2])]))
        .await;
    env.write_docx_claims("c", json!([claim(THAI, "number", &[c2])]))
        .await;
    let slow_bytes = slow.bytes.clone();
    let inner = fake(&[&quick]);
    let spent = Arc::new(std::sync::Mutex::new(None));
    let record = spent.clone();
    let ex: ExtractFn = Arc::new(move |kind, bytes, limits| {
        if bytes == slow_bytes.as_slice() {
            loop {
                if let Err(e) = katwork::docs::deadline::check() {
                    *record.lock().unwrap() = Some(std::time::Instant::now());
                    return Err(e);
                }
                std::thread::yield_now();
            }
        }
        inner(kind, bytes, limits)
    });
    // A third of the window, less the reserve, is far more than the fast outputs' own work, so a
    // loaded host cannot run them out of their share; the slow one still spends its whole share.
    // A first output whose pass ends more than 3 s after its 13 s (a fixed slot over 18 s, or the
    // whole window, even when something delays its extraction) fails the share check below (#244).
    let window = std::time::Duration::from_secs(45);
    let began = std::time::Instant::now();
    let timed = pass::PassEnv {
        deadline: Some(tokio::time::Instant::now() + window),
        ..env.env(&ex)
    };
    let outcomes = pass::verify_run(&timed, RunId(env.f.run)).await.unwrap();
    // The cut-off output records `unavailable` in the reserve its share keeps back (at most 2 s).
    // A loaded host can run that record past the reserve; `verify_run_checked` then leaves the
    // output without an outcome, for conclusion to record (#244). It never has a report.
    let rest = match outcomes.as_slice() {
        [EvidenceOutcome::Unavailable { name, code, .. }, rest @ ..] if name == "a.docx" => {
            assert_eq!(*code, "verification_unavailable");
            rest
        }
        all => all,
    };
    assert!(
        matches!(
            rest,
            [EvidenceOutcome::Report(b), EvidenceOutcome::Report(c)]
                if b.name == "b.docx" && c.name == "c.docx"
        ),
        "{outcomes:?}"
    );
    // No report row exists for the slow output, so the check below settles it from nothing.
    let reports: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM evidence_reports WHERE artifact_version_id = $1 AND outcome = 'report'",
    )
    .bind(first)
    .fetch_one(&env.pool)
    .await
    .unwrap();
    assert_eq!(reports, 0, "the cut-off output has a report row");
    // The fallback with no deadline settles the slow output as `unavailable`, never a report.
    let settled = pass::record_unavailable(&env.env(&ex), first)
        .await
        .unwrap();
    assert!(
        matches!(&settled, EvidenceOutcome::Unavailable { name, .. } if name == "a.docx"),
        "{settled:?}"
    );
    // The slow pass ended by its share of the window: a third, less the reserve (13 s of 45),
    // counted from the window's start, so a delay before extraction does not hide a larger slot.
    // Three seconds of slack cover a host that runs the deadline check late; a fixed 22 s slot,
    // which the old half-window bound let through, ends its pass at 20 s, and a fixed 19 s slot
    // at 17 s; both are over the 16 s bound.
    let took = spent
        .lock()
        .unwrap()
        .expect("the slow pass ended on its deadline")
        .duration_since(began);
    let share = std::time::Duration::from_secs(16);
    assert!(
        took < share,
        "the first output used {took:?} of {window:?}, over its share of {share:?}"
    );
    close(&env).await;
}

/// A written output whose artifact row another connection holds, so a pass over it waits for the
/// lock: the connection, its backend pid and the output's source.
async fn output_with_blocker(env: &Env) -> (sqlx::PgConnection, i32, Src) {
    let (src, cite) = env.cited(THAI).await;
    let version = env
        .write_docx_claims("a", json!([claim(THAI, "number", &[cite])]))
        .await;
    let artifact: Uuid =
        sqlx::query_scalar("SELECT artifact_id FROM artifact_versions WHERE id = $1")
            .bind(version)
            .fetch_one(&env.pool)
            .await
            .unwrap();
    let mut holder = sqlx::PgConnection::connect_with(&env.pool.connect_options())
        .await
        .unwrap();
    sqlx::query("BEGIN").execute(&mut holder).await.unwrap();
    sqlx::query("SELECT 1 FROM artifacts WHERE id = $1 FOR UPDATE")
        .bind(artifact)
        .execute(&mut holder)
        .await
        .unwrap();
    let holder_pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&mut holder)
        .await
        .unwrap();
    (holder, holder_pid, src)
}

/// Ends the blocker and waits for every transaction still queued on the artifact row to finish,
/// so none outlives the test and holds up the drop of its database. One bound covers both steps:
/// a blocker that cannot answer, or a backend that does not end, is an error, not a hang.
async fn release_and_drain(
    pool: &sqlx::PgPool,
    holder: &mut sqlx::PgConnection,
) -> Result<(), String> {
    tokio::time::timeout(std::time::Duration::from_secs(30), async {
        sqlx::query("ROLLBACK")
            .execute(&mut *holder)
            .await
            .map_err(|e| format!("the blocker's rollback failed: {e}"))?;
        loop {
            let left: i64 = sqlx::query_scalar(
                "SELECT count(*) FROM pg_stat_activity WHERE datname = current_database()
                    AND pid <> pg_backend_pid() AND state <> 'idle'
                    AND query ILIKE '%FOR SHARE%'",
            )
            .fetch_one(pool)
            .await
            .map_err(|e| format!("the drain query failed: {e}"))?;
            if left == 0 {
                return Ok(());
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap_or_else(|_| {
        Err(
            "the blocker did not end, or a queued backend of the cut-off output test never ended"
                .to_string(),
        )
    })
}

/// Runs `body`, then the cleanup on every path, a failed assertion or a panic included. The
/// body's own failure is the one reported; a cleanup failure after it is only printed.
async fn with_cleanup(
    env: &Env,
    holder: &mut sqlx::PgConnection,
    body: impl std::future::Future<Output = ()>,
) {
    let result = futures::FutureExt::catch_unwind(std::panic::AssertUnwindSafe(body)).await;
    let cleaned = release_and_drain(&env.pool, holder).await;
    match result {
        Err(panic) => {
            if let Err(why) = cleaned {
                eprintln!("cleanup of the cut-off output test also failed: {why}");
            }
            std::panic::resume_unwind(panic);
        }
        Ok(()) => cleaned.expect("cleanup of the cut-off output test"),
    }
}

/// A cut-off output's `unavailable` record starts inside the reserve its slot keeps back and
/// runs under the slot's end, not the pass's expired deadline. No clock decides it: another
/// connection holds the output's artifact row, so the pass waits for its lock until its deadline,
/// and the record then waits for the same lock until the slot's end. The record reports its start
/// (`test_hooks::observe_record_attempts`) with the backend its transaction runs on, and the
/// shared lock probe then shows that backend blocked by the fixture's blocker, besides the pass's.
/// The pass and the record drop their requests while queued, and a backend queued on a row lock
/// does not notice a closed socket, so both are still in the queue while the blocker holds; the
/// test looks once the run is over, with no sampling. A slot with no reserve, or a record given
/// the pass's deadline, never starts the record, and a second `verify_version` in its place never
/// reports (#244, #328). Where the record's wait ends is checked in
/// `a_cut_off_outputs_record_is_cut_at_its_slots_end`.
#[sqlx::test(migrations = "./migrations")]
async fn a_cut_off_output_gets_its_reserve_to_record_unavailable(
    opts: PgPoolOptions,
    conn: PgConnectOptions,
) {
    let env = patient(opts, conn).await;
    let (mut holder, holder_pid, src) = output_with_blocker(&env).await;
    let ex = fake(&[&src]);
    // One output, so its slot is the whole window: the pass ends 2 s before it (the reserve).
    let timed = pass::PassEnv {
        deadline: Some(tokio::time::Instant::now() + std::time::Duration::from_secs(10)),
        // Far longer than the window, so only the deadline ends a lock wait, and the queued
        // backends are still there when the test looks.
        lock_timeout: std::time::Duration::from_secs(600),
        ..env.env(&ex)
    };
    // The queued backends stay queued after their clients drop only if the server does not probe
    // for dead clients.
    let probe: String = sqlx::query_scalar("SHOW client_connection_check_interval")
        .fetch_one(&env.pool)
        .await
        .unwrap();
    assert_eq!(
        probe, "0",
        "a server that probes dead clients ends queued backends early"
    );
    let body = async {
        let (tx, mut attempts) = tokio::sync::mpsc::unbounded_channel();
        let run = pass::test_hooks::observe_record_attempts(
            tx,
            pass::verify_run(&timed, RunId(env.f.run)),
        );
        tokio::pin!(run);
        // Biased: after a host stall both are ready, and the report is the one that happened first.
        let attempt = tokio::select! {
            biased;
            attempt = attempts.recv() => attempt.expect("the record reported its start"),
            ended = &mut run => {
                panic!("the run ended ({ended:?}) without the record taking its lock")
            }
        };
        // The record's wait ends with the slot. This bound only turns a record that ignores its
        // deadline (it would wait out the 600 s lock timeout) into a failure that names it.
        let outcomes = tokio::time::timeout(std::time::Duration::from_secs(60), run)
            .await
            .expect("the record of the cut-off output outlived its slot")
            .unwrap();
        // The lock never came, so the record could not commit: the pass leaves no outcome.
        assert!(outcomes.is_empty(), "{outcomes:?}");
        // The record's own backend is blocked by the fixture's blocker, as is the pass's.
        let blocked = crate::support::locks::wait_until_backend_blocked_on(
            &env.pool,
            holder_pid,
            attempt.backend_pid,
        )
        .await;
        assert!(
            blocked.len() >= 2,
            "the pass's wait is missing beside the record's {}: {blocked:?}",
            attempt.backend_pid
        );
    };
    with_cleanup(&env, &mut holder, body).await;
    holder.close().await.unwrap();
    close(&env).await;
}

/// The record's wait is cut at the slot's end, to the millisecond. The record reports its start,
/// freezes the clock in that same poll and waits forever without touching the database, so the
/// only thing that can end it is the deadline it is bounded by, and nothing the host does after
/// the report changes what the test sees. The clock is then moved by hand to just before the
/// slot's end, where the run is still going, and past it, where it has ended with no outcome.
/// Both observations are always made: a host stall before the record started, which leaves no
/// time before the slot's end, fails the test by name. A bound moved either way, at the call or
/// in the enforcement, fails one of the two steps.
#[sqlx::test(migrations = "./migrations")]
async fn a_cut_off_outputs_record_is_cut_at_its_slots_end(
    opts: PgPoolOptions,
    conn: PgConnectOptions,
) {
    let env = patient(opts, conn).await;
    let (mut holder, _, src) = output_with_blocker(&env).await;
    let ex = fake(&[&src]);
    let timed = pass::PassEnv {
        deadline: Some(tokio::time::Instant::now() + std::time::Duration::from_secs(10)),
        lock_timeout: std::time::Duration::from_secs(600),
        ..env.env(&ex)
    };
    let body = async {
        let (tx, mut attempts) = tokio::sync::mpsc::unbounded_channel();
        let run = pass::test_hooks::freeze_at_record_attempts(
            tx,
            tokio::time::pause,
            pass::verify_run(&timed, RunId(env.f.run)),
        );
        tokio::pin!(run);
        let attempt = tokio::select! {
            biased;
            attempt = attempts.recv() => attempt.expect("the record reported its start"),
            ended = &mut run => {
                panic!("the run ended ({ended:?}) without the record starting")
            }
        };
        let _resume = ResumeClock;
        let slot_end = timed.deadline.unwrap();
        assert_eq!(
            attempt.deadline,
            Some(slot_end),
            "the record of the cut-off output was not given the slot's end"
        );
        let ms = std::time::Duration::from_millis(1);
        let left = slot_end.saturating_duration_since(tokio::time::Instant::now());
        assert!(
            left > ms,
            "a host stall before the record started left no time before the slot's end"
        );
        tokio::time::advance(left - ms).await;
        assert!(
            futures::poll!(run.as_mut()).is_pending(),
            "the record of the cut-off output was cut before its slot's end"
        );
        tokio::time::advance(ms * 2).await;
        let std::task::Poll::Ready(outcomes) = futures::poll!(run.as_mut()) else {
            panic!("the record of the cut-off output outlived its slot's end");
        };
        assert!(outcomes.unwrap().is_empty());
    };
    with_cleanup(&env, &mut holder, body).await;
    holder.close().await.unwrap();
    close(&env).await;
}

/// With two outputs the first is cut at its own slot's end, half the window, not at the run's
/// deadline, and the second still gets its turn and a report. The first is the one whose
/// artifact another connection holds; discovery lists outputs by artifact id, so the blocked one
/// is the one with the smaller id. Its record reports the deadline it was given: it must lie
/// where half the remaining window puts it, between the start of the run and the report, and
/// well before the run's deadline. The clock is then moved past that deadline by hand and
/// started again, and the run goes on to the second output on a live clock.
#[sqlx::test(migrations = "./migrations")]
async fn a_blocked_first_output_is_cut_at_its_slot_and_the_next_gets_its_turn(
    opts: PgPoolOptions,
    conn: PgConnectOptions,
) {
    let env = patient(opts, conn).await;
    let (src, cite) = env.cited(THAI).await;
    let (_, a1) = env
        .write_docx_as(&env.ctx(), "a", json!([claim(THAI, "number", &[cite])]))
        .await;
    let (_, a2) = env
        .write_docx_as(&env.ctx(), "b", json!([claim(THAI, "number", &[cite])]))
        .await;
    let (blocked, free) = if a1.0 < a2.0 { (a1, a2) } else { (a2, a1) };
    let mut holder = sqlx::PgConnection::connect_with(&env.pool.connect_options())
        .await
        .unwrap();
    sqlx::query("BEGIN").execute(&mut holder).await.unwrap();
    sqlx::query("SELECT 1 FROM artifacts WHERE id = $1 FOR UPDATE")
        .bind(blocked.0)
        .execute(&mut holder)
        .await
        .unwrap();
    let ex = fake(&[&src]);
    let window = std::time::Duration::from_secs(20);
    let began = tokio::time::Instant::now();
    let run_deadline = began + window;
    let timed = pass::PassEnv {
        deadline: Some(run_deadline),
        lock_timeout: std::time::Duration::from_secs(600),
        ..env.env(&ex)
    };
    let body = async {
        let (tx, mut attempts) = tokio::sync::mpsc::unbounded_channel();
        let run = pass::test_hooks::freeze_at_record_attempts(
            tx,
            tokio::time::pause,
            pass::verify_run(&timed, RunId(env.f.run)),
        );
        tokio::pin!(run);
        let attempt = tokio::select! {
            biased;
            attempt = attempts.recv() => attempt.expect("the record reported its start"),
            ended = &mut run => {
                panic!("the run ended ({ended:?}) without the record starting")
            }
        };
        let resume = ResumeClock;
        let reported = tokio::time::Instant::now();
        let slot_end = attempt.deadline.expect("the record was given a deadline");
        // Half of what is left when the slot is cut: (now + deadline) / 2, now somewhere
        // between the start of the run and this report.
        assert!(
            slot_end >= began + window / 2 && slot_end <= reported + (run_deadline - reported) / 2,
            "the first output's record was not given its own slot's end"
        );
        assert!(
            slot_end + std::time::Duration::from_secs(1) < run_deadline,
            "the first output's record was given the run's deadline"
        );
        tokio::time::advance(
            slot_end.saturating_duration_since(reported) + std::time::Duration::from_millis(1),
        )
        .await;
        drop(resume);
        let outcomes = tokio::time::timeout(std::time::Duration::from_secs(60), run)
            .await
            .expect("the second output never got its turn")
            .unwrap();
        assert_eq!(outcomes.len(), 1, "{outcomes:?}");
        match &outcomes[0] {
            EvidenceOutcome::Report(summary) => assert_eq!(summary.artifact_id, free),
            other => panic!("the second output has no report: {other:?}"),
        }
    };
    with_cleanup(&env, &mut holder, body).await;
    holder.close().await.unwrap();
    close(&env).await;
}

/// The unobserved record runs main's lock-timeout statement and no other: the statement a pooled
/// backend already has cached, so the record's first round trips are the ones it always made.
/// The pool has one connection, so the statements prepared on it can be read afterwards.
#[sqlx::test(migrations = "./migrations")]
async fn the_unobserved_record_runs_the_original_lock_timeout_statement(
    opts: PgPoolOptions,
    conn: PgConnectOptions,
) {
    let env = patient(opts, conn).await;
    let (src, cite) = env.cited(THAI).await;
    let version = env
        .write_docx_claims("a", json!([claim(THAI, "number", &[cite])]))
        .await;
    let ex = fake(&[&src]);
    let single = PgPoolOptions::new()
        .max_connections(1)
        .connect_with(env.pool.connect_options().as_ref().clone())
        .await
        .unwrap();
    let alone = pass::PassEnv {
        pool: &single,
        ..env.env(&ex)
    };
    pass::record_unavailable(&alone, version).await.unwrap();
    let prepared: Vec<String> = sqlx::query_scalar("SELECT statement FROM pg_prepared_statements")
        .fetch_all(&single)
        .await
        .unwrap();
    assert!(
        prepared
            .iter()
            .any(|s| s == "SELECT set_config('lock_timeout', $1, true)"),
        "main's lock-timeout statement was not run: {prepared:?}"
    );
    assert!(
        prepared.iter().all(|s| !s.contains("pg_backend_pid")),
        "an unobserved record asked for its backend pid: {prepared:?}"
    );
    single.close().await;
    close(&env).await;
}

/// Starts the clock again when dropped, so cleanup never runs on a frozen one.
struct ResumeClock;

impl Drop for ResumeClock {
    fn drop(&mut self) {
        tokio::time::resume();
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn frozen_stable_ids_must_match_the_fresh_block(opts: PgPoolOptions, conn: PgConnectOptions) {
    let pool = crate::pool::patient(opts, conn).await;
    use katwork::docs::Locator;
    let env = Env::new(pool).await;
    // DOCX: the same part, ordinal and text under another paragraph id.
    let key = "word/document.xml";
    let docx1 = ExtractorId {
        name: "docx-accepted".into(),
        version: 1,
    };
    let docx2 = ExtractorId {
        name: "docx-accepted".into(),
        version: 2,
    };
    let quote = "ก่อน รายได้ 1,250 ล้านบาท หลัง";
    let src = env
        .src_with(
            "d.txt",
            docx1,
            vec![crate::files::docx_block(key, 3, 0, quote)],
        )
        .await;
    let cite = env.cite_span(src.spans[0]).await;
    let version = env
        .write_docx_claims("out", json!([claim(quote, "number", &[cite])]))
        .await;
    let docx = |para: &str| -> ExtractFn {
        let (v2, para) = (docx2.clone(), para.to_owned());
        Arc::new(move |_, _, _| {
            let mut block = crate::files::docx_block(key, 3, 0, quote);
            block.locator = Locator::DocxParagraph {
                part: key.into(),
                ordinal: 3,
                para_id: Some(para.clone()),
            };
            Ok(extracted(v2.clone(), vec![block]))
        })
    };
    pass::verify_version(&env.env(&docx("FFFFFFFF")), version)
        .await
        .unwrap();
    let other = Env::by_text(&env.report_json(version).await, quote).clone();
    assert_eq!(other["code"], "stale", "{other}");
    pass::verify_version(&env.env(&docx("1A2B3C4D")), version)
        .await
        .unwrap();
    let same = Env::by_text(&env.report_json(version).await, quote).clone();
    assert_ne!(same["code"], "stale", "{same}");
    // XLSX: the same sheet name and cell under another sheet id.
    let x1 = xlsx_extractor();
    let x2 = ExtractorId {
        name: x1.name.clone(),
        version: 2,
    };
    let sheet = env
        .src_with("s.txt", x1, vec![cell_block(1, 1, "Budget", 7, 2, "1,250")])
        .await;
    let cite = env.cite_span(sheet.spans[0]).await;
    let version = env
        .write_docx_claims("out2", json!([claim("รายได้ 1,250", "number", &[cite])]))
        .await;
    let xlsx = |id: u32| -> ExtractFn {
        let x2 = x2.clone();
        Arc::new(move |_, _, _| {
            Ok(extracted(
                x2.clone(),
                vec![cell_block(1, id, "Budget", 7, 2, "1,250")],
            ))
        })
    };
    pass::verify_version(&env.env(&xlsx(2)), version)
        .await
        .unwrap();
    let moved = Env::by_text(&env.report_json(version).await, "รายได้ 1,250").clone();
    assert_eq!(moved["code"], "stale", "{moved}");
    pass::verify_version(&env.env(&xlsx(1)), version)
        .await
        .unwrap();
    let same = Env::by_text(&env.report_json(version).await, "รายได้ 1,250").clone();
    assert_ne!(same["code"], "stale", "{same}");
}

fn gate() -> pass::test_hooks::Gate {
    pass::test_hooks::Gate {
        reached: Arc::new(tokio::sync::Notify::new()),
        release: Arc::new(tokio::sync::Notify::new()),
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn target_and_sources_moved_together_are_never_published(
    opts: PgPoolOptions,
    conn: PgConnectOptions,
) {
    let pool = crate::pool::patient(opts, conn).await;
    let env = Env::new(pool).await;
    let (src, version) = simple(&env).await;
    let other = other_space(&env).await;
    let artifact = env.artifact_of(version).await;
    let ex = fake(&[&src]);
    let g = gate();
    let run = async {
        let e = env.env(&ex);
        pass::test_hooks::pause_after_step_2(g.clone(), pass::verify_version(&e, version)).await
    };
    let mover = async {
        g.reached.notified().await;
        sqlx::query("UPDATE artifacts SET space_id = $1 WHERE id = ANY($2)")
            .bind(other)
            .bind(vec![artifact.0, src.file.id.0])
            .execute(&env.pool)
            .await
            .unwrap();
        g.release.notify_one();
    };
    let (result, ()) = tokio::join!(run, mover);
    assert_eq!(result.unwrap_err().code(), "verification_unavailable");
    assert_eq!(env.rows("evidence_reports").await, 0);
    // The same for the unavailable record: the target is no longer in the authorized Space.
    let error = pass::record_unavailable(&env.env(&ex), version)
        .await
        .unwrap_err();
    assert_eq!(error.code(), "not_found");
    assert_eq!(env.rows("evidence_reports").await, 0);
}

#[sqlx::test(migrations = "./migrations")]
async fn source_moved_after_the_load_is_never_opened(opts: PgPoolOptions, conn: PgConnectOptions) {
    let pool = crate::pool::patient(opts, conn).await;
    let env = Env::new(pool).await;
    let (src, version) = simple(&env).await;
    let other = other_space(&env).await;
    let (ex, seen) = recording(fake(&[&src]));
    let g = gate();
    let run = async {
        let e = env.env(&ex);
        pass::test_hooks::pause_after_step_1(g.clone(), pass::verify_version(&e, version)).await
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
    assert!(seen.lock().unwrap().is_empty(), "the moved source was read");
}

#[sqlx::test(migrations = "./migrations")]
async fn both_report_paths_recheck_authority_just_before_commit(
    opts: PgPoolOptions,
    conn: PgConnectOptions,
) {
    let pool = crate::pool::patient(opts, conn).await;
    let env = Env::new(pool).await;
    let (src, version) = simple(&env).await;
    let ex = fake(&[&src]);
    for unavailable in [false, true] {
        let token = tokio_util::sync::CancellationToken::new();
        let (mut holder, pid) = lock_table(&env, "evidence_reports").await;
        let e = pass::PassEnv {
            cancel: &token,
            ..env.env(&ex)
        };
        let work = async {
            if unavailable {
                pass::record_unavailable(&e, version).await.map(|_| ())
            } else {
                pass::verify_version(&e, version).await.map(|_| ())
            }
        };
        let cancel = async {
            crate::support::locks::wait_until_blocked_on(&env.pool, pid, "evidence_reports").await;
            token.cancel();
            sqlx::query("COMMIT").execute(&mut holder).await.unwrap();
        };
        let (result, ()) = tokio::join!(work, cancel);
        assert_eq!(
            result.unwrap_err().code(),
            "verification_unavailable",
            "unavailable={unavailable}"
        );
        assert_eq!(
            env.rows("evidence_reports").await,
            0,
            "unavailable={unavailable}"
        );
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn a_report_and_its_fallback_share_one_attempt(opts: PgPoolOptions, conn: PgConnectOptions) {
    let pool = crate::pool::patient(opts, conn).await;
    let env = Env::new(pool).await;
    let (src, version) = simple(&env).await;
    let ex = fake(&[&src]);
    let attempt = Some(EvidenceReportId::new());
    let shared = pass::PassEnv {
        attempt,
        ..env.env_bare(&ex)
    };
    let summary = pass::verify_version(&shared, version).await.unwrap();
    // The fallback finds the attempt's row and returns it; it appends nothing.
    let outcome = pass::record_unavailable(&shared, version).await.unwrap();
    assert!(
        matches!(&outcome, EvidenceOutcome::Report(s) if s.report_id == summary.report_id),
        "{outcome:?}"
    );
    assert_eq!(env.rows("evidence_reports").await, 1);
    // The other way round: the fallback first, then the late report is refused by the key.
    let second_id = EvidenceReportId::new();
    let shared = pass::PassEnv {
        attempt: Some(second_id),
        ..env.env_bare(&ex)
    };
    let written = pass::record_unavailable(&shared, version).await.unwrap();
    assert!(matches!(written, EvidenceOutcome::Unavailable { .. }));
    assert!(pass::verify_version(&shared, version).await.is_err());
    let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM evidence_reports WHERE id = $1")
        .bind(second_id)
        .fetch_one(&env.pool)
        .await
        .unwrap();
    assert_eq!(rows, 1);
}

#[sqlx::test(migrations = "./migrations")]
async fn output_discovery_obeys_the_window_deadline(opts: PgPoolOptions, conn: PgConnectOptions) {
    let pool = crate::pool::patient(opts, conn).await;
    let env = Env::new(pool).await;
    let (src, _) = simple(&env).await;
    let ex = fake(&[&src]);
    let (mut holder, _pid) = lock_table(&env, "artifact_versions").await;
    // The window is a real deadline: the pass must not return before it passes (lower bound,
    // checked against the deadline itself) and must return once it has (hang guard, far above
    // what a loaded host needs). No upper wall-clock bound: only a hang fails.
    let window_end = tokio::time::Instant::now() + std::time::Duration::from_secs(3);
    let timed = pass::PassEnv {
        deadline: Some(window_end),
        ..env.env(&ex)
    };
    let done = tokio::time::timeout(
        std::time::Duration::from_secs(120),
        pass::verify_run(&timed, RunId(env.f.run)),
    )
    .await
    .expect("discovery outlived its window");
    assert!(
        tokio::time::Instant::now() >= window_end,
        "discovery returned while the table was locked and before its window closed"
    );
    assert!(done.unwrap().is_empty());
    sqlx::query("ROLLBACK").execute(&mut holder).await.unwrap();
}

#[sqlx::test(migrations = "./migrations")]
async fn refs_are_bounded_before_they_are_decoded(opts: PgPoolOptions, conn: PgConnectOptions) {
    let pool = crate::pool::patient(opts, conn).await;
    let env = Env::new(pool).await;
    let thai = "รายได้รวม 1,250 ล้านบาท ปี ๒๕๖๗ ".repeat(8);
    let (_, spans) = env
        .real_src(
            "t.txt",
            katwork::artifacts::MediaType::Text,
            thai.as_bytes(),
        )
        .await;
    let cite = env
        .cite_span(
            *spans
                .get(thai.trim_end())
                .or_else(|| spans.values().next())
                .unwrap(),
        )
        .await;
    let claims: Vec<serde_json::Value> = (0..12)
        .map(|i| claim(&format!("{THAI} {i}"), "number", &[cite]))
        .collect();
    let version = env
        .write_docx_claims("out", serde_json::Value::Array(claims))
        .await;
    let (ex, seen) = recording(real());
    let tight = pass::PassEnv {
        bound_bytes: 1024,
        ..env.env(&ex)
    };
    let error = pass::verify_version(&tight, version).await.unwrap_err();
    assert_eq!(error.code(), "verification_unavailable");
    assert!(
        seen.lock().unwrap().is_empty(),
        "a source was opened before the bound"
    );
    pass::verify_version(&env.env(&ex), version).await.unwrap();
}

#[sqlx::test(migrations = "./migrations")]
async fn a_source_deleted_while_its_parser_runs_is_a_tombstone(
    opts: PgPoolOptions,
    conn: PgConnectOptions,
) {
    let pool = crate::pool::patient(opts, conn).await;
    use std::sync::mpsc;
    let env = Env::new(pool).await;
    let (src, version) = simple(&env).await;
    let (reached_tx, reached_rx) = mpsc::channel::<()>();
    let (release_tx, release_rx) = mpsc::channel::<()>();
    let (reached_tx, release_rx) = (
        std::sync::Mutex::new(reached_tx),
        std::sync::Mutex::new(release_rx),
    );
    let failing: ExtractFn = Arc::new(move |_, _, _| {
        reached_tx.lock().unwrap().send(()).unwrap();
        release_rx
            .lock()
            .unwrap()
            .recv_timeout(std::time::Duration::from_secs(30))
            .unwrap();
        Err(katwork::docs::DocError::Malformed("forced"))
    });
    let e = env.env(&failing);
    let run = pass::verify_version(&e, version);
    let remove = async {
        tokio::task::spawn_blocking(move || {
            reached_rx.recv_timeout(std::time::Duration::from_secs(30))
        })
        .await
        .unwrap()
        .unwrap();
        env.delete(src.file.id).await;
        release_tx.send(()).unwrap();
    };
    let (result, ()) = tokio::join!(run, remove);
    result.unwrap();
    let claim = Env::by_text(&env.report_json(version).await, "[deleted]").clone();
    assert_eq!(claim["code"], "source_deleted");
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
async fn unavailable_record_rechecks_lease_and_cancellation_after_its_lock_wait(
    opts: PgPoolOptions,
    conn: PgConnectOptions,
) {
    let pool = crate::pool::patient(opts, conn).await;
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
async fn a_late_acknowledged_report_is_never_followed_by_unavailable(
    opts: PgPoolOptions,
    conn: PgConnectOptions,
) {
    let pool = crate::pool::patient(opts, conn).await;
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
async fn many_refs_to_one_large_block_stay_bounded(opts: PgPoolOptions, conn: PgConnectOptions) {
    let env = patient(opts, conn).await;
    let big = format!("{THAI} {}", "ก".repeat(50_000));
    let src = env.src("big.txt", vec![text_block(1, &big)]).await;
    let cite = env.cite_quote(src.spans[0], THAI).await;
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
    assert_eq!(error.code(), "verification_unavailable", "{error:?}");
    close(&env).await;
}

#[sqlx::test(migrations = "./migrations")]
async fn claim_text_is_charged_against_the_byte_bound(opts: PgPoolOptions, conn: PgConnectOptions) {
    let pool = crate::pool::patient(opts, conn).await;
    let env = Env::new(pool).await;
    let (src, cite) = env.cited(THAI).await;
    // One ref, so the frozen JSON stays far under the bound; the claim's own text does not.
    let text = THAI.repeat(20);
    assert!(text.len() > 1024, "{}", text.len());
    let version = env
        .write_docx_claims("out", json!([claim(&text, "number", &[cite])]))
        .await;
    let (ex, seen) = recording(fake(&[&src]));
    let tight = pass::PassEnv {
        bound_bytes: 1024,
        ..env.env(&ex)
    };
    let error = pass::verify_version(&tight, version).await.unwrap_err();
    assert_eq!(error.code(), "verification_unavailable");
    assert!(
        seen.lock().unwrap().is_empty(),
        "a source was opened before the claim text was charged"
    );
    pass::verify_version(&env.env(&ex), version).await.unwrap();
}

#[sqlx::test(migrations = "./migrations")]
async fn claim_text_over_the_bound_is_refused_before_any_claim_row_is_read(
    opts: PgPoolOptions,
    conn: PgConnectOptions,
) {
    let env = patient(opts, conn).await;
    let (src, cite) = env.cited(THAI).await;
    let text = THAI.repeat(20);
    let version = env
        .write_docx_claims("out", json!([claim(&text, "number", &[cite])]))
        .await;
    let ex = fake(&[&src]);
    let tight = pass::PassEnv {
        bound_bytes: 1024,
        ..env.env(&ex)
    };
    // Reading the claim rows needs `claim_refs` (their ref counts). Held exclusively, it stalls
    // any load that gets that far; the early text check refuses without touching it.
    let (mut holder, _pid) = lock_table(&env, "claim_refs").await;
    // The probe has a connection of its own, so a busy pool cannot delay or fail it.
    let mut observer = sqlx::PgConnection::connect_with(&env.pool.connect_options())
        .await
        .unwrap();
    let work = pass::verify_version(&tight, version);
    tokio::pin!(work);
    let outcome = {
        tokio::select! {
            biased;
            done = &mut work => done,
            () = async {
                // A condition, not a clock: a backend queued on `claim_refs` in this test's own
                // database. `pg_locks` lists the whole cluster, where sibling tests queue on their
                // own locks (#244); only this database's wait counts.
                loop {
                    let waiting: bool = sqlx::query_scalar(
                        "SELECT EXISTS (SELECT 1 FROM pg_locks
                          WHERE NOT granted AND locktype = 'relation'
                            AND database = (SELECT oid FROM pg_database WHERE datname = current_database())
                            AND relation = 'claim_refs'::regclass)",
                    )
                    .fetch_one(&mut observer)
                    .await
                    .unwrap();
                    if waiting {
                        return;
                    }
                    tokio::task::yield_now().await;
                }
            } => panic!("the load queued on a lock: the claim text was not refused first"),
        }
    };
    let error = outcome.unwrap_err();
    assert_eq!(error.code(), "verification_unavailable", "{error:?}");
    sqlx::query("ROLLBACK").execute(&mut holder).await.unwrap();
    observer.close().await.unwrap();
    close(&env).await;
}

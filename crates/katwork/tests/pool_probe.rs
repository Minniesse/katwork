//! The long-test probe of `support/pool.rs` (#257): it counts wall-clock time, stays out of the
//! test database, and does not count itself.
#[path = "support/pool.rs"]
mod pool;

use std::{
    io,
    sync::{Arc, Mutex},
    time::Duration,
};

use sqlx::{Connection, PgConnection, postgres::PgConnectOptions};

type Lines = Arc<Mutex<Vec<String>>>;

fn collector() -> (Lines, pool::Emit) {
    let lines = Arc::new(Mutex::new(Vec::new()));
    let sink = lines.clone();
    (lines, Arc::new(move |line| sink.lock().unwrap().push(line)))
}

/// How long a probe waits in these tests (the real one waits 60 s).
const SHORT: Duration = Duration::from_secs(3);

/// A wait the test never reaches unless something is stuck.
const LONG: Duration = Duration::from_secs(60);

/// A scratch database that only this test connects to.
async fn scratch(conn: &PgConnectOptions) -> (PgConnection, String, PgConnectOptions) {
    let mut maintenance = PgConnection::connect_with(&conn.clone().database("postgres"))
        .await
        .unwrap();
    let name = format!("probe_scratch_{}", uuid::Uuid::new_v4().simple());
    sqlx::query(sqlx::AssertSqlSafe(format!("CREATE DATABASE {name}")))
        .execute(&mut maintenance)
        .await
        .unwrap();
    let options = conn.clone().database(&name);
    (maintenance, name, options)
}

/// Ends the backend of a probe, so a failing test leaves no query running.
async fn terminate(conn: &mut PgConnection, app: &str) {
    sqlx::query("SELECT pg_terminate_backend(pid) FROM pg_stat_activity WHERE application_name = $1 AND pid <> pg_backend_pid()")
        .bind(app)
        .execute(conn)
        .await
        .unwrap();
}

// No database: a paused clock jumps past the probe's wait, and nothing may fire.
#[tokio::test(start_paused = true)]
async fn a_paused_clock_does_not_fire_the_probe() {
    let dead = PgConnectOptions::new().host("127.0.0.1").port(1);
    let (lines, emit) = collector();
    let (stop, handle) = pool::watch(dead, Duration::from_secs(60), 0.0, emit).unwrap();
    // The wait is wall-clock, so this jump cannot reach it.
    tokio::time::advance(Duration::from_secs(61)).await;
    tokio::time::sleep(Duration::from_secs(40)).await;
    // A probe that took the virtual jump for its wait would be done within moments of real time.
    std::thread::sleep(Duration::from_secs(3));
    // Still waiting for its 60 s of wall time.
    assert!(!handle.is_finished());
    drop(stop);
    handle.join().unwrap();
    assert_eq!(*lines.lock().unwrap(), Vec::<String>::new());
}

// The probe is in the middle of its query when the test database is dropped, as at teardown.
#[sqlx::test]
async fn a_running_probe_does_not_keep_the_test_database_alive(
    _opts: sqlx::postgres::PgPoolOptions,
    conn: PgConnectOptions,
) {
    let (mut maintenance, name, scratch_options) = scratch(&conn).await;
    let app = format!("probe-{name}");
    let (lines, emit) = collector();
    // The query holds for 10 minutes unless the probe is stopped.
    let (stop, handle) =
        pool::watch(scratch_options.application_name(&app), SHORT, 600.0, emit).unwrap();
    // This probe's own query, by its application name, not any session that looks alike.
    let mut database = None;
    for _ in 0..600 {
        database = sqlx::query_scalar(
            "SELECT datname FROM pg_stat_activity \
             WHERE application_name = $1 AND state = 'active' AND pid <> pg_backend_pid()",
        )
        .bind(&app)
        .fetch_optional(&mut maintenance)
        .await
        .unwrap();
        if database.is_some() || handle.is_finished() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let Some(database): Option<String> = database else {
        terminate(&mut maintenance, &app).await;
        panic!(
            "the probe never ran its query; it said {:?}",
            lines.lock().unwrap()
        );
    };
    // Not the database the test would drop.
    assert_eq!(database, "postgres");
    let before: i64 = sqlx::query_scalar("SELECT count(*) FROM pg_database WHERE datname = $1")
        .bind(&name)
        .fetch_one(&mut maintenance)
        .await
        .unwrap();
    // No FORCE, as sqlx drops its test databases.
    let dropped = sqlx::query(sqlx::AssertSqlSafe(format!("DROP DATABASE {name}")))
        .execute(&mut maintenance)
        .await;
    let after: i64 = sqlx::query_scalar("SELECT count(*) FROM pg_database WHERE datname = $1")
        .bind(&name)
        .fetch_one(&mut maintenance)
        .await
        .unwrap();
    // Stopping the probe ends its thread at once. The server query runs on until it ends, so the
    // test ends it, and checks the backend is gone.
    drop(stop);
    let mut stopped = false;
    for _ in 0..100 {
        if handle.is_finished() {
            stopped = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    terminate(&mut maintenance, &app).await;
    let mut gone = false;
    for _ in 0..100 {
        let backends: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM pg_stat_activity WHERE application_name = $1 AND pid <> pg_backend_pid()",
        )
        .bind(&app)
        .fetch_one(&mut maintenance)
        .await
        .unwrap();
        if backends == 0 {
            gone = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    handle.join().unwrap();
    dropped.unwrap();
    assert_eq!((before, after), (1, 0));
    assert!(
        stopped,
        "the probe kept its running query after it was stopped"
    );
    assert!(gone, "the probe's backend is still on the server");
    // The warning came before the query, so the stopped probe still said it.
    let lines = lines.lock().unwrap();
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].contains("over 60 s"), "{lines:?}");
}

// The counts leave out the backend that runs the query.
#[sqlx::test]
async fn the_probe_does_not_count_its_own_backend(
    _opts: sqlx::postgres::PgPoolOptions,
    conn: PgConnectOptions,
) {
    let (mut maintenance, name, scratch_options) = scratch(&conn).await;
    // Only this query connects to the scratch database, so its own backend is the only one the
    // counts could list under that name.
    let counts = pool::connection_counts(&scratch_options, 0.0)
        .await
        .unwrap();
    let own: Vec<_> = counts.into_iter().filter(|(db, ..)| *db == name).collect();
    assert_eq!(own, Vec::new());
    sqlx::query(sqlx::AssertSqlSafe(format!("DROP DATABASE {name}")))
        .execute(&mut maintenance)
        .await
        .unwrap();
}

// `patient` hands its probe to the test's runtime: when sqlx drops that runtime at the end of the
// test, the probe ends without a line. The probe's wait is long, so a slow pool setup cannot fire
// it; a probe that does not end with the runtime keeps waiting, then fires.
#[sqlx::test]
async fn patient_ends_its_probe_with_the_runtime(
    opts: sqlx::postgres::PgPoolOptions,
    conn: PgConnectOptions,
) {
    let (lines, emit) = collector();
    let probe = std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let probe = runtime.block_on(async {
            let (pool, probe) = pool::patient_with(opts, conn, LONG, emit).await;
            drop(pool);
            probe
        });
        drop(runtime);
        probe.unwrap()
    })
    .join()
    .unwrap();
    // A probe still holding its sender fires after LONG instead.
    probe.join().unwrap();
    assert_eq!(*lines.lock().unwrap(), Vec::<String>::new());
}

struct Sink(Arc<Mutex<Vec<u8>>>);

impl io::Write for Sink {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

// One real firing through `patient`'s own wiring on a live runtime, logged the way the test log
// gets it: both lines, each under the test's name.
#[sqlx::test]
async fn a_firing_probe_logs_its_counts_under_the_test_name(
    opts: sqlx::postgres::PgPoolOptions,
    conn: PgConnectOptions,
) {
    let out = Arc::new(Mutex::new(Vec::new()));
    let sink = out.clone();
    let emit: pool::Emit = Arc::new(move |line| {
        let writer = sink.clone();
        // The probe thread has no subscriber of its own here, so give it the diagnostics one.
        tracing::subscriber::with_default(pool::subscriber(move || Sink(writer.clone())), || {
            pool::log_line(line)
        });
    });
    let (_pool, probe) = pool::patient_with(opts, conn, SHORT, emit).await;
    probe.unwrap().join().unwrap();
    let text = String::from_utf8(out.lock().unwrap().clone()).unwrap();
    let lines: Vec<_> = text.lines().collect();
    assert_eq!(lines.len(), 2, "{text}");
    assert!(lines[0].contains("reading connection counts"), "{text}");
    assert!(lines[1].contains("connections:"), "{text}");
    for line in lines {
        assert!(
            line.contains("a_firing_probe_logs_its_counts_under_the_test_name"),
            "{text}"
        );
    }
}

// nextest hides a passing test's stderr, so the probe also appends to the file CI tails while the
// run goes on (#335). The line carries the test's name.
#[test]
fn a_probe_line_reaches_the_live_log_file() {
    let dir = std::env::temp_dir().join(format!("katwork-probe-{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir(&dir).unwrap();
    let file = dir.join("probe.log");
    pool::append_line(&file, "test running over 60 s; connections: a idle=1");
    pool::append_line(&file, "second");
    let text = std::fs::read_to_string(&file).unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
    let lines: Vec<_> = text.lines().collect();
    assert_eq!(lines.len(), 2, "{text}");
    assert!(
        lines[0].contains("a_probe_line_reaches_the_live_log_file")
            && lines[0].ends_with("connections: a idle=1"),
        "{text}"
    );
}

// sqlx's slow-acquire warning must reach the live file too: nextest hides a passing test's
// stderr, and a pool wait is the stall this probe exists to explain. A probe line is not written
// twice (`log_line` appends it itself).
#[test]
fn a_slow_acquire_warning_reaches_the_live_log_file() {
    let dir = std::env::temp_dir().join(format!("katwork-probe-{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir(&dir).unwrap();
    let file = dir.join("probe.log");
    let stderr = Arc::new(Mutex::new(Vec::new()));
    let sink = stderr.clone();
    tracing::subscriber::with_default(
        pool::subscriber_to(move || Sink(sink.clone()), Some(file.clone())),
        || {
            tracing::warn!(target: "sqlx::pool::acquire", "acquired a connection after 6 s");
            tracing::warn!(target: "katwork_test_pool", "probe line");
        },
    );
    let text = std::fs::read_to_string(&file).unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
    assert_eq!(text.lines().count(), 1, "{text}");
    assert!(text.contains("acquired a connection after 6 s"), "{text}");
    assert!(
        text.contains("a_slow_acquire_warning_reaches_the_live_log_file"),
        "{text}"
    );
    let stderr = String::from_utf8(stderr.lock().unwrap().clone()).unwrap();
    assert_eq!(stderr.lines().count(), 2, "{stderr}");
}

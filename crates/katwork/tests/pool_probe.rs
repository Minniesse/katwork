//! The long-test probe of `support/pool.rs` (#257): it counts wall-clock time, stays out of the
//! test database, and does not count itself.
#[path = "support/pool.rs"]
mod pool;

use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use sqlx::{Connection, PgConnection, postgres::PgConnectOptions};

type Lines = Arc<Mutex<Vec<String>>>;
type Emit = Arc<dyn Fn(String) + Send + Sync>;

fn collector() -> (Lines, Emit) {
    let lines = Arc::new(Mutex::new(Vec::new()));
    let sink = lines.clone();
    (lines, Arc::new(move |line| sink.lock().unwrap().push(line)))
}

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

// No database: a paused clock jumps past the probe's wait, and nothing may fire.
#[tokio::test(start_paused = true)]
async fn a_paused_clock_does_not_fire_the_probe() {
    let dead = PgConnectOptions::new().host("127.0.0.1").port(1);
    let (lines, emit) = collector();
    let (stop, handle) = pool::watch(dead.clone(), Duration::from_secs(60), emit);
    // The wait is wall-clock, so this jump cannot reach it.
    tokio::time::advance(Duration::from_secs(61)).await;
    // Run any probe task the test's own clock drives, to its end (connect refused, or its
    // 30 s timeout on this clock).
    tokio::time::sleep(Duration::from_secs(40)).await;
    // A probe that took the virtual jump for its wait would be done within moments of real time.
    std::thread::sleep(Duration::from_secs(3));
    // Still waiting for its 60 s of wall time.
    assert!(!handle.is_finished());
    drop(stop);
    handle.join().unwrap();
    assert_eq!(*lines.lock().unwrap(), Vec::<String>::new());
}

// The probe is still running its query when the test database is dropped, as at teardown.
#[sqlx::test]
async fn a_running_probe_does_not_keep_the_test_database_alive(
    _opts: sqlx::postgres::PgPoolOptions,
    conn: PgConnectOptions,
) {
    let (mut maintenance, name, scratch_options) = scratch(&conn).await;
    let (_lines, emit) = collector();
    let probe = std::thread::spawn(move || pool::report(&scratch_options, 5.0, &*emit));
    // Wait until the probe's query is running on the cluster.
    loop {
        let running: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM pg_stat_activity WHERE query LIKE '%pg_sleep(%' \
             AND pid <> pg_backend_pid())",
        )
        .fetch_one(&mut maintenance)
        .await
        .unwrap();
        if running {
            break;
        }
        tokio::task::yield_now().await;
    }
    let before: i64 = sqlx::query_scalar("SELECT count(*) FROM pg_database WHERE datname = $1")
        .bind(&name)
        .fetch_one(&mut maintenance)
        .await
        .unwrap();
    // No FORCE, as sqlx drops its test databases.
    sqlx::query(sqlx::AssertSqlSafe(format!("DROP DATABASE {name}")))
        .execute(&mut maintenance)
        .await
        .unwrap();
    let after: i64 = sqlx::query_scalar("SELECT count(*) FROM pg_database WHERE datname = $1")
        .bind(&name)
        .fetch_one(&mut maintenance)
        .await
        .unwrap();
    assert_eq!((before, after), (1, 0));
    probe.join().unwrap();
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

//! The pool of a `sqlx::test` in the slow test binaries.
//!
//! Every `sqlx::test` pool draws on one parent pool of 20 connections. Under CI load the default
//! 30 s connection wait ran out and a test failed with `database_unavailable` although the code
//! under test was right (#244, #246). A test takes `opts` and `conn` and builds its pool with
//! [`patient`]; the wait then only bounds a hang. Tests that assert `database_unavailable` on
//! purpose build their own pool instead. Tests that assert a 503 `busy` keep `pool: PgPool`: the
//! wait they check is a lock timeout, and sqlx's own 30 s pool wait must stay the one they run on.
//!
//! [`patient`] also makes a stalled run explain itself (#257): the first call in a test process
//! installs a tracing subscriber on stderr (libtest does not capture it, so passing tests show
//! their lines in the CI log), a pool acquire slower than [`SLOW_ACQUIRE`] logs its duration, and
//! a test still running after [`LONG_TEST`] logs the connection counts of the test cluster. Both
//! kinds of line carry the test's name as the thread name.
use std::{
    future::pending,
    sync::{
        Arc, Once,
        mpsc::{self, RecvTimeoutError, Sender},
    },
    thread::JoinHandle,
    time::Duration,
};

use sqlx::{
    Connection, PgConnection, PgPool, Row,
    postgres::{PgConnectOptions, PgPoolOptions},
};
use tracing_subscriber::EnvFilter;

/// How long a test pool waits for a connection.
pub const CONNECTION_WAIT: Duration = Duration::from_secs(600);

/// A pool acquire slower than this logs a warning. A healthy acquire takes milliseconds, so 5 s
/// is a stall while sqlx's own 2 s default would also flag a merely busy runner.
const SLOW_ACQUIRE: Duration = Duration::from_secs(5);

/// A test still running after this long logs the connection counts (#256).
const LONG_TEST: Duration = Duration::from_secs(60);

static DIAGNOSTICS: Once = Once::new();

/// Installs the subscriber once per test process. `try_init` leaves one a test installed itself.
fn install_diagnostics() {
    DIAGNOSTICS.call_once(|| {
        let _ = tracing_subscriber::fmt()
            .with_env_filter(EnvFilter::new(
                "sqlx::pool::acquire=warn,katwork_test_pool=warn",
            ))
            .with_writer(std::io::stderr)
            .with_ansi(false)
            // libtest names a test's thread after the test, so this names the test.
            .with_thread_names(true)
            .try_init();
    });
}

/// How many backends of one database are in one state.
pub type Count = (String, String, i64);

/// Backends per database and state, other than this query's own. Connects with `opts` as given
/// and takes no pool permit. `sleep_secs` delays the query, so a test can hold it open; the
/// probe itself passes 0.
#[allow(
    dead_code,
    reason = "Not every test binary that includes this file uses it"
)]
pub async fn connection_counts(
    opts: &PgConnectOptions,
    sleep_secs: f64,
) -> Result<Vec<Count>, sqlx::Error> {
    let mut c = PgConnection::connect_with(opts).await?;
    let rows = sqlx::query(
        "SELECT datname, state, count(*) AS n FROM pg_stat_activity, (SELECT pg_sleep($1)) s \
         WHERE datname IS NOT NULL AND pid <> pg_backend_pid() GROUP BY 1, 2 ORDER BY 1, 2",
    )
    .bind(sleep_secs)
    .fetch_all(&mut c)
    .await?;
    Ok(rows
        .iter()
        .map(|r| {
            (
                r.get::<String, _>("datname"),
                r.get::<Option<String>, _>("state").unwrap_or_default(),
                r.get::<i64, _>("n"),
            )
        })
        .collect())
}

/// Reports the connection counts of the whole cluster through `emit`. It connects to the
/// maintenance database, never the test's: `pg_stat_activity` lists every database, a probe
/// connected to the test database would block sqlx's `DROP DATABASE` and would show up in
/// `assert_pool_clean` (which looks at the current database). It runs on its own runtime, so
/// neither a paused test clock nor the test's thread drives it.
#[allow(
    dead_code,
    reason = "Not every test binary that includes this file uses it"
)]
pub fn report(conn: &PgConnectOptions, sleep_secs: f64, emit: &(dyn Fn(String) + Send + Sync)) {
    let maintenance = conn.clone().database("postgres");
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let counts = runtime.block_on(async {
        tokio::time::timeout(
            Duration::from_secs(30),
            connection_counts(&maintenance, sleep_secs),
        )
        .await
    });
    emit(match counts {
        Ok(Ok(counts)) => format!(
            "test running over 60 s; connections: {}",
            counts
                .iter()
                .map(|(db, state, n)| format!("{db} {state}={n}"))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        Ok(Err(error)) => format!("test running over 60 s; pg_stat_activity unreadable: {error}"),
        Err(_) => "test running over 60 s; pg_stat_activity query took over 30 s".to_owned(),
    });
}

/// Starts a thread that calls [`report`] once `after` of wall-clock time has passed, unless the
/// returned sender is dropped first. The thread has its own clock: a test that pauses and
/// advances tokio's clock does not move it. It is named like the calling (test) thread.
#[allow(
    dead_code,
    reason = "Not every test binary that includes this file uses it"
)]
pub fn watch(
    conn: PgConnectOptions,
    after: Duration,
    emit: Arc<dyn Fn(String) + Send + Sync>,
) -> (Sender<()>, JoinHandle<()>) {
    let (stop, stopped) = mpsc::channel::<()>();
    let name = std::thread::current().name().unwrap_or("test").to_owned();
    let handle = std::thread::Builder::new()
        .name(name)
        .spawn(move || {
            if stopped.recv_timeout(after) == Err(RecvTimeoutError::Timeout) {
                report(&conn, 0.0, &*emit);
            }
        })
        .unwrap();
    (stop, handle)
}

#[allow(
    dead_code,
    reason = "Not every test binary that includes this file uses it"
)]
pub async fn patient(opts: PgPoolOptions, conn: PgConnectOptions) -> PgPool {
    install_diagnostics();
    let (stop, _probe) = watch(
        conn.clone(),
        LONG_TEST,
        Arc::new(|line| tracing::warn!(target: "katwork_test_pool", "{line}")),
    );
    // The task lives as long as the test's runtime; dropping it drops `stop` and ends the probe.
    tokio::spawn(async move {
        let _stop = stop;
        pending::<()>().await;
    });
    opts.acquire_timeout(CONNECTION_WAIT)
        .acquire_slow_threshold(SLOW_ACQUIRE)
        .connect_with(conn)
        .await
        .unwrap()
}

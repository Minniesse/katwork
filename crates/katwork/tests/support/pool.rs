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
//! a test still running after [`LONG_TEST`] logs the connection counts of the test cluster.
use std::{sync::Once, time::Duration};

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
            .try_init();
    });
}

/// Connection counts per database and state, as one line. Opens its own connection and holds no
/// pool, so it neither takes a pool permit nor keeps the test's pool alive.
async fn connection_counts(conn: &PgConnectOptions) -> Result<String, sqlx::Error> {
    let mut c = PgConnection::connect_with(conn).await?;
    let rows = sqlx::query(
        "SELECT datname, state, count(*) AS n FROM pg_stat_activity \
         WHERE datname IS NOT NULL GROUP BY 1, 2 ORDER BY 1, 2",
    )
    .fetch_all(&mut c)
    .await?;
    Ok(rows
        .iter()
        .map(|r| {
            format!(
                "{} {}={}",
                r.get::<String, _>("datname"),
                r.get::<Option<String>, _>("state").unwrap_or_default(),
                r.get::<i64, _>("n")
            )
        })
        .collect::<Vec<_>>()
        .join(", "))
}

#[allow(
    dead_code,
    reason = "Not every test binary that includes this file uses it"
)]
pub async fn patient(opts: PgPoolOptions, conn: PgConnectOptions) -> PgPool {
    install_diagnostics();
    // The task ends with the test's runtime, so a test under `LONG_TEST` never logs.
    let probe = conn.clone();
    tokio::spawn(async move {
        tokio::time::sleep(LONG_TEST).await;
        let counts = tokio::time::timeout(Duration::from_secs(30), connection_counts(&probe)).await;
        match counts {
            Ok(Ok(counts)) => {
                tracing::warn!(target: "katwork_test_pool", "test running over 60 s; connections: {counts}")
            }
            Ok(Err(error)) => {
                tracing::warn!(target: "katwork_test_pool", "test running over 60 s; pg_stat_activity unreadable: {error}")
            }
            Err(_) => {
                tracing::warn!(target: "katwork_test_pool", "test running over 60 s; pg_stat_activity query took over 30 s")
            }
        }
    });
    opts.acquire_timeout(CONNECTION_WAIT)
        .acquire_slow_threshold(SLOW_ACQUIRE)
        .connect_with(conn)
        .await
        .unwrap()
}

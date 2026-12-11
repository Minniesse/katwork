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
    sync::{Arc, Once},
    thread::JoinHandle,
    time::Duration,
};

use tokio::sync::oneshot::{self, Receiver, Sender};

use sqlx::{
    Connection, PgConnection, PgPool, Row,
    postgres::{PgConnectOptions, PgPoolOptions},
};
use tracing_subscriber::{EnvFilter, fmt::MakeWriter};

/// How long a test pool waits for a connection.
pub const CONNECTION_WAIT: Duration = Duration::from_secs(600);

/// A pool acquire slower than this logs a warning. A healthy acquire takes milliseconds, so 5 s
/// is a stall while sqlx's own 2 s default would also flag a merely busy runner.
const SLOW_ACQUIRE: Duration = Duration::from_secs(5);

/// A test still running after this long logs the connection counts (#256).
const LONG_TEST: Duration = Duration::from_secs(60);

/// How long the probe's snapshot query may take.
const SNAPSHOT_LIMIT: Duration = Duration::from_secs(30);

/// Receives the probe's lines.
pub type Emit = Arc<dyn Fn(String) + Send + Sync>;

static DIAGNOSTICS: Once = Once::new();

/// The diagnostics subscriber, writing to `writer`. When `KATWORK_PROBE_LOG` is set, sqlx's
/// slow-acquire warnings also go to that file (see [`subscriber_to`]).
pub fn subscriber<W>(writer: W) -> impl tracing::Subscriber + Send + Sync
where
    W: for<'w> MakeWriter<'w> + Send + Sync + 'static,
{
    subscriber_to(
        writer,
        std::env::var_os("KATWORK_PROBE_LOG").map(Into::into),
    )
}

/// [`subscriber`] with the probe file chosen. nextest hides a passing test's stderr, so the
/// slow-acquire warning (target `sqlx::pool::acquire`) is also appended to `probe_log`, which CI
/// shows in the job log. The probe's own lines reach the file through [`log_line`], so this file
/// layer takes only the sqlx target and nothing is written twice.
pub fn subscriber_to<W>(
    writer: W,
    probe_log: Option<std::path::PathBuf>,
) -> impl tracing::Subscriber + Send + Sync
where
    W: for<'w> MakeWriter<'w> + Send + Sync + 'static,
{
    use tracing_subscriber::{Layer, layer::SubscriberExt};
    let stderr = tracing_subscriber::fmt::layer()
        .with_writer(writer)
        .with_ansi(false)
        // libtest names a test's thread after the test, so this names the test.
        .with_thread_names(true)
        .with_filter(EnvFilter::new(
            "sqlx::pool::acquire=warn,katwork_test_pool=warn",
        ));
    let file = probe_log.map(|path| {
        tracing_subscriber::fmt::layer()
            .with_writer(move || ProbeFile(path.clone()))
            .with_ansi(false)
            .with_thread_names(true)
            .with_filter(EnvFilter::new("sqlx::pool::acquire=warn"))
    });
    tracing_subscriber::registry().with(stderr).with(file)
}

/// One `O_APPEND` write per call, like [`append_line`]; a failed write is dropped.
struct ProbeFile(std::path::PathBuf);

impl std::io::Write for ProbeFile {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if let Ok(mut file) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.0)
        {
            let _ = std::io::Write::write_all(&mut file, bytes);
        }
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Installs the subscriber once per test process. A subscriber a test installed itself stays.
fn install_diagnostics() {
    DIAGNOSTICS.call_once(|| {
        let _ = tracing::subscriber::set_global_default(subscriber(std::io::stderr));
    });
}

/// The probe's lines, as the log shows them. Also appended to the file named by
/// `KATWORK_PROBE_LOG`, when set: nextest hides a passing test's stderr, so CI tails that file
/// to show the lines while the run goes on (#335).
#[allow(
    dead_code,
    reason = "Not every test binary that includes this file uses it"
)]
pub fn log_line(line: String) {
    tracing::warn!(target: "katwork_test_pool", "{line}");
    if let Some(path) = std::env::var_os("KATWORK_PROBE_LOG") {
        append_line(path.as_ref(), &line);
    }
}

/// Appends `line`, under the calling thread's name (the test's), to `path`. A failed write is
/// dropped: diagnostics never fail a test. One small `O_APPEND` write per line, so processes
/// that share the file do not interleave a line.
#[allow(
    dead_code,
    reason = "Not every test binary that includes this file uses it"
)]
pub fn append_line(path: &std::path::Path, line: &str) {
    use std::io::Write;
    let name = std::thread::current().name().unwrap_or("test").to_owned();
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let _ = file.write_all(format!("{name}: {line}\n").as_bytes());
    }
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

/// Waits `after` of wall-clock time, then reports the connection counts of the whole cluster
/// through `emit`: first that the test runs long, then the counts. Stops at once, also in the
/// middle of the query, when `stop` is dropped or fires. It connects to the maintenance
/// database, never the test's: `pg_stat_activity` lists every database, a probe connected to
/// the test database would block sqlx's `DROP DATABASE` and would show up in `assert_pool_clean`
/// (which looks at the current database). It runs on its own runtime, so neither a paused test
/// clock nor the test's thread drives it. `sleep_secs` is [`connection_counts`]'s.
fn run(
    conn: &PgConnectOptions,
    after: Duration,
    sleep_secs: f64,
    emit: &(dyn Fn(String) + Send + Sync),
    mut stop: Receiver<()>,
) {
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => return emit(format!("the long-test probe could not start: {error}")),
    };
    let secs = LONG_TEST.as_secs();
    runtime.block_on(async {
        if tokio::time::timeout(after, &mut stop).await.is_ok() {
            return;
        }
        // First, so the warning survives a snapshot that never ends.
        emit(format!(
            "test running over {secs} s; reading connection counts"
        ));
        // The server ends a snapshot that hangs: dropping the client side of the query (on stop)
        // leaves the backend running until the statement ends.
        let maintenance = conn
            .clone()
            .database("postgres")
            .options([("statement_timeout", SNAPSHOT_LIMIT.as_millis().to_string())]);
        let counts = tokio::select! {
            _ = &mut stop => return,
            counts = tokio::time::timeout(
                SNAPSHOT_LIMIT,
                connection_counts(&maintenance, sleep_secs),
            ) => counts,
        };
        emit(match counts {
            Ok(Ok(counts)) => format!(
                "test running over {secs} s; connections: {}",
                counts
                    .iter()
                    .map(|(db, state, n)| format!("{db} {state}={n}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            Ok(Err(error)) => {
                format!("test running over {secs} s; pg_stat_activity unreadable: {error}")
            }
            Err(_) => format!(
                "test running over {secs} s; pg_stat_activity query took over {} s",
                SNAPSHOT_LIMIT.as_secs()
            ),
        });
    });
}

/// Starts the probe thread (see [`run`]). It ends when the returned sender is dropped. The
/// thread is named like the calling (test) thread. A thread that cannot start is logged and
/// gives `None`: diagnostics never fail a test.
#[allow(
    dead_code,
    reason = "Not every test binary that includes this file uses it"
)]
pub fn watch(
    conn: PgConnectOptions,
    after: Duration,
    sleep_secs: f64,
    emit: Emit,
) -> Option<(Sender<()>, JoinHandle<()>)> {
    let (stop, stopped) = oneshot::channel::<()>();
    let name = std::thread::current().name().unwrap_or("test").to_owned();
    let sink = emit.clone();
    match std::thread::Builder::new()
        .name(name)
        .spawn(move || run(&conn, after, sleep_secs, &*emit, stopped))
    {
        Ok(handle) => Some((stop, handle)),
        Err(error) => {
            sink(format!("the long-test probe could not start: {error}"));
            None
        }
    }
}

#[allow(
    dead_code,
    reason = "Not every test binary that includes this file uses it"
)]
pub async fn patient(opts: PgPoolOptions, conn: PgConnectOptions) -> PgPool {
    install_diagnostics();
    patient_with(opts, conn, LONG_TEST, Arc::new(log_line))
        .await
        .0
}

/// [`patient`] with the probe's wait and sink chosen. Gives the probe thread too.
#[allow(
    dead_code,
    reason = "Not every test binary that includes this file uses it"
)]
pub async fn patient_with(
    opts: PgPoolOptions,
    conn: PgConnectOptions,
    after: Duration,
    emit: Emit,
) -> (PgPool, Option<JoinHandle<()>>) {
    let probe = watch(conn.clone(), after, 0.0, emit).map(|(stop, handle)| {
        // The task lives as long as the test's runtime; dropping it drops `stop` and ends the
        // probe.
        tokio::spawn(async move {
            let _stop = stop;
            pending::<()>().await;
        });
        handle
    });
    let pool = opts
        .acquire_timeout(CONNECTION_WAIT)
        .acquire_slow_threshold(SLOW_ACQUIRE)
        .connect_with(conn)
        .await
        .unwrap();
    (pool, probe)
}

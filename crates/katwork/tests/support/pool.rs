//! The pool of a `sqlx::test` in the slow test binaries.
//!
//! Every `sqlx::test` pool draws on one parent pool of 20 connections. Under CI load the default
//! 30 s connection wait ran out and a test failed with `database_unavailable` although the code
//! under test was right (#244, #246). A test takes `opts` and `conn` and builds its pool with
//! [`patient`]; the wait then only bounds a hang. Tests that assert `database_unavailable` on
//! purpose build their own pool instead.
use std::time::Duration;

use sqlx::{
    PgPool,
    postgres::{PgConnectOptions, PgPoolOptions},
};

/// How long a test pool waits for a connection.
pub const CONNECTION_WAIT: Duration = Duration::from_secs(600);

/// Logs an acquire that waited longer than this, so CI shows real waits under load.
const SLOW_ACQUIRE: Duration = Duration::from_secs(30);

#[allow(
    dead_code,
    reason = "Not every test binary that includes this file uses it"
)]
pub async fn patient(opts: PgPoolOptions, conn: PgConnectOptions) -> PgPool {
    opts.acquire_timeout(CONNECTION_WAIT)
        .acquire_slow_threshold(SLOW_ACQUIRE)
        .acquire_slow_level(log::LevelFilter::Warn)
        .connect_with(conn)
        .await
        .unwrap()
}

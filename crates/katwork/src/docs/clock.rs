//! The one clock a document pool and the jobs on its threads read: the pool's
//! timers and the job's deadline checks compare instants of the same clock.
use std::{
    future::Future,
    pin::Pin,
    time::{Duration, Instant},
};

/// A wait that ends once the clock has reached its instant.
pub type Sleep = Pin<Box<dyn Future<Output = ()> + Send + 'static>>;

pub trait Clock: Send + Sync + 'static {
    /// Now, on this clock.
    fn now(&self) -> Instant;
    /// Ends once `now() >= at`; at once if it already is.
    fn sleep_until(&self, at: Instant) -> Sleep;
}

/// The host's clock: `Instant::now`, and tokio's timer for the waits (exactly what the pool used
/// before this clock existed).
#[derive(Debug, Default, Clone, Copy)]
pub struct RealClock;

impl Clock for RealClock {
    fn now(&self) -> Instant {
        Instant::now()
    }
    fn sleep_until(&self, at: Instant) -> Sleep {
        Box::pin(tokio::time::sleep_until(tokio::time::Instant::from_std(at)))
    }
}

/// A clock only `advance` moves: a test decides when a deadline passes, on the pool's waits and
/// on the job's checks alike.
#[derive(Debug)]
pub struct ManualClock {
    now: tokio::sync::watch::Sender<Instant>,
}

impl ManualClock {
    /// Starts at the host's `Instant::now()`.
    pub fn new() -> ManualClock {
        ManualClock {
            now: tokio::sync::watch::channel(Instant::now()).0,
        }
    }

    /// Moves the clock forward by `by` and wakes every wait it reached.
    pub fn advance(&self, by: Duration) {
        let _ = by;
        todo!("B3")
    }
}

impl Default for ManualClock {
    fn default() -> Self {
        Self::new()
    }
}

impl Clock for ManualClock {
    fn now(&self) -> Instant {
        *self.now.borrow()
    }
    fn sleep_until(&self, at: Instant) -> Sleep {
        let _ = at;
        todo!("B3")
    }
}

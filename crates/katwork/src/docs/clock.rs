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
        self.now.send_modify(|now| *now += by);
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
        let mut now = self.now.subscribe();
        Box::pin(async move {
            // The sender lives as long as the clock; if it is gone, nothing can move the clock.
            let closed = now.wait_for(|now| *now >= at).await.is_err();
            if closed {
                std::future::pending::<()>().await
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use std::{
        sync::Arc,
        task::{Context, Poll, Waker},
    };

    use super::*;

    #[test]
    fn a_manual_clock_moves_only_when_advanced() {
        let clock = ManualClock::new();
        let start = clock.now();
        clock.advance(Duration::ZERO);
        assert_eq!(clock.now(), start);
        clock.advance(Duration::from_secs(5));
        assert_eq!(clock.now(), start + Duration::from_secs(5));
    }

    #[test]
    fn a_manual_sleep_ends_once_the_clock_reaches_its_instant() {
        let clock = Arc::new(ManualClock::new());
        let mut sleep = clock.sleep_until(clock.now() + Duration::from_secs(10));
        let mut cx = Context::from_waker(Waker::noop());
        assert!(matches!(sleep.as_mut().poll(&mut cx), Poll::Pending));
        clock.advance(Duration::from_secs(9));
        assert!(matches!(sleep.as_mut().poll(&mut cx), Poll::Pending));
        clock.advance(Duration::from_secs(1));
        assert!(matches!(sleep.as_mut().poll(&mut cx), Poll::Ready(())));
    }
}

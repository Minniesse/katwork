//! The deadline, cancel token and memory budget of the job running on this thread. Every guard,
//! decoder and loop that can grow calls `check`, so a timed-out, cancelled or oversized job frees
//! its pool thread soon after.
use std::{cell::RefCell, time::Instant};

use tokio_util::sync::CancellationToken;

use super::{
    DocError,
    clock::{Clock, RealClock},
    heap,
};

struct Scope {
    /// The clock `deadline` is compared with: the pool's, for a pool job.
    clock: std::sync::Arc<dyn Clock>,
    deadline: Instant,
    cancel: Option<CancellationToken>,
    /// `DocLimits::max_read_bytes`: the live bytes the job may hold on this thread.
    max_read_bytes: u64,
    checks: u32,
    /// Checks after this count fail with `Timeout` (`expire_after_checks`).
    expire_after: Option<u32>,
}

thread_local! {
    static SCOPE: RefCell<Option<Scope>> = const { RefCell::new(None) };
}

/// Restores the enclosing scope (none, outside a nested call) when `scope` ends or unwinds.
struct Restore(Option<Scope>);

impl Drop for Restore {
    fn drop(&mut self) {
        let outer = self.0.take();
        SCOPE.with_borrow_mut(|scope| *scope = outer);
    }
}

/// Runs `f` with this thread's job deadline, cancel token and memory budget set, counting the
/// bytes it holds (`heap::ReadHeap`), and clears all of it after `f`, on a panic too. The pool
/// runs every job inside one; tests call readers inside one directly.
pub fn scope<T>(
    deadline: Instant,
    cancel: Option<CancellationToken>,
    max_read_bytes: u64,
    f: impl FnOnce() -> T,
) -> T {
    scope_on(
        std::sync::Arc::new(RealClock),
        deadline,
        cancel,
        max_read_bytes,
        f,
    )
}

/// `scope` on `clock`: the deadline is compared with that clock's time, so a pool and the jobs
/// it runs read one clock.
pub fn scope_on<T>(
    clock: std::sync::Arc<dyn Clock>,
    deadline: Instant,
    cancel: Option<CancellationToken>,
    max_read_bytes: u64,
    f: impl FnOnce() -> T,
) -> T {
    let outer = SCOPE.with_borrow_mut(|scope| {
        scope.replace(Scope {
            clock,
            deadline,
            cancel,
            max_read_bytes,
            checks: 0,
            expire_after: None,
        })
    });
    let _restore = Restore(outer);
    let _counted = heap::Opened::new();
    f()
}

/// What a job has already settled on and may still improve: a finished result (`offer`) or the
/// error it would return as things stand (`offer_error`). The pool returns it if the job is then
/// stopped by its deadline (not by a cancel), so a deadline never throws away an answer the job
/// already has.
pub type Early = std::sync::Arc<std::sync::Mutex<Option<Offered>>>;

/// One offer: the job's output (any type, the pool downcasts it) or an error.
pub type Offered = Result<Box<dyn std::any::Any + Send>, DocError>;

thread_local! {
    static EARLY: RefCell<Option<Early>> = const { RefCell::new(None) };
}

/// A new, empty slot for `with_early`.
pub fn early_slot() -> Early {
    std::sync::Arc::default()
}

/// Runs `f` with `slot` as this thread's early result, and removes it after `f`.
pub fn with_early<T>(slot: Early, f: impl FnOnce() -> T) -> T {
    let outer = EARLY.with_borrow_mut(|early| early.replace(slot));
    struct Back(Option<Early>);
    impl Drop for Back {
        fn drop(&mut self) {
            let outer = self.0.take();
            EARLY.with_borrow_mut(|early| *early = outer);
        }
    }
    let _back = Back(outer);
    f()
}

/// Whether this job is past the point where the pool stops it: cancelled or past its deadline
/// (the pool's own cutoff is the same instant). Counts no check.
fn cut_off() -> bool {
    SCOPE.with_borrow(|scope| {
        scope.as_ref().is_some_and(|scope| {
            scope
                .cancel
                .as_ref()
                .is_some_and(CancellationToken::is_cancelled)
                || scope.expire_after.is_some_and(|after| scope.checks > after)
                || scope.clock.now() >= scope.deadline
        })
    })
}

/// Stores `offered` unless the job is past its cutoff, checked while the slot is locked: the pool
/// takes the slot under the same lock, so an offer is either there before the pool looks or not
/// accepted at all.
fn put(offered: Offered) {
    EARLY.with_borrow(|early| {
        if let Some(slot) = early {
            let mut slot = slot
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if !cut_off() {
                *slot = Some(offered);
            }
        }
    });
}

/// Offers `value`, the job's output, as its result for the case that the job is stopped by its
/// deadline before it returns; the last offer stands. Nothing outside a pool job.
pub fn offer<T: std::any::Any + Send>(value: T) {
    put(Ok(Box::new(value)));
}

/// Offers `error` as the job's result for the same case: the error the job would return now, if
/// what it still does fails or does not finish.
pub fn offer_error(error: DocError) {
    put(Err(error));
}

/// The result offered in `slot`: an error, or the output if it is a `T`.
pub fn take_early<T: std::any::Any>(slot: &Early) -> Option<Result<T, DocError>> {
    let offered = slot
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .take()?;
    match offered {
        Err(error) => Some(Err(error)),
        Ok(value) => value.downcast::<T>().ok().map(|value| Ok(*value)),
    }
}

/// `Ok` outside a scope (the fuzz targets run readers without a pool), `Err(Cancelled)` once the
/// scope's token is cancelled, `Err(Timeout)` once its deadline has passed, and
/// `Err(TooComplex("memory"))` once the job holds more than its `max_read_bytes`.
pub fn check() -> Result<(), DocError> {
    SCOPE.with_borrow_mut(|scope| {
        let Some(scope) = scope else {
            return Ok(());
        };
        scope.checks = scope.checks.saturating_add(1);
        if scope
            .cancel
            .as_ref()
            .is_some_and(CancellationToken::is_cancelled)
        {
            return Err(DocError::Cancelled);
        }
        if scope.expire_after.is_some_and(|after| scope.checks > after)
            || scope.clock.now() >= scope.deadline
        {
            return Err(DocError::Timeout);
        }
        if heap::live() > scope.max_read_bytes {
            return Err(DocError::TooComplex("memory"));
        }
        Ok(())
    })
}

/// Inside the current scope, check number `n + 1` and every later one is `Err(Timeout)`, so a
/// test can make a deadline pass mid-job without a clock. Outside a scope it does nothing.
#[doc(hidden)]
pub fn expire_after_checks(n: u32) {
    SCOPE.with_borrow_mut(|scope| {
        if let Some(scope) = scope {
            scope.expire_after = Some(n);
        }
    });
}

/// How many `check` calls the current scope has made (0 outside a scope), so a test can bound a
/// job's work by a count that a slow host does not stretch.
#[doc(hidden)]
pub fn checks_made() -> u32 {
    SCOPE.with_borrow(|scope| scope.as_ref().map_or(0, |scope| scope.checks))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What `take_early` finds after `offer_error` ran in a scope that ends at `deadline`.
    fn offered_in(
        deadline: Instant,
        cancel: Option<CancellationToken>,
    ) -> Option<Result<(), DocError>> {
        let slot = early_slot();
        with_early(slot.clone(), || {
            scope(deadline, cancel, u64::MAX, || {
                offer_error(DocError::Malformed("claim_unreadable"));
            });
        });
        take_early::<()>(&slot)
    }

    #[test]
    fn an_offer_after_the_cutoff_is_not_kept() {
        let far = Instant::now() + std::time::Duration::from_secs(3600);
        assert_eq!(
            offered_in(far, None),
            Some(Err(DocError::Malformed("claim_unreadable")))
        );
        // The deadline passed: the pool stops at this instant, so the offer is too late.
        assert_eq!(offered_in(Instant::now(), None), None);
        // The caller cancelled.
        let cancelled = CancellationToken::new();
        cancelled.cancel();
        assert_eq!(offered_in(far, Some(cancelled)), None);
    }

    #[test]
    fn a_scope_on_a_manual_clock_times_out_when_that_clock_passes_its_deadline() {
        use std::{sync::Arc, time::Duration};

        use super::super::clock::ManualClock;
        let clock = Arc::new(ManualClock::new());
        let deadline = clock.now() + Duration::from_secs(60);
        let slot = early_slot();
        with_early(slot.clone(), || {
            scope_on(clock.clone(), deadline, None, u64::MAX, || {
                assert_eq!(check(), Ok(()));
                clock.advance(Duration::from_secs(61));
                assert_eq!(check(), Err(DocError::Timeout));
                // The cutoff is on the same clock: this offer is too late.
                offer_error(DocError::Malformed("claim_unreadable"));
            });
        });
        assert!(take_early::<()>(&slot).is_none());
    }
}

//! The deadline, cancel token and memory budget of the job running on this thread. Every guard,
//! decoder and loop that can grow calls `check`, so a timed-out, cancelled or oversized job frees
//! its pool thread soon after.
use std::{cell::RefCell, time::Instant};

use tokio_util::sync::CancellationToken;

use super::{DocError, heap};

struct Scope {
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
    let outer = SCOPE.with_borrow_mut(|scope| {
        scope.replace(Scope {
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

/// A result a job has finished and may still improve: what the pool returns if the job is then
/// stopped by its deadline (not by a cancel), so a deadline never throws away a finished render.
pub type Early = std::sync::Arc<std::sync::Mutex<Option<Box<dyn std::any::Any + Send>>>>;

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

/// Offers `value` as the job's result for the case that the job is stopped by its deadline
/// before it returns; the last offer stands. Nothing outside a pool job.
pub fn offer<T: std::any::Any + Send>(value: T) {
    EARLY.with_borrow(|early| {
        if let Some(slot) = early {
            *slot
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(Box::new(value));
        }
    });
}

/// The value offered in `slot`, if it is a `T`.
pub fn take_early<T: std::any::Any>(slot: &Early) -> Option<T> {
    let offered = slot
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .take()?;
    offered.downcast::<T>().ok().map(|value| *value)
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
            || Instant::now() >= scope.deadline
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

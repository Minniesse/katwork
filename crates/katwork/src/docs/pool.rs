//! The bounded pool of dedicated document threads. A parse runs here, never on an async task or
//! `spawn_blocking`: a running blocking task cannot be stopped, and its queue has no bound.
use std::{
    collections::HashMap,
    panic::AssertUnwindSafe,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

use tokio::sync::{OwnedSemaphorePermit, Semaphore, oneshot};
use tokio_util::sync::CancellationToken;

use super::{
    DocError, DocLimits,
    clock::{Clock, RealClock},
    deadline,
    watchdog::WedgeSource,
};
use crate::ids::WorkspaceId;

const STACK_BYTES: usize = 64 << 20;

/// A queued job; it gets the index of the worker that picked it up.
type Job = Box<dyn FnOnce(usize) + Send>;

pub struct DocPool {
    shared: Arc<Shared>,
    jobs: mpsc::SyncSender<Job>,
}

struct Shared {
    limits: DocLimits,
    /// One permit per thread, so the pool never runs more jobs than threads.
    threads: Arc<Semaphore>,
    /// `max(1, workers − 1)` permits per workspace with a job running or waiting.
    workspaces: Mutex<HashMap<WorkspaceId, Arc<Semaphore>>>,
    per_workspace: usize,
    /// The one clock of the pool's timers and of the deadline scope of every job it runs.
    clock: Arc<dyn Clock>,
    epoch: Instant,
    /// When each worker's current job started, in nanoseconds after `epoch` plus one; 0 is idle.
    started: Box<[AtomicU64]>,
}

/// A queued or running job's places: its workspace's and a thread's. Dropping it frees both,
/// whether `run` was dropped while waiting or the job ended on its thread.
struct Slot {
    shared: Arc<Shared>,
    workspace: WorkspaceId,
    workspace_permit: Option<OwnedSemaphorePermit>,
    thread_permit: Option<OwnedSemaphorePermit>,
}

impl Drop for Slot {
    fn drop(&mut self) {
        self.thread_permit.take();
        self.workspace_permit.take();
        let mut workspaces = self
            .shared
            .workspaces
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        // Only the map holds a semaphore no job waits on or holds.
        if workspaces
            .get(&self.workspace)
            .is_some_and(|semaphore| Arc::strong_count(semaphore) == 1)
        {
            workspaces.remove(&self.workspace);
        }
    }
}

impl DocPool {
    /// Starts `workers` threads (at least one) with 64 MiB stacks; a thread that cannot be
    /// spawned is this function's error, so the server does not start without its pool.
    pub fn new(workers: usize, limits: DocLimits) -> Result<DocPool, std::io::Error> {
        Self::with_clock(workers, limits, Arc::new(RealClock))
    }

    /// `new`, on `clock`: the pool's waits and the jobs' deadline checks all read it.
    pub fn with_clock(
        workers: usize,
        limits: DocLimits,
        clock: Arc<dyn Clock>,
    ) -> Result<DocPool, std::io::Error> {
        let workers = workers.max(1);
        let (jobs, queue) = mpsc::sync_channel::<Job>(workers);
        let queue = Arc::new(Mutex::new(queue));
        let shared = Arc::new(Shared {
            limits,
            threads: Arc::new(Semaphore::new(workers)),
            workspaces: Mutex::new(HashMap::new()),
            per_workspace: workers.saturating_sub(1).max(1),
            epoch: clock.now(),
            clock,
            started: (0..workers).map(|_| AtomicU64::new(0)).collect(),
        });
        for index in 0..workers {
            let queue = queue.clone();
            std::thread::Builder::new()
                .name(format!("doc-worker-{index}"))
                .stack_size(STACK_BYTES)
                .spawn(move || {
                    loop {
                        let job = queue.lock().unwrap_or_else(PoisonError::into_inner).recv();
                        let Ok(job) = job else {
                            return;
                        };
                        // A job catches its own panics; this keeps the thread if the wrapper
                        // ever panics.
                        let _ = std::panic::catch_unwind(AssertUnwindSafe(|| job(index)));
                    }
                })?;
        }
        Ok(DocPool { shared, jobs })
    }

    pub fn limits(&self) -> &DocLimits {
        &self.shared.limits
    }

    /// Runs `job` on a pool thread. Waiting for a thread is cancel-safe: a cancel while queued
    /// starts nothing, and a `deadline` passed while queued is `Timeout`. Once a worker picks the
    /// job up it is raced against `started + call_timeout` (`CallTimeout`), `deadline`
    /// (`Timeout`) and `cancel` (`Cancelled`), and `run` returns at once on any of them while
    /// the job stops at its next `deadline::check`, which also refuses it once it holds more than
    /// `max_read_bytes`. A deadline stop (`Timeout`, `CallTimeout`) returns instead what the job offered with `deadline::offer`, if anything. Dropping this future cancels the job too. A panic in `job` is `Internal`.
    pub async fn run<T: Send + 'static>(
        &self,
        workspace: WorkspaceId,
        cancel: &CancellationToken,
        deadline: Option<tokio::time::Instant>,
        job: impl FnOnce(&DocLimits) -> Result<T, DocError> + Send + 'static,
    ) -> Result<T, DocError> {
        let token = cancel.child_token();
        let _cancel_on_drop = token.clone().drop_guard();
        let expired = async {
            match deadline {
                Some(at) => self.shared.clock.sleep_until(at.into_std()).await,
                None => std::future::pending().await,
            }
        };
        tokio::pin!(expired);
        let mut slot = Slot {
            shared: self.shared.clone(),
            workspace,
            workspace_permit: None,
            thread_permit: None,
        };
        let workspace_slots = self.shared.workspace_slots(workspace);
        tokio::select! {
            biased;
            () = token.cancelled() => return Err(DocError::Cancelled),
            () = &mut expired => return Err(DocError::Timeout),
            permit = workspace_slots.acquire_owned() => {
                slot.workspace_permit = Some(permit.map_err(|_| DocError::Internal)?);
            }
        }
        tokio::select! {
            biased;
            () = token.cancelled() => return Err(DocError::Cancelled),
            () = &mut expired => return Err(DocError::Timeout),
            permit = self.shared.threads.clone().acquire_owned() => {
                slot.thread_permit = Some(permit.map_err(|_| DocError::Internal)?);
            }
        }
        let (started_tx, mut started_rx) = oneshot::channel::<Instant>();
        let (result_tx, result_rx) = oneshot::channel::<Result<T, DocError>>();
        let early = deadline::early_slot();
        let job_early = early.clone();
        let shared = self.shared.clone();
        let caller_deadline = deadline.map(tokio::time::Instant::into_std);
        let job_token = token.clone();
        let queued: Job = Box::new(move |worker| {
            // `run` gave up while this job was queued: it never starts.
            if job_token.is_cancelled() {
                return;
            }
            let started = shared.clock.now();
            shared.started[worker].store(shared.mark(started), Ordering::Relaxed);
            let _ = started_tx.send(started);
            let (job_deadline, _) = stop_kind(started, shared.limits.call_timeout, caller_deadline);
            let result = std::panic::catch_unwind(AssertUnwindSafe(|| {
                deadline::scope_on(
                    shared.clock.clone(),
                    job_deadline,
                    Some(job_token),
                    shared.limits.max_read_bytes,
                    || deadline::with_early(job_early, || job(&shared.limits)),
                )
            }))
            .unwrap_or(Err(DocError::Internal));
            shared.started[worker].store(0, Ordering::Relaxed);
            // Sent before the slot is released: a test that sees the permit free knows the result
            // is waiting.
            let _ = result_tx.send(result);
            drop(slot);
        });
        // Each queued job holds a thread permit, so the channel (one place per thread) is never
        // full; it is closed only when every worker is gone.
        self.jobs.try_send(queued).map_err(|_| DocError::Internal)?;
        let started = tokio::select! {
            biased;
            () = token.cancelled() => return Err(DocError::Cancelled),
            () = &mut expired => {
                // A worker that started before the caller's deadline passed may have hit the
                // call timeout first: settle on whichever came first.
                return deadline_stop(
                    &early,
                    &token,
                    started_rx.try_recv().ok(),
                    self.shared.limits.call_timeout,
                    caller_deadline,
                );
            }
            started = &mut started_rx => match started {
                Ok(started) => started,
                // The worker saw a cancel before it sent its start: that is the cancel.
                Err(_) => return unless_cancelled(&token, Err(DocError::Internal)),
            },
        };
        let (stop_at, _) = stop_kind(started, self.shared.limits.call_timeout, caller_deadline);
        // An explicit cancel comes first, whatever else is ready, and is looked at again after the
        // result or the offer was chosen.
        let stopped = tokio::select! {
            biased;
            () = token.cancelled() => Err(DocError::Cancelled),
            // A job that saw its deadline pass (it checks the earlier of the two) stopped for the
            // same reason the timer below would have fired.
            result = result_rx => match result.unwrap_or(Err(DocError::Internal)) {
                Err(DocError::Timeout) => deadline_stop(
                    &early,
                    &token,
                    Some(started),
                    self.shared.limits.call_timeout,
                    caller_deadline,
                ),
                other => other,
            },
            () = self.shared.clock.sleep_until(stop_at) => deadline_stop(
                &early,
                &token,
                Some(started),
                self.shared.limits.call_timeout,
                caller_deadline,
            ),
        };
        unless_cancelled(&token, stopped)
    }

    /// When every thread has run one job for more than three call timeouts: the instant that
    /// became true.
    pub fn wedged_since(&self) -> Option<Instant> {
        let shared = &self.shared;
        let stuck_after = shared.limits.call_timeout.checked_mul(3)?;
        let now = shared.clock.now();
        let mut since: Option<Instant> = None;
        for started in &shared.started {
            let started = match started.load(Ordering::Relaxed) {
                0 => return None,
                mark => shared
                    .epoch
                    .checked_add(Duration::from_nanos(mark - 1))?
                    .checked_add(stuck_after)?,
            };
            if now <= started {
                return None;
            }
            since = Some(since.map_or(started, |since| since.max(started)));
        }
        since
    }

    pub fn wedged(&self) -> bool {
        self.wedged_since().is_some()
    }
}

/// `result`, unless the caller has cancelled: a cancel that lands while `run` picks between a
/// result, an offer and a timer still wins.
fn unless_cancelled<T>(
    token: &CancellationToken,
    result: Result<T, DocError>,
) -> Result<T, DocError> {
    if token.is_cancelled() {
        Err(DocError::Cancelled)
    } else {
        result
    }
}

/// When a started job is stopped and why: the earlier of the call timeout (`CallTimeout`) and the
/// caller's deadline (`Timeout`).
fn stop_kind(
    started: Instant,
    call_timeout: Duration,
    caller_deadline: Option<Instant>,
) -> (Instant, DocError) {
    let call_deadline = started + call_timeout;
    match caller_deadline {
        Some(at) if at < call_deadline => (at, DocError::Timeout),
        _ => (call_deadline, DocError::CallTimeout),
    }
}

/// What a deadline stop returns: the result the job offered (`deadline::offer`), if it had one,
/// else the stop (`stop_kind` of the job's start, or `Timeout` when the worker has not started).
/// An explicit cancel takes precedence over both, whichever was ready first.
fn deadline_stop<T: Send + 'static>(
    early: &deadline::Early,
    token: &CancellationToken,
    started: Option<Instant>,
    call_timeout: Duration,
    caller_deadline: Option<Instant>,
) -> Result<T, DocError> {
    let stop = match started {
        Some(started) => stop_kind(started, call_timeout, caller_deadline).1,
        None => DocError::Timeout,
    };
    if token.is_cancelled() {
        return Err(DocError::Cancelled);
    }
    unless_cancelled(token, deadline::take_early::<T>(early).unwrap_or(Err(stop)))
}

impl Shared {
    fn workspace_slots(&self, workspace: WorkspaceId) -> Arc<Semaphore> {
        self.workspaces
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(workspace)
            .or_insert_with(|| Arc::new(Semaphore::new(self.per_workspace)))
            .clone()
    }

    fn mark(&self, started: Instant) -> u64 {
        let nanos = started.saturating_duration_since(self.epoch).as_nanos();
        u64::try_from(nanos).unwrap_or(u64::MAX - 1) + 1
    }
}

impl WedgeSource for DocPool {
    fn wedged_since(&self) -> Option<Instant> {
        DocPool::wedged_since(self)
    }
}

/// `KATWORK_SMOKE_WEDGE_ONCE`: blocks every pool thread forever, once per `marker` file, so the
/// smoke stack can watch the watchdog restart the container.
#[cfg(feature = "smoke-fixtures")]
pub mod smoke {
    use std::{path::Path, sync::Arc};

    use tokio_util::sync::CancellationToken;

    use super::DocPool;
    use crate::{docs::DocError, ids::WorkspaceId};

    /// Creates `marker` and blocks each thread with a job of its own workspace (one workspace
    /// cannot hold every thread). An empty path, or one that already exists, does nothing.
    pub fn wedge_once(pool: &Arc<DocPool>, marker: &Path) -> std::io::Result<bool> {
        if marker.as_os_str().is_empty() || marker.exists() {
            return Ok(false);
        }
        std::fs::File::create_new(marker)?;
        for _ in 0..pool.shared.started.len() {
            let pool = pool.clone();
            tokio::spawn(async move {
                let _ = pool
                    .run(
                        WorkspaceId::new(),
                        &CancellationToken::new(),
                        None,
                        |_| -> Result<(), DocError> {
                            loop {
                                std::thread::park();
                            }
                        },
                    )
                    .await;
            });
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use std::{
        future::Future,
        task::{Context, Poll, Waker},
    };

    use super::{super::clock::ManualClock, *};

    /// The longest a test waits for a worker: a regression fails the test, it does not hang it.
    const WAIT: Duration = Duration::from_secs(60);

    /// An offer that cancels the caller when `take_early` drops it: the cancel lands while the
    /// pool takes the offer.
    struct CancelOnDrop(CancellationToken);

    impl Drop for CancelOnDrop {
        fn drop(&mut self) {
            self.0.cancel();
        }
    }

    #[test]
    fn a_cancel_beats_an_offered_result_at_a_deadline_stop() {
        // Both are ready at the stop: the worker's timeout (or the timer) and the caller's cancel.
        let early = deadline::early_slot();
        deadline::with_early(early.clone(), || {
            deadline::offer_error(DocError::Malformed("claim_unreadable"));
        });
        let token = CancellationToken::new();
        token.cancel();
        let started = Instant::now();
        let call = Duration::from_secs(5);
        let stopped: Result<u8, DocError> =
            deadline_stop(&early, &token, Some(started), call, None);
        assert_eq!(stopped, Err(DocError::Cancelled));
        // Not cancelled: the offer is what the stop returns.
        deadline::with_early(early.clone(), || {
            deadline::offer_error(DocError::Malformed("claim_unreadable"));
        });
        let stopped: Result<u8, DocError> =
            deadline_stop(&early, &CancellationToken::new(), Some(started), call, None);
        assert_eq!(stopped, Err(DocError::Malformed("claim_unreadable")));
    }

    #[tokio::test]
    async fn a_caller_deadline_ready_with_the_startup_returns_the_offered_error() {
        // The job has started and offered; the caller's deadline passes before `run` looks at
        // either, so both are ready at its next poll. The pool's clock is manual and `run` is
        // polled by hand: nothing but this test decides when that is.
        let clock = Arc::new(ManualClock::new());
        let pool = DocPool::with_clock(1, DocLimits::default(), clock.clone()).unwrap();
        let cancel = CancellationToken::new();
        let at = tokio::time::Instant::from_std(clock.now() + Duration::from_secs(10));
        let (offered_tx, offered_rx) = mpsc::channel::<()>();
        let (release, hold) = mpsc::channel::<()>();
        let call = pool.run(WorkspaceId::new(), &cancel, Some(at), move |_| {
            deadline::offer_error(DocError::Malformed("claim_unreadable"));
            let _ = offered_tx.send(());
            // Returns when the test drops `release`.
            let _ = hold.recv_timeout(WAIT);
            Ok(())
        });
        let mut call = std::pin::pin!(call);
        let mut cx = Context::from_waker(Waker::noop());
        assert!(call.as_mut().poll(&mut cx).is_pending());
        offered_rx
            .recv_timeout(WAIT)
            .expect("the worker picked the job up");
        clock.advance(Duration::from_secs(11));
        let stopped = call.as_mut().poll(&mut cx);
        drop(release);
        assert_eq!(
            stopped,
            Poll::Ready(Err(DocError::Malformed("claim_unreadable")))
        );
    }

    #[tokio::test]
    async fn a_cancel_beats_a_result_that_is_ready_with_it() {
        // The job has returned and the caller has cancelled before `run` looks at either.
        let pool = DocPool::new(1, DocLimits::default()).unwrap();
        let cancel = CancellationToken::new();
        let (in_tx, in_rx) = mpsc::channel::<()>();
        let (release, hold) = mpsc::channel::<()>();
        let call = pool.run(WorkspaceId::new(), &cancel, None, move |_| {
            let _ = in_tx.send(());
            // Returns when the test drops `release`.
            let _ = hold.recv_timeout(WAIT);
            Ok(1_u8)
        });
        let mut call = std::pin::pin!(call);
        let mut cx = Context::from_waker(Waker::noop());
        assert!(call.as_mut().poll(&mut cx).is_pending());
        in_rx
            .recv_timeout(WAIT)
            .expect("the worker picked the job up");
        assert!(call.as_mut().poll(&mut cx).is_pending());
        cancel.cancel();
        drop(release);
        // The worker sends its result, then frees its slot.
        let mut spins = 0_u32;
        while pool.shared.threads.available_permits() == 0 {
            spins += 1;
            assert!(spins < 20_000_000, "the worker never released its slot");
            std::thread::yield_now();
        }
        assert_eq!(
            call.as_mut().poll(&mut cx),
            Poll::Ready(Err(DocError::Cancelled))
        );
    }

    #[tokio::test]
    async fn the_call_timeout_is_the_stop_when_it_came_before_the_caller_deadline() {
        // The worker started; the call timeout (5 s) and then the caller's deadline (10 s) pass
        // before `run` polls again. Both are ready at its next poll: the stop is the earlier one.
        let limits = DocLimits {
            call_timeout: Duration::from_secs(5),
            ..DocLimits::default()
        };
        let clock = Arc::new(ManualClock::new());
        let pool = DocPool::with_clock(1, limits, clock.clone()).unwrap();
        let cancel = CancellationToken::new();
        let at = tokio::time::Instant::from_std(clock.now() + Duration::from_secs(10));
        let (in_tx, in_rx) = mpsc::channel::<()>();
        let (release, hold) = mpsc::channel::<()>();
        let call = pool.run(WorkspaceId::new(), &cancel, Some(at), move |_| {
            let _ = in_tx.send(());
            let _ = hold.recv_timeout(WAIT);
            Ok(())
        });
        let mut call = std::pin::pin!(call);
        let mut cx = Context::from_waker(Waker::noop());
        assert!(call.as_mut().poll(&mut cx).is_pending());
        in_rx
            .recv_timeout(WAIT)
            .expect("the worker picked the job up");
        clock.advance(Duration::from_secs(11));
        let stopped = call.as_mut().poll(&mut cx);
        drop(release);
        assert_eq!(stopped, Poll::Ready(Err(DocError::CallTimeout)));
    }

    #[test]
    fn both_stop_rules_give_the_call_timeout_at_an_exact_tie() {
        let started = Instant::now();
        let call = Duration::from_secs(5);
        let tie = Some(started + call);
        assert_eq!(stop_kind(started, call, tie).1, DocError::CallTimeout);
        assert_eq!(
            deadline_stop::<u8>(
                &deadline::early_slot(),
                &CancellationToken::new(),
                Some(started),
                call,
                tie
            )
            .unwrap_err(),
            DocError::CallTimeout,
            "the startup path breaks the tie as the running path does"
        );
        // Well either side of the tie.
        let early = Some(started + call - Duration::from_secs(3));
        assert_eq!(stop_kind(started, call, early).1, DocError::Timeout);
        assert_eq!(
            deadline_stop::<u8>(
                &deadline::early_slot(),
                &CancellationToken::new(),
                Some(started),
                call,
                early
            )
            .unwrap_err(),
            DocError::Timeout
        );
        let late = Some(started + call + Duration::from_secs(3));
        assert_eq!(stop_kind(started, call, late).1, DocError::CallTimeout);
        assert_eq!(
            deadline_stop::<u8>(
                &deadline::early_slot(),
                &CancellationToken::new(),
                Some(started),
                call,
                late
            )
            .unwrap_err(),
            DocError::CallTimeout
        );
        // No start seen: the caller's deadline.
        assert_eq!(
            deadline_stop::<u8>(
                &deadline::early_slot(),
                &CancellationToken::new(),
                None,
                call,
                tie
            )
            .unwrap_err(),
            DocError::Timeout
        );
    }

    #[test]
    fn a_cancel_replaces_any_result_at_the_final_check() {
        // The token cancelled after the select chose: a render, an error or an offer.
        let token = CancellationToken::new();
        assert_eq!(unless_cancelled(&token, Ok(1_u8)), Ok(1));
        token.cancel();
        assert_eq!(unless_cancelled(&token, Ok(1_u8)), Err(DocError::Cancelled));
        assert_eq!(
            unless_cancelled::<u8>(&token, Err(DocError::CallTimeout)),
            Err(DocError::Cancelled)
        );
    }

    /// A pool with no worker threads and the queue its jobs wait in: the test decides when (and
    /// whether) a queued job runs.
    fn pool_without_workers(clock: Arc<dyn Clock>) -> (DocPool, mpsc::Receiver<Job>) {
        let (jobs, queue) = mpsc::sync_channel::<Job>(1);
        let shared = Arc::new(Shared {
            limits: DocLimits::default(),
            threads: Arc::new(Semaphore::new(1)),
            workspaces: Mutex::new(HashMap::new()),
            per_workspace: 1,
            epoch: clock.now(),
            clock,
            started: Box::new([AtomicU64::new(0)]),
        });
        (DocPool { shared, jobs }, queue)
    }

    /// A waker that cancels the token when its last reference is dropped.
    struct CancelOnDropWaker(CancellationToken);

    #[expect(clippy::manual_noop_waker, reason = "its Drop is what the test needs")]
    impl std::task::Wake for CancelOnDropWaker {
        fn wake(self: Arc<Self>) {}
    }

    impl Drop for CancelOnDropWaker {
        fn drop(&mut self) {
            self.0.cancel();
        }
    }

    #[tokio::test]
    async fn a_cancel_that_lands_while_the_startup_takes_the_offer_returns_cancelled() {
        // The queue is the test's, so the worker's start is sent only after the first poll has
        // returned, and the caller's deadline passes before the second: `run` is on its startup
        // path at the second poll, where both are ready. Taking the offer cancels the caller.
        let clock = Arc::new(ManualClock::new());
        let (pool, queue) = pool_without_workers(clock.clone());
        let cancel = CancellationToken::new();
        let at = tokio::time::Instant::from_std(clock.now() + Duration::from_secs(10));
        let offered_cancel = cancel.clone();
        let call = pool.run(WorkspaceId::new(), &cancel, Some(at), move |_| {
            deadline::offer(CancelOnDrop(offered_cancel));
            Ok(1_u8)
        });
        let mut call = std::pin::pin!(call);
        let mut cx = Context::from_waker(Waker::noop());
        assert!(call.as_mut().poll(&mut cx).is_pending());
        // The worker runs, and offers, before the clock passes the deadline: an offer made after
        // it would be refused as too late, and dropped (which also cancels) at the offer.
        let job = queue.try_recv().expect("the job was queued");
        job(0);
        clock.advance(Duration::from_secs(11));
        assert_eq!(
            call.as_mut().poll(&mut cx),
            Poll::Ready(Err(DocError::Cancelled))
        );
    }

    #[tokio::test]
    async fn a_cancel_that_lands_while_a_closed_start_is_settled_returns_cancelled() {
        // The worker drops the start sender without sending (it saw a cancel). The old waker, the
        // last holder of which is dropped as `run` completes the start, cancels the caller.
        let (pool, queue) = pool_without_workers(Arc::new(RealClock));
        let cancel = CancellationToken::new();
        let call = pool.run(WorkspaceId::new(), &cancel, None, |_| Ok(1_u8));
        let mut call = std::pin::pin!(call);
        let waker = Waker::from(Arc::new(CancelOnDropWaker(cancel.clone())));
        assert!(
            call.as_mut()
                .poll(&mut Context::from_waker(&waker))
                .is_pending()
        );
        drop(waker);
        drop(queue.try_recv().expect("the job was queued"));
        assert_eq!(
            call.as_mut().poll(&mut Context::from_waker(Waker::noop())),
            Poll::Ready(Err(DocError::Cancelled))
        );
    }

    #[tokio::test]
    async fn a_cancel_that_lands_while_the_running_stop_takes_the_offer_returns_cancelled() {
        // The call timeout stops a running job; taking the offer cancels. The clock moves past
        // the worker's actual call deadline: it does not move until the test advances it, so the
        // start the worker recorded is the clock's value before the call.
        let clock = Arc::new(ManualClock::new());
        let pool = DocPool::with_clock(1, DocLimits::default(), clock.clone()).unwrap();
        let call_timeout = pool.limits().call_timeout;
        let cancel = CancellationToken::new();
        let offered_cancel = cancel.clone();
        let (in_tx, in_rx) = mpsc::channel::<()>();
        let (release, hold) = mpsc::channel::<()>();
        let started = clock.now();
        let call = pool.run(WorkspaceId::new(), &cancel, None, move |_| {
            deadline::offer(CancelOnDrop(offered_cancel));
            let _ = in_tx.send(());
            let _ = hold.recv_timeout(WAIT);
            Ok(1_u8)
        });
        let mut call = std::pin::pin!(call);
        let mut cx = Context::from_waker(Waker::noop());
        assert!(call.as_mut().poll(&mut cx).is_pending());
        in_rx
            .recv_timeout(WAIT)
            .expect("the worker picked the job up");
        assert!(call.as_mut().poll(&mut cx).is_pending());
        let past = (started + call_timeout).saturating_duration_since(clock.now())
            + Duration::from_secs(3);
        clock.advance(past);
        let stopped = call.as_mut().poll(&mut cx);
        drop(release);
        assert_eq!(stopped, Poll::Ready(Err(DocError::Cancelled)));
    }

    #[tokio::test]
    async fn a_job_reads_the_pools_clock() {
        // `run` cancels the job's token as soon as it returns, so only a look from inside the job,
        // before `run` is polled again, tells the pool's clock from the host's.
        let clock = Arc::new(ManualClock::new());
        let limits = DocLimits {
            call_timeout: Duration::from_secs(60),
            ..DocLimits::default()
        };
        let pool = DocPool::with_clock(1, limits, clock.clone()).unwrap();
        let cancel = CancellationToken::new();
        let (in_tx, in_rx) = mpsc::channel::<()>();
        let (go_tx, go_rx) = mpsc::channel::<()>();
        let (res_tx, res_rx) = mpsc::channel::<Result<(), DocError>>();
        let (release, hold) = mpsc::channel::<()>();
        let call = pool.run(WorkspaceId::new(), &cancel, None, move |_| {
            let _ = in_tx.send(());
            // Waits for the controller's signal (or for its sender to drop): a timeout here could end
            // the wait before the clock moved.
            let _ = go_rx.recv();
            let _ = res_tx.send(deadline::check());
            // Held, so that the call is not yet answered by this job's result.
            let _ = hold.recv();
            Ok(())
        });
        let mut call = std::pin::pin!(call);
        let mut cx = Context::from_waker(Waker::noop());
        assert!(call.as_mut().poll(&mut cx).is_pending());
        in_rx
            .recv_timeout(WAIT)
            .expect("the worker picked the job up");
        clock.advance(Duration::from_secs(61));
        go_tx.send(()).unwrap();
        assert_eq!(res_rx.recv_timeout(WAIT), Ok(Err(DocError::Timeout)));
        let stopped = call.as_mut().poll(&mut cx);
        drop(release);
        assert_eq!(stopped, Poll::Ready(Err(DocError::CallTimeout)));
    }
}

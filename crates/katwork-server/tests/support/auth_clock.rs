//! Auth behavior tests wait for I/O and Argon2 capacity without consuming request time.

use std::{sync::mpsc, time::Duration};

/// Real-time hang guard. A paused clock fires no timeout until this elapses, so it must sit far
/// above the slowest legitimate test on a loaded runner (a 3x slower binary took 170 s).
const HANG_GUARD: Duration = Duration::from_secs(600);

pub struct PausedIoClock {
    _hold: mpsc::Sender<()>,
}

impl Drop for PausedIoClock {
    fn drop(&mut self) {
        tokio::time::resume();
    }
}

pub fn pause_during_io() -> PausedIoClock {
    let (hold, wait) = mpsc::channel();
    tokio::time::pause();
    // Tokio inhibits auto-advance while blocking work runs. The real-time limit lets
    // the normal timeout report a hang even if the test never drops this guard; the line below
    // names the cause, because the timeout that then fires reads as `auth_busy` or 408.
    drop(tokio::task::spawn_blocking(move || {
        if wait.recv_timeout(HANG_GUARD) == Err(mpsc::RecvTimeoutError::Timeout) {
            eprintln!(
                "auth_clock: the test hung for {HANG_GUARD:?} of real time with its clock paused"
            );
        }
    }));
    PausedIoClock { _hold: hold }
}

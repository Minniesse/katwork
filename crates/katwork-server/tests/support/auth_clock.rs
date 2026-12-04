//! Auth behavior tests wait for I/O and Argon2 capacity without consuming request time.

use std::{sync::mpsc, time::Duration};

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
    // the normal timeout report a hang even if the test never drops this guard.
    drop(tokio::task::spawn_blocking(move || {
        let _ = wait.recv_timeout(Duration::from_secs(120));
    }));
    PausedIoClock { _hold: hold }
}

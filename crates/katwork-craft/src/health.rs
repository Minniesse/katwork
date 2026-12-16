//! `katwork-craft healthcheck`: ask the local server whether it is healthy.

use std::net::SocketAddr;
use std::time::Duration;

/// Where the sidecar's API listens inside its container.
pub const API_ADDR: &str = "127.0.0.1:8095";

/// True only when `GET /v1/health` on `addr` answers 200 within `timeout`.
pub fn check(_addr: SocketAddr, _timeout: Duration) -> bool {
    false
}

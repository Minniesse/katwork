//! `katwork-craft healthcheck`: ask the local server whether it is healthy.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::{Duration, Instant};

/// Where the sidecar's API listens inside its container.
pub const API_ADDR: &str = "127.0.0.1:8095";

/// True only when `GET /v1/health` on `addr` answers 200 within `timeout` (connect, send and read
/// share the one deadline). Anything else, including no answer, is false.
pub fn check(addr: SocketAddr, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    let left = || {
        deadline
            .saturating_duration_since(Instant::now())
            .max(Duration::from_millis(1))
    };
    let Ok(mut conn) = TcpStream::connect_timeout(&addr, timeout) else {
        return false;
    };
    let request = b"GET /v1/health HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n";
    if conn.set_write_timeout(Some(left())).is_err() || conn.write_all(request).is_err() {
        return false;
    }
    // Only the status line matters; 128 bytes hold any honest one.
    let mut head = [0u8; 128];
    let mut got = 0;
    while got < head.len() && !head[..got].contains(&b'\n') {
        if Instant::now() >= deadline || conn.set_read_timeout(Some(left())).is_err() {
            return false;
        }
        match conn.read(&mut head[got..]) {
            Ok(0) | Err(_) => break,
            Ok(n) => got += n,
        }
    }
    let line = String::from_utf8_lossy(&head[..got]);
    // A status line that ends before its newline is a cut-off answer, not a healthy one.
    let Some((status_line, _)) = line.split_once('\n') else {
        return false;
    };
    let mut parts = status_line.trim_end_matches('\r').split(' ');
    matches!(parts.next(), Some("HTTP/1.1" | "HTTP/1.0")) && parts.next() == Some("200")
}

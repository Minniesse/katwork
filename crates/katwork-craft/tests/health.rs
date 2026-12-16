//! `katwork-craft healthcheck` against stand-in servers on loopback port 0.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener};
use std::thread;
use std::time::Duration;

use katwork_craft::health::check;

/// Serve one connection with `reply`, then return the request line the client sent.
fn serve_once(reply: &'static [u8], hang: bool) -> (SocketAddr, thread::JoinHandle<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = thread::spawn(move || {
        // No client within the deadline (the check failed before connecting) ends the server too.
        listener.set_nonblocking(true).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        let mut conn = loop {
            match listener.accept() {
                Ok((conn, _)) => break conn,
                Err(_) if std::time::Instant::now() < deadline => {
                    thread::sleep(Duration::from_millis(10))
                }
                Err(_) => return String::new(),
            }
        };
        conn.set_nonblocking(false).unwrap();
        conn.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let mut seen = Vec::new();
        let mut buf = [0u8; 512];
        while !seen.windows(4).any(|w| w == b"\r\n\r\n") {
            let Ok(n) = conn.read(&mut buf) else { break };
            if n == 0 {
                break;
            }
            seen.extend_from_slice(&buf[..n]);
        }
        if hang {
            thread::sleep(Duration::from_secs(3));
        } else {
            let _ = conn.write_all(reply);
        }
        String::from_utf8_lossy(&seen)
            .lines()
            .next()
            .unwrap_or("")
            .to_owned()
    });
    (addr, handle)
}

const OK: &[u8] =
    b"HTTP/1.1 200 OK\r\nContent-Length: 11\r\nConnection: close\r\n\r\n{\"ok\":true}";

#[test]
fn a_200_from_v1_health_is_healthy() {
    let (addr, server) = serve_once(OK, false);
    assert!(check(addr, Duration::from_secs(2)));
    assert_eq!(server.join().unwrap(), "GET /v1/health HTTP/1.1");
}

#[test]
fn any_other_answer_is_unhealthy() {
    for reply in [
        &b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\n\r\n"[..],
        b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n",
        b"HTTP/1.1 301 Moved\r\nLocation: /\r\nContent-Length: 0\r\n\r\n",
        b"HTTP/1.1 2000 Odd\r\n\r\n",
        b"", // closed with no reply
        b"garbage",
    ] {
        let (addr, server) = serve_once(Box::leak(reply.to_vec().into_boxed_slice()), false);
        assert!(
            !check(addr, Duration::from_secs(2)),
            "{:?}",
            String::from_utf8_lossy(reply)
        );
        server.join().unwrap();
    }
}

#[test]
fn nothing_listening_is_unhealthy() {
    let addr = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap();
    assert!(!check(addr, Duration::from_secs(2)));
}

#[test]
fn a_server_that_never_answers_is_unhealthy_within_the_timeout() {
    let (addr, server) = serve_once(OK, true);
    let start = std::time::Instant::now();
    assert!(!check(addr, Duration::from_millis(300)));
    assert!(
        start.elapsed() < Duration::from_secs(2),
        "{:?}",
        start.elapsed()
    );
    server.join().unwrap();
}

#[test]
fn the_binary_knows_the_healthcheck_command() {
    // Nothing listens on the sidecar's port in this environment, so it is unhealthy: exit 1, not
    // the usage exit 64.
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_katwork-craft"))
        .arg("healthcheck")
        .output()
        .unwrap();
    assert_ne!(
        out.status.code(),
        Some(64),
        "{:?}",
        String::from_utf8_lossy(&out.stderr)
    );
}

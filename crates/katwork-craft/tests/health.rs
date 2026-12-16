//! `katwork-craft healthcheck` against stand-in servers on loopback port 0.
//!
//! No test measures time: servers block on a channel or a socket, never on a clock.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use katwork_craft::health::check;

/// Long enough that a healthy answer never races it; a hung server is cut off by `HUNG`.
const PATIENT: Duration = Duration::from_secs(30);
/// The deadline of the test whose server never answers; the test returns once it has passed.
const HUNG: Duration = Duration::from_secs(3);

/// Accept one connection, read the request, then call `then` with the stream.
fn serve_once(
    then: impl FnOnce(&mut std::net::TcpStream) + Send + 'static,
) -> (SocketAddr, thread::JoinHandle<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = thread::spawn(move || {
        let (mut conn, _) = listener.accept().unwrap();
        let mut seen = Vec::new();
        let mut buf = [0u8; 512];
        while !seen.windows(4).any(|w| w == b"\r\n\r\n") {
            let Ok(n) = conn.read(&mut buf) else { break };
            if n == 0 {
                break;
            }
            seen.extend_from_slice(&buf[..n]);
        }
        then(&mut conn);
        String::from_utf8_lossy(&seen)
            .lines()
            .next()
            .unwrap_or("")
            .to_owned()
    });
    (addr, handle)
}

fn replies(bytes: &'static [u8]) -> impl FnOnce(&mut std::net::TcpStream) + Send + 'static {
    move |conn| {
        let _ = conn.write_all(bytes);
    }
}

const OK: &[u8] =
    b"HTTP/1.1 200 OK\r\nContent-Length: 11\r\nConnection: close\r\n\r\n{\"ok\":true}";

#[test]
fn a_200_from_v1_health_is_healthy() {
    let (addr, server) = serve_once(replies(OK));
    assert!(check(addr, PATIENT));
    assert_eq!(server.join().unwrap(), "GET /v1/health HTTP/1.1");
}

#[test]
fn any_other_answer_is_unhealthy() {
    // The server threads are not joined: when a check fails before connecting, a thread would
    // wait in accept for ever. They end with the test process.
    for reply in [
        &b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\n\r\n"[..],
        b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n",
        b"HTTP/1.1 301 Moved\r\nLocation: /\r\nContent-Length: 0\r\n\r\n",
        b"HTTP/1.1 2000 Odd\r\n\r\n",
        b"", // closed with no reply
        b"garbage",
        b"HTTP/1.1 200", // a status line cut short is not an answer
    ] {
        let (addr, _server) = serve_once(replies(Box::leak(reply.to_vec().into_boxed_slice())));
        assert!(
            !check(addr, PATIENT),
            "{:?}",
            String::from_utf8_lossy(reply)
        );
    }
}

#[test]
fn nothing_listening_is_unhealthy() {
    let addr = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap();
    assert!(!check(addr, PATIENT));
}

/// The server reads the request and then says nothing until the check has given up. A check that
/// ignores its deadline never returns, and this test hangs.
#[test]
fn a_server_that_never_answers_is_unhealthy() {
    let (release, hold) = mpsc::channel::<()>();
    let (addr, server) = serve_once(move |_conn| {
        let _ = hold.recv();
    });
    assert!(!check(addr, HUNG));
    release.send(()).unwrap();
    server.join().unwrap();
}

#[test]
fn the_binary_knows_the_healthcheck_command() {
    // Nothing listens on the sidecar's port in this environment, so it is unhealthy: exit 1.
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_katwork-craft"))
        .arg("healthcheck")
        .output()
        .unwrap();
    assert!(
        matches!(out.status.code(), Some(0 | 1)),
        "{:?} {:?}",
        out.status,
        String::from_utf8_lossy(&out.stderr)
    );
}

/// `healthcheck --web` is Task 17's probe of another port; until it exists it must be refused, not
/// answered by the API probe.
#[test]
fn healthcheck_takes_no_other_argument() {
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_katwork-craft"))
        .args(["healthcheck", "--web"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(64));
}

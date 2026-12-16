//! Startup verification of the image inventory. All bytes are synthetic.

use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use katwork_craft::startup::{EXIT_UNVERIFIED, serve_after_verify};
use katwork_craft::verify::{ImageKind, TrustedRoot, VerifyError, verify_image};
use sha2::{Digest, Sha256};

static NEXT: AtomicU32 = AtomicU32::new(0);

/// A scratch directory holding the image root (`root/`) and the files that live outside it.
struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!(
            "katwork-craft-verify-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(dir.join("root")).unwrap();
        Self(dir)
    }
    fn root(&self) -> PathBuf {
        self.0.join("root")
    }
    fn list(&self) -> PathBuf {
        self.0.join("BUILD-HASHES.txt")
    }
    fn put(&self, path: &str, bytes: &[u8]) {
        let full = self.root().join(path.trim_start_matches('/'));
        fs::create_dir_all(full.parent().unwrap()).unwrap();
        fs::write(full, bytes).unwrap();
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn digest(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

const LOADER: &str = "/lib64/ld-linux-x86-64.so.2";
const BINARY: &str = "/usr/lib/katwork-craft/bin/wordcraft-cli";
const FONT: &str = "/usr/share/fonts/katwork/thai.ttf";

/// A tree of three files and the inventory naming exactly them.
fn image() -> Scratch {
    let s = Scratch::new();
    for (path, bytes) in [
        (LOADER, &b"loader"[..]),
        (BINARY, b"binary"),
        (FONT, b"font"),
    ] {
        s.put(path, bytes);
    }
    write_list(
        &s,
        &[(LOADER, "loader"), (BINARY, "binary"), (FONT, "font")],
    );
    s
}

fn write_list(s: &Scratch, entries: &[(&str, &str)]) {
    let text: String = entries
        .iter()
        .map(|(path, bytes)| format!("{}  {path}\n", digest(bytes.as_bytes())))
        .collect();
    fs::write(s.list(), text).unwrap();
}

fn no_trust() -> TrustedRoot {
    TrustedRoot::with_parts(Vec::new(), PathBuf::from("/nonexistent/cosign"))
}

fn local(s: &Scratch) -> Result<ImageKind, VerifyError> {
    verify_image(&s.root(), &s.list(), None, &no_trust(), true)
}

fn refused(s: &Scratch) -> VerifyError {
    local(s).unwrap_err()
}

#[test]
fn tampered_binary_fails_the_startup_check() {
    let s = image();
    assert_eq!(local(&s), Ok(ImageKind::Local));
    for path in [BINARY, LOADER, FONT] {
        let s = image();
        s.put(path, b"changed");
        assert_eq!(refused(&s), VerifyError::HashMismatch { path: path.into() });
    }
    let s = image();
    fs::remove_file(s.root().join(LOADER.trim_start_matches('/'))).unwrap();
    assert_eq!(
        refused(&s),
        VerifyError::HashMismatch {
            path: LOADER.into()
        }
    );
}

#[test]
fn unlisted_file_fails_the_startup_check() {
    let s = image();
    s.put("/usr/lib/katwork-craft/bin/extra", b"x");
    assert_eq!(
        refused(&s),
        VerifyError::Unlisted {
            path: "/usr/lib/katwork-craft/bin/extra".into()
        }
    );

    // Paths the image leaves out of the list.
    let s = image();
    s.put("/work/a", b"x");
    s.put("/sbin/docker-init", b"x");
    s.put("/etc/hostname", b"x");
    s.put("/etc/hosts", b"x");
    s.put("/etc/resolv.conf", b"x");
    s.put("/proc/1", b"x");
    s.put("/usr/share/katwork-craft/BUILD-HASHES.txt", b"the list");
    s.put(
        "/usr/share/katwork-craft/BUILD-HASHES.sigstore.json",
        b"the bundle",
    );
    s.put("/.dockerenv", b"");
    assert_eq!(local(&s), Ok(ImageKind::Local));

    // Docker's marker is exempt only when it is empty; near misses are not exempt.
    let s = image();
    s.put("/.dockerenv", b"not empty");
    assert_eq!(
        refused(&s),
        VerifyError::Unlisted {
            path: "/.dockerenv".into()
        }
    );
    for path in [
        "/sbin/other",
        "/etc/hosts.backup",
        "/work.d/a",
        "/usr/share/katwork-craft/other",
    ] {
        let s = image();
        s.put(path, b"x");
        assert_eq!(
            refused(&s),
            VerifyError::Unlisted { path: path.into() },
            "{path}"
        );
    }
}

#[test]
fn malformed_inventory_is_refused() {
    let good = digest(b"binary");
    let other = digest(b"loader");
    let cases: Vec<(&str, String)> = vec![
        ("duplicate", format!("{good}  {BINARY}\n{good}  {BINARY}\n")),
        ("unsorted", format!("{good}  {BINARY}\n{other}  {LOADER}\n")),
        ("short digest", format!("{}  {BINARY}\n", &good[..63])),
        (
            "upper-case digest",
            format!("{}  {BINARY}\n", good.to_uppercase()),
        ),
        ("non-hex digest", format!("{}z  {}\n", &good[..63], BINARY)),
        ("traversal", format!("{good}  /usr/lib/../../etc/passwd\n")),
        ("dot component", format!("{good}  /usr/./lib/x\n")),
        ("relative path", format!("{good}  usr/lib/x\n")),
        ("empty component", format!("{good}  /usr//lib/x\n")),
        ("one space", format!("{good} {BINARY}\n")),
        ("no final newline", format!("{good}  {BINARY}")),
        ("empty path", format!("{good}  \n")),
    ];
    // A positive control: the same shape, well formed, verifies.
    assert_eq!(local(&image()), Ok(ImageKind::Local));
    for (name, text) in cases {
        let s = image();
        fs::write(s.list(), &text).unwrap();
        assert!(
            matches!(refused(&s), VerifyError::Malformed(_)),
            "{name}: {:?}",
            local(&s)
        );
    }
}

#[test]
fn a_symlink_never_stands_in_for_a_listed_file() {
    // The target has exactly the listed bytes, so following the link would hash right.
    let s = image();
    let outside = s.0.join("outside");
    fs::write(&outside, b"binary").unwrap();
    let link = s.root().join(BINARY.trim_start_matches('/'));
    fs::remove_file(&link).unwrap();
    symlink(&outside, &link).unwrap();
    assert_eq!(
        refused(&s),
        VerifyError::HashMismatch {
            path: BINARY.into()
        }
    );

    // A listed file reached through a symlinked directory is refused too.
    let s = image();
    let real = s.0.join("real-bin");
    fs::rename(s.root().join("usr/lib/katwork-craft/bin"), &real).unwrap();
    symlink(&real, s.root().join("usr/lib/katwork-craft/bin")).unwrap();
    assert_eq!(
        refused(&s),
        VerifyError::HashMismatch {
            path: BINARY.into()
        }
    );
}

#[test]
fn unsigned_image_needs_the_local_opt_in() {
    let s = image();
    assert_eq!(
        verify_image(&s.root(), &s.list(), None, &no_trust(), false),
        Err(VerifyError::Unsigned)
    );
    assert_eq!(local(&s), Ok(ImageKind::Local));

    // A bundle that is present but bad never falls back to Local, opt-in or not.
    let bundle = s.0.join("BUILD-HASHES.sigstore.json");
    fs::write(&bundle, b"not a bundle").unwrap();
    for allow in [true, false] {
        let got = verify_image(&s.root(), &s.list(), Some(&bundle), &no_trust(), allow);
        assert!(
            matches!(got, Err(VerifyError::Signature(_))),
            "allow={allow}: {got:?}"
        );
    }
}

fn run_gate(s: &Scratch, bundle: Option<&Path>, allow: bool) -> (u8, String, bool) {
    let mut log = Vec::new();
    let mut served = false;
    let code = serve_after_verify(
        &s.root(),
        &s.list(),
        bundle,
        &no_trust(),
        allow,
        &mut log,
        || {
            served = true;
            0
        },
    );
    (code, String::from_utf8(log).unwrap(), served)
}

#[test]
fn startup_verifies_before_serving() {
    // Invalid bytes, an extra file and a missing or bad signature each exit 78 before serving.
    let tampered = image();
    tampered.put(BINARY, b"changed");
    let extra = image();
    extra.put("/usr/bin/extra", b"x");
    let unsigned = image();
    let badsig = image();
    let bundle = badsig.0.join("bundle.json");
    fs::write(&bundle, b"junk").unwrap();
    for (name, s, bundle, allow) in [
        ("tampered", &tampered, None, true),
        ("extra", &extra, None, true),
        ("unsigned", &unsigned, None, false),
        ("bad signature", &badsig, Some(bundle.as_path()), true),
    ] {
        let (code, log, served) = run_gate(s, bundle, allow);
        assert_eq!(code, EXIT_UNVERIFIED, "{name}");
        assert_eq!(EXIT_UNVERIFIED, 78);
        assert!(!served, "{name}: served before the check passed");
        let lines: Vec<_> = log.lines().collect();
        assert_eq!(lines.len(), 1, "{name}: {log:?}");
        assert!(
            lines[0].starts_with("craft_image_unverified: "),
            "{name}: {log:?}"
        );
    }

    // A valid local inventory with the opt-in logs the warning once, then serves.
    let ok = image();
    let (code, log, served) = run_gate(&ok, None, true);
    assert_eq!((code, served), (0, true));
    assert_eq!(
        log,
        "katwork-craft: local build, the binary list is not signed\n"
    );
}

#[test]
fn fixture_perms_are_irrelevant_to_the_gate() {
    // The gate reads regular files by content, never by mode.
    let s = image();
    let p = s.root().join(BINARY.trim_start_matches('/'));
    fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(local(&s), Ok(ImageKind::Local));
}

#[test]
fn the_signature_is_checked_before_any_listed_file() {
    // The list is authenticated first: a bad bundle over a tampered image reports the signature.
    let s = image();
    s.put(BINARY, b"changed");
    let bundle = s.0.join("bundle.json");
    fs::write(&bundle, b"junk").unwrap();
    let got = verify_image(&s.root(), &s.list(), Some(&bundle), &no_trust(), true);
    assert!(matches!(got, Err(VerifyError::Signature(_))), "{got:?}");
}

#[test]
fn the_embedded_trusted_root_is_the_reviewed_one() {
    let root = TrustedRoot::embedded();
    assert_eq!(
        digest(&root.root_json),
        "6494e21ea73fa7ee769f85f57d5a3e6a08725eae1e38c755fc3517c9e6bc0b66"
    );
}

#[test]
fn the_binary_serve_command_runs_the_gate_first() {
    // Nothing in this environment is an image, so the gate refuses before anything is served.
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_katwork-craft"))
        .arg("serve")
        .env_remove("KATWORK_CRAFT_ALLOW_LOCAL")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(78));
    let err = String::from_utf8(out.stderr).unwrap();
    assert_eq!(err.lines().count(), 1, "{err:?}");
    assert!(err.starts_with("craft_image_unverified: "), "{err:?}");
}

#[test]
fn a_hostile_file_name_cannot_split_the_log_record() {
    let s = image();
    s.put("/usr/bin/two\nlines", b"x");
    let (code, log, served) = run_gate(&s, None, true);
    assert_eq!((code, served), (EXIT_UNVERIFIED, false));
    assert_eq!(log.lines().count(), 1, "{log:?}");
}

#[test]
fn a_fifo_at_a_listed_path_is_refused_not_waited_on() {
    let s = image();
    let p = s.root().join(BINARY.trim_start_matches('/'));
    fs::remove_file(&p).unwrap();
    let made = std::process::Command::new("mkfifo")
        .arg(&p)
        .status()
        .unwrap();
    assert!(made.success());
    assert_eq!(
        refused(&s),
        VerifyError::HashMismatch {
            path: BINARY.into()
        }
    );
}

/// A script that accepts anything stands in for Cosign. It is not the pinned binary, so the
/// signature check must refuse it before running it.
#[test]
fn only_the_pinned_cosign_binary_is_run() {
    let s = Scratch::new();
    let fake = s.0.join("cosign");
    fs::write(&fake, b"#!/bin/sh\nexit 0\n").unwrap();
    fs::set_permissions(&fake, fs::Permissions::from_mode(0o755)).unwrap();
    let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/signing");
    let root = TrustedRoot::with_parts(TrustedRoot::embedded().root_json, fake);
    let got = katwork_craft::verify::verify_bundle(
        &fixture.join("BUILD-HASHES.txt"),
        &fixture.join("BUILD-HASHES.sigstore.json"),
        &root,
        "any identity",
        katwork_craft::verify::ISSUER,
    );
    match got {
        Err(VerifyError::Signature(why)) => assert!(why.contains("pinned"), "{why}"),
        other => panic!("a stand-in cosign must be refused, got {other:?}"),
    }
}

/// A bundle path that exists but cannot be read (here a dangling link) is a bundle that fails to
/// verify, never a missing one: with the local opt-in it must not turn into a local build.
#[test]
fn an_unreadable_bundle_is_not_a_missing_bundle() {
    let s = Scratch::new();
    let dangling = s.0.join("BUNDLE");
    symlink("/nonexistent/target", &dangling).unwrap();
    assert!(katwork_craft::startup::bundle_if_present(&dangling).is_some());
    assert!(katwork_craft::startup::bundle_if_present(&s.0.join("absent")).is_none());
}

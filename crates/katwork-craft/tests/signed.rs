//! The signed fixture: a real Sigstore bundle over a synthetic inventory, verified offline.
//!
//! These tests need the pinned Cosign binary. Set `KATWORK_TEST_COSIGN` to its path and run
//! `cargo test -p katwork-craft --test signed -- --ignored`. With the variable unset they fail:
//! they never skip.

use std::fs;
use std::path::{Path, PathBuf};

use katwork_craft::verify::{ISSUER, TrustedRoot, VerifyError, verify_bundle, verify_image};
use serde_json::{Value, json};

fn dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/signing")
}

fn trust() -> TrustedRoot {
    let cosign = std::env::var("KATWORK_TEST_COSIGN")
        .expect("KATWORK_TEST_COSIGN must name the pinned cosign binary");
    TrustedRoot::with_parts(TrustedRoot::embedded().root_json, PathBuf::from(cosign))
}

fn identity() -> String {
    fs::read_to_string(dir().join("IDENTITY"))
        .unwrap()
        .trim()
        .to_owned()
}

struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let p = std::env::temp_dir().join(format!(
            "katwork-craft-signed-{}-{name}",
            std::process::id()
        ));
        fs::create_dir_all(&p).unwrap();
        Self(p)
    }
    fn write(&self, name: &str, bytes: &[u8]) -> PathBuf {
        let p = self.0.join(name);
        fs::write(&p, bytes).unwrap();
        p
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn list() -> PathBuf {
    dir().join("BUILD-HASHES.txt")
}

fn bundle() -> PathBuf {
    dir().join("BUILD-HASHES.sigstore.json")
}

fn ok(list: &Path, bundle: &Path, root: &TrustedRoot, identity: &str, issuer: &str) -> bool {
    verify_bundle(list, bundle, root, identity, issuer).is_ok()
}

/// The fixture bundle with one field of its first transparency-log entry changed.
fn with_tlog(s: &Scratch, name: &str, edit: impl FnOnce(&mut Value)) -> PathBuf {
    let mut b: Value = serde_json::from_slice(&fs::read(bundle()).unwrap()).unwrap();
    edit(&mut b["verificationMaterial"]["tlogEntries"][0]);
    s.write(name, &serde_json::to_vec(&b).unwrap())
}

fn flip(v: &mut Value) {
    let s = v.as_str().unwrap();
    let first = if s.starts_with('A') { 'B' } else { 'A' };
    *v = Value::String(format!("{first}{}", &s[1..]));
}

#[test]
#[ignore = "needs the pinned cosign: KATWORK_TEST_COSIGN"]
fn bundle_from_another_identity_is_refused() {
    let s = Scratch::new("identity");
    let root = trust();
    // The positive control: the fixture verifies for exactly its own workflow and issuer.
    assert!(ok(&list(), &bundle(), &root, &identity(), ISSUER));

    // Production's identity, a wrong identity and a wrong issuer.
    let prod =
        "https://github.com/Minniesse/katwork/.github/workflows/craft-image.yml@refs/heads/main";
    assert!(!ok(&list(), &bundle(), &root, prod, ISSUER));
    let got = verify_image(
        Path::new("/nonexistent"),
        &list(),
        Some(&bundle()),
        &root,
        true,
    );
    assert!(matches!(got, Err(VerifyError::Signature(_))), "{got:?}");
    assert!(!ok(
        &list(),
        &bundle(),
        &root,
        &identity(),
        "https://issuer.example.com"
    ));

    // Changed manifest bytes.
    let mut bytes = fs::read(list()).unwrap();
    bytes.push(b'\n');
    assert!(!ok(
        &s.write("list.txt", &bytes),
        &bundle(),
        &root,
        &identity(),
        ISSUER
    ));

    // A changed trusted root: one that trusts no log and no certificate authority.
    let empty = json!({
        "mediaType": "application/vnd.dev.sigstore.trustedroot+json;version=0.1",
        "tlogs": [], "certificateAuthorities": [], "ctlogs": [], "timestampAuthorities": []
    });
    let other = TrustedRoot::with_parts(serde_json::to_vec(&empty).unwrap(), root.cosign.clone());
    assert!(!ok(&list(), &bundle(), &other, &identity(), ISSUER));
}

#[test]
#[ignore = "needs the pinned cosign: KATWORK_TEST_COSIGN"]
fn each_transparency_proof_is_checked_on_its_own() {
    let s = Scratch::new("proofs");
    let root = trust();
    assert!(ok(&list(), &bundle(), &root, &identity(), ISSUER));
    let cases: Vec<(&str, PathBuf)> = vec![
        (
            "inclusion proof hash",
            with_tlog(&s, "proof.json", |t| {
                flip(&mut t["inclusionProof"]["hashes"][0])
            }),
        ),
        (
            "inclusion proof root",
            with_tlog(&s, "root.json", |t| {
                flip(&mut t["inclusionProof"]["rootHash"])
            }),
        ),
        (
            "signed entry timestamp",
            with_tlog(&s, "set.json", |t| {
                flip(&mut t["inclusionPromise"]["signedEntryTimestamp"])
            }),
        ),
        (
            "integrated time",
            with_tlog(&s, "time.json", |t| {
                let at: u64 = t["integratedTime"].as_str().unwrap().parse().unwrap();
                t["integratedTime"] = Value::String((at + 30 * 86_400).to_string());
            }),
        ),
    ];
    for (name, bundle) in cases {
        assert!(
            !ok(&list(), &bundle, &root, &identity(), ISSUER),
            "{name} was accepted"
        );
    }
}

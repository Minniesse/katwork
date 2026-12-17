//! The inventory generator and the verifier agree on what an image tree is. All bytes are synthetic.

use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};

use katwork_craft::verify::{ImageKind, TrustedRoot, VerifyError, verify_image};

static NEXT: AtomicU32 = AtomicU32::new(0);

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!(
            "katwork-craft-inventory-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(dir.join("root")).unwrap();
        Self(dir)
    }
    fn root(&self) -> PathBuf {
        self.0.join("root")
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

fn script() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docker/craft-hashes.sh")
}

/// Run the generator over the tree; `locale` is the caller's, which the script must not trust.
fn generate(s: &Scratch) -> Result<Vec<u8>, String> {
    let out = Command::new("bash")
        .arg(script())
        .arg(s.root())
        .env_clear()
        .env("PATH", std::env::var("PATH").unwrap())
        .env("LC_ALL", "en_US.UTF-8")
        .output()
        .unwrap();
    if out.status.success() {
        Ok(out.stdout)
    } else {
        Err(String::from_utf8_lossy(&out.stderr).into_owned())
    }
}

fn verify_local(s: &Scratch, list: &[u8]) -> Result<ImageKind, VerifyError> {
    let list_path = s.0.join("BUILD-HASHES.txt");
    fs::write(&list_path, list).unwrap();
    let root = TrustedRoot::with_parts(Vec::new(), PathBuf::from("/nonexistent"));
    verify_image(&s.root(), &list_path, None, &root, true)
}

#[test]
fn the_generated_inventory_passes_the_startup_check() {
    let s = Scratch::new();
    s.put("/usr/lib/katwork-craft/bin/cli", b"binary");
    s.put("/usr/share/fonts/katwork/a b.ttf", b"font with a space");
    // Upper case sorts before lower case bytewise, and '.' before '/': the locale must not decide.
    s.put("/usr/B", b"upper");
    s.put("/usr/a", b"lower");
    s.put("/usr/x.b", b"dot");
    s.put("/usr/x/b", b"slash");
    symlink("usr/lib", s.root().join("lib64")).unwrap();
    // Docker mounts or creates these; the verifier skips them and so must the generator.
    s.put("/work/a", b"scratch");
    s.put("/etc/hosts", b"mounted by docker");
    s.put("/etc/hostname", b"mounted by docker");
    s.put("/sbin/docker-init", b"docker's init");
    s.put("/.dockerenv", b"");
    let list = generate(&s).expect("the generator runs");
    let text = String::from_utf8(list.clone()).unwrap();
    for skipped in [
        "/work/a",
        "/etc/hosts",
        "/etc/hostname",
        "/sbin/docker-init",
        "/.dockerenv",
    ] {
        assert!(
            !text.contains(skipped),
            "{skipped} must not be listed:\n{text}"
        );
    }
    assert!(
        text.contains("  /usr/share/fonts/katwork/a b.ttf\n"),
        "{text}"
    );
    assert_eq!(verify_local(&s, &list), Ok(ImageKind::Local), "{text}");
}

#[test]
fn the_generator_refuses_a_tree_the_verifier_would_refuse() {
    let s = Scratch::new();
    s.put("/usr/bin/cli", b"binary");
    s.put("/.dockerenv", b"not empty");
    assert!(
        generate(&s).is_err(),
        "a non-empty /.dockerenv is not Docker's"
    );

    let s = Scratch::new();
    s.put("/usr/bin/cli", b"binary");
    s.put("/usr/bin/two\nlines", b"hostile name");
    assert!(
        generate(&s).is_err(),
        "a newline in a name cannot be listed"
    );

    let s = Scratch::new();
    let why = generate(&s).expect_err("an empty tree is no image");
    assert!(why.contains("no files"), "{why}");
}

#[test]
fn a_file_added_after_the_inventory_fails_the_startup_check() {
    let s = Scratch::new();
    s.put("/usr/bin/cli", b"binary");
    let list = generate(&s).expect("the generator runs");
    s.put("/usr/bin/extra", b"added later");
    assert_eq!(
        verify_local(&s, &list),
        Err(VerifyError::Unlisted {
            path: "/usr/bin/extra".into()
        })
    );
}

//! Startup verification of the image: the signed inventory, then the files it names.

use std::collections::BTreeSet;
use std::fmt;
use std::fs::{self, File};
use std::io::Read;
use std::os::fd::AsRawFd;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

/// What `verify_image` accepted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageKind {
    Signed,
    Local,
}

#[derive(Debug, PartialEq, Eq)]
pub enum VerifyError {
    /// A listed file is missing or differs.
    HashMismatch { path: String },
    /// A regular file the list does not name.
    Unlisted { path: String },
    /// The list itself is not a valid inventory.
    Malformed(String),
    /// No bundle, and no local opt-in.
    Unsigned,
    /// The bundle does not verify.
    Signature(String),
}

impl fmt::Display for VerifyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::HashMismatch { path } => write!(f, "hash mismatch: {path:?}"),
            Self::Unlisted { path } => write!(f, "unlisted file: {path:?}"),
            Self::Malformed(why) => write!(f, "malformed inventory: {why}"),
            Self::Unsigned => write!(f, "no signature bundle and local builds are not allowed"),
            Self::Signature(why) => write!(f, "signature: {why}"),
        }
    }
}

impl std::error::Error for VerifyError {}

/// Sigstore's trusted root and the Cosign binary that reads it.
pub struct TrustedRoot {
    pub root_json: Vec<u8>,
    pub cosign: PathBuf,
}

impl TrustedRoot {
    /// The reviewed public-good root compiled into the binary, and the image's own Cosign.
    pub fn embedded() -> Self {
        Self {
            root_json: include_bytes!("../../../docker/sigstore-trusted-root.json").to_vec(),
            cosign: PathBuf::from("/usr/local/bin/cosign"),
        }
    }

    /// A root and a Cosign path chosen by the caller; tests only reach the signed fixture this way.
    pub fn with_parts(root_json: Vec<u8>, cosign: PathBuf) -> Self {
        Self { root_json, cosign }
    }
}

/// Where the image keeps its inventory and the bundle that signs it.
pub const LIST_PATH: &str = "/usr/share/katwork-craft/BUILD-HASHES.txt";
pub const BUNDLE_PATH: &str = "/usr/share/katwork-craft/BUILD-HASHES.sigstore.json";

/// Directories the walk never enters.
const SKIPPED_DIRS: [&str; 4] = ["/proc", "/sys", "/dev", "/work"];
/// Files Docker mounts at run time, and the inventory with its bundle.
const SKIPPED_FILES: [&str; 6] = [
    "/etc/hostname",
    "/etc/hosts",
    "/etc/resolv.conf",
    "/sbin/docker-init",
    LIST_PATH,
    BUNDLE_PATH,
];
/// Docker's init layer creates this in every container; it is exempt only while empty.
const DOCKERENV: &str = "/.dockerenv";
const MAX_DEPTH: usize = 256;

fn is_under(path: &str, dir: &str) -> bool {
    path == dir
        || path
            .strip_prefix(dir)
            .is_some_and(|rest| rest.starts_with('/'))
}

/// Parse the inventory: `<sha256>  <path>\n` lines, absolute normalized paths in strictly
/// increasing bytewise order.
fn parse_list(text: &[u8]) -> Result<Vec<(String, String)>, VerifyError> {
    let bad = |why: &str| VerifyError::Malformed(why.to_owned());
    let text = std::str::from_utf8(text).map_err(|_| bad("not UTF-8"))?;
    if text.is_empty() {
        return Err(bad("empty"));
    }
    if !text.ends_with('\n') {
        return Err(bad("no final newline"));
    }
    let mut out: Vec<(String, String)> = Vec::new();
    for line in text[..text.len() - 1].split('\n') {
        let (digest, path) = line
            .split_once("  ")
            .ok_or_else(|| bad("line is not `<digest>  <path>`"))?;
        if digest.len() != 64
            || !digest
                .bytes()
                .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        {
            return Err(bad("digest is not 64 lower-case hex digits"));
        }
        let Some(rel) = path.strip_prefix('/') else {
            return Err(bad("path is not absolute"));
        };
        if rel.is_empty()
            || rel
                .split('/')
                .any(|c| matches!(c, "" | "." | "..") || c.contains('\0'))
        {
            return Err(bad("path is not normalized"));
        }
        if out
            .last()
            .is_some_and(|(_, prev)| prev.as_bytes() >= path.as_bytes())
        {
            return Err(bad("paths are not strictly sorted"));
        }
        out.push((digest.to_owned(), path.to_owned()));
    }
    Ok(out)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Hash one listed regular file without following a link in any component of its path.
fn hash_listed(root_dir: &Path, path: &str) -> Option<String> {
    let mut full = root_dir.to_path_buf();
    let comps: Vec<&str> = path[1..].split('/').collect();
    // shortcut: components are checked, then the file is opened; a root-only race can swap one in
    // between. The image is read-only and the check runs once at startup; upgrade with openat2.
    for dir in &comps[..comps.len() - 1] {
        full.push(dir);
        if !fs::symlink_metadata(&full).ok()?.is_dir() {
            return None;
        }
    }
    full.push(comps[comps.len() - 1]);
    let mut file = File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK)
        .open(&full)
        .ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf).ok()?;
        if n == 0 {
            return Some(hex(&hasher.finalize()));
        }
        hasher.update(&buf[..n]);
    }
}

/// Find a regular file the list does not name. Stays on the root's filesystem, follows no link.
fn find_unlisted(
    dir: &Path,
    rel: &str,
    (dev, root_uid): (u64, u32),
    listed: &BTreeSet<&str>,
    depth: usize,
) -> Result<Option<String>, VerifyError> {
    if depth > MAX_DEPTH {
        return Err(VerifyError::Malformed("tree is too deep".into()));
    }
    let io = |e: std::io::Error| VerifyError::Malformed(format!("cannot read {rel:?}: {e}"));
    let mut names: Vec<_> = fs::read_dir(dir)
        .map_err(io)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(io)?;
    names.sort_by_key(|e| e.file_name());
    for entry in names {
        let path = format!("{rel}/{}", entry.file_name().to_string_lossy());
        let meta = entry.metadata().map_err(io)?;
        if meta.is_dir() {
            if SKIPPED_DIRS.iter().any(|d| is_under(&path, d)) || meta.dev() != dev {
                continue;
            }
            if let Some(found) =
                find_unlisted(&entry.path(), &path, (dev, root_uid), listed, depth + 1)?
            {
                return Ok(Some(found));
            }
        } else if meta.is_file() {
            let exempt = SKIPPED_FILES.contains(&path.as_str())
                || (path == DOCKERENV && meta.len() == 0 && meta.uid() == root_uid);
            if !listed.contains(path.as_str()) && !exempt {
                return Ok(Some(path));
            }
        }
    }
    Ok(None)
}

pub fn verify_image(
    root_dir: &Path,
    hashes: &Path,
    bundle: Option<&Path>,
    root: &TrustedRoot,
    allow_local: bool,
) -> Result<ImageKind, VerifyError> {
    let text = fs::read(hashes)
        .map_err(|e| VerifyError::Malformed(format!("cannot read the inventory: {e}")))?;
    // The list is authenticated first, over the bytes parsed below, so an unsigned list never
    // drives the walk and the file cannot change between the check and the parse.
    if let Some(bundle) = bundle {
        verify_bundle_bytes(&text, bundle, root, IDENTITY, ISSUER)?;
    } else if !allow_local {
        return Err(VerifyError::Unsigned);
    }
    let entries = parse_list(&text)?;
    for (digest, path) in &entries {
        if hash_listed(root_dir, path).as_deref() != Some(digest) {
            return Err(VerifyError::HashMismatch { path: path.clone() });
        }
    }
    let listed: BTreeSet<&str> = entries.iter().map(|(_, p)| p.as_str()).collect();
    let root_meta = fs::metadata(root_dir)
        .map_err(|e| VerifyError::Malformed(format!("cannot read the root: {e}")))?;
    // The root is root's in the image, so "root-owned" means owned like the root directory.
    if let Some(path) = find_unlisted(root_dir, "", (root_meta.dev(), root_meta.uid()), &listed, 0)?
    {
        return Err(VerifyError::Unlisted { path });
    }
    Ok(if bundle.is_some() {
        ImageKind::Signed
    } else {
        ImageKind::Local
    })
}

/// The only identity and issuer a production image may be signed by.
pub const IDENTITY: &str =
    "https://github.com/Minniesse/katwork/.github/workflows/craft-image.yml@refs/heads/main";
pub const ISSUER: &str = "https://token.actions.githubusercontent.com";

/// Verify `bundle` over `list` offline, against the trusted root, for exactly this identity.
pub fn verify_bundle(
    list: &Path,
    bundle: &Path,
    root: &TrustedRoot,
    identity: &str,
    issuer: &str,
) -> Result<(), VerifyError> {
    let bytes = fs::read(list)
        .map_err(|e| VerifyError::Signature(format!("cannot read the inventory: {e}")))?;
    verify_bundle_bytes(&bytes, bundle, root, identity, issuer)
}

/// Cosign reads the blob and the root from anonymous files holding exactly the bytes in hand.
fn verify_bundle_bytes(
    blob: &[u8],
    bundle: &Path,
    root: &TrustedRoot,
    identity: &str,
    issuer: &str,
) -> Result<(), VerifyError> {
    let sig = |why: String| VerifyError::Signature(why);
    let root_file = root_memfd(&root.root_json).map_err(|e| sig(format!("trusted root: {e}")))?;
    let blob_file = match root_memfd(blob) {
        Ok(fd) => fd,
        Err(e) => {
            // SAFETY: closing the descriptor opened above.
            unsafe { libc::close(root_file) };
            return Err(sig(format!("inventory: {e}")));
        }
    };
    let cosign = match open_cosign(&root.cosign) {
        Ok(file) => file,
        Err(e) => {
            // SAFETY: closing the two descriptors opened above.
            unsafe {
                libc::close(root_file);
                libc::close(blob_file);
            }
            return Err(e);
        }
    };
    let out = std::process::Command::new(format!("/proc/self/fd/{}", cosign.as_raw_fd()))
        .env_clear()
        .args(["verify-blob", "--offline", "--trusted-root"])
        .arg(format!("/proc/self/fd/{root_file}"))
        .arg("--bundle")
        .arg(bundle)
        .args([
            "--certificate-identity",
            identity,
            "--certificate-oidc-issuer",
            issuer,
        ])
        .arg(format!("/proc/self/fd/{blob_file}"))
        .stdin(std::process::Stdio::null())
        .output();
    // SAFETY: closing the two descriptors this function opened and no one else holds.
    unsafe {
        libc::close(root_file);
        libc::close(blob_file);
    }
    drop(cosign);
    let out = out.map_err(|e| sig(format!("cannot run cosign: {e}")))?;
    if out.status.success() {
        return Ok(());
    }
    let why = String::from_utf8_lossy(&out.stderr);
    Err(sig(why
        .lines()
        .last()
        .unwrap_or("verification failed")
        .chars()
        .take(200)
        .collect()))
}

/// SHA-256 of the one Cosign build the image ships and the fixture signer installs: the v3.1.6
/// release asset `cosign-linux-<arch>`, as listed in that release's `cosign_checksums.txt`.
#[cfg(target_arch = "x86_64")]
pub const COSIGN_SHA256: &str = "318a99ade4156a0c4113aa983b46c0a0830fa7896a096c63121ee47b610a94c6";
#[cfg(target_arch = "aarch64")]
pub const COSIGN_SHA256: &str = "bbb2ebc765f483cf9fac42da8763dddc2b55b350ee12ea0c44a520a6d6d52334";
/// No digest is known for another architecture, so no binary matches and nothing is verified.
#[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
pub const COSIGN_SHA256: &str = "";

/// Open the Cosign binary and check its digest. The caller runs this same descriptor, so the
/// bytes hashed are the bytes executed.
fn open_cosign(path: &Path) -> Result<File, VerifyError> {
    let sig = |why: String| VerifyError::Signature(why);
    let mut file = File::open(path).map_err(|e| sig(format!("cannot open cosign: {e}")))?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = file
            .read(&mut buf)
            .map_err(|e| sig(format!("cannot read cosign: {e}")))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    if hex(&hasher.finalize()) != COSIGN_SHA256 {
        return Err(sig("cosign is not the pinned binary".into()));
    }
    Ok(file)
}

/// The root as an anonymous file, so a read-only image needs no writable path for it. The
/// descriptor is not close-on-exec: Cosign inherits it and reads `/proc/self/fd/<n>`.
fn root_memfd(bytes: &[u8]) -> std::io::Result<i32> {
    use std::io::Write;
    use std::os::fd::FromRawFd;
    // SAFETY: a plain syscall with a NUL-terminated name.
    let fd = unsafe { libc::memfd_create(c"trusted-root".as_ptr(), 0) };
    if fd < 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: `fd` is a fresh descriptor; the File is leaked below so the caller owns the close.
    let mut f = unsafe { File::from_raw_fd(fd) };
    let res = f.write_all(bytes);
    std::mem::forget(f);
    res.map(|()| fd).inspect_err(|_| {
        // SAFETY: closing the descriptor just created.
        unsafe { libc::close(fd) };
    })
}

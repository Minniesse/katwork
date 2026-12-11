//! Startup verification of the image: the signed inventory, then the files it names.

use std::fmt;
use std::path::{Path, PathBuf};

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
            Self::HashMismatch { path } => write!(f, "hash mismatch: {path}"),
            Self::Unlisted { path } => write!(f, "unlisted file: {path}"),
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
            root_json: Vec::new(),
            cosign: PathBuf::from("/usr/local/bin/cosign"),
        }
    }

    /// A root and a Cosign path chosen by the caller; tests only reach the signed fixture this way.
    pub fn with_parts(root_json: Vec<u8>, cosign: PathBuf) -> Self {
        Self { root_json, cosign }
    }
}

pub fn verify_image(
    _root_dir: &Path,
    _hashes: &Path,
    _bundle: Option<&Path>,
    _root: &TrustedRoot,
    _allow_local: bool,
) -> Result<ImageKind, VerifyError> {
    Err(VerifyError::Malformed("not implemented".into()))
}

pub fn verify_bundle(
    _list: &Path,
    _bundle: &Path,
    _root: &TrustedRoot,
    _identity: &str,
    _issuer: &str,
) -> Result<(), VerifyError> {
    Err(VerifyError::Signature("not implemented".into()))
}

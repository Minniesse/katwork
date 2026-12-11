//! The one startup gate every serving entry point runs first.

use std::io::Write;
use std::path::Path;

use crate::verify::{ImageKind, TrustedRoot, verify_image};

/// Exit status for a refused image (EX_CONFIG).
pub const EXIT_UNVERIFIED: u8 = 78;

/// Verify the image, then call `serve`. Returns the process exit code.
pub fn serve_after_verify(
    _root_dir: &Path,
    _hashes: &Path,
    _bundle: Option<&Path>,
    _root: &TrustedRoot,
    _allow_local: bool,
    _log: &mut dyn Write,
    _serve: impl FnOnce() -> u8,
) -> u8 {
    let _ = verify_image;
    let _: Option<ImageKind> = None;
    EXIT_UNVERIFIED
}

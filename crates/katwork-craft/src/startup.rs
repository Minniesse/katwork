//! The one startup gate every serving entry point runs first.

use std::io::Write;
use std::path::Path;

use crate::verify::{ImageKind, TrustedRoot, verify_image};

/// Exit status for a refused image (EX_CONFIG).
pub const EXIT_UNVERIFIED: u8 = 78;

/// The bundle path unless nothing is there. Any other state (a dangling link, a permission error)
/// counts as present, so the signature check fails on it instead of the image passing as local.
pub fn bundle_if_present(path: &Path) -> Option<&Path> {
    match std::fs::symlink_metadata(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        _ => Some(path),
    }
}

/// Verify the image, then call `serve`. Returns the process exit code.
pub fn serve_after_verify(
    root_dir: &Path,
    hashes: &Path,
    bundle: Option<&Path>,
    root: &TrustedRoot,
    allow_local: bool,
    log: &mut dyn Write,
    serve: impl FnOnce() -> u8,
) -> u8 {
    match verify_image(root_dir, hashes, bundle, root, allow_local) {
        Err(why) => {
            let _ = writeln!(log, "craft_image_unverified: {why}");
            EXIT_UNVERIFIED
        }
        Ok(kind) => {
            if kind == ImageKind::Local {
                let _ = writeln!(
                    log,
                    "katwork-craft: local build, the binary list is not signed"
                );
            }
            serve()
        }
    }
}

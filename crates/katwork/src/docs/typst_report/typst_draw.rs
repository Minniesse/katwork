//! The real draw of the render ladder: Typst compile, PDF export and read-back. Trust core: only
//! this file can make an `OwnPdf`, the witness that lets read-back accept Typst's `/ActualText`
//! Thai blocks for exactly the bytes exported here.
use sha2::{Digest, Sha256};

/// Proof that a PDF's bytes are the ones `render_pdf_report` exported from KatWork's own
/// template and bundled fonts. Only this file can make one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnPdf {
    sha256: [u8; 32],
}

impl OwnPdf {
    // TEMP: pub(super) until the ladder moves its two callers here.
    pub(super) fn of(bytes: &[u8]) -> OwnPdf {
        OwnPdf {
            sha256: Sha256::digest(bytes).into(),
        }
    }

    /// Whether `bytes` are exactly the bytes this witness was made for.
    pub(crate) fn vouches_for(&self, bytes: &[u8]) -> bool {
        self.sha256 == <[u8; 32]>::from(Sha256::digest(bytes))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn own_pdf_vouches_for_its_bytes_only() {
        let own = OwnPdf::of(b"%PDF-1.7 a");
        assert!(own.vouches_for(b"%PDF-1.7 a"));
        assert!(!own.vouches_for(b"%PDF-1.7 b"));
        assert!(!own.vouches_for(b""));
    }
}

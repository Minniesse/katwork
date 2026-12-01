//! PDF reports through Typst, with a Thai profile (SP2a Task 32).
use sha2::{Digest, Sha256};

/// Proof that a PDF's bytes are the ones `render_pdf_report` exported from KatWork's own
/// template and bundled fonts. Only this module can make one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnPdf {
    sha256: [u8; 32],
}

impl OwnPdf {
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "used by render_pdf_report in the next commit")
    )]
    fn of(bytes: &[u8]) -> OwnPdf {
        OwnPdf {
            sha256: Sha256::digest(bytes).into(),
        }
    }

    /// Whether `bytes` are exactly the bytes this witness was made for.
    pub(crate) fn vouches_for(&self, bytes: &[u8]) -> bool {
        self.sha256 == <[u8; 32]>::from(Sha256::digest(bytes))
    }
}

/// A witness for tests of read-back inside this crate.
#[cfg(test)]
pub(crate) fn own_pdf_for_test(bytes: &[u8]) -> OwnPdf {
    OwnPdf::of(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn own_pdf_vouches_for_its_bytes_only() {
        let own = own_pdf_for_test(b"%PDF-1.7 a");
        assert!(own.vouches_for(b"%PDF-1.7 a"));
        assert!(!own.vouches_for(b"%PDF-1.7 b"));
        assert!(!own.vouches_for(b""));
    }
}

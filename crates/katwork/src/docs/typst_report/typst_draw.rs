//! The real draw of the render ladder: Typst compile, PDF export and read-back. Trust core: only
//! this file can make an `OwnPdf`, the witness that lets read-back accept Typst's `/ActualText`
//! Thai blocks for exactly the bytes exported here.
use std::collections::BTreeSet;

use serde_json::Value;
use sha2::{Digest, Sha256};

use super::{
    super::{
        DocLimits,
        content::{ClaimSpec, DocContent},
    },
    Places,
    ladder::{Budget, Drawer, Outcome, Request},
};
use crate::evidence::citation::CitationRow;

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

/// The Typst adapter of the render ladder's draw seam: the report's content, its sources and the
/// layout of `lay_out(content)`.
pub(super) struct TypstDrawer<'a> {
    pub(super) content: &'a DocContent,
    pub(super) sources: &'a [CitationRow],
    pub(super) limits: &'a DocLimits,
    pub(super) specs: &'a [&'a ClaimSpec],
    pub(super) ordinals: &'a [u32],
    pub(super) blocks: Vec<Value>,
    pub(super) places: Places,
}

impl Drawer for TypstDrawer<'_> {
    fn draw(&mut self, _request: &Request, _budget: &dyn Budget) -> Outcome {
        unimplemented!("ladder: A5")
    }

    fn cited_rows(&self) -> BTreeSet<(usize, usize)> {
        unimplemented!("ladder: A5")
    }

    fn names_differ(&self) -> bool {
        unimplemented!("ladder: A5")
    }

    fn offers_tie(&self) -> bool {
        unimplemented!("ladder: A5")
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

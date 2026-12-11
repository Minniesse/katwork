//! The real draw of the render ladder: Typst compile, PDF export and read-back. Trust core: only
//! this file can make an `OwnPdf`, the witness that lets read-back accept Typst's `/ActualText`
//! Thai blocks for exactly the bytes exported here.
use std::collections::BTreeSet;

use serde_json::Value;
use sha2::{Digest, Sha256};
use typst_layout::PagedDocument;
use typst_pdf::{PdfOptions, PdfStandard, PdfStandards};

use super::{
    super::{
        Block, DocError, DocLimits, Locator, MediaKind, PageInfo,
        content::{ClaimSpec, DocContent, PlacedClaim},
        deadline,
        tools::PdfPages,
        typst_world::{DeadlineStop, ReportWorld},
    },
    EvictOnDrop, PAGE_MARGIN_PT, Places, Scan, after_compile, cited_rows, data_with, footnote_name,
    ladder::{Budget, Cause, Drawer, Drawn, Outcome, Request, Rows, Sight},
    lines_overlap, now_utc, offers_tie, scan,
};
use crate::evidence::citation::CitationRow;

/// Proof that a PDF's bytes are the ones `render_pdf_report` exported from KatWork's own
/// template and bundled fonts. Only this file can make one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnPdf {
    sha256: [u8; 32],
}

impl OwnPdf {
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
    /// `budget` is not read: the real draw's checks run inside Typst, the reader and
    /// `place_claims`, against the same deadline scope that the product's budget reads.
    fn draw(&mut self, request: &Request, _budget: &dyn Budget) -> Outcome {
        let mut sight = Sight::default();
        let result = self.draw_into(request, &mut sight);
        Outcome { result, sight }
    }

    fn cited_rows(&self) -> BTreeSet<(usize, usize)> {
        cited_rows(&self.blocks)
    }

    fn names_differ(&self) -> bool {
        self.sources
            .iter()
            .any(|row| footnote_name(row, false) != footnote_name(row, true))
    }

    fn offers_tie(&self) -> bool {
        offers_tie(self.content)
    }
}

/// The kind of a typst-pdf export error for the log: its internal-error text up to the source
/// location, which names no content, else `other`.
fn export_kind(message: Option<&str>) -> &str {
    match message {
        Some(m) if m.starts_with("internal error") => {
            m.split(" (occurred at").next().unwrap_or("internal error")
        }
        _ => "other",
    }
}

impl TypstDrawer<'_> {
    /// One compile and export of `content`. The compiled document is checked first: a line of text whose ink
    /// crosses a vertical table rule is `overflow` (`seen` keeps what `scan` found). The PDF is then
    /// read back and checked for text off the page or lines on top of each other, which stay as
    /// backstops. `request.fixed` lists the groups whose tables the template gives every figure column only
    /// its widest piece; `request.need` the widths it gives the columns of the groups listed (`Scan::need`).
    /// Returns the PDF, what the reader found in it and where its claims are, and sets what the draw showed in `sight`.
    fn draw_into(&self, request: &Request, sight: &mut Sight) -> Result<Drawn, DocError> {
        // The compiled document and Typst's cache are gone before the claims are placed, as
        // they were before the ladder: the claim deadline checks run on the same heap.
        let (bytes, extracted, order) = self.compile_and_read(request, sight)?;
        let size = (text_lines(&extracted), extracted.pages.len());
        let claims = place_claims(
            &extracted,
            &order,
            self.specs,
            self.ordinals,
            &self.places,
            &mut sight.cause,
        );
        Ok(Drawn {
            own_pdf: Some(OwnPdf::of(&bytes)),
            bytes,
            claims,
            size,
        })
    }

    /// Compile, export and read back. It returns only bytes, text and order: the compiled document,
    /// the full scan and Typst's cache are gone when it returns, so placement holds none of them.
    /// What the scan found that the ladder keeps goes into `sight`, the refit of a refused layout
    /// included.
    fn compile_and_read(
        &self,
        request: &Request,
        sight: &mut Sight,
    ) -> Result<(Vec<u8>, super::super::Extracted, Vec<usize>), DocError> {
        let mut seen = Scan::default();
        let result = self.compile_scanned(request, sight, &mut seen);
        if let Err(error @ DocError::TooComplex("overflow" | "pages")) = &result {
            sight.refit = seen.fallback(error);
        }
        result
    }

    /// The compile, scan, export and read-back of `compile_and_read`; `seen` keeps what the scan found.
    fn compile_scanned(
        &self,
        request: &Request,
        sight: &mut Sight,
        seen: &mut Scan,
    ) -> Result<(Vec<u8>, super::super::Extracted, Vec<usize>), DocError> {
        let (data, order) = data_with(self.content, self.sources, request)?;
        let world = ReportWorld::new(data);
        let _evict = EvictOnDrop;
        let compiled = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            typst::compile::<PagedDocument>(&world)
        })) {
            Ok(compiled) => compiled,
            Err(payload) => match world.failed() {
                Some(error) if payload.is::<DeadlineStop>() => return Err(error),
                _ => std::panic::resume_unwind(payload),
            },
        };
        // Warnings are dropped: they can quote content.
        let document = compiled.output.map_err(|_| DocError::Internal)?;
        *seen = scan(&document);
        // Moved, not copied: `Scan::fallback` reads none of these three.
        sight.rows = Some(Rows {
            split: std::mem::take(&mut seen.split_rows),
            tagged: std::mem::take(&mut seen.tagged_rows),
        });
        sight.columns = std::mem::take(&mut seen.columns);
        after_compile(document.pages().len(), self.limits)?;
        if seen.crossings {
            return Err(DocError::TooComplex("overflow"));
        }
        let options = PdfOptions {
            timestamp: now_utc(),
            standards: PdfStandards::new(&[PdfStandard::A_2b]).map_err(|_| DocError::Internal)?,
            ..PdfOptions::default()
        };
        sight.exported = true;
        let exported = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            typst_pdf::pdf(&document, &options)
        }));
        let bytes = match exported {
            Ok(Ok(bytes)) => bytes,
            // typst-pdf cannot tag a footnoted row that a page breaks, and panics for some layouts:
            // both are the writer's failure, kept apart from the others that end as `Internal`.
            Ok(Err(errors)) => {
                let message = errors.first().map(|e| e.message.as_str());
                let kind = export_kind(message);
                tracing::warn!(kind, "pdf_export_failed");
                sight.cause = Some(Cause::Export);
                return Err(DocError::Internal);
            }
            Err(payload) => {
                if payload.is::<DeadlineStop>() {
                    std::panic::resume_unwind(payload);
                }
                tracing::warn!("pdf_export_panicked");
                sight.cause = Some(Cause::Export);
                return Err(DocError::Internal);
            }
        };
        if bytes.len() as u64 > self.limits.max_input_bytes {
            return Err(DocError::TooLarge("output"));
        }
        let extracted = super::super::extract(MediaKind::Pdf, &bytes, self.limits)?;
        // Text that still runs off the page (a Thai run the line breaker cannot break) is refused:
        // the reader hides it, and a report never leaves text out.
        let overflows = |page: &PageInfo, block: &Block| {
            block.hidden.is_some()
                || block.lines.iter().any(|line| {
                    line.page == page.page
                        && line.rect[2] > page.media_box[2] - PAGE_MARGIN_PT + 2.0
                })
        };
        if extracted.blocks.iter().any(|block| {
            extracted
                .pages
                .iter()
                .find(
                    |page| matches!(block.locator, Locator::PdfPage { page: n } if n == page.page),
                )
                .is_none_or(|page| overflows(page, block))
        }) {
            return Err(DocError::TooComplex("overflow"));
        }
        if lines_overlap(&extracted.blocks) {
            return Err(DocError::TooComplex("overflow"));
        }
        Ok((bytes, extracted, order))
    }
}

/// The text lines of a read-back PDF, as the parity grids count them.
fn text_lines(extracted: &super::super::Extracted) -> usize {
    extracted
        .blocks
        .iter()
        .map(|block| block.text.split('\n').count())
        .sum()
}

/// Each cited claim on the first page, from the previous claim's, that holds its text and
/// footnote markers, in the order the template draws them. A claim that does not read back names
/// its row for the retries (`cause`).
fn place_claims(
    extracted: &super::super::Extracted,
    order: &[usize],
    specs: &[&ClaimSpec],
    ordinals: &[u32],
    places: &Places,
    cause: &mut Option<Cause>,
) -> Result<Vec<PlacedClaim>, DocError> {
    let pages = PdfPages::new(extracted, true)?;
    let last = extracted.pages.len() as u32;
    let mut claims: Vec<Option<PlacedClaim>> = vec![None; specs.len()];
    let mut page = 1u32;
    let mut footnote = 0usize;
    // In the order the template draws the claims: its footnotes are numbered, and its pages
    // run, in that order.
    for &index in order {
        deadline::check()?;
        let (spec, ordinal) = (specs[index], ordinals[index]);
        let marks: String = (1..=spec.cite.len())
            .map(|k| format!("[{}]", footnote + k))
            .collect();
        footnote += spec.cite.len();
        let found = (page..=last)
            .find(|&p| pages.holds(p, &format!("{}{marks}", spec.text)))
            .or_else(|| (page..=last).find(|&p| pages.holds(p, &spec.text)))
            // The drawn text differs from the claim (Thai marks the font stacks into others): the
            // Kat's own text, so a named refusal.
            .ok_or_else(|| {
                if let Some(&place) = places.get(&index) {
                    *cause = Some(Cause::Claim(place));
                }
                DocError::Malformed("claim_unreadable")
            })?;
        page = found;
        claims[index] = Some(PlacedClaim {
            ordinal,
            kind: spec.kind,
            text: spec.text.clone(),
            location: format!("page:{found}"),
            cite: spec.cite.clone(),
            derive: spec.derive.clone(),
            cited: true,
        });
    }
    let claims: Vec<PlacedClaim> = claims
        .into_iter()
        .collect::<Option<_>>()
        .ok_or(DocError::Internal)?;
    Ok(claims)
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

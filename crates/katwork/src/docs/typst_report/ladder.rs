//! The render ladder: main's layout, the width fallback, the word-aware footnote breaks, the
//! cited-row recovery (#295) and the tied draw (#280), each a draw through `Drawer`, with the best
//! answer so far offered through `Budget`. It makes no deadline check of its own: every check is
//! a draw's.
use std::collections::{BTreeMap, BTreeSet};

use super::{
    super::{DocError, Rendered, content::PlacedClaim, deadline},
    OwnPdf,
};

/// What one draw is asked for.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Request {
    pub(super) fixed: Vec<usize>,
    pub(super) need: BTreeMap<usize, Vec<f64>>,
    pub(super) whole: bool,
    pub(super) keep: BTreeSet<(usize, usize)>,
    pub(super) tie: BTreeMap<usize, Vec<f64>>,
}

/// A failure a table row broken across a page can cause.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Cause {
    /// The PDF export failed (an error of the writer, or a panic in it). A split cited row is
    /// the cause only if the scan found one the writer cannot tag, so a report with none (a
    /// glyph PDF/A cannot hold) is not drawn again.
    Export,
    /// The claim that did not read back is in this `(group, row)` of a table.
    Claim((usize, usize)),
}

/// The rows a draw's scan found.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Rows {
    /// The `(group, row)` of each table row the scan found split across pages.
    pub(super) split: BTreeSet<(usize, usize)>,
    /// The `(group, row)` of each table row with a tagged cell.
    pub(super) tagged: BTreeSet<(usize, usize)>,
}

/// What one draw showed, whatever its result.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Sight {
    /// Set by a failed export, or by a claim that did not read back in a table row.
    pub(super) cause: Option<Cause>,
    /// `None` when the draw failed before its scan ran.
    pub(super) rows: Option<Rows>,
    /// `Scan::columns`: the widths the draw gave each group's columns (empty if not scanned).
    pub(super) columns: BTreeMap<usize, Vec<f64>>,
    /// `Scan::fallback(&error)` when the draw failed `TooComplex("overflow" | "pages")`, else empty.
    pub(super) refit: (Vec<usize>, BTreeMap<usize, Vec<f64>>),
    /// The document was handed to the PDF export.
    pub(super) exported: bool,
}

/// A draw that passed every check after export and read-back.
pub(super) struct Drawn {
    pub(super) bytes: Vec<u8>,
    /// The claims placed on the read-back pages, or why one could not be.
    pub(super) claims: Result<Vec<PlacedClaim>, DocError>,
    /// (text lines, pages) of the read-back PDF.
    pub(super) size: (usize, usize),
    /// `Some` only from the Typst adapter, which alone can make one.
    pub(super) own_pdf: Option<OwnPdf>,
}

pub(super) struct Outcome {
    pub(super) result: Result<Drawn, DocError>,
    pub(super) sight: Sight,
}

/// The draw seam.
pub(super) trait Drawer {
    fn draw(&mut self, request: &Request, budget: &dyn Budget) -> Outcome;
    /// `(group, row)` of every table row with a cited cell.
    fn cited_rows(&self) -> BTreeSet<(usize, usize)>;
    /// Whether main's footnote breaks differ from the word-aware ones for some source.
    fn names_differ(&self) -> bool;
    /// `offers_tie(content)`.
    fn offers_tie(&self) -> bool;
}

/// The budget seam: where time running out is learnt and the best answer so far is left.
pub(super) trait Budget {
    fn check(&self) -> Result<(), DocError>;
    fn offer(&self, best: &Result<Rendered, DocError>);
}

/// The product's budget: the job's deadline scope (over the pool's clock) and its offer slot.
pub(super) struct Scoped;

impl Budget for Scoped {
    fn check(&self) -> Result<(), DocError> {
        deadline::check()
    }

    fn offer(&self, best: &Result<Rendered, DocError>) {
        match best {
            Ok(rendered) => deadline::offer(rendered.clone()),
            Err(error) => deadline::offer_error(*error),
        }
    }
}

/// The most renders of narrow retries (kept rows added as failures implicate them)
/// `render_pdf_report` makes after main's layout failed. The last resort adds one more render of
/// its own; every render is up to four draws (`render_once`), so a report costs at most 24.
pub(super) const MAX_KEEP_RETRIES: usize = 4;

/// Climbs the ladder for one report.
pub(super) fn climb(_drawer: &mut dyn Drawer, _budget: &dyn Budget) -> Result<Rendered, DocError> {
    unimplemented!("ladder: A5")
}

/// The result of `render_pdf_report` once a retry (or the last resort) has ended without growing
/// the kept rows: a render stands, and so does a cancellation (the caller asked to stop). Any
/// other error of the retry, a named limit or the deadline included, is the retry's own doing, so
/// the first render's error is the answer. The pool's deadline and cancel token still act at
/// their next check.
// TEMP: pub(super) until `climb` takes the only call (the ladder commit).
pub(super) fn settle(
    first: Result<Rendered, DocError>,
    second: Result<Rendered, DocError>,
) -> Result<Rendered, DocError> {
    match second {
        Ok(done) => Ok(done),
        Err(DocError::Cancelled) => Err(DocError::Cancelled),
        Err(_) => first,
    }
}

/// The rows the last resort keeps whole: every cited row of the tables `keep` has a row of, so
/// that no table the failure did not touch changes. `None` when that is the set `tried` (the last
/// retry) already: the draw would repeat it.
pub(super) fn last_resort(
    cited: &BTreeSet<(usize, usize)>,
    keep: &BTreeSet<(usize, usize)>,
    tried: &BTreeSet<(usize, usize)>,
) -> Option<BTreeSet<(usize, usize)>> {
    let groups: BTreeSet<usize> = keep.iter().map(|&(group, _)| group).collect();
    let last: BTreeSet<(usize, usize)> = cited
        .iter()
        .filter(|(group, _)| groups.contains(group))
        .copied()
        .collect();
    (last != *tried).then_some(last)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_resort_keeps_whole_only_the_cited_rows_of_the_tables_that_needed_a_row() {
        let cited: BTreeSet<(usize, usize)> =
            [(0, 1), (0, 2), (0, 3), (1, 0), (1, 4), (2, 0)].into();
        let keep: BTreeSet<(usize, usize)> = [(0, 1), (1, 0)].into();
        let tried: BTreeSet<(usize, usize)> = [(0, 1)].into();
        assert_eq!(
            last_resort(&cited, &keep, &tried),
            Some([(0, 1), (0, 2), (0, 3), (1, 0), (1, 4)].into())
        );
        // Everything the last resort would keep is what the last retry kept: no draw.
        let tried: BTreeSet<(usize, usize)> = [(0, 1), (0, 2), (0, 3)].into();
        assert_eq!(last_resort(&cited, &[(0, 2)].into(), &tried), None);
    }
}

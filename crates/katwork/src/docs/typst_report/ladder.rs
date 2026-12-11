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
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "only a scripted draw calls it: the real draw's checks run inside Typst"
        )
    )]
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
/// `climb` makes after main's layout failed. The last resort adds one more render of
/// its own; every render is up to four draws (`Ladder::render`), so a report costs at most 24.
pub(super) const MAX_KEEP_RETRIES: usize = 4;

/// The parameters of the last draw whose document `scan` read (`fixed`, `need`, `whole`, the kept
/// rows) and the widths of the columns it drew (`Scan::columns`): what the tied draw (#280)
/// starts from, so that it cannot bring back a row split that the cited-row recovery repaired.
/// `size` is that of the render that drew them, once it has one.
struct TieBase {
    fixed: Vec<usize>,
    need: BTreeMap<usize, Vec<f64>>,
    whole: bool,
    keep: BTreeSet<(usize, usize)>,
    columns: BTreeMap<usize, Vec<f64>>,
    size: Option<(usize, usize)>,
}

/// The ladder's state for one report: what the last draw showed, and what the tied draw starts from.
struct Ladder<'a> {
    drawer: &'a mut dyn Drawer,
    budget: &'a dyn Budget,
    /// What the last draw showed, for the decision to draw again.
    last: Sight,
    base: Option<TieBase>,
}

/// Climbs the ladder for one report: main's layout, then the cited-row recovery (#295), then the
/// tied draw (#280). Until the tied draw ends, the best answer so far is what the budget holds.
pub(super) fn climb(drawer: &mut dyn Drawer, budget: &dyn Budget) -> Result<Rendered, DocError> {
    let mut ladder = Ladder {
        drawer,
        budget,
        last: Sight::default(),
        base: None,
    };
    let main = ladder.baseline();
    ladder.tie_dates(main)
}

impl Ladder<'_> {
    /// One draw. This is the only path of a draw that is not the tied one.
    fn draw(&mut self, request: Request) -> Result<Drawn, DocError> {
        // Before the draw, so that a draw that panics leaves no stale sight.
        self.last = Sight::default();
        let Outcome { result, sight } = self.drawer.draw(&request, self.budget);
        // What the tied draw (#280) starts from: the last draw that has a document to read.
        if !sight.columns.is_empty() {
            self.base = Some(TieBase {
                fixed: request.fixed,
                need: request.need,
                whole: request.whole,
                keep: request.keep,
                columns: sight.columns.clone(),
                size: None,
            });
        }
        self.last = sight;
        result
    }

    /// A table gets the width of its whole figures when it has room. If that layout is refused, the
    /// first draw says which tables to draw once more with the old widths (`Scan::fallback`), and
    /// the rest of the report keeps its widths: at most two draws.
    fn attempt(&mut self, whole: bool, keep: &BTreeSet<(usize, usize)>) -> Result<Drawn, DocError> {
        let first = self.draw(Request {
            whole,
            keep: keep.clone(),
            ..Request::default()
        });
        match first {
            Err(error @ DocError::TooComplex("overflow" | "pages")) => {
                let (fixed, need) = self.last.refit.clone();
                if fixed.is_empty() && need.is_empty() {
                    return Err(error);
                }
                self.draw(Request {
                    fixed,
                    need,
                    whole,
                    keep: keep.clone(),
                    tie: BTreeMap::new(),
                })
            }
            drawn => drawn,
        }
    }

    /// One render of the report in main's layout, or with the table rows of `keep`
    /// (`(group, row)`) whole on their pages.
    fn render(&mut self, keep: &BTreeSet<(usize, usize)>) -> Result<Rendered, DocError> {
        // The word-aware footnote breaks add success where main refused, but they can change where
        // Typst finds its own boundaries and take a footnote line more. When a draw with them is
        // refused for a limit main's breaks can pass (a line over a table rule or the page, the page
        // cap, the output size) and a name would be cut otherwise, main's breaks are the last
        // fallback, so the change only adds successes. At most four draws: two per attempt. The
        // retries of `climb` (a split cited row, `MAX_KEEP_RETRIES` of them and a last
        // resort) each make a render of their own, so a report that needs them costs at most six
        // renders: 24 draws.
        let drawn = match self.attempt(false, keep) {
            Err(DocError::TooComplex(_) | DocError::TooLarge(_)) if self.drawer.names_differ() => {
                self.attempt(true, keep)?
            }
            drawn => drawn?,
        };
        if let Some(base) = self.base.as_mut() {
            base.size = Some(drawn.size);
        }
        let claims = drawn.claims?;
        Ok(Rendered {
            bytes: drawn.bytes,
            claims,
            own_pdf: drawn.own_pdf,
        })
    }

    /// One retry (or the last resort): `render` with `keep` whole. A panic in it ends as
    /// `Internal`, which the caller treats as a failure of the retry (the first error stands unless a
    /// row is implicated), not as the report's own.
    fn retry(&mut self, keep: &BTreeSet<(usize, usize)>) -> Result<Rendered, DocError> {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.render(keep)))
            .unwrap_or(Err(DocError::Internal))
    }

    /// The cited rows the last scan saw with no tag, and (unless `untagged`) those it saw on two
    /// pages, that are not kept yet. A draw that failed before its scan ran saw nothing: that is
    /// no row without tags.
    fn split(
        &self,
        cited: &BTreeSet<(usize, usize)>,
        keep: &BTreeSet<(usize, usize)>,
        untagged: bool,
    ) -> BTreeSet<(usize, usize)> {
        let Some(seen) = &self.last.rows else {
            return BTreeSet::new();
        };
        cited
            .iter()
            .filter(|row| !seen.tagged.contains(row) || (!untagged && seen.split.contains(row)))
            .filter(|row| !keep.contains(row))
            .copied()
            .collect()
    }

    /// What the last draw's failure implicates, beyond the rows in `keep`: for a claim that did not
    /// read back, its own row if a page splits it (a row `keep` already holds whole is no cause any
    /// more); for a failed export, the rows without tags (the writer cannot tag a cited row broken
    /// across a page, and a split row it did tag is not the cause); nothing for any other failure,
    /// which no row explains.
    fn implicated(
        &self,
        cited: &BTreeSet<(usize, usize)>,
        keep: &BTreeSet<(usize, usize)>,
    ) -> BTreeSet<(usize, usize)> {
        match self.last.cause {
            None => BTreeSet::new(),
            Some(Cause::Export) => self.split(cited, keep, true),
            Some(Cause::Claim(row)) => self
                .split(cited, keep, false)
                .into_iter()
                .filter(|r| *r == row)
                .collect(),
        }
    }

    /// The render before the tied draw: main's layout, then the cited-row recovery (#295).
    fn baseline(&mut self) -> Result<Rendered, DocError> {
        // A row Typst breaks across a page, with a cited cell in each column, ends as `Internal` (the
        // writer cannot tag it) or as a claim that does not read back. Main's layout is tried first.
        // The report is drawn again only when that failure can be put down to such a row: a tagging
        // failure of the PDF writer, or a claim of a table row that the scan found split across pages
        // or without tags (the row of the failing claim itself, not any other row). The retry keeps
        // whole those rows, and the rows later failures implicate, a few times at most. Only a render
        // (or the deadline) ends it: whatever else the retries end in, a named limit included, the
        // first failure is the answer.
        let none = BTreeSet::new();
        let first = self.render(&none);
        if !matches!(
            first,
            Err(DocError::Internal | DocError::Malformed("claim_unreadable"))
        ) {
            return first;
        }
        // From here on the first error is what a deadline answers with (the retries come later).
        self.budget.offer(&first);
        let cited = self.drawer.cited_rows();
        // The first retry keeps just that: other rows are added only when a later failure of a retry
        // implicates them (keeping a row whole moves what follows it), up to `MAX_KEEP_RETRIES`
        // retries, then the last resort. A failure no row explains ends it with the first error.
        let mut keep = self.implicated(&cited, &none);
        let mut tried = BTreeSet::new();
        for _ in 0..MAX_KEEP_RETRIES {
            if keep.is_empty() {
                return first;
            }
            tried.clone_from(&keep);
            // The retry is optional: before it, the first error is what a deadline answers with.
            self.budget.offer(&first);
            match self.retry(&keep) {
                Err(DocError::Internal | DocError::Malformed(_)) => {
                    let more = self.implicated(&cited, &keep);
                    if more.is_empty() {
                        return first;
                    }
                    keep.extend(more);
                }
                second => return settle(first, second),
            }
        }
        // The last resort, reached when the retries ran out with the failure still implicating rows:
        // every cited row of the tables that needed a kept row, so that no table the failure did not
        // touch changes. It is skipped when it would repeat the last retry. As for every retry, only a
        // render or a deadline ends it: any other error is the first render's. (`climb` never
        // reaches the `None`: the loop leaves only after a retry that added rows, so `last` is a
        // strict superset of `tried`. It stays as a guard, pinned through the helper.)
        let Some(last) = last_resort(&cited, &keep, &tried) else {
            return first;
        };
        self.budget.offer(&first);
        let second = self.retry(&last);
        settle(first, second)
    }

    /// Dates tied (#280): one more draw with the widths and kept rows of the last draw of the
    /// baseline, kept only where it is no worse than the baseline's (its text lines and its pages),
    /// or where the baseline is a refused layout. The baseline stays the last fallback: a tied error,
    /// timeout or panic gives it back, and a cancel stays a cancel. Until the tied draw ends, the
    /// baseline (its render, or its error) is what a deadline answers with.
    fn tie_dates(&mut self, main: Result<Rendered, DocError>) -> Result<Rendered, DocError> {
        // An error the tied widths can cure is a layout the baseline refused. The others (a deadline,
        // a cancel, a failure the cited-row recovery found no row for) are the baseline's answer, and
        // no extra draw is made for them.
        let tieable = matches!(
            main,
            Ok(_) | Err(DocError::TooComplex(_) | DocError::TooLarge(_))
        );
        let Some(base) = self
            .base
            .take()
            .filter(|_| tieable && self.drawer.offers_tie())
        else {
            return main;
        };
        self.budget.offer(&main);
        let request = Request {
            fixed: base.fixed,
            need: base.need,
            whole: base.whole,
            keep: base.keep,
            tie: base.columns,
        };
        let tied = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let drawn = self.drawer.draw(&request, self.budget).result?;
            let claims = drawn.claims?;
            Ok::<_, DocError>((drawn.bytes, drawn.size, claims, drawn.own_pdf))
        }))
        .ok();
        let (bytes, size, claims, own_pdf) = match tied {
            Some(Err(DocError::Cancelled)) => return Err(DocError::Cancelled),
            Some(Ok(tied)) => tied,
            _ => return main,
        };
        let better = match (&main, base.size) {
            (Ok(_), Some((lines, pages))) => size.0 <= lines && size.1 <= pages,
            (Ok(_), None) => false,
            (Err(_), _) => true,
        };
        if !better {
            return main;
        }
        Ok(Rendered {
            bytes,
            claims,
            own_pdf,
        })
    }
}

/// The result of `climb` once a retry (or the last resort) has ended without growing
/// the kept rows: a render stands, and so does a cancellation (the caller asked to stop). Any
/// other error of the retry, a named limit or the deadline included, is the retry's own doing, so
/// the first render's error is the answer. The pool's deadline and cancel token still act at
/// their next check.
fn settle(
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
    use std::{
        cell::{Cell, RefCell},
        collections::VecDeque,
        rc::Rc,
        sync::{Arc, mpsc},
        time::Duration,
    };

    use tokio::sync::oneshot;
    use tokio_util::sync::CancellationToken;

    use super::*;
    use crate::{
        docs::{DocLimits, clock::ManualClock, pool::DocPool},
        ids::WorkspaceId,
    };

    const M: DocError = DocError::Malformed("claim_unreadable");

    #[derive(Clone, Debug, PartialEq)]
    enum Event {
        Draw {
            keep: BTreeSet<(usize, usize)>,
            tied: bool,
        },
        Offer(Result<Vec<u8>, DocError>),
    }

    type Log = Rc<RefCell<Vec<Event>>>;
    type Step = Box<dyn FnOnce(&Request, &dyn Budget) -> Outcome>;

    /// A draw adapter that answers each draw with the next step of its script.
    struct Scripted {
        steps: VecDeque<Step>,
        cited: BTreeSet<(usize, usize)>,
        names_differ: bool,
        offers_tie: bool,
        log: Log,
    }

    impl Scripted {
        fn new(log: &Log) -> Scripted {
            Scripted {
                steps: VecDeque::new(),
                cited: BTreeSet::new(),
                names_differ: false,
                offers_tie: false,
                log: log.clone(),
            }
        }

        fn step(mut self, step: impl FnOnce(&Request, &dyn Budget) -> Outcome + 'static) -> Self {
            self.steps.push_back(Box::new(step));
            self
        }

        fn cited(mut self, rows: &[(usize, usize)]) -> Self {
            self.cited = rows.iter().copied().collect();
            self
        }

        fn names_differ(mut self) -> Self {
            self.names_differ = true;
            self
        }

        fn offers_tie(mut self) -> Self {
            self.offers_tie = true;
            self
        }
    }

    impl Drawer for Scripted {
        fn draw(&mut self, request: &Request, budget: &dyn Budget) -> Outcome {
            self.log.borrow_mut().push(Event::Draw {
                keep: request.keep.clone(),
                tied: !request.tie.is_empty(),
            });
            let step = self.steps.pop_front().expect("no step left");
            step(request, budget)
        }

        fn cited_rows(&self) -> BTreeSet<(usize, usize)> {
            self.cited.clone()
        }

        fn names_differ(&self) -> bool {
            self.names_differ
        }

        fn offers_tie(&self) -> bool {
            self.offers_tie
        }
    }

    /// A budget that runs out after `left` checks, and logs every offer.
    struct Counted {
        left: Cell<Option<u32>>,
        cancelled: Cell<bool>,
        log: Log,
    }

    impl Budget for Counted {
        fn check(&self) -> Result<(), DocError> {
            if self.cancelled.get() {
                return Err(DocError::Cancelled);
            }
            match self.left.get() {
                Some(0) => Err(DocError::Timeout),
                Some(left) => {
                    self.left.set(Some(left - 1));
                    Ok(())
                }
                None => Ok(()),
            }
        }

        fn offer(&self, best: &Result<Rendered, DocError>) {
            self.log.borrow_mut().push(Event::Offer(
                best.as_ref().map(|r| r.bytes.clone()).map_err(|e| *e),
            ));
        }
    }

    fn drawn(bytes: &[u8], size: (usize, usize), sight: Sight) -> Outcome {
        Outcome {
            result: Ok(Drawn {
                bytes: bytes.to_vec(),
                claims: Ok(vec![]),
                size,
                own_pdf: None,
            }),
            sight,
        }
    }

    fn refused(error: DocError, sight: Sight) -> Outcome {
        Outcome {
            result: Err(error),
            sight,
        }
    }

    /// A draw whose claim in `row` did not read back, with the row split and tagged.
    fn claim_failure(row: (usize, usize)) -> Outcome {
        let mut outcome = drawn(
            b"first",
            (1, 1),
            Sight {
                cause: Some(Cause::Claim(row)),
                rows: Some(Rows {
                    split: [row].into(),
                    tagged: [row].into(),
                }),
                ..Sight::default()
            },
        );
        if let Ok(drawn) = &mut outcome.result {
            drawn.claims = Err(M);
        }
        outcome
    }

    fn columns(group: usize, widths: &[f64]) -> Sight {
        Sight {
            columns: [(group, widths.to_vec())].into(),
            ..Sight::default()
        }
    }

    fn draw(keep: &[(usize, usize)], tied: bool) -> Event {
        Event::Draw {
            keep: keep.iter().copied().collect(),
            tied,
        }
    }

    fn offer(bytes: &[u8]) -> Event {
        Event::Offer(Ok(bytes.to_vec()))
    }

    fn offer_err(error: DocError) -> Event {
        Event::Offer(Err(error))
    }

    /// `climb` over `drawer` with a budget of `left` checks: the bytes or error, and every event.
    fn climbed(
        drawer: Scripted,
        log: &Log,
        left: Option<u32>,
    ) -> (Result<Vec<u8>, DocError>, Vec<Event>) {
        let mut drawer = drawer;
        let budget = Counted {
            left: Cell::new(left),
            cancelled: Cell::new(false),
            log: log.clone(),
        };
        let result = climb(&mut drawer, &budget).map(|rendered| rendered.bytes);
        let events = log.borrow().clone();
        (result, events)
    }

    fn new_log() -> Log {
        Rc::new(RefCell::new(Vec::new()))
    }

    #[test]
    fn a_failure_no_row_explains_is_offered_once_and_returned() {
        let log = new_log();
        let drawer = Scripted::new(&log).step(|_, _| refused(DocError::Internal, Sight::default()));
        let (result, events) = climbed(drawer, &log, None);
        assert_eq!(result, Err(DocError::Internal));
        assert_eq!(events, [draw(&[], false), offer_err(DocError::Internal)]);
    }

    #[test]
    fn the_first_error_is_offered_before_every_retry_draws() {
        let log = new_log();
        let drawer = Scripted::new(&log)
            .cited(&[(0, 0)])
            .step(|_, _| claim_failure((0, 0)))
            .step(|_, _| drawn(b"retry", (5, 1), Sight::default()));
        let (result, events) = climbed(drawer, &log, None);
        assert_eq!(result, Ok(b"retry".to_vec()));
        assert_eq!(
            events,
            [
                draw(&[], false),
                offer_err(M),
                offer_err(M),
                draw(&[(0, 0)], false)
            ]
        );
    }

    #[test]
    fn a_retry_that_runs_out_of_budget_returns_the_first_error() {
        let log = new_log();
        let drawer = Scripted::new(&log)
            .cited(&[(0, 0)])
            .step(|_, budget| match budget.check() {
                Ok(()) => claim_failure((0, 0)),
                Err(e) => refused(e, Sight::default()),
            })
            .step(|_, budget| match budget.check() {
                Ok(()) => drawn(b"retry", (5, 1), Sight::default()),
                Err(e) => refused(e, Sight::default()),
            });
        let (result, events) = climbed(drawer, &log, Some(1));
        assert_eq!(result, Err(M));
        let draws = events
            .iter()
            .filter(|event| matches!(event, Event::Draw { .. }))
            .count();
        assert_eq!(draws, 2, "{events:?}");
    }

    #[test]
    fn a_cancelled_retry_returns_cancelled() {
        let log = new_log();
        let drawer = Scripted::new(&log)
            .cited(&[(0, 0)])
            .step(|_, _| claim_failure((0, 0)))
            .step(|_, _| refused(DocError::Cancelled, Sight::default()));
        let (result, _) = climbed(drawer, &log, None);
        assert_eq!(result, Err(DocError::Cancelled));
    }

    #[test]
    fn a_retry_draw_that_panics_leaves_no_stale_sight() {
        let log = new_log();
        let seen = std::rc::Rc::new(std::cell::RefCell::new(None));
        let drawer = Scripted::new(&log)
            .cited(&[(0, 0), (1, 0)])
            .step(|_, _| claim_failure((0, 0)))
            .step(|_, _| {
                // Its sight implicates the untagged row (1, 0).
                refused(
                    DocError::TooComplex("overflow"),
                    Sight {
                        cause: Some(Cause::Export),
                        rows: Some(Rows {
                            split: BTreeSet::new(),
                            tagged: [(0, 0)].into(),
                        }),
                        refit: (vec![0], BTreeMap::new()),
                        ..Sight::default()
                    },
                )
            })
            .step({
                let seen = seen.clone();
                move |request, _| {
                    // Recorded, not asserted: a panic here would be the ladder's caught one.
                    *seen.borrow_mut() = Some(request.fixed.clone());
                    panic!("a draw that panics")
                }
            });
        let (result, events) = climbed(drawer, &log, None);
        assert_eq!(*seen.borrow(), Some(vec![0]));
        assert_eq!(result, Err(M));
        assert_eq!(
            events,
            [
                draw(&[], false),
                offer_err(M),
                offer_err(M),
                draw(&[(0, 0)], false),
                draw(&[(0, 0)], false)
            ]
        );
    }

    #[test]
    fn the_last_draw_of_a_render_decides_the_retry() {
        let log = new_log();
        let drawer = Scripted::new(&log)
            .cited(&[(0, 0), (0, 1)])
            .step(|_, _| {
                refused(
                    DocError::TooComplex("overflow"),
                    Sight {
                        rows: Some(Rows {
                            split: [(0, 0)].into(),
                            tagged: [(0, 0), (0, 1)].into(),
                        }),
                        refit: (vec![0], BTreeMap::new()),
                        ..Sight::default()
                    },
                )
            })
            .step(|request, _| {
                assert_eq!(request.fixed, [0]);
                refused(
                    DocError::Internal,
                    Sight {
                        cause: Some(Cause::Export),
                        rows: Some(Rows {
                            split: BTreeSet::new(),
                            tagged: [(0, 0)].into(),
                        }),
                        ..Sight::default()
                    },
                )
            })
            .step(|request, _| {
                // The row draw 2 left untagged, not draw 1's split row.
                assert_eq!(request.keep, BTreeSet::from([(0, 1)]));
                drawn(b"ok", (5, 1), Sight::default())
            });
        let (result, _) = climbed(drawer, &log, None);
        assert_eq!(result, Ok(b"ok".to_vec()));
    }

    #[test]
    fn a_draw_that_failed_before_its_scan_implicates_no_row() {
        let log = new_log();
        let drawer = Scripted::new(&log).cited(&[(0, 0)]).step(|_, _| {
            refused(
                DocError::Internal,
                Sight {
                    cause: Some(Cause::Export),
                    rows: None,
                    ..Sight::default()
                },
            )
        });
        let (result, events) = climbed(drawer, &log, None);
        assert_eq!(result, Err(DocError::Internal));
        let draws = events
            .iter()
            .filter(|event| matches!(event, Event::Draw { .. }))
            .count();
        assert_eq!(draws, 1, "{events:?}");
    }

    #[test]
    fn the_word_aware_breaks_are_tried_only_when_names_differ_and_the_draw_was_refused() {
        let wholes = Rc::new(RefCell::new(Vec::new()));
        let record = |wholes: &Rc<RefCell<Vec<bool>>>| {
            let wholes = wholes.clone();
            move |request: &Request| wholes.borrow_mut().push(request.whole)
        };
        // (a) The names differ and the draw was refused for a limit: the word-aware breaks are drawn.
        let log = new_log();
        let (note_1, note_2) = (record(&wholes), record(&wholes));
        let drawer = Scripted::new(&log)
            .names_differ()
            .step(move |request, _| {
                note_1(request);
                refused(DocError::TooLarge("output"), Sight::default())
            })
            .step(move |request, _| {
                note_2(request);
                drawn(b"whole", (5, 1), Sight::default())
            });
        let (result, _) = climbed(drawer, &log, None);
        assert_eq!(result, Ok(b"whole".to_vec()));
        assert_eq!(*wholes.borrow(), [false, true]);
        // (b) The names do not differ: the refusal stands after one draw.
        let log = new_log();
        let drawer = Scripted::new(&log)
            .step(|_, _| refused(DocError::TooLarge("output"), Sight::default()));
        let (result, events) = climbed(drawer, &log, None);
        assert_eq!(result, Err(DocError::TooLarge("output")));
        assert_eq!(events, [draw(&[], false)]);
        // (c) A claim-stage refusal is no draw refusal: one draw, whatever the names.
        let log = new_log();
        let drawer = Scripted::new(&log).names_differ().step(|_, _| {
            let mut outcome = drawn(b"main", (5, 1), Sight::default());
            if let Ok(drawn) = &mut outcome.result {
                drawn.claims = Err(DocError::TooComplex("text"));
            }
            outcome
        });
        let (result, events) = climbed(drawer, &log, None);
        assert_eq!(result, Err(DocError::TooComplex("text")));
        assert_eq!(events, [draw(&[], false)]);
    }

    #[test]
    fn the_tied_draw_starts_from_the_last_draw_with_columns() {
        let log = new_log();
        let drawer = Scripted::new(&log)
            .cited(&[(0, 0)])
            .offers_tie()
            .step(|_, _| {
                let mut outcome = claim_failure((0, 0));
                outcome.sight.columns = [(0, vec![100.0])].into();
                outcome
            })
            .step(|_, _| drawn(b"retry", (10, 1), columns(0, &[90.0])))
            .step(|request, _| {
                assert_eq!(request.tie, BTreeMap::from([(0, vec![90.0])]));
                assert_eq!(request.keep, BTreeSet::from([(0, 0)]));
                drawn(b"tied", (10, 1), Sight::default())
            });
        let (result, events) = climbed(drawer, &log, None);
        assert_eq!(result, Ok(b"tied".to_vec()));
        assert_eq!(
            events,
            [
                draw(&[], false),
                offer_err(M),
                offer_err(M),
                draw(&[(0, 0)], false),
                offer(b"retry"),
                draw(&[(0, 0)], true)
            ]
        );
    }

    #[test]
    fn a_tie_that_adds_lines_or_pages_is_not_used() {
        for tied_size in [(11, 1), (10, 2)] {
            let log = new_log();
            let drawer = Scripted::new(&log)
                .offers_tie()
                .step(|_, _| drawn(b"main", (10, 1), columns(0, &[1.0])))
                .step(move |_, _| drawn(b"tied", tied_size, Sight::default()));
            let (result, _) = climbed(drawer, &log, None);
            assert_eq!(result, Ok(b"main".to_vec()), "{tied_size:?}");
        }
    }

    #[test]
    fn a_cancelled_tie_is_cancelled_and_a_failed_tie_gives_main() {
        let tie = |step: Step| {
            let log = new_log();
            let mut drawer = Scripted::new(&log)
                .offers_tie()
                .step(|_, _| drawn(b"main", (10, 1), columns(0, &[1.0])));
            drawer.steps.push_back(step);
            climbed(drawer, &log, None).0
        };
        assert_eq!(
            tie(Box::new(|_, _| refused(
                DocError::Cancelled,
                Sight::default()
            ))),
            Err(DocError::Cancelled)
        );
        assert_eq!(
            tie(Box::new(|_, _| refused(
                DocError::Internal,
                Sight::default()
            ))),
            Ok(b"main".to_vec())
        );
        assert_eq!(
            tie(Box::new(|_, _| panic!("a tied draw that panics"))),
            Ok(b"main".to_vec())
        );
    }

    #[test]
    fn a_baseline_refused_for_its_layout_takes_any_tie() {
        let log = new_log();
        let drawer = Scripted::new(&log)
            .offers_tie()
            .step(|_, _| {
                refused(
                    DocError::TooComplex("overflow"),
                    Sight {
                        columns: [(0, vec![1.0])].into(),
                        refit: (vec![], BTreeMap::new()),
                        ..Sight::default()
                    },
                )
            })
            .step(|_, _| drawn(b"tied", (99, 9), Sight::default()));
        let (result, _) = climbed(drawer, &log, None);
        assert_eq!(result, Ok(b"tied".to_vec()));
    }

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

    // The pool tests: a scripted draw and the product's budget on a pool whose clock is manual.

    /// The most a pool test waits for anything: it bounds a hang, no assertion depends on it.
    const BOUND: Duration = Duration::from_secs(300);

    fn manual_pool() -> (DocPool, Arc<ManualClock>) {
        let clock = Arc::new(ManualClock::new());
        // An hour ahead of the host's clock: a job whose deadline were read on the host's clock
        // would not reach it inside any bound of these tests.
        clock.advance(Duration::from_secs(3600));
        let limits = DocLimits {
            call_timeout: Duration::from_secs(60),
            ..DocLimits::default()
        };
        (
            DocPool::with_clock(1, limits, clock.clone()).unwrap(),
            clock,
        )
    }

    /// Holds the draw: says so on `held`, waits until the controller has seen the pool's answer
    /// and releases it (or is gone), then returns once the budget runs out. Until then the job
    /// cannot end by itself, so the answer the controller sees is the pool's, not the job's.
    fn hold(
        held: oneshot::Sender<()>,
        release: &mpsc::Receiver<()>,
        budget: &dyn Budget,
    ) -> Outcome {
        let _ = held.send(());
        let _ = release.recv();
        loop {
            if let Err(error) = budget.check() {
                return refused(error, Sight::default());
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// `Scoped`, holding at its first offer (after the job's first answer, before its retry).
    struct HoldOnFirstOffer {
        held: Cell<Option<oneshot::Sender<()>>>,
        release: mpsc::Receiver<()>,
    }

    impl Budget for HoldOnFirstOffer {
        fn check(&self) -> Result<(), DocError> {
            Scoped.check()
        }

        fn offer(&self, best: &Result<Rendered, DocError>) {
            Scoped.offer(best);
            if let Some(held) = self.held.take() {
                let _ = hold(held, &self.release, &Scoped);
            }
        }
    }

    enum Hold {
        /// The retry's draw holds.
        Retry,
        /// The first offer holds, and the retry then fails.
        FirstOffer,
        /// The tied draw holds, after a main render.
        Tie,
    }

    /// The job: `climb` over a scripted draw, with the product's budget.
    fn scripted_job(
        hold_at: Hold,
        held: oneshot::Sender<()>,
        release: mpsc::Receiver<()>,
    ) -> impl FnOnce(&DocLimits) -> Result<Rendered, DocError> + Send + 'static {
        move |_| {
            let log = new_log();
            let drawer = Scripted::new(&log).cited(&[(0, 0)]);
            match hold_at {
                Hold::Retry => {
                    let mut drawer = drawer
                        .step(|_, _| claim_failure((0, 0)))
                        .step(move |_, budget| hold(held, &release, budget));
                    climb(&mut drawer, &Scoped)
                }
                Hold::FirstOffer => {
                    let mut drawer = drawer
                        .step(|_, _| claim_failure((0, 0)))
                        .step(|_, _| refused(DocError::Timeout, Sight::default()));
                    let budget = HoldOnFirstOffer {
                        held: Cell::new(Some(held)),
                        release,
                    };
                    climb(&mut drawer, &budget)
                }
                Hold::Tie => {
                    let mut drawer = drawer
                        .offers_tie()
                        .step(|_, _| drawn(b"main", (10, 1), columns(0, &[1.0])))
                        .step(move |_, budget| hold(held, &release, budget));
                    climb(&mut drawer, &Scoped)
                }
            }
        }
    }

    /// Runs `hold_at` on `pool`, waits until it is held, runs `act`, and returns the call's result.
    async fn held_call(
        pool: &DocPool,
        cancel: &CancellationToken,
        hold_at: Hold,
        act: impl FnOnce(),
    ) -> Result<Rendered, DocError> {
        let (held_tx, mut held_rx) = oneshot::channel::<()>();
        let (release, release_rx) = mpsc::channel::<()>();
        let call = pool.run(
            WorkspaceId::new(),
            cancel,
            None,
            scripted_job(hold_at, held_tx, release_rx),
        );
        let mut call = std::pin::pin!(call);
        // The bound fails the test on a hang; it is no deadline anything asserts on.
        tokio::select! {
            biased;
            Ok(()) = &mut held_rx => {}
            result = &mut call => panic!("the call ended before it was held: {result:?}"),
            () = tokio::time::sleep(BOUND) => panic!("the draw was never held"),
        }
        act();
        let result = tokio::time::timeout(BOUND, call.as_mut())
            .await
            .expect("the call did not return");
        // The pool has answered while the job was still held: now the job may go on, and stops at
        // its next check.
        drop(release);
        result
    }

    #[tokio::test]
    async fn a_pooled_deadline_during_a_held_retry_returns_the_offered_first_error() {
        let (pool, clock) = manual_pool();
        let cancel = CancellationToken::new();
        let result = held_call(&pool, &cancel, Hold::Retry, || {
            clock.advance(Duration::from_secs(61))
        })
        .await;
        assert_eq!(result.map(|r| r.bytes), Err(M));
    }

    #[tokio::test]
    async fn the_pool_returns_the_first_error_when_its_deadline_fires_before_the_retry_is_prepared()
    {
        let (pool, clock) = manual_pool();
        let cancel = CancellationToken::new();
        let result = held_call(&pool, &cancel, Hold::FirstOffer, || {
            clock.advance(Duration::from_secs(61))
        })
        .await;
        assert_eq!(result.map(|r| r.bytes), Err(M));
    }

    #[tokio::test]
    async fn a_caller_cancel_during_a_pooled_retry_returns_cancelled() {
        let (pool, _clock) = manual_pool();
        let cancel = CancellationToken::new();
        let result = held_call(&pool, &cancel, Hold::Retry, || cancel.cancel()).await;
        assert_eq!(result.map(|r| r.bytes), Err(DocError::Cancelled));
    }

    #[tokio::test]
    async fn the_worker_is_free_after_the_pool_returns_the_offered_first_error() {
        let (pool, clock) = manual_pool();
        let cancel = CancellationToken::new();
        let result = held_call(&pool, &cancel, Hold::Retry, || {
            clock.advance(Duration::from_secs(61))
        })
        .await;
        assert_eq!(result.map(|r| r.bytes), Err(M));
        // The held job stops at its next check, and the next job gets the only worker.
        let next = tokio::time::timeout(
            BOUND,
            pool.run(WorkspaceId::new(), &CancellationToken::new(), None, |_| {
                Ok(7_u8)
            }),
        )
        .await
        .expect("the worker is still held");
        assert_eq!(next, Ok(7));
    }

    #[tokio::test]
    async fn a_finished_baseline_is_returned_when_the_tied_draw_outlasts_the_pool_deadline() {
        let (pool, clock) = manual_pool();
        let cancel = CancellationToken::new();
        let result = held_call(&pool, &cancel, Hold::Tie, || {
            clock.advance(Duration::from_secs(61))
        })
        .await;
        assert_eq!(result.map(|r| r.bytes), Ok(b"main".to_vec()));
    }

    #[tokio::test]
    async fn an_explicit_cancel_during_the_tied_draw_is_cancelled() {
        let (pool, _clock) = manual_pool();
        let cancel = CancellationToken::new();
        let result = held_call(&pool, &cancel, Hold::Tie, || cancel.cancel()).await;
        assert_eq!(result.map(|r| r.bytes), Err(DocError::Cancelled));
    }
}

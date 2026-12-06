//! The figure scan every document writer runs before it renders, and the value that proves it
//! ran. Trust core.
use std::sync::Arc;

use super::{ToolCtx, ToolDeps, ToolError, from_doc};
use crate::docs::content::{
    ScanStop, UncitedFigure, WrittenContent, claim_specs, uncited_claims_within,
};

/// Content with its uncited figures, counted under `DocLimits::max_claims` together with its
/// claims. Only `scan_uncited` builds one, so a writer cannot hand `commit_document` figures it
/// did not scan or skip the cap.
pub struct Scanned {
    content: Arc<WrittenContent>,
    uncited: Vec<UncitedFigure>,
}

impl Scanned {
    pub fn content(&self) -> &Arc<WrittenContent> {
        &self.content
    }

    /// `too_many_claims` unless the claims and the figures together fit `max_claims`:
    /// `commit_document` asks again, so it never relies on the scan having refused.
    pub(super) fn check_cap(&self, max_claims: usize) -> Result<(), ToolError> {
        if claim_specs(&self.content).len() + self.uncited.len() > max_claims {
            return Err(ToolError::InvalidArgs("too_many_claims".into()));
        }
        Ok(())
    }

    /// A `Scanned` without the scan, for the test of `check_cap`.
    #[cfg(test)]
    fn unchecked(content: Arc<WrittenContent>, uncited: Vec<UncitedFigure>) -> Self {
        Self { content, uncited }
    }

    pub(super) fn into_parts(self) -> (Arc<WrittenContent>, Vec<UncitedFigure>) {
        (self.content, self.uncited)
    }
}

/// The figure scan of `content` and the claim cap, before anything renders. It counts the
/// claims first, then scans block by block in the pool and refuses (`too_many_claims`) as soon
/// as claims and figures pass `max_claims`, so a document past the cap costs a fraction of its
/// full scan, and polls the deadline between blocks. The stop is per block: one huge paragraph
/// is scanned whole before the first check, and the pool's call timeout bounds it. Cost is
/// linear in the text, about 35 microseconds a figure in a debug build.
pub async fn scan_uncited(
    ctx: &ToolCtx,
    deps: &ToolDeps,
    content: Arc<WrittenContent>,
) -> Result<Scanned, ToolError> {
    let too_many = || ToolError::InvalidArgs("too_many_claims".into());
    let budget = deps
        .docs
        .limits()
        .max_claims
        .checked_sub(claim_specs(&content).len())
        .ok_or_else(too_many)?;
    let scan = content.clone();
    let scanned = deps
        .docs
        .run(
            ctx.tenant.workspace_id(),
            &ctx.cancel,
            Some(ctx.deadline),
            move |_| Ok(uncited_claims_within(&scan, budget)),
        )
        .await
        .map_err(from_doc)?;
    match scanned {
        Ok(uncited) => Ok(Scanned { content, uncited }),
        Err(ScanStop::Cap) => Err(too_many()),
        Err(ScanStop::TooLong) => Err(ToolError::Coded("text_too_long")),
        Err(ScanStop::Doc(error)) => Err(from_doc(error)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::docs::content::{ContentBlock, DocContent, Inline, uncited_claims};

    /// A `Scanned` of three figures, as no `scan_uncited` under a cap of two would build it.
    fn three_figures() -> Scanned {
        let content = WrittenContent::Doc(DocContent {
            title: None,
            blocks: vec![ContentBlock::Paragraph {
                text: vec![Inline::Text("1 2 3".into())],
            }],
        });
        let uncited = uncited_claims(&content).unwrap();
        assert_eq!(uncited.len(), 3);
        Scanned::unchecked(Arc::new(content), uncited)
    }

    #[test]
    fn the_commit_recheck_refuses_a_scan_over_the_cap() {
        let scanned = three_figures();
        assert!(scanned.check_cap(3).is_ok());
        assert!(matches!(
            scanned.check_cap(2),
            Err(ToolError::InvalidArgs(detail)) if detail == "too_many_claims"
        ));
    }
}

//! Whether a claim reproduces the words a source's bound spans need (the comparison layer's side
//! of the binding: `scan` exposes the spans, this module matches them to a claim).
use katwork_thai::Ctx;

use super::number::ClaimSide;
use super::scan::{Scan, Sides};

/// Whether the claim fails to reproduce what the source's words around a figure need. A claim
/// that holds a weak separator reads a side across it only as the source has the words: its
/// words before the figure end the source's label, its words after start the source's text
/// after it. A joint label or post is met only by reproducing it whole. Returns (crossed, joint).
pub(super) fn unreproduced(
    scan: &Scan,
    claim: &ClaimSide,
    sides: &Sides,
    ctx: &Ctx,
) -> (bool, bool) {
    let keys = scan.side_keys(sides, ctx);
    let crossed = claim.through.label()
        && keys
            .label
            .is_some_and(|label| !label.ends_with(&claim.before_key))
        || claim.through.post()
            && keys
                .post
                .is_some_and(|post| !post.starts_with(&claim.after_key));
    let joint = !claim.before.is_empty()
        && keys
            .joint_label
            .is_some_and(|joint| !claim.before_key.ends_with(&joint))
        || !claim.after.is_empty()
            && keys
                .joint_post
                .is_some_and(|joint| !claim.after_key.starts_with(&joint));
    (crossed, joint)
}

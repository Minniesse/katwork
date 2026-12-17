//! Claims that must never pass (review of PR #361, round 1): each is held or contradicted, and
//! no figure check is `Supported`. Controls beside them still pass.
use super::harness::{claim, derived, in_block, number, q};
use katwork::evidence::claim::{ClaimKind, DeriveOp};
use katwork::evidence::scan_ctx;
use katwork::evidence::verify::{
    CheckMethod, CheckVerdict, ClaimInput, ClaimStatus, check_claim, roll_up,
};

/// Why the claim passes wrongly (`Passed`, or a `Supported` figure check), if it does.
pub(super) fn wrong_pass(c: &ClaimInput) -> Option<String> {
    let all = check_claim(c, &scan_ctx());
    let (status, code) = roll_up(c.cited, &all);
    let supported = all.iter().any(|o| {
        o.verdict == CheckVerdict::Supported
            && matches!(
                o.method,
                CheckMethod::Number
                    | CheckMethod::Date
                    | CheckMethod::Cell
                    | CheckMethod::Arithmetic
            )
    });
    (status == ClaimStatus::Passed || supported).then(|| {
        format!(
            "{status:?} {code} {:?}",
            all.iter()
                .map(|o| format!("{:?}/{:?}/{}", o.method, o.verdict, o.code))
                .collect::<Vec<_>>()
        )
    })
}

/// The claim is neither passed nor has a `Supported` figure check.
pub(super) fn never_passes(id: &str, c: &ClaimInput) {
    if let Some(why) = wrong_pass(c) {
        panic!("{id}: {why}");
    }
}

pub(super) fn passes(id: &str, c: ClaimInput) {
    let all = check_claim(&c, &scan_ctx());
    assert_eq!(
        roll_up(c.cited, &all),
        (ClaimStatus::Passed, "checked"),
        "{id}"
    );
}

#[test]
fn accounting_sign_retry_keeps_the_post_word_check() {
    never_passes(
        "loss in Europe against outside Europe",
        &number(
            "net loss 1,250 baht in Europe",
            "net profit (loss) (1,250) baht outside Europe",
        ),
    );
    passes(
        "control: the same line without the post words",
        number("net loss 1,250 baht", "net profit (loss) (1,250) baht"),
    );
}

#[test]
fn a_narrow_quote_keeps_the_blocks_date_reading() {
    let block = "Meeting 2024-05-08 or 2024-05-10";
    // The quote leaves out the alternative date: the block's reading still decides.
    never_passes(
        "narrow quote of one alternative date",
        &claim(
            ClaimKind::Date,
            "Meeting 2024-05-08",
            vec![in_block("Meeting 2024-05-08", block)],
        ),
    );
    never_passes(
        "narrow quote of the other alternative",
        &claim(
            ClaimKind::Date,
            "Meeting 2024-05-10",
            vec![in_block("2024-05-10", block)],
        ),
    );
    // A block with one date passes through a narrow quote.
    passes(
        "control: a narrow quote of a block with one date",
        claim(
            ClaimKind::Date,
            "Meeting 2024-05-08",
            vec![in_block(
                "Meeting 2024-05-08",
                "Meeting 2024-05-08 in Paris",
            )],
        ),
    );
}

#[test]
fn a_points_suffix_is_a_whole_word() {
    let total = |a: &str, b: &str, text: &str| derived(text, DeriveOp::Sum, vec![q(a), q(b)]);
    for word in ["pointsman", "ppm", "ptsx", "bpm", "pointless"] {
        let src = format!("margin 5 {word}");
        never_passes(&src, &total(&src, &src, "margin total 10 points"));
        never_passes(&src, &number("margin 5 points", &src));
    }
    passes(
        "control: complete suffixes",
        total("margin 5 points", "margin 5 pts", "margin total 10 points"),
    );
}

#[test]
fn a_reporting_phrase_does_not_hide_a_conflicting_reading() {
    never_passes(
        "as reported against as announced",
        &number(
            "revenue 1250",
            "revenue 1250 as reported; revenue 1300 as announced",
        ),
    );
    never_passes(
        "restated against reported",
        &number(
            "revenue 1250",
            "revenue 1250 as restated; revenue 1300 as originally reported",
        ),
    );
    // Held since round 6: `reported` is a word nobody reads. A claim that states it passes.
    never_passes(
        "a reporting phrase alone",
        &number("revenue 1250", "revenue 1250 as reported"),
    );
    passes(
        "control: a reporting phrase the claim states",
        number("revenue 1250 as reported", "revenue 1250 as reported"),
    );
    // Another entity or period is another fact: the figure still passes.
    passes(
        "control: another period",
        number(
            "revenue 1250 in 2023",
            "revenue 1250 in 2023; revenue 1300 in 2024",
        ),
    );
}

#[test]
fn the_conflict_scan_is_not_spent_on_other_facts() {
    // A conflicting reading of the same fact after many figures of other facts still holds.
    for others in [10, 63, 64, 65, 200] {
        let mut quote = String::from("revenue 1250; ");
        for i in 0..others {
            quote.push_str(&format!("cost {}; ", 2 + i));
        }
        quote.push_str("revenue 1300");
        never_passes(
            &format!("{others} other figures"),
            &number("revenue 1250", &quote),
        );
    }
}

#[test]
fn a_fact_key_does_not_depend_on_a_list_of_reporting_words() {
    for post in [
        "as first reported",
        "as per the filing",
        "according to management",
        "unaudited",
    ] {
        let source = format!("revenue 1250 {post}; revenue 1300 as announced");
        never_passes(post, &number("revenue 1250", &source));
    }
}

#[test]
fn an_ambiguous_reading_of_the_same_fact_is_unresolved() {
    never_passes(
        "bracketed other reading",
        &number("revenue 1250", "revenue 1250; revenue (1300)"),
    );
}

#[test]
fn a_thai_points_word_ends_at_a_boundary() {
    let src = "margin 5 จุดหมาย";
    never_passes(
        "จุดหมาย",
        &derived("margin total 10 จุด", DeriveOp::Sum, vec![q(src), q(src)]),
    );
    passes(
        "control",
        derived(
            "margin total 10 จุด",
            DeriveOp::Sum,
            vec![q("margin 5 จุด"), q("margin 5 จุด")],
        ),
    );
}

#[test]
fn an_unlisted_direction_word_never_passes_a_wrong_change() {
    // `falls` and the like are no listed direction word; the claim's word is then a subject word
    // the operands do not hold, so the claim is held (pinned: a rise called a fall never passes).
    for word in [
        "falls",
        "dropped",
        "drops",
        "declined",
        "down",
        "reduced",
        "ลดลง",
    ] {
        let text = format!("sales {word} 50%");
        never_passes(
            word,
            &derived(
                &text,
                DeriveOp::PercentChange,
                vec![q("sales 20"), q("sales 30")],
            ),
        );
    }
}

#[test]
fn a_thai_points_word_joined_to_a_percent_word_is_points() {
    for word in ["จุดเปอร์เซ็นต์", "จุดร้อยละ"] {
        let src = format!("margin 5 {word}");
        never_passes(
            word,
            &derived("margin total 10", DeriveOp::Sum, vec![q(&src), q(&src)]),
        );
    }
}

#[test]
fn a_reporting_word_before_the_figure_does_not_hide_a_conflict() {
    never_passes(
        "label-side reporting words",
        &number(
            "revenue 1250",
            "revenue as reported 1,250; revenue as announced 1,300",
        ),
    );
}

#[test]
fn a_joined_other_reading_of_the_same_fact_is_unresolved() {
    never_passes(
        "a series of other readings",
        &number("revenue 1250", "revenue 1,250; revenue 1,300 or 1,400"),
    );
}

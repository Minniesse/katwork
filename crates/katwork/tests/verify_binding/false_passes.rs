//! Claims that must never pass (review of PR #361, round 1): each is held or contradicted, and
//! no figure check is `Supported`. Controls beside them still pass.
use super::harness::number;
use katwork::evidence::scan_ctx;
use katwork::evidence::verify::{
    CheckMethod, CheckVerdict, ClaimInput, ClaimStatus, check_claim, roll_up,
};

/// The claim is neither passed nor has a `Supported` figure check.
fn never_passes(id: &str, c: &ClaimInput) {
    let all = check_claim(c, &scan_ctx());
    let (status, code) = roll_up(c.cited, &all);
    let supported = all.iter().any(|o| {
        o.verdict == CheckVerdict::Supported
            && matches!(
                o.method,
                CheckMethod::Number | CheckMethod::Date | CheckMethod::Cell | CheckMethod::Arithmetic
            )
    });
    assert!(
        status != ClaimStatus::Passed && !supported,
        "{id}: {status:?} {code} {:?}",
        all.iter()
            .map(|o| format!("{:?}/{:?}/{}", o.method, o.verdict, o.code))
            .collect::<Vec<_>>()
    );
}

fn passes(id: &str, c: ClaimInput) {
    let all = check_claim(&c, &scan_ctx());
    assert_eq!(roll_up(c.cited, &all), (ClaimStatus::Passed, "checked"), "{id}");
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

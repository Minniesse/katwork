//! The cost of verifying one claim with many long refs. Ignored by default: run in release with
//! `cargo test --release -p katwork --test verify_cost -- --ignored --nocapture`; it prints the
//! time taken and asserts only on what the checks return, never on time.
use katwork::evidence::claim::{ClaimKind, Derive, DeriveOp};
use katwork::evidence::scan_ctx;
use katwork::evidence::verify::{
    ClaimInput, RefQuality, ResolvedRef, check_claim, check_qualifiers, check_quote, check_resolve,
};

const REFS: usize = 255;

/// A block of about 200,000 code points whose first 19 are the quote.
fn long_ref() -> ResolvedRef {
    let line = "รายได้ 1,250 ล้านบาท ";
    let block = line.repeat(200_000 / line.chars().count());
    ResolvedRef::Ok {
        exact: "รายได้ 1,250 ล้านบาท".into(),
        block_text: block,
        quote_start: 0,
        quote_end: 19,
        unit_context: None,
        cell: None,
        sheet: None,
        quality: RefQuality::Full,
    }
}

/// The same block quoted whole.
fn whole_ref() -> ResolvedRef {
    let ResolvedRef::Ok { block_text, .. } = long_ref() else {
        unreachable!()
    };
    let len = block_text.chars().count() as u32;
    ResolvedRef::Ok {
        exact: block_text.clone(),
        block_text,
        quote_start: 0,
        quote_end: len,
        unit_context: None,
        cell: None,
        sheet: None,
        quality: RefQuality::Full,
    }
}

/// Task 10's checks alone, for the share of the time they take.
fn task_10(label: &str, claim: &ClaimInput) {
    let ctx = scan_ctx();
    let start = std::time::Instant::now();
    let mut checks = check_resolve(&claim.refs);
    checks.extend(check_quote(claim, &ctx));
    checks.extend(check_qualifiers(claim));
    eprintln!(
        "{label} (Task 10's checks only): {} checks, {:.1} s",
        checks.len(),
        start.elapsed().as_secs_f64()
    );
}

fn timed(label: &str, claim: &ClaimInput) {
    let start = std::time::Instant::now();
    let checks = check_claim(claim, &scan_ctx());
    eprintln!(
        "{label}: {} refs, {} checks, {:.1} s",
        claim.refs.len(),
        checks.len(),
        start.elapsed().as_secs_f64()
    );
    assert!(!checks.is_empty());
}

#[test]
#[ignore = "a measurement, run by hand in release"]
fn many_long_refs() {
    let refs: Vec<ResolvedRef> = (0..REFS).map(|_| long_ref()).collect();
    let plain = ClaimInput {
        kind: ClaimKind::Number,
        text: "รายได้ 1,250 ล้านบาท".into(),
        cited: true,
        derive: None,
        refs: refs.clone(),
    };
    timed("plain", &plain);
    task_10("plain", &plain);
    let derived = ClaimInput {
        text: "รายได้รวม 318,750 ล้านบาท".into(),
        derive: Some(Derive {
            op: DeriveOp::Sum,
            args: (0..REFS as u8).collect(),
        }),
        ..plain
    };
    timed("derived", &derived);
    let whole = ClaimInput {
        text: "รายได้ 1,250 ล้านบาท".into(),
        derive: None,
        refs: (0..REFS).map(|_| whole_ref()).collect(),
        ..derived
    };
    timed("whole-block quotes", &whole);
    task_10("whole-block quotes", &whole);
}

/// One ref whose quote repeats `x 1; ` up to `code_points`: every figure equals the claim's and
/// no figure's part holds its subject word.
fn equal_figures(code_points: usize) {
    let quote = "x 1; ".repeat(code_points / 5);
    let len = quote.chars().count() as u32;
    let claim = ClaimInput {
        kind: ClaimKind::Number,
        text: "cost 1".into(),
        cited: true,
        derive: None,
        refs: vec![ResolvedRef::Ok {
            exact: quote.clone(),
            block_text: quote,
            quote_start: 0,
            quote_end: len,
            unit_context: None,
            cell: None,
            sheet: None,
            quality: RefQuality::Full,
        }],
    };
    timed(&format!("equal figures, {code_points} code points"), &claim);
}

#[test]
#[ignore = "a measurement, run by hand in release"]
fn equal_figures_20k() {
    equal_figures(20_000);
}

#[test]
#[ignore = "a measurement, run by hand in release"]
fn equal_figures_200k() {
    equal_figures(200_000);
}

/// A loss claim against a quote under a "profit (loss)" label whose every figure has the
/// claim's size, with no separators.
#[test]
#[ignore = "a measurement, run by hand in release"]
fn loss_figures_200k() {
    let quote = format!("profit (loss) {}", "x 1 ".repeat(200_000 / 4 - 4));
    let len = quote.chars().count() as u32;
    let claim = ClaimInput {
        kind: ClaimKind::Number,
        text: "loss 1".into(),
        cited: true,
        derive: None,
        refs: vec![ResolvedRef::Ok {
            exact: quote.clone(),
            block_text: quote,
            quote_start: 0,
            quote_end: len,
            unit_context: None,
            cell: None,
            sheet: None,
            quality: RefQuality::Full,
        }],
    };
    timed("loss figures, 200000 code points", &claim);
}

/// One ref quoting `pattern` repeated whole up to `code_points`, against `cost 1`: every figure
/// equals the claim's and a joiner chains them all into one part.
fn joined_figures(label: &str, pattern: &str, code_points: usize) {
    let quote = pattern.repeat(code_points / pattern.chars().count());
    let len = quote.chars().count() as u32;
    let claim = ClaimInput {
        kind: ClaimKind::Number,
        text: "cost 1".into(),
        cited: true,
        derive: None,
        refs: vec![ResolvedRef::Ok {
            exact: quote.clone(),
            block_text: quote,
            quote_start: 0,
            quote_end: len,
            unit_context: None,
            cell: None,
            sheet: None,
            quality: RefQuality::Full,
        }],
    };
    timed(&format!("{label}, {code_points} code points"), &claim);
}

#[test]
#[ignore = "a measurement, run by hand in release"]
fn joined_figures_200k() {
    joined_figures("x 1 x 1 ...", "x 1 ", 200_000);
    joined_figures("1 to 1 to ...", "1 to ", 200_000);
    joined_figures("1 or 1 or ...", "1 or ", 200_000);
    joined_figures("1 x 1, 1 x 1, ...", "1 x 1, ", 200_000);
}

/// The work-budget shapes of `evidence::verify::bind::tests::work_is_linear` at 200,000 code
/// points; timings are printed, never asserted.
#[test]
#[ignore = "a measurement, run by hand in release"]
fn linear_shapes_200k() {
    let shapes = [
        ("P01", "margin 2.5 pp.", ClaimKind::Number, "margin 2.5 pp"),
        (
            "P02",
            "rate at least 2.5%.",
            ClaimKind::Number,
            "rate at least 2.5%",
        ),
        ("P03a", "x 1 and", ClaimKind::Number, "x 1"),
        ("P03b", "profit or loss x 1", ClaimKind::Number, "loss 1"),
        ("P07", "2 or", ClaimKind::Number, "cost 1"),
    ];
    for (label, unit, kind, text) in shapes {
        let series = vec![unit; 200_000 / (unit.chars().count() + 1)].join(" ");
        // P07: a standalone match first, then one long group of alternatives.
        let block = if label == "P07" {
            format!("cost 1; cost {series}")
        } else {
            series
        };
        let len = block.chars().count() as u32;
        let r = ResolvedRef::Ok {
            exact: block.clone(),
            block_text: block,
            quote_start: 0,
            quote_end: len,
            unit_context: None,
            cell: None,
            sheet: None,
            quality: RefQuality::Full,
        };
        let claim = ClaimInput {
            kind,
            text: text.into(),
            cited: true,
            derive: None,
            refs: vec![r],
        };
        timed(label, &claim);
    }
}

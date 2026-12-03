//! PLANTED timing-sensitive tests, to prove the CI checks go red. Removed in the next commit.
use std::{
    hint::black_box,
    time::{Duration, Instant},
};

fn work() -> u64 {
    let mut x = 0u64;
    for i in 0..4_000_000u64 {
        x = x.wrapping_add(black_box(i));
    }
    x
}

#[test]
fn planted_finishes_within_50ms_0() {
    let started = Instant::now();
    black_box(work());
    assert!(
        started.elapsed() < Duration::from_millis(50),
        "took {:?}",
        started.elapsed()
    );
}

#[test]
fn planted_finishes_within_50ms_1() {
    let started = Instant::now();
    black_box(work());
    assert!(
        started.elapsed() < Duration::from_millis(50),
        "took {:?}",
        started.elapsed()
    );
}

#[test]
fn planted_finishes_within_50ms_2() {
    let started = Instant::now();
    black_box(work());
    assert!(
        started.elapsed() < Duration::from_millis(50),
        "took {:?}",
        started.elapsed()
    );
}

#[test]
fn planted_finishes_within_50ms_3() {
    let started = Instant::now();
    black_box(work());
    assert!(
        started.elapsed() < Duration::from_millis(50),
        "took {:?}",
        started.elapsed()
    );
}

#[test]
fn planted_finishes_within_50ms_4() {
    let started = Instant::now();
    black_box(work());
    assert!(
        started.elapsed() < Duration::from_millis(50),
        "took {:?}",
        started.elapsed()
    );
}

#[test]
fn planted_finishes_within_50ms_5() {
    let started = Instant::now();
    black_box(work());
    assert!(
        started.elapsed() < Duration::from_millis(50),
        "took {:?}",
        started.elapsed()
    );
}

#[test]
fn planted_finishes_within_50ms_6() {
    let started = Instant::now();
    black_box(work());
    assert!(
        started.elapsed() < Duration::from_millis(50),
        "took {:?}",
        started.elapsed()
    );
}

#[test]
fn planted_finishes_within_50ms_7() {
    let started = Instant::now();
    black_box(work());
    assert!(
        started.elapsed() < Duration::from_millis(50),
        "took {:?}",
        started.elapsed()
    );
}

#[test]
fn planted_finishes_within_50ms_8() {
    let started = Instant::now();
    black_box(work());
    assert!(
        started.elapsed() < Duration::from_millis(50),
        "took {:?}",
        started.elapsed()
    );
}

#[test]
fn planted_finishes_within_50ms_9() {
    let started = Instant::now();
    black_box(work());
    assert!(
        started.elapsed() < Duration::from_millis(50),
        "took {:?}",
        started.elapsed()
    );
}

#[test]
fn planted_finishes_within_50ms_10() {
    let started = Instant::now();
    black_box(work());
    assert!(
        started.elapsed() < Duration::from_millis(50),
        "took {:?}",
        started.elapsed()
    );
}

#[test]
fn planted_finishes_within_50ms_11() {
    let started = Instant::now();
    black_box(work());
    assert!(
        started.elapsed() < Duration::from_millis(50),
        "took {:?}",
        started.elapsed()
    );
}

#[test]
fn planted_finishes_within_50ms_12() {
    let started = Instant::now();
    black_box(work());
    assert!(
        started.elapsed() < Duration::from_millis(50),
        "took {:?}",
        started.elapsed()
    );
}

#[test]
fn planted_finishes_within_50ms_13() {
    let started = Instant::now();
    black_box(work());
    assert!(
        started.elapsed() < Duration::from_millis(50),
        "took {:?}",
        started.elapsed()
    );
}

#[test]
fn planted_finishes_within_50ms_14() {
    let started = Instant::now();
    black_box(work());
    assert!(
        started.elapsed() < Duration::from_millis(50),
        "took {:?}",
        started.elapsed()
    );
}

#[test]
fn planted_finishes_within_50ms_15() {
    let started = Instant::now();
    black_box(work());
    assert!(
        started.elapsed() < Duration::from_millis(50),
        "took {:?}",
        started.elapsed()
    );
}

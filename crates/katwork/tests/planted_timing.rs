// TEMPORARY: proves the load job still catches a CPU-bound timing test. Removed in the next commit.
#[test]
fn planted_cpu_bound_finishes_within_50ms() {
    let started = std::time::Instant::now();
    let mut x = 0u64;
    for i in 0..4_000_000u64 {
        x = std::hint::black_box(x.wrapping_add(i));
    }
    assert!(x > 0);
    assert!(started.elapsed() < std::time::Duration::from_millis(50), "took {:?}", started.elapsed());
}

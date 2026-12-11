//! The scan for Thai month-name date ranges in a table cell takes memory linear in the cell, also
//! when the date sits inside thousands of nested brackets (#280). The scan is private: this
//! drives it through `render_pdf_report`, the entry a report uses, and compares the peak heap of
//! a deeply nested cell with a control cell of the same length whose layout costs the same.
use katwork::docs::{
    DocLimits,
    content::DocContent,
    heap::{self, ReadHeap},
    typst_report::render_pdf_report,
};
use serde_json::json;

#[global_allocator]
static ALLOCATOR: ReadHeap = ReadHeap;

fn peak(text: &str) -> u64 {
    let content: DocContent = serde_json::from_value(json!({"blocks": [
        {"type": "table", "header": [], "rows": [[[text], ["x"]]]}
    ]}))
    .unwrap();
    let (rendered, peak) =
        heap::measure(|| render_pdf_report(&content, &[], &DocLimits::default()));
    let _ = rendered;
    peak
}

#[test]
fn a_deeply_nested_date_cell_costs_no_more_memory_than_a_flat_one() {
    assert!(heap::installed());
    let date = "1 ม.ค. 2569\u{2013}31 ธ.ค. 2569";
    let n = 4_096;
    let nested = format!("{} {date} {}", "(".repeat(n), ")".repeat(n));
    // The same length, with no bracket for the scan to pair.
    let flat = format!("{} {date} {}", "a".repeat(n), "a".repeat(n));
    let (nested, flat) = (peak(&nested), peak(&flat));
    println!("nested {nested} flat {flat}");
    assert!(
        nested < flat + (8 << 20),
        "nested {nested} bytes, flat {flat}"
    );
}

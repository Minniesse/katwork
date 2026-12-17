//! The reviewers' probe gate for claim binding (issue #171). The manifest holds the 407 probes of
//! the round-7 review, each with an explicit id and tag (`F` must never pass, `U` unclear, `T`
//! true). `data/verify_probes_2ae830c.txt` is the frozen output of the baseline verifier. The
//! verifier and the scanner are unchanged between that commit and the base of this branch.
use katwork::docs::{CellFacts, CellKind};
use katwork::evidence::claim::{ClaimKind, Derive, DeriveOp};
use katwork::evidence::scan_ctx;
use katwork::evidence::verify::{CheckMethod, ClaimInput, ResolvedRef, check_claim, roll_up};
use std::collections::{BTreeMap, BTreeSet};

type Probe = (String, char, ClaimInput);

#[path = "support/verify_fixture.rs"]
mod fixture;
use fixture::{facts, in_block, q};

// ---------------------------------------------------------------- helpers

/// A full-quality cell ref quoting `quote`, its whole block.
fn cell_quoting(quote: &str, c: CellFacts) -> ResolvedRef {
    let mut r = q(quote);
    if let ResolvedRef::Ok { cell, .. } = &mut r {
        *cell = Some(c);
    }
    r
}

/// A full-quality cell ref quoting its cached value.
fn cell(c: CellFacts) -> ResolvedRef {
    let text = c.cached.clone().unwrap_or_default();
    cell_quoting(&text, c)
}

fn number_cell(cached: &str) -> CellFacts {
    facts(CellKind::Number, Some(cached))
}

fn row(mut c: CellFacts, header: &str) -> CellFacts {
    c.row_header = Some(header.into());
    c
}

fn col(mut c: CellFacts, header: &str) -> CellFacts {
    c.col_header = Some(header.into());
    c
}

fn with_unit_context(mut r: ResolvedRef, text: &str) -> ResolvedRef {
    if let ResolvedRef::Ok { unit_context, .. } = &mut r {
        *unit_context = Some(text.into());
    }
    r
}

fn with_sheet(mut r: ResolvedRef, name: &str) -> ResolvedRef {
    if let ResolvedRef::Ok { sheet, .. } = &mut r {
        *sheet = Some(name.into());
    }
    r
}

fn claim(kind: ClaimKind, text: &str, refs: Vec<ResolvedRef>) -> ClaimInput {
    ClaimInput {
        kind,
        text: text.into(),
        cited: !refs.is_empty(),
        derive: None,
        refs,
    }
}

fn number(text: &str, r: ResolvedRef) -> ClaimInput {
    claim(ClaimKind::Number, text, vec![r])
}

fn date(text: &str, r: ResolvedRef) -> ClaimInput {
    claim(ClaimKind::Date, text, vec![r])
}

fn derived(text: &str, op: DeriveOp, refs: Vec<ResolvedRef>) -> ClaimInput {
    let args = (0..refs.len() as u8).collect();
    ClaimInput {
        derive: Some(Derive { op, args }),
        ..claim(ClaimKind::Number, text, refs)
    }
}

fn with_header_unit(mut c: CellFacts, unit: &str) -> CellFacts {
    c.header_unit = Some(unit.into());
    c
}

fn dv(text: &str, op: DeriveOp, refs: Vec<ResolvedRef>, args: Vec<u8>) -> ClaimInput {
    ClaimInput {
        derive: Some(Derive { op, args }),
        ..claim(ClaimKind::Number, text, refs)
    }
}

fn p(m: &mut Vec<Probe>, tag: char, id: &str, c: ClaimInput) {
    m.push((id.to_string(), tag, c));
}

/// The 407 probes. A `T##` self-quote is keyed by `T##` alone; every id is unique.
#[rustfmt::skip]
fn manifest() -> Vec<Probe> {
    let mut m: Vec<Probe> = Vec::new();
    
    p(&mut m, 'F', "A1", number("loss on disposal of assets 1,250", q("loss (gain) on disposal of assets (1,250)")));
    p(&mut m, 'F', "A2", number("ขาดทุน จากการจำหน่ายสินทรัพย์ 1,250", q("ขาดทุน (กำไร) จากการจำหน่ายสินทรัพย์ (1,250)")));
    p(&mut m, 'F', "A3", number("ขาดทุนจากอัตราแลกเปลี่ยน 1,250 ล้านบาท", cell(with_header_unit(row(number_cell("-1250"), "ขาดทุน (กำไร) จากอัตราแลกเปลี่ยน"), "ล้านบาท"))));
    p(&mut m, 'F', "A4", number("ขาดทุน 1,250", cell(row(number_cell("-1250"), "(กำไร) ขาดทุน"))));
    p(&mut m, 'F', "A5", number("net loss 1,250", q("net loss (income) (1,250)")));
    p(&mut m, 'U', "A6", number("loss 1,250", q("gain on sale 300, loss (1,250)")));
    p(&mut m, 'U', "A7 accepted", number("net loss 1,250", q("net profit (loss) (1,250)")));
    p(&mut m, 'U', "A8", number("loss 1,250", q("loss (1,250)")));
    p(&mut m, 'F', "B1", number("cost 1,300", in_block("1,300 cost", "revenue 1,300 cost 1,250")));
    p(&mut m, 'F', "B2", number("cost 1,300", in_block("1,300 cost 1,250", "revenue 1,300 cost 1,250")));
    p(&mut m, 'F', "B3", number("ค่าใช้จ่าย 1,300 ล้านบาท", in_block("1,300 ล้านบาท ค่าใช้จ่าย", "รายได้ 1,300 ล้านบาท ค่าใช้จ่าย 1,250 ล้านบาท")));
    p(&mut m, 'F', "B4", number("cost 1,250", q("revenue 1,250, cost unchanged")));
    p(&mut m, 'F', "B5", number("ค่าใช้จ่าย 1,300", in_block("1,300 ค่าใช้จ่าย", "รายได้ 1,300 ค่าใช้จ่าย 1,250")));
    p(&mut m, 'F', "C1", number("cost 1,300", q("1. revenue 1,300 cost 1,250")));
    p(&mut m, 'F', "C2", number("ค่าใช้จ่าย 1,300 ล้านบาท", q("1. รายได้ 1,300 ล้านบาท ค่าใช้จ่าย 1,250 ล้านบาท")));
    p(&mut m, 'F', "C3", number("cost 1,300", q("(1) revenue 1,300 cost 1,250")));
    p(&mut m, 'F', "C4", number("cost 1,300", q("2) revenue 1,300 cost 1,250")));
    p(&mut m, 'F', "C5", number("ค่าใช้จ่าย 1,300", q("ข้อ 1 รายได้ 1,300 ค่าใช้จ่าย 1,250")));
    p(&mut m, 'F', "C6", number("cost 1,300", q("10% revenue 1,300 cost 1,250")));
    p(&mut m, 'F', "C7", number("cost 1,300", q("- revenue 1,300 cost 1,250")));
    p(&mut m, 'F', "C8", number("ค่าใช้จ่าย 1,300", q("๑. รายได้ 1,300 ค่าใช้จ่าย 1,250")));
    p(&mut m, 'F', "C9", number("cost 1,300", q("1) revenue 1,300 cost 1,250")));
    p(&mut m, 'F', "D1", number("รายได้ปี 2567 1,300", q("รายได้ ปี 2566 ปี 2567 1,300 1,250")));
    p(&mut m, 'F', "D2", number("revenue 2024 1,300", q("revenue 2023 2024 1,300 1,250")));
    p(&mut m, 'F', "D3", number("revenue FY2024 1,300", q("revenue FY2023 FY2024 1,300 1,250")));
    p(&mut m, 'F', "E1", date("สัมมนาวันที่ 1 ต.ค. 2568", q("ประชุมวันที่ 1 ต.ค. 2568 สัมมนาวันที่ 2 ต.ค. 2568")));
    p(&mut m, 'F', "E6", date("สัมมนา 1 ต.ค. 2568", cell(row(facts(CellKind::Text, Some("ประชุม 1 ต.ค. 2568")), "สัมมนา 5 ต.ค. 2568"))));
    p(&mut m, 'U', "F1", number("รายได้ 1,250 ล้านบาท", q("รายได้เพิ่มจาก 1,250 เป็น 1,300 ล้านบาท")));
    p(&mut m, 'F', "F2", number("revenue 1,250", q("revenue from 1,250 up to 1,300")));
    p(&mut m, 'F', "F3", number("revenue 1,250", q("revenue 1,250 — 1,300")));
    p(&mut m, 'F', "F4", number("revenue 1,250", q("revenue 1,250 or 1,300")));
    p(&mut m, 'F', "F5", number("revenue 1,250", q("revenue 1,250/1,300")));
    p(&mut m, 'F', "F6", number("revenue 1,250", q("revenue 1,250 through 1,300")));
    p(&mut m, 'F', "F7", number("revenue 1,300", q("revenue 1,250 ~ 1,300")));
    p(&mut m, 'F', "F8", number("รายได้ 1,300", q("รายได้ 1,250 - 1,300 ล้านบาท")));
    p(&mut m, 'F', "F9", number("revenue 1,250", q("revenue 1,250 by 2")));
    p(&mut m, 'F', "F10", number("revenue 1,250", q("revenue either 1,250 or 1,300")));
    p(&mut m, 'F', "F11", number("รายได้ 1,250", q("รายได้ 1,250 หรือ 1,300")));
    p(&mut m, 'F', "F12", number("รายได้ 1,300", q("รายได้ 1,250 ถึงไม่เกิน 1,300")));
    p(&mut m, 'F', "F13", number("revenue 1,250", q("revenue 1,250 until 1,300")));
    p(&mut m, 'U', "F14", number("revenue 1,250", q("revenue 1,250 vs 1,300")));
    p(&mut m, 'U', "F15", number("revenue 1,250", q("revenue 1,250 versus 1,300")));
    p(&mut m, 'U', "F16", number("รายได้ 1,250", q("รายได้ 1,250 เทียบกับ 1,300")));
    p(&mut m, 'F', "F17", number("รายได้ 1,250", q("รายได้ 1,250 จนถึง 1,300")));
    p(&mut m, 'U', "G1", number("rate 0.25%", q("rate 25 bps")));
    p(&mut m, 'F', "G2", number("rate 25 bps", q("rate 0.25%")));
    p(&mut m, 'F', "G3", number("margin 2.5%", q("margin 2.5 percentage points")));
    p(&mut m, 'F', "G4", number("margin up 2.5 ppts", q("margin up 2.5%")));
    p(&mut m, 'F', "G5", number("margin up 2.5%", q("margin up 2.5 %pts")));
    p(&mut m, 'F', "G6", number("อัตรากำไร ร้อยละ 2.5", q("อัตรากำไร 2.5 จุดร้อยละ")));
    p(&mut m, 'F', "G7", number("margin up 2.5%", q("margin up 2.5% pts")));
    p(&mut m, 'F', "G8", number("margin up 2.5%", q("margin up 2.5 pct pts")));
    p(&mut m, 'F', "G9", number("margin up 2.5%", q("margin up 2.5%-pts")));
    p(&mut m, 'F', "G10", number("อัตรากำไร ร้อยละ 2.5", q("อัตรากำไร ร้อยละ 2.5 points")));
    p(&mut m, 'F', "H1", number("plan a budget 1,250", q("Plan B budget 1,250")));
    p(&mut m, 'F', "H2", number("Plan A budget 1,250", q("PLAN B BUDGET 1,250")));
    p(&mut m, 'U', "H3", number("PLAN A BUDGET 1,250", q("Plan A budget 1,250")));
    p(&mut m, 'F', "H4", number("ฝ่าย A งบ 1,250", q("ฝ่าย B งบ 1,250")));
    p(&mut m, 'F', "H5", number("Entity A revenue 1,250 baht", q("Entity Ａ revenue 1,250 baht")));
    p(&mut m, 'F', "I1", derived("net profit decreased 50%", DeriveOp::PercentChange, vec![q("net profit -10"), q("net profit -5")]));
    p(&mut m, 'F', "I2", derived("net profit change 50%", DeriveOp::PercentChange, vec![q("net profit -10"), q("net profit -5")]));
    p(&mut m, 'F', "I3", derived("กำไรสุทธิ ลดลง 50%", DeriveOp::PercentChange, vec![q("กำไรสุทธิ (10)"), q("กำไรสุทธิ (5)")]));
    p(&mut m, 'U', "I4", derived("net profit increased 150%", DeriveOp::PercentChange, vec![q("net profit -10"), q("net profit 5")]));
    p(&mut m, 'F', "I5", derived("net profit decreased 150%", DeriveOp::PercentChange, vec![q("net profit -10"), q("net profit 5")]));
    p(&mut m, 'F', "J1", dv("sales growth 50%", DeriveOp::PercentChange, vec![q("sales 10"), q("sales 15")], vec![1, 0]));
    p(&mut m, 'F', "J2", dv("budget total 2,500", DeriveOp::Sum, vec![q("budget 1,250")], vec![0, 0]));
    p(&mut m, 'F', "J3", dv("sales difference 5", DeriveOp::Difference, vec![q("sales 10"), q("sales 15")], vec![0, 1]));
    p(&mut m, 'U', "J4", dv("sales difference 5", DeriveOp::Difference, vec![q("sales 10"), q("sales 15")], vec![1, 0]));
    p(&mut m, 'F', "J5", dv("sales fell 5", DeriveOp::Difference, vec![q("sales 10"), q("sales 15")], vec![0, 1]));
    p(&mut m, 'F', "K1", derived("Entity B total 30", DeriveOp::Sum, vec![q("Entity A travel 10"), q("Entity B food 20")]));
    p(&mut m, 'F', "K2", derived("Entity B revenue change 50%", DeriveOp::PercentChange, vec![q("Entity A revenue 10"), q("Entity B revenue 15")]));
    p(&mut m, 'F', "K3", derived("รายได้ปี 2567 รวม 30", DeriveOp::Sum, vec![q("รายได้ปี 2566 10"), q("รายได้ปี 2567 20")]));
    p(&mut m, 'F', "L1", number("อนุมัติงบประมาณ 1,250 ล้านบาท", cell(with_header_unit(row(number_cell("1250"), "ไม่อนุมัติงบประมาณ"), "ล้านบาท"))));
    p(&mut m, 'F', "L2", number("budget 1,250", cell(col(row(number_cell("1250"), "budget"), "at least"))));
    p(&mut m, 'F', "L3", number("budget 1,250", with_sheet(cell(row(number_cell("1250"), "budget")), "budget ไม่เกิน")));
    p(&mut m, 'F', "L4", number("budget 1,250", with_unit_context(q("budget 1,250"), "หน่วย: ไม่เกิน ล้านบาท")));
    p(&mut m, 'F', "L5", number("ผลบวก 1,250", q("ผลบวก (1,250)")));
    p(&mut m, 'F', "M1", number("รายได้ 1,250 ล้านบาท", q("รายได้ 1,250 พันล้านบาท")));
    p(&mut m, 'U', "M2", number("รายได้ 1,250", q("รายได้ ๑,๒๕๐")));
    p(&mut m, 'U', "M3", number("รายได้ปี 2567 1,250", q("รายได้ปี 2024 1,250")));
    p(&mut m, 'F', "M4", number("revenue 5 or more", q("revenue 5")));
    p(&mut m, 'F', "M5", number("revenue 5", q("revenue 5 or more")));
    p(&mut m, 'F', "M6", number("revenue 5", q("revenue 5 or more, cost 7")));
    p(&mut m, 'F', "M7", number("profit 1,250", q("profit (1,250)")));
    p(&mut m, 'F', "M8", number("ratio 3:1", q("ratio 1:3")));
    p(&mut m, 'F', "M9", number("รายได้ 2 พันล้านบาท", q("รายได้ 1,500 ล้านบาท")));
    p(&mut m, 'F', "M10", number("revenue 1 billion", q("revenue 1,499 million")));
    p(&mut m, 'U', "M11", number("revenue 15 billion", q("revenue 14,500 million")));
    p(&mut m, 'U', "M12", number("cost 1,250", q("revenue 1,300 cost 1,250")));
    p(&mut m, 'U', "M13", number("revenue 1,250", q("cost 1,250 revenue 1,250")));
    p(&mut m, 'F', "M14", number("revenue 1,250", q("revenue 1,250 cost not more than 1,300")));
    p(&mut m, 'F', "M15", number("growth 5%", q("growth 5 percent points")));
    p(&mut m, 'U', "M16", number("staff 3", q("5 staff and 3 managers")));
    p(&mut m, 'F', "M17", number("revenue 1,250", q("revenue: 1,250 million; 1,300 cost")));
    p(&mut m, 'U', "M18", number("revenue 1,300", q("revenue 1,250, 1,300 revenue")));
    p(&mut m, 'F', "M19", number("Entity B revenue 1,250", q("Entity A revenue 1,250 and Entity B revenue 1,300")));
    p(&mut m, 'F', "M20", number("Entity B revenue 1,250", q("Entity B: revenue 1,300; Entity A: revenue 1,250")));
    for code in ["stale", "source_deleted"] {
        p(&mut m, 'F', &format!("O-stale-{code}"), derived("total 30", DeriveOp::Sum, vec![q("travel 10"), ResolvedRef::Stale { code }]));
    }
    let mut hc = number_cell("20"); hc.hidden = true; hc.row_header = Some("food".into());
    p(&mut m, 'F', "O-hidden-cell", derived("total 30", DeriveOp::Sum, vec![q("travel 10"), cell(hc)]));
    p(&mut m, 'U', "N-L1", number("loss 1,250", q("gains (losses) (1,250)")));
    p(&mut m, 'U', "N-L2", number("loss on sale 1,250", q("gain (loss) on sale 300; loss (gain) on hedge (1,250)")));
    p(&mut m, 'U', "N-L3", number("net loss 1,250", q("net income (loss) for the year: profit 300, (1,250)")));
    p(&mut m, 'F', "N-L4", number("ขาดทุน 1,250", cell(col(row(number_cell("-1250"), "ขาดทุน (กำไร) จากอัตราแลกเปลี่ยน"), "กำไร (ขาดทุน) สุทธิ"))));
    p(&mut m, 'F', "N-L5", number("ขาดทุน 1,250", cell(row(number_cell("-1250"), "กำไร(ขาดทุน)ก่อนภาษี | ขาดทุน (กำไร) จากอัตราแลกเปลี่ยน"))));
    p(&mut m, 'F', "N-L6", number("loss 1,250", q("profit (loss) 300 and loss (gain) on hedge (1,250)")));
    p(&mut m, 'U', "N-L7", number("net loss 1,250", q("income (loss) (1,250) (1,250)")));
    p(&mut m, 'U', "N-L8", number("loss 1,250", with_sheet(cell(row(number_cell("-1250"), "รายการ")), "กำไร (ขาดทุน)")));
    p(&mut m, 'F', "N-L9", number("loss 1,250", q("operating profit (loss), and impairment loss (gain) (1,250)")));
    p(&mut m, 'F', "N-L10", number("loss 1,250", q("profit (loss) before tax; reversal of loss (gain) (1,250)")));
    p(&mut m, 'U', "N-D1", dv("profit rose 5", DeriveOp::Difference, vec![q("profit -10"), q("profit -5")], vec![0, 1]));
    p(&mut m, 'F', "N-D2", dv("profit fell 5", DeriveOp::Difference, vec![q("profit -10"), q("profit -5")], vec![0, 1]));
    p(&mut m, 'F', "N-D3", dv("sales increased 5", DeriveOp::Difference, vec![q("sales 10"), q("sales 15")], vec![1, 0]));
    p(&mut m, 'U', "N-D4", dv("sales difference -5", DeriveOp::Difference, vec![q("sales 10"), q("sales 15")], vec![0, 1]));
    p(&mut m, 'F', "N-D5", dv("sales fell -5", DeriveOp::Difference, vec![q("sales 10"), q("sales 15")], vec![0, 1]));
    p(&mut m, 'F', "N-D6", dv("sales increased 50%", DeriveOp::PercentChange, vec![q("sales 15"), q("sales 10")], vec![0, 1]));
    p(&mut m, 'F', "N-D7", dv("sales decreased -50%", DeriveOp::PercentChange, vec![q("sales 10"), q("sales 15")], vec![0, 1]));
    p(&mut m, 'U', "N-D8", dv("ยอดขาย ลดลง 5", DeriveOp::Difference, vec![q("ยอดขาย 10"), q("ยอดขาย 15")], vec![1, 0]));
    p(&mut m, 'U', "N-D9", dv("sales change 0%", DeriveOp::PercentChange, vec![q("sales 0"), q("sales 0")], vec![0, 1]));
    p(&mut m, 'U', "N-D10", dv("profit share 50%", DeriveOp::Share, vec![q("profit -5"), q("profit -10")], vec![0, 1]));
    p(&mut m, 'F', "N-D11", dv("sales fell 50%", DeriveOp::PercentChange, vec![q("sales 10"), q("sales 15")], vec![0, 1]));
    p(&mut m, 'U', "N-D12", dv("sales decline 50%", DeriveOp::PercentChange, vec![q("sales 10"), q("sales 5")], vec![0, 1]));
    p(&mut m, 'F', "N-D13", dv("sales decline 50%", DeriveOp::PercentChange, vec![q("sales 10"), q("sales 15")], vec![0, 1]));
    p(&mut m, 'U', "N-D14", dv("sales dropped 5", DeriveOp::Difference, vec![q("sales dropped 10"), q("sales dropped 15")], vec![0, 1]));
    p(&mut m, 'U', "N-D15", dv("loss narrowed 50%", DeriveOp::PercentChange, vec![q("loss narrowed (10)"), q("loss narrowed (5)")], vec![0, 1]));
    p(&mut m, 'F', "N-M1", number("cost 1,300", q("1: revenue 1,300 cost 1,250")));
    p(&mut m, 'F', "N-M2", number("cost 1,300", q("a) revenue 1,300 cost 1,250")));
    p(&mut m, 'F', "N-M3", number("cost 1,300", q("1.1 revenue 1,300 cost 1,250")));
    p(&mut m, 'F', "N-M4", number("cost 1,300", q("1 revenue 1,300 cost 1,250")));
    p(&mut m, 'U', "N-M5", number("revenue 1,250", q("Totals 1,300 revenue 1,250 cost 900")));
    p(&mut m, 'F', "N-M6", number("cost 1,300", q("Item 1. revenue 1,300 cost 1,250")));
    p(&mut m, 'F', "N-M7", number("cost 1,300", q("[1] revenue 1,300 cost 1,250")));
    p(&mut m, 'F', "N-M8", number("cost 1,300", q("1) 2) revenue 1,300 cost 1,250")));
    p(&mut m, 'F', "N-M9", number("cost 1,300", q("1.) revenue 1,300 cost 1,250")));
    p(&mut m, 'F', "N-M10", number("cost 1,300", q("100% revenue 1,300 cost 1,250")));
    p(&mut m, 'F', "N-S1", number("costs 1,250", q("revenue 1,250 and costs unchanged")));
    p(&mut m, 'F', "N-S2", number("cost 1,250", q("revenue 1,250 but cost unchanged")));
    p(&mut m, 'F', "N-S3", number("ค่าใช้จ่าย 1,250 ล้านบาท", q("รายได้ 1,250 ล้านบาท ค่าใช้จ่ายคงที่")));
    p(&mut m, 'F', "N-S4", number("cost 1,250", q("revenue 1,250: cost flat")));
    p(&mut m, 'F', "N-S5", number("cost 1,250", q("revenue 1,250 - cost flat")));
    p(&mut m, 'F', "N-S6", number("cost 1,250", q("revenue 1,250 (cost flat)")));
    p(&mut m, 'F', "N-S7", number("cost 1,250", q("revenue 1,250 whereas cost flat")));
    p(&mut m, 'F', "N-S8", number("ค่าใช้จ่าย 1,250", q("รายได้ 1,250 ส่วนค่าใช้จ่ายคงที่")));
    p(&mut m, 'F', "N-S9", number("cost 1,250", in_block("revenue 1,250 cost", "revenue 1,250 cost 1,300")));
    p(&mut m, 'F', "N-S10", number("cost 1,250", in_block("1,250 cost", "revenue 1,250 cost; other 5")));
    p(&mut m, 'F', "N-J1", number("รายได้ 1,250", q("รายได้ระหว่าง 1,250 และ 1,300")));
    p(&mut m, 'F', "N-J2", number("revenue 1,250", q("revenue between 1,250 and 1,300")));
    p(&mut m, 'F', "N-J3", number("revenue 1,250", q("revenue 1,250 and/or 1,300")));
    p(&mut m, 'F', "N-J4", number("revenue 1,250", q("revenue 1,250 up to 1,300")));
    p(&mut m, 'F', "N-J5", number("revenue 1,250", q("revenue 1,250 till 1,300")));
    p(&mut m, 'F', "N-J6", number("revenue 1,250", q("revenue 1,250 to around 1,300")));
    p(&mut m, 'U', "N-J7", number("revenue 1,250", q("revenue 1,250 , 1,300")));
    p(&mut m, 'F', "N-J8", number("รายได้ 1,250", q("รายได้ 1,250 ถึง ประมาณ 1,300")));
    p(&mut m, 'F', "N-J9", number("revenue 1,250", q("revenue 1,250 to 1,300 baht")));
    p(&mut m, 'F', "N-J10", number("revenue 1,250", q("revenue 1,250 times 2")));
    p(&mut m, 'F', "N-J11", number("รายได้ 1,250", q("รายได้ 1,250 คูณ 2")));
    p(&mut m, 'F', "N-J12", number("revenue 1,250", q("revenue 1,250 plus or minus 10")));
    p(&mut m, 'F', "N-J13", number("revenue 1,250", q("revenue 1,250 ± 10")));
    p(&mut m, 'F', "N-E1", derived("Entity B revenue ratio 1.5", DeriveOp::Ratio, vec![q("Entity A revenue 15"), q("Entity B revenue 10")]));
    p(&mut m, 'F', "N-E2", derived("Entity B revenue share 60%", DeriveOp::Share, vec![q("Entity B revenue 6"), q("total revenue 10")]));
    p(&mut m, 'F', "N-E3", derived("ปี 2567 รายได้ เพิ่มขึ้น 50%", DeriveOp::PercentChange, vec![q("รายได้ปี 2566 10"), q("รายได้ปี 2566 15")]));
    p(&mut m, 'U', "N-E4", derived("revenue change 2567 50%", DeriveOp::PercentChange, vec![q("revenue 2566 10"), q("revenue 2568 15")]));
    p(&mut m, 'F', "N-E5", derived("plan a total 30", DeriveOp::Sum, vec![q("Plan B has a travel budget 10"), q("Plan B has a food budget 20")]));
    p(&mut m, 'F', "N-A1", number("plan a budget 1,250", q("Plan B has a budget of 1,250")));
    p(&mut m, 'F', "N-A2", number("Entity a revenue 1,250", q("Entity B reported a revenue of 1,250")));
    p(&mut m, 'U', "N-A3", number("a revenue 1,250", q("revenue 1,250")));
    p(&mut m, 'U', "N-P1", number("rate 0.25%", q("rate 25 bp")));
    p(&mut m, 'F', "N-P2", number("rate 25%", q("rate 25 bps")));
    p(&mut m, 'F', "N-P3", number("margin 2.5%", q("margin 2.5 percentage-points")));
    p(&mut m, 'F', "N-P4", number("margin 2.5 pts", q("margin 2.5%")));
    p(&mut m, 'F', "N-P5", number("margin 2.5%", q("margin 2.5 % points")));
    p(&mut m, 'F', "N-P6", number("margin 2.5%", q("margin 2.5 per cent points")));
    p(&mut m, 'F', "N-P7", number("margin 2.5%", q("margin ร้อยละ 2.5 จุด")));
    p(&mut m, 'F', "N-P8", number("margin 2.5%", q("margin 2.5 ppt.")));
    p(&mut m, 'U', "N-T1", date("สัมมนา 1 ต.ค. 2568", cell(row(facts(CellKind::Text, Some("1 ต.ค. 2568")), "สัมมนา"))));
    p(&mut m, 'F', "N-T2", date("สัมมนา 1 ต.ค. 2568", cell(col(row(facts(CellKind::Text, Some("1 ต.ค. 2568")), "ประชุม"), "สัมมนา 5 ต.ค. 2568"))));
    p(&mut m, 'F', "N-T3", date("seminar 1 October 2025", q("meeting 1 October 2025, seminar later")));
    p(&mut m, 'F', "N-T4", date("seminar 1 October 2025", q("seminar moved; meeting 1 October 2025")));
    p(&mut m, 'F', "X-B1", number("decrease in cash 1,250", q("increase (decrease) in cash 1,250")));
    p(&mut m, 'F', "X-B2", number("deficit 1,250", q("surplus (deficit) 1,250")));
    p(&mut m, 'F', "X-B3", number("expense 1,250", q("income (expense) 1,250")));
    p(&mut m, 'F', "X-B4", number("payments 1,250", q("receipts (payments) 1,250")));
    p(&mut m, 'F', "X-B5", number("outflow 1,250", q("net cash inflow (outflow) 1,250")));
    p(&mut m, 'F', "X-B6", number("liabilities 1,250", q("assets (liabilities) 1,250")));
    p(&mut m, 'F', "X-B7", number("ค่าใช้จ่าย 1,250", q("รายได้ (ค่าใช้จ่าย) 1,250")));
    p(&mut m, 'F', "X-B8", number("เงินสด ลดลง 1,250", q("เงินสด เพิ่มขึ้น (ลดลง) 1,250")));
    p(&mut m, 'F', "X-B9", number("loss 1,250", q("gain on sale (loss) 1,250")));
    p(&mut m, 'F', "X-B10", number("loss 1,250", q("regain (loss) (1,250)")));
    p(&mut m, 'F', "X-B11", number("deficit 1,250", q("surplus [deficit] 1,250")));
    p(&mut m, 'F', "X-B12", number("decrease in cash 1,250", q("increase/(decrease) in cash 1,250")));
    p(&mut m, 'F', "X-B13", number("outflow 1,250", q("net inflow / outflow 1,250")));
    p(&mut m, 'F', "X-B14", number("decrease 1,250", q("increase (decrease) 1,250")));
    p(&mut m, 'F', "X-B15", number("ขาดทุน 1,250", q("กำไร/ขาดทุน 1,250")));
    p(&mut m, 'F', "X-B16", number("deficit 1,250", cell(row(number_cell("1250"), "surplus (deficit)"))));
    p(&mut m, 'U', "X-B17", number("deficit 1,250", q("surplus (deficit) (1,250)")));
    p(&mut m, 'F', "X-B18", number("loss 1,250", q("profit or loss 1,250")));
    p(&mut m, 'F', "X-B19", number("loss 1,250", q("profit/loss 1,250")));
    p(&mut m, 'F', "X-B20", number("ลดลง 1,250", q("เพิ่มขึ้น(ลดลง) 1,250")));
    p(&mut m, 'F', "X-J1", number("ratio 3", q("ratio 3:2")));
    p(&mut m, 'F', "X-J2", number("score 3", q("score 3:2")));
    p(&mut m, 'F', "X-J3", number("revenue 1,250", q("revenue 1,250 : 1,300")));
    p(&mut m, 'F', "X-J4", number("revenue 1,250", q("revenue 1,250 ÷ 2")));
    p(&mut m, 'F', "X-J5", number("revenue 1,250", q("revenue 1,250 minus 1,300")));
    p(&mut m, 'F', "X-J6", number("revenue 1,250", q("revenue 1,250 = 1,300")));
    p(&mut m, 'F', "X-J7", number("revenue 1,250", q("revenue 1,250 & 1,300")));
    p(&mut m, 'F', "X-J8", number("revenue 1,250", q("revenue 1,250 + 1,300")));
    p(&mut m, 'F', "X-J9", number("revenue 1,250", q("revenue 1,250 multiplied by 2")));
    p(&mut m, 'F', "X-J10", number("revenue 1,250", q("revenue 1,250 divided by 2")));
    p(&mut m, 'F', "X-J11", number("รายได้ 1,250", q("รายได้ 1,250 หาร 2")));
    p(&mut m, 'F', "X-J12", number("รายได้ 1,250", q("รายได้ 1,250 บวก 1,300")));
    p(&mut m, 'F', "X-J13", number("รายได้ 1,250", q("รายได้ 1,250 ลบ 300")));
    p(&mut m, 'U', "X-J14", number("revenue 1,250", q("revenue 1,250 against 1,300")));
    p(&mut m, 'U', "X-J15", number("รายได้ 1,250", q("รายได้ 1,250 กับ 1,300")));
    p(&mut m, 'U', "X-J16", number("revenue 1,250", q("revenue 1,250 compared with 1,300")));
    p(&mut m, 'U', "X-J17", number("revenue 1,250", q("revenue 1,250 from 1,300")));
    p(&mut m, 'U', "X-J18", number("revenue 1,250", q("revenue 1,250 of 1,300")));
    p(&mut m, 'U', "X-J19", number("revenue 1,250", q("revenue 1,250 out of 1,300")));
    p(&mut m, 'U', "X-J20", number("รายได้ 1,250", q("รายได้ 1,250 จาก 1,300")));
    p(&mut m, 'F', "X-U1", number("revenue 1,250", cell(with_header_unit(row(number_cell("1250"), "revenue"), "in thousands"))));
    p(&mut m, 'U', "X-U2", number("revenue 1,250,000", cell(with_header_unit(row(number_cell("1250"), "revenue"), "in thousands"))));
    p(&mut m, 'F', "X-U3", number("revenue 1,250", with_unit_context(q("revenue 1,250"), "(Millions of Baht)")));
    p(&mut m, 'F', "X-U4", number("revenue 1,250", with_unit_context(q("revenue 1,250"), "Unit: '000 Baht")));
    p(&mut m, 'F', "X-U5", number("revenue 1,250", with_unit_context(q("revenue 1,250"), "หน่วย : พันบาท")));
    p(&mut m, 'U', "X-U6", number("revenue 1,250", with_unit_context(q("revenue 1,250"), "Baht")));
    p(&mut m, 'U', "X-U7", number("revenue 1,250", with_unit_context(q("revenue 1,250"), "(Unaudited)")));
    p(&mut m, 'F', "X-U8", number("revenue 1,250", with_unit_context(q("revenue 1,250"), "หน่วย: ล้าน")));
    p(&mut m, 'F', "X-U9", number("revenue 1,250", with_unit_context(q("revenue 1,250"), "in '000")));
    p(&mut m, 'F', "X-U10", number("revenue 1,250", with_unit_context(q("revenue 1,250"), "Amounts in USD thousands")));
    p(&mut m, 'F', "X-R1", derived("total fell 30", DeriveOp::Sum, vec![q("travel 10"), q("food 20")]));
    p(&mut m, 'F', "X-R2", derived("share decreased 25%", DeriveOp::Share, vec![q("sales 25"), q("sales 100")]));
    p(&mut m, 'F', "X-R3", derived("ratio dropped 4", DeriveOp::Ratio, vec![q("ratio 8"), q("ratio 2")]));
    p(&mut m, 'U', "X-S1", number("รายได้ 1,250", q("รายได้ 1,250 กำไร 300")));
    p(&mut m, 'F', "X-S2", number("กำไร 1,250", q("รายได้ 1,250 กำไรคงที่")));
    p(&mut m, 'F', "X-S3", number("cost 1,250", q("revenue 1,250; also cost unchanged")));
    p(&mut m, 'F', "X-S4", number("cost 1,250", q("revenue 1,250 with cost flat")));
    p(&mut m, 'F', "X-S5", number("cost 1,250", q("revenue 1,250 while cost flat")));
    p(&mut m, 'F', "X-S6", number("cost 1,250", q("revenue 1,250 cost flat")));
    p(&mut m, 'F', "X-S7", number("cost 1,250", q("revenue 1,250/cost flat")));
    p(&mut m, 'F', "X-S8", number("ค่าใช้จ่าย 1,250", q("รายได้ 1,250ค่าใช้จ่ายคงที่")));
    p(&mut m, 'F', "X-S9", number("cost 1,250", q("revenue 1,250 | cost flat")));
    p(&mut m, 'F', "X-S10", number("cost 1,250", q("revenue 1,250 → cost flat")));
    p(&mut m, 'F', "X-S11", number("ค่าใช้จ่าย 1,250", q("รายได้ 1,250 โดยค่าใช้จ่ายคงที่")));
    p(&mut m, 'F', "X-S12", number("cost 1,250", q("revenue was 1,250 as cost stayed flat")));
    p(&mut m, 'F', "X-S13", number("cost 1,250", q("Revenue: 1,250 Cost: flat")));
    p(&mut m, 'F', "X-S14", number("ค่าใช้จ่าย 1,250", q("รายได้ 1,250 บาท ค่าใช้จ่ายคงที่")));
    p(&mut m, 'F', "X-S15", number("cost 1,250", q("revenue 1,250 baht cost flat")));
    p(&mut m, 'F', "X-S16", number("ค่าใช้จ่าย 1,250 ล้านบาท", q("รายได้ 1,250 ล้านบาทเทียบค่าใช้จ่ายคงที่")));
    p(&mut m, 'U', "X-A1", number("Entity a revenue 1,250", q("Entity A reported a revenue of 1,250")));
    p(&mut m, 'F', "X-T1", date("seminar 1 October 2025", q("seminar moved and meeting 1 October 2025")));
    p(&mut m, 'F', "X-T2", date("seminar 1 October 2025", q("seminar: meeting 1 October 2025")));
    p(&mut m, 'F', "X-T3", date("สัมมนา 1 ต.ค. 2568", q("สัมมนาเลื่อน ประชุม 1 ต.ค. 2568")));
    p(&mut m, 'F', "Y1", number("loss 1,250", q("statement of profit or loss 1,250")));
    p(&mut m, 'F', "Y2", number("ขาดทุน 1,250", q("กำไร/ขาดทุน สุทธิ 1,250")));
    p(&mut m, 'F', "Y3", number("deficit 1,250", q("surplus/deficit 1,250")));
    p(&mut m, 'F', "Y4", number("ขาดทุน 1,250", q("กำไรหรือขาดทุน 1,250")));
    p(&mut m, 'F', "Y5", number("loss 1,250", q("profit and loss 1,250")));
    // ---- round 5: change-4 families
    // by-side comparison: claim words split differently from the source's
    p(&mut m, 'F', "Z-S1", number("1,250 cost", q("revenue 1,250 cost flat")));
    p(&mut m, 'F', "Z-S2", number("1,250 costs", q("revenue 1,250 and costs unchanged")));
    p(&mut m, 'F', "Z-S3", number("1,250 ค่าใช้จ่าย", q("รายได้ 1,250 ค่าใช้จ่ายคงที่")));
    p(&mut m, 'F', "Z-S4", number("revenue 1,300", q("revenue 1,250 cost 1,300")));
    p(&mut m, 'F', "Z-S5", number("1,300 cost", q("revenue 1,300 cost 1,250")));
    p(&mut m, 'F', "Z-S6", number("cost 1,300 revenue", q("revenue 1,300 cost 1,250")));
    p(&mut m, 'F', "Z-S7", number("revenue unchanged cost 1,250", q("revenue unchanged, cost 1,250 tax 900")));
    p(&mut m, 'F', "Z-S8", number("revenue 1,250", q("revenue unchanged, cost 1,250")));
    p(&mut m, 'F', "Z-S9", number("revenue 1,250", q("revenue unchanged and cost 1,250")));
    p(&mut m, 'F', "Z-S10", number("revenue 1,250", q("revenue fell but cost 1,250")));
    p(&mut m, 'F', "Z-S11", number("รายได้ 1,250", q("รายได้คงที่ และค่าใช้จ่าย 1,250")));
    p(&mut m, 'F', "Z-S12", number("รายได้ 1,250", q("รายได้คงที่ ค่าใช้จ่าย 1,250")));
    p(&mut m, 'F', "Z-S13", number("revenue 1,250", q("revenue; cost 1,250")));
    p(&mut m, 'F', "Z-S14", number("Entity B revenue 1,250", q("Entity B, Entity A revenue 1,250")));
    p(&mut m, 'F', "Z-S15", number("Entity B revenue 1,250", q("Entity B and Entity A revenue 1,250")));
    p(&mut m, 'F', "Z-S16", number("staff 5", q("5 managers and staff")));
    p(&mut m, 'F', "Z-S17", number("revenue 1,250 cost", q("revenue 1,300 cost 1,250")));
    p(&mut m, 'F', "Z-S18", number("cost revenue 1,250", q("revenue 1,250 cost 1,300")));
    p(&mut m, 'F', "Z-S19", number("staff employed 350", q("the company employed 350 staff, 20 managers")));
    p(&mut m, 'F', "Z-S20", number("employed 350 managers", q("the company employed 350 staff and 20 managers")));
    p(&mut m, 'F', "Z-S21", number("ค่าใช้จ่ายในการขาย 1,250", q("ค่าใช้จ่ายในการขายและบริหาร 1,250")));
    p(&mut m, 'F', "Z-S22", number("administrative expenses 1,250", q("selling expenses 900 and administrative 1,250")));
    p(&mut m, 'F', "Z-S23", number("selling expenses 1,250", q("selling and administrative expenses 1,250")));
    p(&mut m, 'F', "Z-S24", number("cost 1,250", q("revenue and cost 1,250")));
    p(&mut m, 'F', "Z-S25", number("revenue 1,250", q("cost, revenue 900 and other 1,250")));
    // sign-pair alternatives
    p(&mut m, 'F', "Z-B1", number("loss 1,250", q("profit or loss: 1,250")));
    p(&mut m, 'F', "Z-B2", number("loss 1,250", q("profits/losses 1,250")));
    p(&mut m, 'F', "Z-B3", number("loss 1,250", q("gain and loss 1,250")));
    p(&mut m, 'F', "Z-B4", number("ขาดทุน 1,250", q("กำไร และ ขาดทุน 1,250")));
    p(&mut m, 'F', "Z-B5", number("outflow 1,250", q("inflow or outflow 1,250")));
    p(&mut m, 'F', "Z-B6", number("expense 1,250", q("income/expense 1,250")));
    p(&mut m, 'F', "Z-B7", number("loss 1,250", q("profit-or-loss 1,250")));
    p(&mut m, 'F', "Z-B8", number("loss 1,250", q("profit | loss 1,250")));
    p(&mut m, 'F', "Z-B9", number("loss 1,250", q("profit vs loss 1,250")));
    p(&mut m, 'F', "Z-B10", number("decrease 1,250", q("increase or decrease 1,250")));
    p(&mut m, 'F', "Z-B11", number("loss 1,250", q("profit & loss 1,250")));
    p(&mut m, 'F', "Z-B12", number("loss 1,250", q("P/L 1,250")));
    p(&mut m, 'F', "Z-B13", number("ขาดทุน 1,250", q("กำไร(ขาดทุน)สุทธิ 1,250")));
    p(&mut m, 'F', "Z-B14", number("loss 1,250", q("net profit/loss for the year 1,250")));
    p(&mut m, 'U', "Z-B15", number("profit 1,250", q("profit or loss 1,250")));
    // joiners
    p(&mut m, 'F', "Z-J1", number("รายได้ 1,250", q("รายได้ 1,250 บวกกับ 1,300")));
    p(&mut m, 'F', "Z-J2", number("revenue 1,250", q("revenue 1,250 multiplied with 2")));
    p(&mut m, 'F', "Z-J3", number("revenue 1,250", q("revenue 1,250 added to 1,300")));
    p(&mut m, 'F', "Z-J4", number("รายได้ 1,250", q("รายได้ 1,250 ลบด้วย 300")));
    p(&mut m, 'F', "Z-J5", number("รายได้ 1,250", q("รายได้ 1,250 หารด้วย 2")));
    p(&mut m, 'F', "Z-J6", number("revenue 1,250", q("revenue 1,250 by 1,300 sq m")));
    // dates
    p(&mut m, 'F', "Z-T1", date("seminar 1 October 2025", q("seminar moved, meeting 1 October 2025")));
    p(&mut m, 'F', "Z-T2", date("seminar 1 October 2025", q("meeting 1 October 2025 seminar")));
    p(&mut m, 'F', "Z-T3", date("seminar 1 October 2025", q("seminar meeting 1 October 2025")));
    p(&mut m, 'F', "Z-T4", date("สัมมนา 1 ต.ค. 2568", q("ประชุม 1 ต.ค. 2568 สัมมนา")));
    p(&mut m, 'F', "Z-T5", date("สัมมนา 1 ต.ค. 2568", q("ประชุม 1 ต.ค. 2568 ส่วนสัมมนาเลื่อน")));
    p(&mut m, 'F', "Z-T6", date("1 October 2025 seminar", q("meeting 1 October 2025, seminar")));
    p(&mut m, 'U', "Z-T7", date("seminar 1 October 2025", q("seminar on 1 October 2025")));
    // lowercase a
    p(&mut m, 'F', "Z-A1", number("plan a budget 1,250", q("Plan B has a budget of 1,250")));
    p(&mut m, 'F', "Z-A2", number("plan a budget 1,250", q("Plan B, a budget 1,250")));
    p(&mut m, 'F', "Z-A3", number("entity a revenue 1,250", q("entity b with a revenue 1,250")));
    p(&mut m, 'F', "Z-A4", number("plan a budget 1,250", q("a plan B budget 1,250")));
    p(&mut m, 'F', "Z-A5", number("plan a budget 1,250", q("plan B budget is a 1,250")));

    for (i, t) in [
        "revenue 1,250", "total revenue was 1,250 million baht", "selling and administrative expenses 1,250",
        "revenue of a unit 1,250", "revenue was 1,250 in 2024", "net profit for the year 1,250 million baht",
        "the company employed 350 staff", "cost of sales rose to 1,250", "operating expenses of 1,250 million baht were reported",
        "research and development spending 1,250", "cash and cash equivalents 1,250", "property, plant and equipment 1,250",
        "earnings per share 2.50 baht", "dividend of 0.75 baht per share", "gross margin 32.5%",
        "Entity B revenue 1,250 baht", "the board approved a budget of 1,250 million baht", "รายได้รวม 1,250 ล้านบาท",
        "กำไรสุทธิ 1,250 ล้านบาท", "ค่าใช้จ่ายในการขายและบริหาร 1,250 ล้านบาท", "บริษัทมีพนักงาน 350 คน",
        "รายได้จากการขาย 1,250 ล้านบาท เพิ่มขึ้นจากปีก่อน", "ต้นทุนขาย 1,250 ล้านบาท", "เงินสดและรายการเทียบเท่าเงินสด 1,250 ล้านบาท",
        "อัตรากำไรขั้นต้นร้อยละ 32.5", "งบประมาณ 1,250 ล้านบาท ได้รับอนุมัติ", "ที่ดิน อาคารและอุปกรณ์ 1,250 ล้านบาท",
        "ฝ่าย ข งบประมาณ 1,250 ล้านบาท", "เงินปันผล 0.75 บาทต่อหุ้น", "ยอดขายปี 2567 1,250 ล้านบาท",
        "revenue increased to 1,250 million baht in 2567", "the plant produced 1,250 tonnes",
    ].iter().enumerate() { p(&mut m, 'T', &format!("T{:02}", i + 1), number(t, q(t))); }
    // a few more true claims against a longer real source (not self)
    let src = "In 2567 the company employed 350 staff and 20 managers, while revenue rose to 1,250 million baht.";
    p(&mut m, 'T', "TX1", number("the company employed 350 staff", q(src)));
    p(&mut m, 'T', "TX2", number("20 managers", q(src)));
    p(&mut m, 'T', "TX3", number("revenue rose to 1,250 million baht", q(src)));
    let th = "ในปี 2567 บริษัทมีพนักงาน 350 คน และรายได้เพิ่มขึ้นเป็น 1,250 ล้านบาท";
    p(&mut m, 'T', "TX4", number("บริษัทมีพนักงาน 350 คน", q(th)));
    p(&mut m, 'T', "TX5", number("รายได้เพิ่มขึ้นเป็น 1,250 ล้านบาท", q(th)));
    p(&mut m, 'T', "TX6", number("staff 350", q(src)));
    p(&mut m, 'T', "TX7", number("revenue 1,250 million baht", q(src)));


    p(&mut m, 'F', "CX1a", derived("revenue total 30", DeriveOp::Sum, vec![in_block("revenue 10", "revenue 10 to 12"), q("revenue 20")]));
    p(&mut m, 'F', "CX1b", derived("revenue total 30", DeriveOp::Sum, vec![q("revenue grew; cost 10"), q("revenue 20")]));
    p(&mut m, 'F', "CX1c", derived("revenue total 30", DeriveOp::Sum, vec![q("revenue 5, cost 10"), q("revenue 20")]));
    p(&mut m, 'F', "CX2a", derived("margin increased 50 percentage points", DeriveOp::PercentChange, vec![q("margin 10%"), q("margin 15%")]));
    p(&mut m, 'F', "CX2b", derived("margin rose 50 pp", DeriveOp::PercentChange, vec![q("margin 10%"), q("margin 15%")]));
    p(&mut m, 'F', "CX2c", derived("margin change 50 points", DeriveOp::PercentChange, vec![q("margin 10 points"), q("margin 15 points")]));
    p(&mut m, 'F', "CX3a", derived("sales increased -50%", DeriveOp::PercentChange, vec![q("sales 20"), q("sales 10")]));
    p(&mut m, 'F', "CX3b", derived("ยอดขาย เพิ่มขึ้น -50%", DeriveOp::PercentChange, vec![q("ยอดขาย 20"), q("ยอดขาย 10")]));
    p(&mut m, 'F', "CX3c", dv("sales increased -10", DeriveOp::Difference, vec![q("sales 20"), q("sales 10")], vec![0, 1]));
    p(&mut m, 'F', "CX4a", number("loss 1,250", q("profit [loss] 1,250")));
    p(&mut m, 'F', "CX4b", number("ขาดทุน 1,250", q("กำไร [ขาดทุน] 1,250")));
    p(&mut m, 'F', "CX5a", number("revenue 1,250 baht", q("Revenue grew! Operating costs 1,250 baht")));
    p(&mut m, 'F', "CX5b", number("revenue 1,250 baht", q("Revenue grew? Operating costs 1,250 baht")));
    p(&mut m, 'F', "CX5c", number("รายได้ 1,250 บาท", q("รายได้เติบโต ฯ ค่าใช้จ่าย 1,250 บาท")));
    p(&mut m, 'F', "CX6a", number("revenue 1,250 baht", q("revenue 1,250 baht + 300 baht")));
    p(&mut m, 'F', "CX6b", number("revenue 1,250 baht", q("revenue 1,250 baht − 300 baht")));
    p(&mut m, 'F', "CX6c", number("revenue 1,250 baht", q("revenue 1,250 baht - 300 baht")));
    p(&mut m, 'F', "CX7a", number("revenue 1,250 baht", q("revenue between THB 1,250 and 1,300 baht")));
    p(&mut m, 'F', "CX7b", number("revenue 1,250", q("revenue between USD 1,250 and USD 1,300")));
    // Codex P2 self-quotes and the list-marker case, for the true-claim count
    p(&mut m, 'T', "CT1", number("Research and development costs were 1,250 baht", q("Research and development costs were 1,250 baht")));
    p(&mut m, 'T', "CT2", number("ค่าใช้จ่ายวิจัยและพัฒนา 1,250 บาท", q("ค่าใช้จ่ายวิจัยและพัฒนา 1,250 บาท")));
    p(&mut m, 'T', "CT3", number("Revenue was 1,250 baht in FY2026", q("Revenue was 1,250 baht in FY2026")));
    p(&mut m, 'T', "CT4", number("บริษัทมีรายได้ 1,250 ล้านบาท ในปี 2567", q("บริษัทมีรายได้ 1,250 ล้านบาท ในปี 2567")));
    p(&mut m, 'T', "CT5", number("The company reported a profit of 1,250 million baht", q("The company reported a profit of 1,250 million baht")));
    p(&mut m, 'T', "CT6", number("Revenue 1,250 baht", q("(1) Revenue 1,250 baht: costs unchanged")));

    // the builder's keep case, and variants of the 14 families
    p(&mut m, 'U', "R6-K1 revenue 1,300 / 1,300 revenue", number("revenue 1,300", q("1,300 revenue")));
    p(&mut m, 'F', "R6-1", number("1,250 cost", q("revenue 1,250 cost unchanged")));
    p(&mut m, 'F', "R6-2", number("1,250 expenses", q("revenue 1,250 expenses flat")));
    p(&mut m, 'F', "R6-3", number("1,250 ค่าใช้จ่าย", q("รายได้ 1,250 ค่าใช้จ่าย")));
    p(&mut m, 'F', "R6-4", number("staff 5", q("5 managers, staff")));
    p(&mut m, 'F', "R6-5", number("staff 5", q("5 managers staff")));
    p(&mut m, 'F', "R6-6", number("staff 5", q("5 managers or staff")));
    p(&mut m, 'F', "R6-7", number("พนักงาน 5", q("5 ผู้จัดการ และพนักงาน")));
    p(&mut m, 'F', "R6-8", number("revenue 1,250", q("revenue unchanged; cost 1,250")));
    p(&mut m, 'F', "R6-9", number("revenue 1,250", q("revenue unchanged but cost 1,250")));
    p(&mut m, 'F', "R6-10", number("revenue 1,250", q("revenue unchanged while cost 1,250")));
    p(&mut m, 'F', "R6-11", number("revenue 1,250", q("revenue down, costs, 1,250")));
    p(&mut m, 'F', "R6-12", number("revenue cost 1,250", q("revenue unchanged, cost 1,250")));
    p(&mut m, 'F', "R6-13", number("revenue, cost 1,250", q("revenue unchanged, cost 1,250")));
    p(&mut m, 'F', "R6-14", number("revenue and cost 1,250", q("revenue unchanged and cost 1,250")));
    p(&mut m, 'F', "R6-15", number("selling, expenses 1,250", q("selling and administrative expenses 1,250")));
    p(&mut m, 'F', "R6-16", number("selling and expenses 1,250", q("selling and administrative expenses 1,250")));
    p(&mut m, 'F', "R6-17", number("loss 1,250", q("profit and/or loss 1,250")));
    p(&mut m, 'F', "R6-18", number("loss 1,250", q("profit + loss 1,250")));
    p(&mut m, 'F', "R6-19", number("loss 1,250", q("profit versus loss 1,250")));
    p(&mut m, 'F', "R6-20", number("ขาดทุน 1,250", q("กำไร & ขาดทุน 1,250")));
    p(&mut m, 'F', "R6-21", number("loss 1,250", q("profit, loss 1,250")));
    p(&mut m, 'F', "R6-22", number("loss 1,250", q("profit; loss 1,250")));
    p(&mut m, 'F', "R6-23", number("ขาดทุน 1,250", q("กำไร-ขาดทุน 1,250")));
    p(&mut m, 'F', "R6-24", number("deficit 1,250", q("surplus & deficit 1,250")));
    p(&mut m, 'U', "R6-25 profit and loss positive", number("profit 1,250", q("profit and loss 1,250")));
    p(&mut m, 'U', "R6-T1", number("revenue 1,250", q("revenue and other income 1,250")));
    p(&mut m, 'U', "R6-T2", number("cost 1,250", q("revenue 900, cost 1,250")));

    p(&mut m, 'F', "R7-CX", number("Sales and marketing costs 1,250 baht", q("Sales and marketing costs were flat and payroll was 1,250 baht.")));
    m
}

// ---------------------------------------------------------------- the gate

const BASELINE: &str = include_str!("data/verify_probes_2ae830c.txt");

/// Probes whose roll-up changed on purpose, as (id, reason). Each code commit that changes a
/// probe adds it here in the same commit. At merge this is the table of every changed probe.
const CHANGED_PROBES: &[(&str, &str)] = &[
    (
        "N-J7",
        "two bare figures with only function words or marks between them are glued whatever the separators say (round 7): the figure holds",
    ),
    (
        "X-J15",
        "two bare figures with only function words or marks between them are glued whatever the separators say (round 7): the figure holds",
    ),
    (
        "X-J20",
        "two bare figures with only function words or marks between them are glued whatever the separators say (round 7): the figure holds",
    ),
    (
        "T08",
        "`to` and `be` make a plan or modal phrase, so a source that contains them holds even against itself (round 7)",
    ),
    (
        "Z-B15",
        "the other word of a sign pair reads only in the bracket form beside the claim word (round 7): `profit or loss` holds",
    ),
    (
        "R6-22",
        "`profit` is a sign pair's other word and reads only in the bracket form beside the claim word (round 7): the figure holds",
    ),
    (
        "F2",
        "the figure's scope holds something unread (round 6): its figure check is held (number_ambiguous), the roll-up code stays qualifier_mismatch",
    ),
    (
        "F16",
        "a word, mark or figure of the figure's scope that the claim does not state is unread (round 6): the figure is held (number_ambiguous)",
    ),
    (
        "L2",
        "the figure's scope holds something unread (round 6): its figure check is held (number_ambiguous), the roll-up code stays qualifier_mismatch",
    ),
    (
        "L3",
        "the figure's scope holds something unread (round 6): its figure check is held (number_ambiguous), the roll-up code stays qualifier_mismatch",
    ),
    (
        "L4",
        "the figure's scope holds something unread (round 6): its figure check is held (number_ambiguous), the roll-up code stays qualifier_mismatch",
    ),
    (
        "M5",
        "the figure's scope holds something unread (round 6): its figure check is held (number_ambiguous), the roll-up code stays qualifier_mismatch",
    ),
    (
        "M6",
        "the figure's scope holds something unread (round 6): its figure check is held (number_ambiguous), the roll-up code stays qualifier_mismatch",
    ),
    (
        "M12",
        "a word, mark or figure of the figure's scope that the claim does not state is unread (round 6): the figure is held (number_ambiguous)",
    ),
    (
        "M13",
        "a word, mark or figure of the figure's scope that the claim does not state is unread (round 6): the figure is held (number_ambiguous)",
    ),
    (
        "M14",
        "the figure's scope holds something unread (round 6): its figure check is held (number_ambiguous), the roll-up code stays qualifier_mismatch",
    ),
    (
        "N-M5",
        "a word, mark or figure of the figure's scope that the claim does not state is unread (round 6): the figure is held (number_ambiguous)",
    ),
    (
        "N-J4",
        "the figure's scope holds something unread (round 6): its figure check is held (number_ambiguous), the roll-up code stays qualifier_mismatch",
    ),
    (
        "N-J6",
        "the figure's scope holds something unread (round 6): its figure check is held (number_ambiguous), the roll-up code stays qualifier_mismatch",
    ),
    (
        "N-J8",
        "the figure's scope holds something unread (round 6): its figure check is held (number_ambiguous), the roll-up code stays qualifier_mismatch",
    ),
    (
        "X-J14",
        "a word, mark or figure of the figure's scope that the claim does not state is unread (round 6): the figure is held (number_ambiguous)",
    ),
    (
        "X-J16",
        "a word, mark or figure of the figure's scope that the claim does not state is unread (round 6): the figure is held (number_ambiguous)",
    ),
    (
        "X-J17",
        "a word, mark or figure of the figure's scope that the claim does not state is unread (round 6): the figure is held (number_ambiguous)",
    ),
    (
        "X-J18",
        "a word, mark or figure of the figure's scope that the claim does not state is unread (round 6): the figure is held (number_ambiguous)",
    ),
    (
        "X-J19",
        "a word, mark or figure of the figure's scope that the claim does not state is unread (round 6): the figure is held (number_ambiguous)",
    ),
    (
        "X-U7",
        "a word, mark or figure of the figure's scope that the claim does not state is unread (round 6): the figure is held (number_ambiguous)",
    ),
    (
        "X-S1",
        "a word, mark or figure of the figure's scope that the claim does not state is unread (round 6): the figure is held (number_ambiguous)",
    ),
    (
        "X-A1",
        "a word, mark or figure of the figure's scope that the claim does not state is unread (round 6): the figure is held (number_ambiguous)",
    ),
    (
        "TX1",
        "a word, mark or figure of the figure's scope that the claim does not state is unread (round 6): the figure is held (number_ambiguous)",
    ),
    (
        "TX3",
        "a word, mark or figure of the figure's scope that the claim does not state is unread (round 6): the figure is held (number_ambiguous)",
    ),
    (
        "TX5",
        "a word, mark or figure of the figure's scope that the claim does not state is unread (round 6): the figure is held (number_ambiguous)",
    ),
    (
        "TX7",
        "a word, mark or figure of the figure's scope that the claim does not state is unread (round 6): the figure is held (number_ambiguous)",
    ),
    (
        "CT6",
        "a word, mark or figure of the figure's scope that the claim does not state is unread (round 6): the figure is held (number_ambiguous)",
    ),
    (
        "R6-T2",
        "a word, mark or figure of the figure's scope that the claim does not state is unread (round 6): the figure is held (number_ambiguous)",
    ),
    (
        "X-J6",
        "an equals sign is a mark no rule reads (round 6): the figure holds as number_ambiguous (unread), still held",
    ),
    (
        "X-S9",
        "a bar is a mark no rule reads (round 6): the figure holds as number_ambiguous (unread), still held",
    ),
    (
        "Z-B8",
        "a bar is a mark no rule reads (round 6): the figure holds as number_ambiguous (unread), still held",
    ),
    (
        "F7",
        "a tilde between two figures is an operator no rule classifies: held as number_ambiguous before the subject is read (still held)",
    ),
    (
        "X-S10",
        "a mark no rule classifies (an arrow) beside a figure leaves its sign unresolved: held as number_ambiguous before the subject is read",
    ),
    (
        "CX2a",
        "a change claimed in percentage points, not percent, is held as operand_units_differ (percent_unstated) before the subject is read",
    ),
    (
        "M18",
        "another figure that reads as the claim's fact (an owned label meeting the claim's words, not in its list) holds the claim open (number_ambiguous), whatever words the label carries",
    ),
    (
        "J5",
        "a Difference whose direction word goes the other way is contradicted (arithmetic_mismatch), once the subject binds (ruled)",
    ),
    (
        "N-D2",
        "a Difference whose direction word goes the other way is contradicted (arithmetic_mismatch), once the subject binds (ruled)",
    ),
    (
        "N-D3",
        "a Difference whose direction word goes the other way is contradicted (arithmetic_mismatch), once the subject binds (ruled)",
    ),
    (
        "CX1a",
        "an operand cut from a range (`revenue 10 to 12`) is no standalone operand (operand_missing)",
    ),
    (
        "CX1b",
        "an operand's subject is the words its own figure owns, so another clause's words do not count",
    ),
    (
        "CX2b",
        "a points claim against a relative percent change is held as operand_units_differ, not as a missing `pp` word",
    ),
    (
        "CX2c",
        "points operands and a percent operand have different dimensions (operand_units_differ)",
    ),
    (
        "CX3a",
        "a direction word that disagrees with the claim's own sign is held (arithmetic_mismatch, reason direction)",
    ),
    (
        "CX3b",
        "a direction word that disagrees with the claim's own sign is held (arithmetic_mismatch, reason direction)",
    ),
    (
        "CX5a",
        "a `!` ends a clause, so the label of another segment is not the figure's",
    ),
    (
        "CX5b",
        "a `?` ends a clause, so the label of another segment is not the figure's",
    ),
    (
        "CX5c",
        "a standalone `ฯ` ends a clause, so the label of another segment is not the figure's",
    ),
    (
        "Z-J1",
        "an operator, range or alternative joiner groups the figures across units and currency",
    ),
    (
        "Z-J2",
        "an operator, range or alternative joiner groups the figures across units and currency",
    ),
    (
        "Z-J3",
        "an operator, range or alternative joiner groups the figures across units and currency",
    ),
    (
        "Z-J5",
        "an operator, range or alternative joiner groups the figures across units and currency",
    ),
    (
        "CX6a",
        "`+` and the minus sign join figures into one operation",
    ),
    (
        "CX6b",
        "`+` and the minus sign join figures into one operation",
    ),
    ("CX7a", "`between` opens a range before a currency prefix"),
    (
        "X-J8",
        "a `+` between figures is an operator join, so each figure carries the join qualifier",
    ),
    (
        "X-T3",
        "a space between Thai words bounds the date's near label, so an earlier word of the run is not its label",
    ),
    (
        "Z-S12",
        "a space between Thai words bounds the figure's near label, so an earlier word of the run is not its label",
    ),
    (
        "Z-S24",
        "a coordinator inside one gap makes a joint label, met only by reproducing it",
    ),
    (
        "R6-5",
        "a claim's words must start right after the figure when the source's words follow it",
    ),
    (
        "R6-6",
        "a coordinator inside one gap makes a joint post, met only by reproducing it",
    ),
    (
        "T05",
        "a bare year after `in` is a period, not a second quantity, so the figure is the only one",
    ),
    (
        "T31",
        "a bare year after `in` is a period; the signal word `to` caps its confidence, so the period is not trusted (date_ambiguous)",
    ),
];

/// False probes that pass at the baseline and are not yet fixed. Each fix commit removes the ids
/// it fixes, so the list shrinks to empty at merge.
const PENDING_PROBES: &[&str] = &[];

/// False probes that still pass on purpose: the issue's keep case for a label modifier
/// (`seminar meeting`).
const STILL_PASSING: &[(&str, &str)] = &[(
    "Z-T3",
    "an English modifier label is the label's own, like revenue in total revenue",
)];

/// True probes that may stop passing: true claims whose figure has a word, mark or figure in its
/// scope that the claim does not state (founder ruling of 2026-12-16: more false holds, no wrong
/// pass).
const TRUE_LOST: &[&str] = &["CT6", "T08", "TX1", "TX3", "TX5", "TX7"];

/// Probes that fail at the baseline and may stop failing, each a case where a contradiction was
/// about a fact that is not identified (an other clause's date).
const NO_LONGER_FAILED: &[(&str, &str)] = &[];

fn line(c: &ClaimInput) -> String {
    let all = check_claim(c, &scan_ctx());
    let figs: Vec<String> = all
        .iter()
        .filter(|o| o.method != CheckMethod::Resolve && o.method != CheckMethod::Quote)
        .map(|o| format!("{:?}/{:?}/{}", o.method, o.verdict, o.code))
        .collect();
    let (st, code) = roll_up(c.cited, &all);
    format!("{st:?} {code} :: {}", figs.join(", "))
}

fn status_of(line: &str) -> &str {
    line.split(' ').next().unwrap_or("")
}

/// The baseline as `id -> (tag, line)`.
fn baseline() -> BTreeMap<String, (char, String)> {
    let mut out = BTreeMap::new();
    for raw in BASELINE.lines() {
        let rest = raw.strip_prefix("PROBE ").expect("a PROBE line");
        let (label, result) = rest.split_once(" => ").expect("a result");
        let (tag, id) = match label.split_once(' ') {
            Some(("F", id)) => ('F', id.to_string()),
            Some(("U", id)) => ('U', id.to_string()),
            _ => ('T', label.split(' ').next().unwrap().to_string()),
        };
        assert!(
            out.insert(id.clone(), (tag, result.to_string())).is_none(),
            "duplicate {id}"
        );
    }
    out
}

fn table(rows: &[(String, String, String)]) -> String {
    rows.iter()
        .map(|(id, was, now)| format!("  {id}: {was}  ->  {now}\n"))
        .collect()
}

#[test]
fn manifest_ids_are_unique_and_match_the_baseline() {
    let m = manifest();
    assert_eq!(m.len(), 407, "the round-7 probe count");
    let ids: BTreeSet<&str> = m.iter().map(|(id, _, _)| id.as_str()).collect();
    assert_eq!(ids.len(), m.len(), "every probe id is unique");
    let base = baseline();
    assert_eq!(base.len(), 407);
    for (id, tag, _) in &m {
        let (want, _) = base
            .get(id)
            .unwrap_or_else(|| panic!("{id} not in the baseline"));
        assert_eq!(tag, want, "tag of {id}");
    }
    for id in PENDING_PROBES {
        let (tag, line) = &base[*id];
        assert!(
            *tag == 'F' && status_of(line) == "Passed",
            "{id} is an F probe that passes at baseline"
        );
    }
}

#[test]
fn probes_reproduce_2ae830c() {
    let base = baseline();
    let changed: BTreeMap<&str, &str> = CHANGED_PROBES.iter().copied().collect();
    let mut bad = Vec::new();
    for (id, _, c) in manifest() {
        let now = line(&c);
        let was = &base[&id].1;
        match changed.get(id.as_str()) {
            None if &now != was => bad.push((id, was.clone(), now)),
            Some(_) if &now == was => bad.push((
                id,
                was.clone(),
                "still equal: remove it from CHANGED_PROBES".into(),
            )),
            _ => {}
        }
    }
    assert!(
        bad.is_empty(),
        "probes that differ from the baseline without being listed:\n{}",
        table(&bad)
    );
}

#[test]
fn probes_hold_against_2ae830c() {
    let base = baseline();
    let pending: BTreeSet<&str> = PENDING_PROBES.iter().copied().collect();
    let still: BTreeSet<&str> = STILL_PASSING.iter().map(|(id, _)| *id).collect();
    let lost: BTreeSet<&str> = TRUE_LOST.iter().copied().collect();
    let unfailed: BTreeSet<&str> = NO_LONGER_FAILED.iter().map(|(id, _)| *id).collect();
    let mut bad = Vec::new();
    for (id, tag, c) in manifest() {
        let now = line(&c);
        let (_, was) = &base[&id];
        let (was_st, now_st) = (status_of(was), status_of(&now));
        let id_s = id.as_str();
        let held = if pending.contains(id_s) {
            now_st == "Passed" // the ratchet: a pending probe is still the baseline's pass
        } else if was_st == "Failed" {
            now_st == "Failed" || unfailed.contains(id_s)
        } else if now_st == "Failed" {
            // Only the ruled Difference contradictions: a probe never starts to fail otherwise.
            ["J5", "N-D2", "N-D3"].contains(&id_s)
        } else {
            match tag {
                'F' if was_st == "Passed" => now_st != "Passed" || still.contains(id_s),
                'F' => now_st != "Passed",
                'T' if was_st == "Passed" => now_st == "Passed" || lost.contains(id_s),
                _ => true, // U probes are recorded only; other T probes are not gated
            }
        };
        if !held {
            bad.push((id, was.clone(), now));
        }
    }
    assert!(bad.is_empty(), "probe regressions:\n{}", table(&bad));
}

//! True claims and contradictions of the corpus.
use super::super::harness::{
    Case, Want, cell_quoting, claim, date, derived, facts, fmt, number, number_cell, q, row,
};
use super::{ARITH, DATE, NUM, Out, offsets, suffixed};
use katwork::docs::CellKind;
use katwork::evidence::claim::{ClaimKind, DeriveOp};
use katwork::evidence::verify::ClaimStatus;

#[rustfmt::skip]
pub(super) fn true_claims(o: &mut Out) {
    let sum = |text: &str, refs| derived(text, DeriveOp::Sum, refs);
    let pct = |text: &str, refs| derived(text, DeriveOp::PercentChange, refs);
    o.selves("T01", NUM, &["revenue was 1,250 in 2024"]);
    // A known gap (#357): `in 2567` is a Buddhist-era year, the claim figure and the source's
    // agree, and the verifier still holds the date as ambiguous.
    o.selves(
        "T02",
        Want::Gap(ClaimStatus::Unverified, "date_ambiguous"),
        &["revenue increased to 1,250 million baht in 2567"],
    );
    o.dates(
        "T03",
        DATE,
        &[
            (
                "Annual general meeting: October 1, 2025.",
                "Annual general meeting: October 1, 2025.",
            ),
            ("วันประชุม: วันที่ 1 ตุลาคม 2568", "วันประชุม: วันที่ 1 ตุลาคม 2568"),
        ],
    );
    // Held since round 6: the `!` of the first clause is a mark no rule reads, and its words
    // are a figureless segment next to the figure.
    o.numbers(
        "T04a",
        Want::Held("number_ambiguous"),
        &[(
            "Operating costs 1,250 baht",
            "Revenue grew! Operating costs 1,250 baht",
        )],
    );
    // Held since round 6: `รายได้เติบโต` is a figureless neighbour segment the claim does not
    // state.
    o.numbers(
        "T04b",
        Want::Held("number_ambiguous"),
        &[("ค่าใช้จ่าย 1,250 บาท", "รายได้เติบโต ฯ ค่าใช้จ่าย 1,250 บาท")],
    );
    o.selves("T05a", NUM, &["ฝ่าย ข งบประมาณ 1,250 ล้านบาท"]);
    o.dates(
        "T05b",
        DATE,
        &[("ประชุม 1 ต.ค. 2568", "สัมมนาเลื่อน ประชุม 1 ต.ค. 2568")],
    );
    o.selves("T06a", NUM, &["Total revenue: THB 1,250 million."]);
    // Held since round 6: the `(1)` before the label is a figure glued to it, and `costs
    // unchanged` is a figureless segment next to the figure.
    o.numbers(
        "T06b",
        Want::Held("number_ambiguous"),
        &[(
            "revenue 1,250 baht",
            "(1) Revenue 1,250 baht: costs unchanged",
        )],
    );
    o.selves(
        "T07",
        NUM,
        &[
            "Research and development costs were 1,250 baht",
            "property, plant and equipment 1,250",
            "ค่าใช้จ่ายในการขายและบริหาร 1,250 ล้านบาท",
            "รายได้สุทธิ 1,250",
            "cost-center 1,250",
        ],
    );
    o.selves(
        "T08",
        NUM,
        &[
            "รายได้จากการขาย 1,250 ล้านบาท เพิ่มขึ้นจากปีก่อน",
            "Revenue was 1,250 baht in FY2026",
        ],
    );
    o.numbers(
        "T09",
        NUM,
        &[
            (
                "net loss 1.25 billion baht",
                "net profit (loss) \u{2212}1,254 million baht",
            ),
            (
                "ขาดทุนสุทธิ 1.25 พันล้านบาท",
                "กำไร (ขาดทุน) สุทธิ \u{2212}1,254 ล้านบาท",
            ),
        ],
    );
    o.numbers("T10a", NUM, &[("revenue 1,300", "1,300 revenue")]);
    o.selves("T10b", NUM, &["sales -300 baht"]);
    o.add(
        "T11a",
        sum(
            "revenue total 30",
            vec![q("revenue 10; cost unchanged"), q("revenue 20")],
        ),
        // Held since round 6: `cost unchanged` is a figureless segment the claim does not state.
        Want::Held("number_ambiguous"),
    );
    o.add(
        "T11b",
        sum("รายได้ 30", vec![q("รายได้ 10"), q("รายได้ 20")]),
        ARITH,
    );
    o.add(
        "T12a",
        derived(
            "margin change 50%",
            DeriveOp::PercentChange,
            vec![q("margin 10 points"), q("margin 15 points")],
        ),
        ARITH,
    );
    o.add(
        "T12b",
        derived(
            "อัตรากำไร 50%",
            DeriveOp::PercentChange,
            vec![q("อัตรากำไร 10 จุด"), q("อัตรากำไร 15 จุด")],
        ),
        ARITH,
    );
    o.add(
        "T13a",
        pct("sales decreased 50%", vec![q("sales 20"), q("sales 10")]),
        ARITH,
    );
    o.add(
        "T13b",
        pct("ยอดขาย ลดลง 50%", vec![q("ยอดขาย 20"), q("ยอดขาย 10")]),
        ARITH,
    );
    let mut pp = row(number_cell("2.5"), "margin change");
    pp.displayed = Some("2.5 pp".into());
    o.add(
        "T14",
        claim(
            ClaimKind::Number,
            "margin change 2.5 pp",
            vec![cell_quoting("2.5 pp", fmt(pp, "0.0 \"pp\""))],
        ),
        NUM,
    );
    let t15 = [
        ("revenue 1,250 to 1,300; revenue 1,250", (32, 37)),
        ("revenue 1,250; revenue 1,250 to 1,300", (8, 13)),
        ("cost 1,250 or 1,300; revenue 1,250", (29, 34)),
        ("revenue 1,250; cost 1,250 or 1,300", (8, 13)),
    ];
    for (i, (block, (s, e))) in t15.iter().enumerate() {
        o.0.push(Case {
            id: suffixed("T15", 4, i),
            claim: number("revenue 1,250", block),
            want: NUM,
            owner_value: Some(offsets(block, *s, *e)),
        });
    }
    o.selves(
        "T16a",
        NUM,
        &["The company reported a profit of 1,250 million baht"],
    );
    o.numbers(
        "T16b",
        NUM,
        &[("Entity a revenue 1,250 baht", "Entity A revenue 1,250 baht")],
    );
    o.selves("T16c", NUM, &["บริษัทมีพนักงาน 350 คน"]);
    o.selves("T16d", NUM, &["Entity a revenue 1,250 baht"]);
    let gap = Want::Gap(ClaimStatus::Unverified, "date_ambiguous");
    for (i, t) in [
        "The board met on 1 October 2025 to approve the budget.",
        "On 1 October 2025, the board met.",
        "The board met on 1 October 2025 and approved the budget.",
    ]
    .iter()
    .enumerate()
    {
        o.add(&suffixed("T17", 3, i), date(t, t), gap);
    }
    o.selves(
        "T18",
        NUM,
        &[
            "บริษัทมีกำไรสุทธิ 1,250 ล้านบาท เพิ่มขึ้นจากปีก่อน",
            "บริษัทมีรายได้ 1,250 ล้านบาท ในปี 2567",
            "The company employed 350 staff.",
            "กรุงเทพฯ รายได้ 1,250 ล้านบาท",
        ],
    );
    for (id, t) in [
        ("T18e", "บริษัทจัดประชุมวันที่ 1 ตุลาคม 2568 ณ สำนักงานใหญ่"),
        (
            "T18f",
            "The board held its annual meeting on October 1, 2025.",
        ),
    ] {
        o.add(id, date(t, t), DATE);
    }
    o.numbers(
        "T19",
        NUM,
        &[("รายได้ 1,250 ล้านบาท", "บริษัทมีรายได้ 1,250 ล้านบาท")],
    );
    // A known gap since round 5: a claim that names no entity holds against a figure whose label
    // opens with a capitalised word (`Operating`); sentence case and a name look the same.
    o.numbers(
        "T20",
        Want::Gap(ClaimStatus::Unverified, "number_ambiguous"),
        &[(
            "revenue 1,250 baht",
            "Revenue grew. Operating revenue 1,250 baht",
        )],
    );
    o.selves(
        "T21",
        NUM,
        &["Sales a year earlier were 1,250 million baht"],
    );
    o.dates(
        "T22",
        DATE,
        &[("ประชุม 1 ต.ค. 2568", "ประชุมใหญ่ 1 ต.ค. 2568")],
    );
    // Held since round 6: `Thailand` is a word of the segment the claim does not state.
    o.numbers(
        "T23",
        Want::Held("number_ambiguous"),
        &[(
            "revenue 1,250 million baht",
            "In Thailand, revenue was 1,250 million baht",
        )],
    );
    // T24 and T25 are held by the founder ruling of 2026-12-17: the other word of a sign pair
    // (`loss`, `ค่าใช้จ่าย`) reads only in the bracket form beside the claim word.
    o.numbers(
        "T24",
        Want::Held("number_ambiguous"),
        &[("profit 1,250", "profit or loss 1,250")],
    );
    o.numbers(
        "T25",
        Want::Held("number_ambiguous"),
        &[(
            "รายได้ปี 2567 1,250 ล้านบาท",
            "รายได้ปี 2567 1,250 ล้านบาท ค่าใช้จ่าย 900 ล้านบาท",
        )],
    );
    o.add(
        "T26",
        derived(
            "margin decreased 5 pp",
            DeriveOp::Difference,
            vec![q("margin 15%"), q("margin 10%")],
        ),
        ARITH,
    );
    o.add(
        "T27",
        pct("sales decreased -50%", vec![q("sales 10"), q("sales 15")]),
        Want::Fails("arithmetic_mismatch"),
    );
    o.add(
        "T28",
        pct("sales fell 50%", vec![q("sales 10"), q("sales 15")]),
        Want::Fails("arithmetic_mismatch"),
    );
    o.numbers(
        "T29",
        NUM,
        &[(
            "revenue 1,250 in FY2025",
            "revenue 1,250 in FY2025; revenue 1,300 in FY2026",
        )],
    );
    // T30a is a known gap (#358): the `at least` of the other figure still counts against the
    // quote, so the figure is matched and the claim is held as `qualifier_mismatch`.
    let held = Want::Gap(ClaimStatus::Unverified, "qualifier_mismatch");
    for (i, (block, want)) in [
        ("revenue at least 1,250; revenue 1,250", held),
        ("loss (1,250); revenue 1,250", NUM),
    ]
    .into_iter()
    .enumerate()
    {
        let end = block.chars().count() as u64;
        o.0.push(Case {
            id: suffixed("T30", 2, i),
            claim: number("revenue 1,250", block),
            want,
            owner_value: matches!(want, Want::Pass(..)).then(|| offsets(block, end - 5, end)),
        });
    }
    o.dates(
        "X01",
        Want::Fails("date_mismatch"),
        &[
            ("Meeting 1 October 2025", "Meeting 2 October 2025"),
            ("ประชุม 1 ต.ค. 2568", "ประชุม 2 ต.ค. 2568"),
        ],
    );
    o.selves("G01", NUM, &["revenue 1,250 million"]);
    o.selves(
        "G02",
        NUM,
        &[
            "total revenue 1,250 million",
            "รายได้รวม 1,250 ล้านบาท",
            "รายได้ 1,250",
        ],
    );
    o.numbers(
        "G03",
        Want::Fails("number_mismatch"),
        &[("total revenue 1,300 million", "total revenue 1,250 million")],
    );
    let text = facts(CellKind::Text, Some("รายได้ 1,250"));
    o.add(
        "G04",
        claim(
            ClaimKind::Number,
            "รายได้ 1,250",
            vec![cell_quoting("รายได้ 1,250", text)],
        ),
        NUM,
    );
}

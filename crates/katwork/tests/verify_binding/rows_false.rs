//! False claims of the corpus: they must never pass.
use super::super::harness::{
    Want, cell_quoting, claim, derived, fmt, in_block, number_cell, number_in, q, row,
};
use super::{Out, SUBJECT};
use katwork::evidence::claim::{ClaimKind, DeriveOp};
use katwork::evidence::verify::ClaimStatus;

#[rustfmt::skip]
pub(super) fn false_claims(o: &mut Out) {
    let sum = |text: &str, refs| derived(text, DeriveOp::Sum, refs);
    let pct = |text: &str, refs| derived(text, DeriveOp::PercentChange, refs);
    o.add(
        "F01",
        sum(
            "revenue total 30",
            vec![in_block("revenue 10", "revenue 10 to 12"), q("revenue 20")],
        ),
        Want::Held("operand_missing"),
    );
    o.add(
        "TH-F01",
        sum(
            "รายได้ 30",
            vec![in_block("รายได้ 10", "รายได้ 10 ถึง 12"), q("รายได้ 20")],
        ),
        Want::Held("operand_missing"),
    );
    o.add(
        "F02",
        sum(
            "revenue total 30",
            vec![q("revenue grew; cost 10"), q("revenue 20")],
        ),
        SUBJECT,
    );
    o.add(
        "TH-F02",
        sum("รายได้ 30", vec![q("รายได้เพิ่มขึ้น; ค่าใช้จ่าย 10"), q("รายได้ 20")]),
        SUBJECT,
    );
    o.add(
        "F03",
        pct(
            "margin change 50 points",
            vec![q("margin 10 points"), q("margin 15 points")],
        ),
        Want::Held("operand_units_differ"),
    );
    o.add(
        "TH-F03",
        pct(
            "อัตรากำไร 50 จุด",
            vec![q("อัตรากำไร 10 จุด"), q("อัตรากำไร 15 จุด")],
        ),
        Want::Held("operand_units_differ"),
    );
    o.add(
        "F04a",
        pct("sales increased -50%", vec![q("sales 20"), q("sales 10")]),
        Want::Held("arithmetic_mismatch"),
    );
    o.add(
        "F04b",
        pct(
            "ยอดขาย เพิ่มขึ้น \u{2212}50%",
            vec![q("ยอดขาย 20"), q("ยอดขาย 10")],
        ),
        Want::Held("arithmetic_mismatch"),
    );
    // The `!` and `?` between the clauses are marks no rule reads (round 6): the figure holds as
    // unread, not as a subject the source lacks. Still a hold.
    o.numbers(
        "F05",
        Want::Held("number_ambiguous"),
        &[
            (
                "revenue 1,250 baht",
                "Revenue grew! Operating costs 1,250 baht",
            ),
            (
                "revenue 1,250 baht",
                "Revenue grew? Operating costs 1,250 baht",
            ),
        ],
    );
    o.numbers(
        "F05c",
        SUBJECT,
        &[("รายได้ 1,250 บาท", "รายได้เติบโต ฯ ค่าใช้จ่าย 1,250 บาท")],
    );
    o.numbers(
        "F06",
        Want::Joined("operator"),
        &[
            ("revenue 1,250 baht", "revenue 1,250 baht + 300 baht"),
            ("revenue 1,250 baht", "revenue 1,250 baht \u{2212} 300 baht"),
        ],
    );
    o.numbers(
        "TH-F06",
        Want::Joined("operator"),
        &[("รายได้ 1,250 บาท", "รายได้ 1,250 บาท + 300 บาท")],
    );
    o.numbers(
        "F07",
        Want::Joined("range"),
        &[(
            "revenue 1,250 baht",
            "revenue between THB 1,250 and 1,300 baht",
        )],
    );
    o.numbers(
        "TH-F07",
        Want::Joined("range"),
        &[("รายได้ 1,250 บาท", "รายได้ระหว่าง 1,250 บาท และ 1,300 บาท")],
    );
    o.numbers("F08", SUBJECT, &[("รายได้ 1,250", "รายได้คงที่ ค่าใช้จ่าย 1,250")]);
    o.dates(
        "F09",
        SUBJECT,
        &[("สัมมนา 1 ต.ค. 2568", "สัมมนาเลื่อน ประชุม 1 ต.ค. 2568")],
    );
    o.numbers(
        "F10",
        Want::Joined("operator"),
        &[
            (
                "revenue 1,250 baht",
                "revenue 1,250 baht multiplied with 300 baht",
            ),
            ("revenue 1,250 baht", "revenue 1,250 baht added to 300 baht"),
            ("รายได้ 1,250 บาท", "รายได้ 1,250 บาท บวกกับ 300 บาท"),
            ("รายได้ 1,250 บาท", "รายได้ 1,250 บาท หารด้วย 300 บาท"),
            ("revenue 1,250", "revenue 1,250 multiplied with 2"),
            ("revenue 1,250", "revenue 1,250 added to 1,300"),
            ("รายได้ 1,250", "รายได้ 1,250 หารด้วย 2"),
        ],
    );
    o.numbers(
        "F11",
        SUBJECT,
        &[(
            "revenue 1,250 in 2024",
            "revenue 1,250; warehouse code 2024",
        )],
    );
    o.numbers(
        "F12",
        SUBJECT,
        &[
            ("รายได้ 1,250", "รายได้สุทธิ 1,250"),
            ("กำไร 1,250", "กำไรขั้นต้น 1,250"),
        ],
    );
    o.numbers(
        "F13",
        SUBJECT,
        &[
            ("cost 1,250", "cost-center 1,250"),
            ("cost 1,250", "revenue and cost 1,250"),
        ],
    );
    o.numbers("TH-F13", SUBJECT, &[("ต้นทุน 1,250", "รายได้และต้นทุน 1,250")]);
    o.numbers(
        "F14",
        SUBJECT,
        &[
            ("revenue and cost 1,250", "revenue unchanged and cost 1,250"),
            (
                "Sales and marketing costs 1,250 baht",
                "Sales and marketing costs were flat and payroll was 1,250 baht.",
            ),
            ("staff 5", "5 managers or staff"),
        ],
    );
    o.numbers(
        "TH-F14",
        SUBJECT,
        &[("รายได้และต้นทุน 1,250", "รายได้คงที่และต้นทุน 1,250")],
    );
    // A claim that skips a word of the source's label does not read the label across it.
    o.numbers(
        "TH-F14b",
        SUBJECT,
        &[
            ("ที่ดิน อาคาร 1,250 บาท", "ที่ดิน คงที่ อาคาร 1,250 บาท"),
            ("ขาย การตลาด 1,250 บาท", "ขาย คงที่ การตลาด 1,250 บาท"),
        ],
    );
    o.dates(
        "F15",
        SUBJECT,
        &[(
            "Meeting 1 October 2025",
            "Meeting postponed; deadline 2 October 2025",
        )],
    );
    let pp = || {
        let mut c = row(number_cell("2.5"), "margin change");
        c.displayed = Some("2.5 pp".into());
        fmt(c, "0.0 \"pp\"")
    };
    o.add(
        "F16",
        claim(
            ClaimKind::Number,
            "margin change 2.5",
            vec![cell_quoting("2.5 pp", pp())],
        ),
        Want::Held("scale_unstated"),
    );
    o.numbers(
        "F17",
        SUBJECT,
        &[(
            "รายได้ 1,250 ล้านบาท เพิ่มขึ้น",
            "รายได้ 1,250 ล้านบาท ค่าใช้จ่ายเพิ่มขึ้น",
        )],
    );
    o.numbers(
        "F18",
        SUBJECT,
        &[(
            "รายได้ปี 2567 1,250 ล้านบาท",
            "รายได้ 1,250 ล้านบาท ค่าใช้จ่ายปี 2567",
        )],
    );
    o.numbers(
        "F19",
        SUBJECT,
        &[(
            "Revenue was 1,250 baht in Europe",
            "Global revenue 1,250 baht Europe revenue 900 baht in FY2026",
        )],
    );
    o.numbers(
        "TH-F19",
        SUBJECT,
        &[(
            "รายได้ 1,250 บาท ยุโรป",
            "รายได้ทั่วโลก 1,250 บาท ยุโรป รายได้ 900 บาท",
        )],
    );
    o.numbers(
        "F20",
        SUBJECT,
        &[(
            "Operating loss 1,250",
            "Profit (loss) held steady and operating loss provision was (1,250)",
        )],
    );
    o.numbers(
        "F20b",
        Want::Held("sign_differs"),
        &[(
            "Operating loss 1,250",
            "Profit (loss) held steady. Operating loss was (1,250)",
        )],
    );
    o.numbers(
        "TH-F20",
        SUBJECT,
        &[(
            "ขาดทุนจากการดำเนินงาน 1,250",
            "กำไร (ขาดทุน) คงที่ และค่าเผื่อขาดทุนจากการดำเนินงาน (1,250)",
        )],
    );
    o.numbers(
        "F21",
        SUBJECT,
        &[(
            "Entity a revenue was 1,250 baht",
            "For our only operating entity a revenue figure of 1,250 baht was reported (Entity B).",
        )],
    );
    o.numbers(
        "F22",
        Want::Held("sign_differs"),
        &[
            ("loss 1,250", "profit [loss] 1,250"),
            ("loss 1,250", "profit and/or loss 1,250"),
            ("loss 1,250", "profit + loss 1,250"),
            ("ขาดทุน 1,250", "กำไร-ขาดทุน 1,250"),
        ],
    );
    o.add(
        "F23",
        number_in(
            "Revenue 1,250 baht",
            "Revenue 1,250 baht",
            "Revenue 1,250 baht or more",
        ),
        Want::Gap(ClaimStatus::Unverified, "qualifier_mismatch"),
    );
    o.numbers("F24", SUBJECT, &[("staff 5", "5 managers staff")]);
    o.numbers(
        "F25",
        SUBJECT,
        &[
            (
                "Property, plant and equipment 1,250 baht",
                "Property, plant and equipment were unchanged, salaries were 1,250 baht.",
            ),
            (
                "ที่ดิน อาคารและอุปกรณ์ 1,250 บาท",
                "ที่ดิน อาคารและอุปกรณ์คงที่ และเงินเดือน 1,250 บาท",
            ),
        ],
    );
    o.dates(
        "F26",
        SUBJECT,
        &[("ยอดขาย 1 ต.ค. 2568", "ยอดขาย 350 ล้านบาท ประชุม 1 ต.ค. 2568")],
    );
    o.numbers(
        "F27",
        SUBJECT,
        &[("costs rose 1,250", "revenue and costs rose; staff 1,250")],
    );
    o.numbers(
        "F05d",
        Want::Held("number_ambiguous"),
        &[(
            "Revenue grew! Operating costs 1,250 baht",
            "Revenue fell! Operating costs 1,250 baht; payroll grew.",
        )],
    );
    // A word after the year leaves it a quantity (`2024 print`), so the claim's period has no
    // period of the source to meet; reading it as a year would pass these.
    o.numbers(
        "F11b",
        Want::Held("subject_not_in_source"),
        &[
            ("ads 1,250 in 2024", "ads 1,250 in 2024 print publications"),
            (
                "revenue 1,250 in 2024",
                "revenue 1,250 in 2024 print edition",
            ),
        ],
    );
    o.numbers(
        "F11c",
        Want::Held("subject_not_in_source"),
        &[(
            "ads 1,250 in 2024",
            "The campaign placed 1,250 ads in 2024 print publications",
        )],
    );
    o.numbers(
        "F18b",
        SUBJECT,
        &[(
            "revenue 1,250 in FY2026",
            "revenue 1,250; costs 900 in FY2026",
        )],
    );
    o.numbers(
        "F19b",
        SUBJECT,
        &[(
            "costs 900 baht in Europe",
            "Global revenue 1,250 baht in Europe 900 baht costs",
        )],
    );
    o.numbers(
        "F21b",
        SUBJECT,
        &[("Entity A revenue 1,250", "Entity B Plan A revenue 1,250")],
    );
    o.numbers(
        "F29",
        SUBJECT,
        &[(
            "revenue 1,250 baht",
            "Revenue unchanged: May expenses reached 1,250 baht",
        )],
    );
    o.numbers(
        "F30",
        Want::Held("number_ambiguous"),
        &[("revenue 1,250", "revenue 1,250; revenue 1,300")],
    );
    o.add(
        "F31",
        number_in("margin 2.5", "margin 2.5", "margin 2.5 pp"),
        Want::Held("quote_cuts_number"),
    );
    o.add(
        "F32",
        sum(
            "margin total 5",
            vec![in_block("margin 2.5", "margin 2.5 pp"), q("margin 2.5")],
        ),
        Want::Held("quote_cuts_number"),
    );
    o.add(
        "F33",
        sum(
            "margin total 15 points",
            vec![q("margin 10 points"), q("margin 5%")],
        ),
        Want::Held("operand_units_differ"),
    );
    o.numbers(
        "F28",
        SUBJECT,
        &[
            ("ทุน 1,250", "ขาดทุน 1,250"),
            ("ทุน 1,250", "ต้นทุน 1,250"),
            ("บริหาร 1,250", "ค่าใช้จ่ายการบริหาร 1,250"),
            ("ดิน 1,250", "ที่ดิน 1,250"),
        ],
    );
}

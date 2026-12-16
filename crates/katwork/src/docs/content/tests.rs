use super::*;
use crate::docs::admission::{admit_docx, admit_pdf, admit_xlsx};
use serde_json::json;

fn id() -> CitationId {
    CitationId::new()
}

fn claim(text: &str) -> Inline {
    Inline::Claim(ClaimInline {
        claim: ClaimSpec {
            text: text.into(),
            kind: ClaimKind::Number,
            cite: vec![id()],
            derive: None,
        },
    })
}

fn doc(blocks: Vec<ContentBlock>) -> WrittenContent {
    WrittenContent::Doc(DocContent {
        title: None,
        blocks,
    })
}

fn texts(content: &WrittenContent) -> Vec<(String, String, u32)> {
    uncited_claims(content)
        .unwrap()
        .into_iter()
        .map(|f| (f.claim.text, f.claim.location, f.after_claims))
        .collect()
}

#[test]
fn a1_names() {
    assert_eq!(a1(0, 0), "A1");
    assert_eq!(a1(1, 1), "B2");
    assert_eq!(a1(0, 25), "Z1");
    assert_eq!(a1(0, 26), "AA1");
    assert_eq!(a1(0, 701), "ZZ1");
    assert_eq!(a1(0, 702), "AAA1");
    assert_eq!(a1(1_048_575, 16_383), "XFD1048576");
}

#[test]
fn number_grammar() {
    for ok in ["0", "-0", "5", "1250", "-12.50", "0.001", "123456789"] {
        assert!(number_ok(ok), "{ok}");
    }
    for bad in [
        "", "1e5", "+5", ".5", "5.", "007", "1,234", "๑๒", "NaN", "inf", "-", "1.2.3", " 1",
    ] {
        assert!(!number_ok(bad), "{bad}");
    }
    assert!(!number_ok(&"9".repeat(400)));
    assert_eq!(significant_digits("1000"), 1);
    assert_eq!(significant_digits("0.00120"), 2);
    assert_eq!(significant_digits("1234567890123456"), 16);
}

#[test]
fn clean_text_makes_text_writable() {
    assert_eq!(
        clean_text("a\0b\u{1}c\u{B}d\u{FFFE}e\r\nf\tg\u{200B}ก"),
        "a\u{FFFD}b\u{FFFD}c\u{FFFD}d\u{FFFD}e f g\u{200B}ก"
    );
}

#[test]
fn uncited_figures_split_across_inlines_are_found() {
    let content = doc(vec![ContentBlock::Paragraph {
        text: vec![Inline::Text("งบ 3,45".into()), Inline::Text("0 บาท".into())],
    }]);
    let found = texts(&content);
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(found[0].0.contains("3,450"), "{found:?}");
    assert_eq!(found[0].1, "block:1");
}

#[test]
fn ordinals_and_years_are_not_uncited_numbers() {
    let content = doc(vec![ContentBlock::Paragraph {
        text: vec![Inline::Text("วาระที่ 3".into())],
    }]);
    assert!(texts(&content).is_empty());
    let years = doc(vec![ContentBlock::Paragraph {
        text: vec![Inline::Text("ปี 2567".into())],
    }]);
    assert!(
        uncited_claims(&years)
            .unwrap()
            .iter()
            .all(|f| f.claim.kind == ClaimKind::Date)
    );
}

#[test]
fn ordinals_interleave_cited_and_uncited() {
    let content = doc(vec![ContentBlock::Paragraph {
        text: vec![
            claim("1"),
            Inline::Text(" งบประมาณ 3,450 บาท ".into()),
            claim("2"),
        ],
    }]);
    let uncited = uncited_claims(&content).unwrap();
    assert_eq!(uncited.len(), 1);
    assert_eq!(uncited[0].after_claims, 1);
    assert_eq!(cited_ordinals(2, &uncited), vec![1, 3]);
    assert_eq!(number_uncited(uncited)[0].ordinal, 2);
    // Two uncited figures before any claim.
    let content = doc(vec![
        ContentBlock::Paragraph {
            text: vec![Inline::Text("ยอด 1,250 บาท และ 3,400 บาท".into())],
        },
        ContentBlock::Paragraph {
            text: vec![claim("x")],
        },
    ]);
    let uncited = uncited_claims(&content).unwrap();
    assert_eq!(uncited.len(), 2);
    assert_eq!(cited_ordinals(1, &uncited), vec![3]);
    let numbered = number_uncited(uncited);
    assert_eq!((numbered[0].ordinal, numbered[1].ordinal), (1, 2));
}

#[test]
fn figures_in_title_lists_tables_cells_and_sheet_names() {
    let content = WrittenContent::Doc(DocContent {
        title: Some("รายงานงบ 9,999 บาท".into()),
        blocks: vec![
            ContentBlock::List {
                ordered: true,
                items: vec![vec![Inline::Text("ค่าใช้จ่าย 1,200 บาท".into())]],
            },
            ContentBlock::Table {
                header: vec![vec![Inline::Text("หัว".into())]],
                rows: vec![vec![vec![Inline::Text("รวม 4,500 บาท".into())]]],
            },
        ],
    });
    let found: Vec<String> = texts(&content).into_iter().map(|t| t.1).collect();
    assert_eq!(found, vec!["block:0", "block:1", "block:2"]);
    let sheets = WrittenContent::Sheets(vec![SheetSpec {
        name: "งบ 9,999 บาท".into(),
        rows: vec![
            vec![CellSpec::Empty],
            vec![
                CellSpec::Empty,
                CellSpec::Number(NumberCell {
                    number: "9999".into(),
                }),
            ],
            vec![CellSpec::Empty, CellSpec::Text("งบ 3,450 บาท".into())],
        ],
    }]);
    let found: Vec<String> = texts(&sheets).into_iter().map(|t| t.1).collect();
    assert_eq!(
        found,
        vec![
            "sheet:งบ 9,999 บาท",
            "cell:งบ 9,999 บาท!B2",
            "cell:งบ 9,999 บาท!B3"
        ]
    );
}

#[test]
fn uncited_window_cuts_at_graphemes() {
    // A combining mark sits exactly where a code-point cut would split its cluster.
    let left = format!("{}{}", "ก".repeat(2), "กี".repeat(16));
    let run = format!("{left} 1,250 บาท");
    let found = texts(&doc(vec![ContentBlock::Paragraph {
        text: vec![Inline::Text(run.clone())],
    }]));
    assert_eq!(found.len(), 1);
    let text = &found[0].0;
    assert!(text.contains("1,250"));
    assert!(!text.starts_with('\u{0E35}'), "{text}");
    assert!(run.contains(text.as_str()));
    assert!(text.chars().count() <= 5 + 2 * UNCITED_CONTEXT);
}

#[test]
fn grammar_refuses_locators_and_unknown_fields() {
    let cite = id();
    for bad in [
        json!({"blocks":[{"type":"paragraph","text":[{"claim":{"text":"1","kind":"number","cite":[cite],"page":3}}]}]}),
        json!({"blocks":[{"type":"paragraph","text":[{"claim":{"text":"1","kind":"number","cite":[cite]},"page":3}]}]}),
        json!({"blocks":[{"type":"paragraph","text":[],"page":1}]}),
        json!({"blocks":[{"type":"image","src":"x"}]}),
        json!({"blocks":[],"file":"x"}),
        json!({"blocks":[{"type":"paragraph","text":[{"link":"http://x"}]}]}),
    ] {
        assert!(
            serde_json::from_value::<DocContent>(bad.clone()).is_err(),
            "{bad}"
        );
    }
    for bad in [
        json!({"name":"S","rows":[[{"number":"1","cell":"A1"}]]}),
        json!({"name":"S","rows":[[{"formula":"=1"}]]}),
        json!({"name":"S","rows":[[1]]}),
    ] {
        assert!(
            serde_json::from_value::<SheetSpec>(bad.clone()).is_err(),
            "{bad}"
        );
    }
    let ok: SheetSpec =
        serde_json::from_value(json!({"name":"S","rows":[[null,"x",{"number":"1"}]]})).unwrap();
    assert_eq!(ok.rows[0][0], CellSpec::Empty);
}

#[test]
fn content_round_trips_through_serde() {
    let cite = id();
    let value = json!({"title":"T","blocks":[
        {"type":"heading","level":1,"text":["H"]},
        {"type":"paragraph","text":["a",{"claim":{"text":"1","kind":"number","cite":[cite],"derive":{"op":"sum","args":[0,0]}}}]},
        {"type":"list","ordered":false,"items":[["x"]]},
        {"type":"table","header":[["h"]],"rows":[[["c"]]]}]});
    let content: DocContent = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(serde_json::to_value(&content).unwrap(), value);
}

#[test]
fn claim_bounds() {
    let check = |claim: ClaimSpec| {
        let mut content = DocContent {
            title: None,
            blocks: vec![ContentBlock::Paragraph {
                text: vec![Inline::Claim(ClaimInline { claim })],
            }],
        };
        check_doc(&mut content)
    };
    let base = ClaimSpec {
        text: "1".into(),
        kind: ClaimKind::Number,
        cite: vec![id()],
        derive: None,
    };
    assert!(check(base.clone()).is_ok());
    let one = id();
    for bad in [
        ClaimSpec {
            text: String::new(),
            ..base.clone()
        },
        ClaimSpec {
            text: "ก".repeat(501),
            ..base.clone()
        },
        ClaimSpec {
            text: " \u{200B} ".into(),
            ..base.clone()
        },
        ClaimSpec {
            cite: vec![],
            ..base.clone()
        },
        ClaimSpec {
            cite: (0..9).map(|_| id()).collect(),
            ..base.clone()
        },
        ClaimSpec {
            cite: vec![one, one],
            ..base.clone()
        },
        ClaimSpec {
            kind: ClaimKind::Quote,
            derive: Some(serde_json::from_value(json!({"op":"sum","args":[0,0]})).unwrap()),
            ..base.clone()
        },
        ClaimSpec {
            cite: vec![id(), id()],
            derive: Some(serde_json::from_value(json!({"op":"sum","args":[0,5]})).unwrap()),
            ..base.clone()
        },
    ] {
        assert!(check(bad.clone()).is_err(), "{bad:?}");
    }
    assert!(
        check(ClaimSpec {
            text: "ก".repeat(500),
            cite: (0..8).map(|_| id()).collect(),
            ..base
        })
        .is_ok()
    );
}

#[test]
fn content_caps() {
    let para = |text: &str| ContentBlock::Paragraph {
        text: vec![Inline::Text(text.into())],
    };
    let mut many = DocContent {
        title: None,
        blocks: (0..=MAX_BLOCKS).map(|_| para("")).collect(),
    };
    assert_eq!(
        check_doc(&mut many),
        Err(ContentError("content_too_many_blocks"))
    );
    let mut long = DocContent {
        title: Some("ก".repeat(MAX_CHARS)),
        blocks: vec![para("x")],
    };
    assert_eq!(check_doc(&mut long), Err(ContentError("content_too_long")));
    let mut cells = DocContent {
        title: None,
        blocks: vec![ContentBlock::Table {
            header: vec![],
            rows: (0..400).map(|_| vec![vec![]; 60]).collect(),
        }],
    };
    assert_eq!(
        check_doc(&mut cells),
        Err(ContentError("content_too_many_pieces"))
    );
    // One wide header row and many empty rows: the renderer pads each row to 63 cells.
    let mut padded = DocContent {
        title: None,
        blocks: vec![ContentBlock::Table {
            header: vec![vec![]; MAX_TABLE_COLUMNS],
            rows: vec![vec![]; 20_000],
        }],
    };
    assert_eq!(
        check_doc(&mut padded),
        Err(ContentError("content_too_many_pieces"))
    );
    let mut items = DocContent {
        title: None,
        blocks: vec![ContentBlock::List {
            ordered: false,
            items: vec![vec![]; MAX_PIECES + 1],
        }],
    };
    assert_eq!(
        check_doc(&mut items),
        Err(ContentError("content_too_many_pieces"))
    );
    let mut levels = DocContent {
        title: None,
        blocks: vec![ContentBlock::Heading {
            level: 4,
            text: vec![],
        }],
    };
    assert_eq!(check_doc(&mut levels), Err(ContentError("heading_level")));
    levels.blocks = vec![ContentBlock::Heading {
        level: 0,
        text: vec![],
    }];
    assert!(check_doc(&mut levels).is_err());
}

#[test]
fn xlsx_caps() {
    let sheet = |name: &str| SheetSpec {
        name: name.into(),
        rows: vec![],
    };
    let check = |mut sheets: Vec<SheetSpec>| check_sheets(&mut sheets);
    assert!(check(vec![sheet("Sheet1")]).is_ok());
    assert!(check(vec![]).is_err());
    assert!(check((0..17).map(|i| sheet(&format!("S{i}"))).collect()).is_err());
    for bad in [
        "a".repeat(32).as_str(),
        "",
        "a:b",
        "'a",
        "a'",
        "a[1]",
        "x/y",
        "History",
        "history",
        "a\u{1}",
    ] {
        assert!(check(vec![sheet(bad)]).is_err(), "{bad}");
    }
    assert!(check(vec![sheet(&"ก".repeat(31))]).is_ok());
    assert!(check(vec![sheet("A!B")]).is_ok());
    assert!(check(vec![sheet("Data"), sheet("DATA")]).is_err());
    assert!(check(vec![sheet("ข้อมูล"), sheet("ข้อมูล")]).is_err());
    let cells = |rows: Vec<Vec<CellSpec>>| {
        check(vec![SheetSpec {
            name: "S".into(),
            rows,
        }])
    };
    assert!(cells(vec![vec![CellSpec::Empty; 10_000]; 5]).is_ok());
    assert!(
        cells(vec![
            vec![CellSpec::Empty; 10_001],
            vec![CellSpec::Empty; 40_000]
        ])
        .is_err()
    );
    assert_eq!(
        cells(vec![vec![CellSpec::Empty; MAX_COLUMNS + 1]]),
        Err(ContentError("sheet_too_many_columns"))
    );
    assert!(cells(vec![vec![CellSpec::Text("ก".repeat(MAX_CELL_CHARS + 1))]]).is_err());
    assert!(cells(vec![vec![CellSpec::Text("ก".repeat(MAX_CELL_CHARS))]]).is_ok());
    assert!(
        cells(vec![vec![CellSpec::Number(NumberCell {
            number: "1e5".into()
        })]])
        .is_err()
    );
    let mut rows = SheetSpec {
        name: "S".into(),
        rows: vec![],
    };
    rows.rows = (0..=MAX_ROWS).map(|_| vec![]).collect();
    assert_eq!(
        check_sheets(std::slice::from_mut(&mut rows)),
        Err(ContentError("sheet_too_many_rows"))
    );
    // Over the character cap across cells.
    assert!(
        cells(
            (0..7)
                .map(|_| vec![CellSpec::Text("ก".repeat(30_000))])
                .collect()
        )
        .is_err()
    );
}

/// Text next to a claim that changes the figure a reader sees: an ordinal or a lone sign
/// before it, a scale word after it. Each alone is no quantity, so only a scan across the
/// claim's boundary finds the figure the file shows.
#[test]
fn figures_crossing_a_claim_boundary_are_uncited() {
    for (inlines, shown) in [
        (
            vec![Inline::Text("ราคาที่ 1".into()), claim("2,000,000 บาท")],
            "12,000,000",
        ),
        (vec![Inline::Text("ลดลง -".into()), claim("450")], "-450"),
        (
            vec![claim("2,000,000"), Inline::Text(" ล้านบาท".into())],
            "ล้าน",
        ),
        (vec![Inline::Text("No. 1".into()), claim("2,000")], "12,000"),
        (vec![Inline::Text("fell by -".into()), claim("450")], "-450"),
        (
            vec![claim("2,000"), Inline::Text(" million".into())],
            "million",
        ),
    ] {
        let content = doc(vec![ContentBlock::Paragraph {
            text: inlines.clone(),
        }]);
        let found = texts(&content);
        assert!(
            found
                .iter()
                .any(|(text, location, _)| text.contains(shown) && location == "block:1"),
            "{inlines:?}: {found:?}"
        );
    }
}

#[test]
fn crossing_figures_keep_document_order() {
    // A figure before the first claim, one crossing the second claim's start, one after it.
    let content = doc(vec![ContentBlock::Paragraph {
        text: vec![
            Inline::Text("งบ 1,250 บาท ".into()),
            claim("ข้อ"),
            Inline::Text(" ลดลง -".into()),
            claim("450"),
            Inline::Text(" รวม 3,400 บาท".into()),
        ],
    }]);
    let uncited = uncited_claims(&content).unwrap();
    let after: Vec<u32> = uncited.iter().map(|f| f.after_claims).collect();
    assert!(after.windows(2).all(|w| w[0] <= w[1]), "{after:?}");
    assert_eq!(after, vec![0, 1, 2], "{uncited:?}");
    assert_eq!(cited_ordinals(2, &uncited), vec![2, 4]);
}

#[test]
fn a_unit_after_a_claim_is_not_an_uncited_figure() {
    // The figure the reader sees is the claim's own value: nothing new to record.
    for inlines in [
        vec![
            Inline::Text("รายได้ ".into()),
            claim("1,250"),
            Inline::Text(" บาท".into()),
        ],
        vec![claim("2,000"), Inline::Text(" baht".into())],
        vec![Inline::Text("ประชุมวันที่ ".into()), claim("11 ต.ค. 2568")],
    ] {
        let content = doc(vec![ContentBlock::Paragraph {
            text: inlines.clone(),
        }]);
        assert_eq!(texts(&content), vec![], "{inlines:?}");
    }
}

#[test]
fn bidi_controls_are_refused_everywhere() {
    for c in [
        '\u{202A}', '\u{202B}', '\u{202C}', '\u{202D}', '\u{202E}', '\u{2066}', '\u{2067}',
        '\u{2068}', '\u{2069}', '\u{200E}', '\u{200F}', '\u{061C}',
    ] {
        assert!(is_bidi_control(c), "{c:?}");
        let mut text = DocContent {
            title: None,
            blocks: vec![ContentBlock::Paragraph {
                text: vec![Inline::Text(format!("ยอด{c}"))],
            }],
        };
        assert_eq!(check_doc(&mut text), Err(ContentError("bidi_control")));
        let mut claimed = DocContent {
            title: None,
            blocks: vec![ContentBlock::Paragraph {
                text: vec![claim(&format!("{c}12"))],
            }],
        };
        assert_eq!(check_doc(&mut claimed), Err(ContentError("bidi_control")));
        let mut sheets = vec![SheetSpec {
            name: format!("S{c}"),
            rows: vec![],
        }];
        assert!(check_sheets(&mut sheets).is_err());
    }
    for c in ['\u{200B}', '\u{200C}', '\u{200D}'] {
        assert!(!is_bidi_control(c));
    }
}

/// A currency sign, `%`, `ปี` or a letter scale glued to a claim joins its figure, so the
/// figure a reader sees is recorded as uncited, on purpose: it only lowers a claim, and the
/// tool's help tells the Kat to keep them inside the claim text.
#[test]
fn glued_signs_and_units_cross_on_purpose() {
    for (inlines, shown) in [
        (vec![Inline::Text("ราคา ฿".into()), claim("450")], "฿450"),
        (vec![claim("45"), Inline::Text("%".into())], "45%"),
        (vec![claim("2"), Inline::Text("K".into())], "2K"),
    ] {
        let content = doc(vec![ContentBlock::Paragraph {
            text: inlines.clone(),
        }]);
        let found = texts(&content);
        assert!(
            found.iter().any(|(text, _, _)| text.contains(shown)),
            "{inlines:?}: {found:?}"
        );
    }
    // Inside the claim text, nothing crosses.
    let inside = doc(vec![ContentBlock::Paragraph {
        text: vec![Inline::Text("ราคา ".into()), claim("฿450")],
    }]);
    assert_eq!(texts(&inside), vec![]);
}

#[test]
fn many_claims_in_one_paragraph_cross_check_by_search() {
    // 2,000 claims, each followed by a glued scale word: every one crosses.
    let mut inlines = Vec::new();
    for _ in 0..2_000 {
        inlines.push(claim("5"));
        inlines.push(Inline::Text(" ล้าน และอื่นๆ ".into()));
    }
    let content = doc(vec![ContentBlock::Paragraph { text: inlines }]);
    let uncited = uncited_claims(&content).unwrap();
    // Each crossing figure is recorded right before its claim (and the scale word alone, a
    // `Code` reading, after it).
    let crossing: Vec<u32> = uncited
        .iter()
        .filter(|f| f.claim.text.contains("5 ล้าน"))
        .map(|f| f.after_claims)
        .collect();
    assert!(crossing.len() >= 2_000, "{}", crossing.len());
    let after: Vec<u32> = uncited.iter().map(|f| f.after_claims).collect();
    assert!(after.windows(2).all(|w| w[0] <= w[1]));
    assert_eq!(after.first(), Some(&0));
    assert!(after.last().is_some_and(|&last| last <= 2_000));
}

/// Digits the figure scanner does not fold (math, superscript, fractions, other scripts)
/// still show a reader a figure, so each run of them is recorded as uncited.
#[test]
fn unfolded_numerals_are_uncited() {
    let content = doc(vec![ContentBlock::Paragraph {
        text: vec![
            Inline::Text("รายได้ 𝟧𝟢𝟢 ล้านบาท กำไร ⁵⁰ ล้าน ส่วนแบ่ง ½ ".into()),
            claim("ข้อ"),
        ],
    }]);
    let found: Vec<String> = texts(&content).into_iter().map(|f| f.0).collect();
    for shown in ["𝟧𝟢𝟢", "⁵⁰", "½"] {
        assert!(
            found.iter().any(|t| t.contains(shown)),
            "{shown}: {found:?}"
        );
    }
    for cell in ["𝟧𝟢𝟢", "५००", "໕໐", "៥០", "၅၀", "①②", "Ⅻ"] {
        let sheets = WrittenContent::Sheets(vec![SheetSpec {
            name: "S".into(),
            rows: vec![vec![CellSpec::Text(cell.into())]],
        }]);
        assert_eq!(texts(&sheets).len(), 1, "{cell}");
    }
    // A combining mark on a digit does not hide the figure.
    let marked = doc(vec![ContentBlock::Paragraph {
        text: vec![Inline::Text("ยอด 5\u{0301}000 บาท".into())],
    }]);
    assert!(!texts(&marked).is_empty());
}

/// Spaces and fillers a reader sees as a gap inside a figure: each folds to a space (DEL is
/// dropped), so the figure is scanned as an ASCII-spaced one is, and recorded.
#[test]
fn invisible_separators_inside_a_figure_are_folded() {
    for c in [
        '\u{2007}', '\u{2009}', '\u{202F}', '\u{3164}', '\u{FFA0}', '\u{2800}', '\u{7F}',
    ] {
        let mut content = DocContent {
            title: None,
            blocks: vec![ContentBlock::Paragraph {
                text: vec![Inline::Text(format!("ยอด 1{c}000 บาท"))],
            }],
        };
        check_doc(&mut content).unwrap();
        let found = texts(&WrittenContent::Doc(content));
        assert!(
            !found.is_empty() && found.iter().all(|f| f.0.contains("000")),
            "{c:?}: {found:?}"
        );
    }
    assert_eq!(clean_text("1\u{7F}000"), "1000");
}

/// Right-to-left letters reorder the text around them as the controls do: a Hebrew maqaf
/// beside a claim moves a sign onto it.
#[test]
fn right_to_left_letters_are_refused() {
    let mut maqaf = DocContent {
        title: None,
        blocks: vec![ContentBlock::Paragraph {
            text: vec![
                Inline::Text("ยอด ־ ".into()),
                claim("450"),
                Inline::Text("- ־ บาท".into()),
            ],
        }],
    };
    assert_eq!(check_doc(&mut maqaf), Err(ContentError("bidi_control")));
    for c in ['א', 'ع', 'ܐ', 'ހ'] {
        let mut text = DocContent {
            title: None,
            blocks: vec![ContentBlock::Paragraph {
                text: vec![claim(&format!("12{c}"))],
            }],
        };
        assert_eq!(
            check_doc(&mut text),
            Err(ContentError("bidi_control")),
            "{c}"
        );
        let mut sheets = vec![SheetSpec {
            name: format!("S{c}"),
            rows: vec![],
        }];
        assert_eq!(
            check_sheets(&mut sheets),
            Err(ContentError("bidi_control")),
            "{c}"
        );
    }
    let mut control = vec![SheetSpec {
        name: "S\u{202E}".into(),
        rows: vec![],
    }];
    assert_eq!(
        check_sheets(&mut control),
        Err(ContentError("bidi_control"))
    );
    // Arabic-Indic digits are numbers, not letters: they stay.
    let mut digits = DocContent {
        title: None,
        blocks: vec![ContentBlock::Paragraph {
            text: vec![Inline::Text("ยอด ١٢".into())],
        }],
    };
    assert!(check_doc(&mut digits).is_ok());
}

/// Figures that touch a claim exactly: recorded once each, in order.
#[test]
fn figures_touching_a_claim_are_recorded_once_in_order() {
    for (inlines, after) in [
        (vec![claim("ข้อ"), Inline::Text("450 บาท".into())], 1),
        (vec![claim("ราคา"), Inline::Text("500".into())], 1),
        (vec![Inline::Text("ยอด 500".into()), claim("บาท")], 0),
    ] {
        let content = doc(vec![ContentBlock::Paragraph {
            text: inlines.clone(),
        }]);
        let uncited = uncited_claims(&content).unwrap();
        let afters: Vec<u32> = uncited.iter().map(|f| f.after_claims).collect();
        assert_eq!(afters, vec![after], "{inlines:?}: {uncited:?}");
    }
}

/// Readings the scanner tags `Code` or `Time` still show a reader a figure: each is recorded
/// as uncited (founder decision, 2026-11-27), accepting noise such as `COVID-19` or a phone
/// number.
#[test]
fn code_and_time_readings_are_uncited() {
    for text in [
        "รายได้ 1/2 ล้านบาท",
        "1\u{200A}000 บาท",
        "1٬000 บาท",
        "5OO บาท",
        "1'000",
        "1·000",
        "1٫5 ล้าน",
        "3/4 ของรายได้",
        "เวลา 12:30",
    ] {
        let content = doc(vec![ContentBlock::Paragraph {
            text: vec![Inline::Text(text.into())],
        }]);
        assert!(!texts(&content).is_empty(), "{text}");
    }
    for cell in ["1/2 ล้าน", "1\u{2008}000", "3/4"] {
        let sheets = WrittenContent::Sheets(vec![SheetSpec {
            name: "S".into(),
            rows: vec![vec![CellSpec::Text(cell.into())]],
        }]);
        assert!(!texts(&sheets).is_empty(), "{cell}");
    }
}

#[test]
fn numeral_runs_inside_a_found_figure_are_dropped() {
    // "ยอด ½ และ ⅓": `½` at code point 4, `⅓` at 10. A figure the scanners found over 3..6
    // already holds `½`; only `⅓` is left.
    let text = "ยอด ½ และ ⅓";
    assert_eq!(unfolded_numerals(text, &[]), vec![(4, 5), (10, 11)]);
    assert_eq!(
        unfolded_numerals(
            text,
            &[(0, 1, ClaimKind::Number), (3, 6, ClaimKind::Number)]
        ),
        vec![(10, 11)]
    );
}

/// A number after a bare `ที่` or `หน้า` is an amount a reader sees ("closed at 1,250"); only
/// after a noun marker (`วาระที่`, `ข้อ`, `No.`) is it a position (founder decision,
/// 2026-11-27). Accepted noise: `วันที่ 5`, `รุ่นที่ 3`, `ฉบับที่ 3` are recorded.
#[test]
fn ordinals_are_kept_out_only_after_noun_markers() {
    let one = |text: &str| {
        texts(&doc(vec![ContentBlock::Paragraph {
            text: vec![Inline::Text(text.into())],
        }]))
    };
    for text in ["ดัชนีปิดที่ 1,250 จุด", "กำไรอยู่ที่ 12", "หยุดที่ 450", "ปีหน้า 12"]
    {
        assert!(!one(text).is_empty(), "{text}");
    }
    for text in [
        "วาระที่ 3",
        "ครั้งที่ 2",
        "ลำดับที่ 4",
        "ข้อ 3",
        "No. 5",
        "# 7",
        "Item 2",
        "agenda 4",
        "Section 9",
        "page 12",
    ] {
        assert_eq!(one(text), vec![], "{text}");
    }
}

#[test]
fn thai_marker_suffix_is_an_uncited_amount() {
    let content = doc(vec![ContentBlock::Paragraph {
        text: vec![Inline::Text("ราคาต่อข้อ 12".into())],
    }]);
    assert_eq!(texts(&content).len(), 1, "ราคาต่อข้อ 12");
}

#[test]
fn formatted_marker_edges_do_not_hide_amounts() {
    for gap in [
        '\u{00AD}', '\u{200B}', '\u{200C}', '\u{200D}', '\u{2060}', '\u{FEFF}',
    ] {
        for text in [format!("ราคาต่อ{gap}ข้อ ๑๒"), format!("ที่{gap}page 12")]
        {
            assert_eq!(ordinal_figures(&text), 1, "{text:?}");
        }
    }
}

#[test]
fn a_combining_mark_continues_the_word_before_a_marker() {
    for text in ["ราคาที่ข้อ 12", "ที่page 12"] {
        assert_eq!(ordinal_figures(text), 1, "{text:?}");
    }
}

#[test]
fn thai_positions_accept_unspaced_markers_and_digits() {
    for text in [
        "ตามข้อ 3",
        "ตามวาระที่ 2",
        "เป็นครั้งที่ 2",
        "ข้อ12",
        "ข้อ๓",
        "วาระที่๓",
        "ข้อ\u{200B}๓",
    ] {
        assert_eq!(ordinal_figures(text), 0, "{text:?}");
    }
}

#[test]
fn price_context_keeps_ordinals_as_amounts() {
    for (text, expected) in [
        ("Price per page 12", 1),
        ("Per page 12", 1),
        ("page 12 dollars", 1),
        ("page 12 (€)", 1),
        ("ราคา ข้อ ๑๒", 1),
        ("ต่อข้อ ๑๒", 1),
        ("Price: No. 12", 1),
        ("No. 12 EUR", 1),
        ("See page 12. Price per page 34", 1),
        ("See page 12; the price is listed separately", 0),
        ("See page 12. The price is listed separately", 0),
        ("See page 12", 0),
        ("See No. 12", 0),
        ("See No.\u{A0}12", 0),
        ("See No.\u{200B}12", 0),
        ("See section 12 for the price", 0),
        ("See page 12 for the pricing preview", 0),
    ] {
        assert_eq!(ordinal_figures(text), expected, "{text:?}");
    }
}

fn ordinal_figures(text: &str) -> usize {
    texts(&doc(vec![ContentBlock::Paragraph {
        text: vec![Inline::Text(text.into())],
    }]))
    .len()
}

#[test]
fn short_ordinals_stay_positional_in_large_inputs() {
    for count in [4_000, 16_000] {
        assert_eq!(ordinal_figures(&"ข้อ 1 ".repeat(count)), 0);
    }
}

/// Characters the currency look-ahead inspected while scanning `text`.
fn lookahead_work(text: &str) -> usize {
    LOOKAHEAD_INSPECTED.with(|count| count.set(0));
    ordinal_figures(text);
    LOOKAHEAD_INSPECTED.with(std::cell::Cell::get)
}

/// Replaces the dropped wall-clock scaling test: the work must grow linearly, with no timing.
#[test]
fn ordinal_lookahead_work_grows_linearly() {
    for unit in ["ข้อ1", "ข้อ 1 ", "No.1"] {
        let small = lookahead_work(&unit.repeat(1_000));
        let large = lookahead_work(&unit.repeat(4_000));
        assert!(small > 0, "{unit:?}: the look-ahead never ran");
        assert!(
            large <= small * 5,
            "{unit:?}: 4x input inspected {large} characters vs {small}"
        );
    }
}

#[test]
fn attached_hash_is_an_uncited_amount() {
    let content = doc(vec![ContentBlock::Paragraph {
        text: vec![Inline::Text("#12".into())],
    }]);
    assert_eq!(texts(&content).len(), 1, "#12");
}

#[test]
fn page_marker_suffix_is_an_uncited_amount() {
    for text in ["ราคาต่อpage 12", "page 12 บาท"] {
        let content = doc(vec![ContentBlock::Paragraph {
            text: vec![Inline::Text(text.into())],
        }]);
        assert_eq!(texts(&content).len(), 1, "{text}");
    }
}

#[test]
#[ignore = "manual release timing"]
fn time_short_ordinals() {
    let mut text = "ข้อ 1 ".repeat(MAX_CHARS / 6);
    text.push_str("  ");
    assert_eq!(text.chars().count(), MAX_CHARS);
    let content = doc(vec![ContentBlock::Paragraph {
        text: vec![Inline::Text(text)],
    }]);
    let start = std::time::Instant::now();
    let figures = uncited_claims(&content).unwrap();
    eprintln!("{MAX_CHARS} code points in {:?}", start.elapsed());
    assert!(figures.is_empty());
}

#[test]
fn price_cues_survive_abbreviation_periods() {
    for text in [
        "Printing: page 12 U.S. dollars",
        "Rate per impression (incl. tax): page 12",
        "Price (excl. tax): No. 12",
    ] {
        assert_eq!(ordinal_figures(text), 1, "{text}");
    }
}

#[test]
fn all_ordinal_nouns_can_introduce_a_price() {
    for text in [
        "Price per item 12",
        "Fee per item 12",
        "Price per section 12",
        "Price: agenda 12",
        "Price: # 12",
        "ราคา วาระที่ 12",
        "ราคา ครั้งที่ 12",
        "ราคา ลำดับที่ 12",
    ] {
        assert_eq!(ordinal_figures(text), 1, "{text}");
    }
}

#[test]
fn format_characters_and_normalization_do_not_hide_amounts() {
    for (text, written_number) in [
        ("ที่\u{200e}page 12", "12"),
        ("ที่\u{2061}item 12", "12"),
        ("ที่\u{2066}page 12", "12"),
        ("ที่\u{0600}page 12", "12"),
        ("ค่าต่\u{200b}อข้อ ๑๒", "๑๒"),
        ("ค่าต่อ\u{2062}ข้อ ๑๒", "๑๒"),
        ("ต่อ\u{200e}วาระที่ ๓", "๓"),
    ] {
        let spans = figures(text).unwrap();
        assert_eq!(spans.len(), 1, "{text:?}");
        let (start, end, ..) = &spans[0];
        let raw = text
            .chars()
            .skip(*start as usize)
            .take((end - start) as usize)
            .collect::<String>();
        assert_eq!(raw, written_number, "{text:?}");
    }
}

#[test]
fn formatted_thai_nouns_still_name_positions() {
    for text in ["ตามข้\u{200b}อ ๓", "ดูวา\u{200b}ระที่ ๓"] {
        assert_eq!(ordinal_figures(text), 0, "{text:?}");
    }
}

#[test]
fn reference_words_keep_ordinals_positional_near_prices() {
    for (text, expected) in [
        ("See page 12 for the price", 0),
        ("See No. 12 for the price", 0),
        ("See item 12 for the price", 0),
        ("See page 12 for the price list", 0),
        ("as per page 12", 0),
        ("See page 12 per the agenda", 0),
        ("Price: see page 12", 0),
        ("ตรวจราคาตามข้อ ๑๒", 0),
        ("ตามข้อ 3 ให้ชำระ 500 บาท", 1),
        ("ข้อ 3 ให้ชำระ 500 บาท", 1),
        ("อ่านต่อข้อ 5", 0),
    ] {
        assert_eq!(ordinal_figures(text), expected, "{text:?}");
    }
}

#[test]
fn thai_per_unit_and_count_prefixes_keep_amounts() {
    for text in ["คะแนนแต่ละข้อ 12", "ค่าตรวจรายข้อ 12", "จำนวนข้อ 12"]
    {
        assert_eq!(ordinal_figures(text), 1, "{text}");
    }
}

fn flood(blocks: usize, figures_per_block: usize) -> WrittenContent {
    doc((0..blocks)
        .map(|_| ContentBlock::Paragraph {
            text: vec![Inline::Text("1 ".repeat(figures_per_block))],
        })
        .collect())
}

fn varied_contents() -> Vec<WrittenContent> {
    let t = |s: &str| Inline::Text(s.into());
    vec![
        doc(vec![]),
        doc(vec![ContentBlock::Paragraph {
            text: vec![
                t("งบ 3,45"),
                t("0 บาท"),
                claim("12.5%"),
                t(" และ 7 มกราคม 2568"),
            ],
        }]),
        WrittenContent::Doc(DocContent {
            title: Some("รายงานงบ 9,999 บาท".into()),
            blocks: vec![
                ContentBlock::Heading {
                    level: 1,
                    text: vec![t("ข้อ 2 ปี 2024 ร้อยละ 15.5")],
                },
                ContentBlock::List {
                    ordered: true,
                    items: vec![vec![t("ค่าใช้จ่าย 1,200 บาท"), claim("5"), t("3 หน่วย")]],
                },
                ContentBlock::Table {
                    header: vec![vec![t("หัว 1")]],
                    rows: vec![vec![vec![t("รวม 4,500 บาท")], vec![t("0.25 และ 1 000")]]],
                },
            ],
        }),
        flood(30, 7),
        WrittenContent::Sheets(vec![SheetSpec {
            name: "งบ 9,999 บาท".into(),
            rows: vec![
                vec![
                    CellSpec::Text("ราว 1,250 บาท".into()),
                    CellSpec::Number(NumberCell {
                        number: "-0.5".into(),
                    }),
                ],
                vec![CellSpec::Empty, CellSpec::Text("12.5% ของ 80".into())],
            ],
        }]),
    ]
}

#[test]
fn bounded_scan_equals_the_full_scan_when_it_fits() {
    for content in varied_contents() {
        let full = uncited_claims(&content).unwrap();
        let within = uncited_claims_within(&content, full.len()).unwrap();
        assert_eq!(within, full);
        assert_eq!(uncited_claims_within(&content, usize::MAX).unwrap(), full);
        if !full.is_empty() {
            assert!(matches!(
                uncited_claims_within(&content, full.len() - 1),
                Err(ScanStop::Cap)
            ));
        }
    }
}

#[test]
fn bounded_scan_stops_after_the_block_that_passes_the_cap() {
    let (per_block, budget) = (100, crate::docs::DocLimits::default().max_claims);
    let content = flood(990, per_block);
    FIGURE_RUNS.set(0);
    assert!(matches!(
        uncited_claims_within(&content, budget),
        Err(ScanStop::Cap)
    ));
    // Block k ends with k * per_block figures, so the first block over the budget is this one:
    // the scan never reads the other 389 blocks.
    assert_eq!(FIGURE_RUNS.get(), budget / per_block + 1);
}

#[test]
fn bounded_scan_polls_the_deadline_between_blocks() {
    let content = flood(10, 3);
    let far = std::time::Instant::now() + std::time::Duration::from_secs(600);
    let result = crate::docs::deadline::scope(far, None, u64::MAX, || {
        crate::docs::deadline::expire_after_checks(4);
        FIGURE_RUNS.set(0);
        uncited_claims_within(&content, usize::MAX)
    });
    assert!(matches!(
        result,
        Err(ScanStop::Doc(crate::docs::DocError::Timeout))
    ));
    assert_eq!(FIGURE_RUNS.get(), 4);
}

/// The PDF template reserves a figure's width from `is_figure_char`. Every code point the scanner
/// reads as part of a figure, written before, between or after digits, must be in that set;
/// otherwise a figure with it is softened at every character or drawn over the next cell.
#[test]
fn the_pdf_figure_set_holds_every_character_the_scanner_reads_as_part_of_a_figure() {
    use crate::docs::typst_report::is_figure_char;
    let mut missing = Vec::new();
    // Only a code point the fonts cover can reach the template (`check_pdf_content` refuses the
    // rest), nor the soft hyphen, nor a zero-width character (a table cell drops it inside a
    // figure: `a_zero_width_character_inside_a_table_figure_is_dropped`). Letters are left out:
    // a code such as `1920x1080` is a figure to the scanner, but a word with a digit in it must
    // stay breakable in a narrow cell.
    for c in ('\0'..=char::MAX).filter(|&c| {
        !c.is_control()
            && !c.is_alphabetic()
            && !matches!(c, '\u{00AD}' | '\u{200B}'..='\u{200D}')
            && crate::docs::typst_world::covers(c)
    }) {
        let inside = |run: &str, at: u32| {
            spans(run, |_, _| true)
                .unwrap()
                .iter()
                .any(|&(start, end, _)| start <= at && at < end)
        };
        let figure = inside(&format!("1{c}2"), 1)
            || inside(&format!("{c}1"), 0)
            || inside(&format!("1{c}"), 1);
        if figure && !is_figure_char(c) {
            missing.push(format!("U+{:04X}", c as u32));
        }
    }
    assert!(missing.is_empty(), "{missing:?}");
}

/// Where `figure_breaks` puts each break, as the text before it and the text after it.
fn pieces(run: &str) -> Vec<String> {
    let chars: Vec<char> = run.chars().collect();
    let mut at = 0usize;
    let mut out = Vec::new();
    for b in figure_breaks(run, true) {
        out.push(chars[at..b as usize].iter().collect());
        at = b as usize;
    }
    out.push(chars[at..].iter().collect());
    out
}

#[test]
fn a_gap_of_only_a_sign_leads_the_next_figure_and_only_currency_is_the_previous_ones_unit() {
    // `+`, `\u{00B1}` and the comparison signs lead the figure after them; only a currency symbol
    // written right after a figure is that figure's unit.
    for (run, expected) in [
        ("5%+6%", vec!["5%", "+6%"]),
        ("10%\u{00B1}2%", vec!["10%", "\u{00B1}2%"]),
        ("5+6+7", vec!["5", "+6", "+7"]),
        (
            "100\u{20AC}+200\u{20AC}",
            vec!["100\u{20AC}", "+200\u{20AC}"],
        ),
        (
            "100\u{20AC}+\u{20AC}200",
            vec!["100\u{20AC}", "+\u{20AC}200"],
        ),
        (
            "100\u{20AC}\u{2013}200\u{20AC}",
            vec!["100\u{20AC}", "\u{2013}200\u{20AC}"],
        ),
        (
            "5\u{2013}<6\u{2013}<7",
            vec!["5\u{2013}", "<6\u{2013}", "<7"],
        ),
        ("5\u{2013}\u{2264}6", vec!["5\u{2013}", "\u{2264}6"]),
        ("5\u{2013}\u{2248}6", vec!["5\u{2013}", "\u{2248}6"]),
    ] {
        assert_eq!(pieces(run), expected, "{run}");
    }
}

#[test]
fn a_slash_or_a_semicolon_between_figures_breaks_after_it_and_a_unit_stays_with_its_figure() {
    for (run, expected) in [
        ("1,000/\u{2013}2,000", vec!["1,000/", "\u{2013}2,000"]),
        (
            "100\u{00A5}/200\u{00A5}",
            vec!["100\u{00A5}/", "200\u{00A5}"],
        ),
        ("1;2;3", vec!["1;", "2;", "3"]),
        ("5/6", vec!["5/", "6"]),
    ] {
        assert_eq!(pieces(run), expected, "{run}");
    }
}

#[test]
fn a_date_is_one_figure_and_never_broken() {
    // The scanner reads each as one date. Parts of a date are no figures of their own.
    for run in ["1/1/2024", "2024-01-01", "1/2/2569", "31/12/2569"] {
        assert_eq!(pieces(run), [run], "{run}");
    }
}

#[test]
fn a_date_range_breaks_after_its_dash_and_each_date_stays_whole() {
    // A range was one unbreakable figure, so a narrow cell could not hold it and the report was
    // refused. The dash ends the first piece, as a line breaks after a dash; the slash rule for
    // units (`mg/kg`) does not glue the dates, and a hyphen inside a date is no break.
    for (run, expected) in [
        (
            "1/1/2024\u{2013}31/12/2024",
            vec!["1/1/2024\u{2013}", "31/12/2024"],
        ),
        (
            "1/2/2569\u{2013}31/12/2569",
            vec!["1/2/2569\u{2013}", "31/12/2569"],
        ),
        (
            "2024-01-01\u{2013}2024-12-31",
            vec!["2024-01-01\u{2013}", "2024-12-31"],
        ),
        (
            "1Jan2024\u{2013}31Dec2024",
            vec!["1Jan2024\u{2013}", "31Dec2024"],
        ),
    ] {
        assert_eq!(pieces(run), expected, "{run}");
    }
}

#[test]
fn a_dash_breaks_only_between_two_whole_dates_and_only_in_a_short_span() {
    // A dash with a number or a part of a date on one side is no range: the pieces are what the
    // scanner's own spans give. The em dash breaks like the en dash.
    for (run, expected) in [
        ("5\u{2013}1/1/2024", vec!["5\u{2013}1/1/2024"]),
        ("1\u{2013}31/12/2024", vec!["1\u{2013}31/12/2024"]),
        ("1/1\u{2013}31/12/2024", vec!["1/", "1\u{2013}31/12/2024"]),
        (
            "January\u{2013}December2024",
            vec!["January\u{2013}December2024"],
        ),
        (
            "1/1/2024\u{2014}31/12/2024",
            vec!["1/1/2024\u{2014}", "31/12/2024"],
        ),
    ] {
        assert_eq!(pieces(run), expected, "{run}");
    }
    // A span longer than `RANGE_SPAN_MAX` characters is never split.
    let long = ["1/1/2024"; 9].join("\u{2013}");
    assert!(long.chars().count() > 64);
    assert_eq!(pieces(&long), [long.as_str()]);
}

#[test]
fn a_date_range_with_a_month_name_is_found_whole_with_the_offset_after_its_dash() {
    let range = |text: &str| {
        let chars = text.chars().count();
        let dash = text
            .chars()
            .position(|c| matches!(c, '\u{2013}' | '\u{2014}'))
            .unwrap();
        (0, chars, dash + 1)
    };
    // With spaces, without, with an em dash and in full month names: one range of the whole span.
    for text in [
        "1 ม.ค. 2569\u{2013}31 ธ.ค. 2569",
        "1ม.ค.2569\u{2013}31ธ.ค.2569",
        "1 ม.ค. 2569\u{2014}31 ธ.ค. 2569",
        "5 กุมภาพันธ์ 2568\u{2013}28 มีนาคม 2569",
    ] {
        assert_eq!(month_date_ranges(text), [range(text)], "{text}");
    }
    // A range around which there are words: the offsets are those of the whole text.
    let text = "ระหว่าง 1 ม.ค. 2569\u{2013}31 ธ.ค. 2569 โดยรวม";
    let start = "ระหว่าง ".chars().count();
    let (_, end, dash) = range("1 ม.ค. 2569\u{2013}31 ธ.ค. 2569");
    assert_eq!(
        month_date_ranges(text),
        [(start, start + end, start + dash)]
    );
    // Not ranges of a month name: the digits and the dates without letters are `figure_breaks`'s,
    // a single date and a pair of years have no dash between two dates.
    for text in [
        "1/2/2569\u{2013}31/12/2569",
        "\u{0E51}/\u{0E52}/\u{0E52}\u{0E55}\u{0E56}\u{0E59}\u{2013}\u{0E53}\u{0E51}/\u{0E51}\u{0E52}/\u{0E52}\u{0E55}\u{0E56}\u{0E59}",
        "1 ม.ค. 2569",
        "ปี 2019\u{2013}2023",
        "1 ม.ค.\u{2013}2569",
    ] {
        assert_eq!(month_date_ranges(text), [], "{text}");
    }
}

#[test]
fn a_chain_of_month_dates_has_no_range_to_tie() {
    // Each side of a dash of the chain holds a range itself: no dash has one date on each side.
    for text in [
        "1 ม.ค. 69\u{2013}2 ม.ค. 69\u{2013}3 ม.ค. 69",
        "1ม.ค.2569\u{2013}31ธ.ค.2569\u{2013}5ม.ค.2570",
    ] {
        assert_eq!(month_date_ranges(text), [], "{text}");
    }
}

#[test]
fn a_year_range_with_an_era_and_a_url_are_no_month_date_range() {
    // The Thai letters of the era are no month; the path of a URL is no date.
    for text in [
        "พ.ศ. 2567\u{2013}พ.ศ. 2569",
        "https://example.com/1ม.ค.2569\u{2013}31ธ.ค.2569",
        "www.example.com/1ม.ค.2569\u{2013}31ธ.ค.2569",
    ] {
        assert_eq!(month_date_ranges(text), [], "{text}");
    }
}

#[test]
fn a_range_touching_a_path_a_host_or_a_word_is_no_month_date_range() {
    // The characters directly outside the span decide: a path, a host, a file name, an
    // assignment and a word all touch it, and a break inside them is not the table's to make.
    for text in [
        "example.com/1ม.ค.2569\u{2013}31ธ.ค.2569",
        "example.com/1 ม.ค. 2569\u{2013}31 ธ.ค. 2569",
        "docs/1ม.ค.2569\u{2013}31ธ.ค.2569.pdf",
        "/srv/data/1ม.ค.2569\u{2013}31ธ.ค.2569.pdf",
        "/reports/1ม.ค.2569\u{2013}31ธ.ค.2569",
        "C:\\reports\\1ม.ค.2569\u{2013}31ธ.ค.2569",
        "file_1ม.ค.2569\u{2013}31ธ.ค.2569",
        "name=1ม.ค.2569\u{2013}31ธ.ค.2569",
        "ช่วง1ม.ค.2569\u{2013}31ธ.ค.2569",
        "1ม.ค.2569\u{2013}31ธ.ค.2569ครับ",
    ] {
        assert_eq!(month_date_ranges(text), [], "{text}");
    }
    // Spaces, brackets, quotes and the punctuation of a sentence are no part of an address.
    for text in [
        "(1 ม.ค. 2569\u{2013}31 ธ.ค. 2569)",
        "[1ม.ค.2569\u{2013}31ธ.ค.2569]",
        "\u{201C}1 ม.ค. 2569\u{2013}31 ธ.ค. 2569\u{201D}",
        "1ม.ค.2569\u{2013}31ธ.ค.2569, 1ม.ค.2570\u{2013}31ธ.ค.2570;",
    ] {
        assert!(!month_date_ranges(text).is_empty(), "{text}");
    }
}

#[test]
fn a_chain_with_another_separator_has_no_month_date_range() {
    // The scanner reads `a~b` and `a ถึง b` as one date hit, so an endpoint that is one hit may
    // be a range itself.
    for text in [
        "1ม.ค.69~2ม.ค.69\u{2013}3ม.ค.69",
        "1ม.ค.69\u{2013}2ม.ค.69~3ม.ค.69",
        "1 ม.ค. 69 ถึง 2 ม.ค. 69\u{2013}3 ม.ค. 69",
        "1 ม.ค. 69\u{2013}2 ม.ค. 69 ถึง 3 ม.ค. 69",
        "1ม.ค.69-2ม.ค.69\u{2013}3ม.ค.69",
        "1ม.ค.69\u{2013}2ม.ค.69-3ม.ค.69",
    ] {
        assert_eq!(month_date_ranges(text), [], "{text}");
    }
}

#[test]
fn a_range_in_brackets_inside_an_address_is_no_month_date_range() {
    // The brackets and the `?` next to the range look like punctuation, but the token they are in
    // is a file name or an address.
    for text in [
        "docs/(1ม.ค.2569\u{2013}31ธ.ค.2569).pdf",
        "/srv/data/[1ม.ค.2569\u{2013}31ธ.ค.2569].pdf",
        "https://example.com/?1ม.ค.2569\u{2013}31ธ.ค.2569",
        "a?(1ม.ค.2569\u{2013}31ธ.ค.2569)",
        "x=(1ม.ค.2569\u{2013}31ธ.ค.2569)",
        "(1ม.ค.2569\u{2013}31ธ.ค.2569).pdf",
        "\\\\server\\(1ม.ค.2569\u{2013}31ธ.ค.2569)",
    ] {
        assert_eq!(month_date_ranges(text), [], "{text}");
    }
    // A standalone bracket, quote or sentence end is none.
    for text in [
        "(1 ม.ค. 2569\u{2013}31 ธ.ค. 2569).",
        "[1ม.ค.2569\u{2013}31ธ.ค.2569];",
        "\u{201C}1ม.ค.2569\u{2013}31ธ.ค.2569\u{201D}.",
    ] {
        assert!(!month_date_ranges(text).is_empty(), "{text}");
    }
}

#[test]
fn spaces_inside_brackets_do_not_hide_the_address_around_them() {
    for text in [
        "docs/(รอบ 1 ม.ค. 2569\u{2013}31 ธ.ค. 2569 ฉบับร่าง).pdf",
        "(รอบ 1 ม.ค. 2569\u{2013}31 ธ.ค. 2569 ฉบับร่าง).docx",
        "/srv/data/[1 ม.ค. 2569\u{2013}31 ธ.ค. 2569]",
    ] {
        assert_eq!(month_date_ranges(text), [], "{text}");
    }
    // A bracketed span of prose is none, nor is an abbreviation with dots inside it.
    for text in [
        "(รอบ 1 ม.ค. 2569\u{2013}31 ธ.ค. 2569 ฉบับร่าง)",
        "(รอบ 1 ม.ค. 2569\u{2013}31 ธ.ค. 2569 ก.ค.)",
        "รอบ (1 ม.ค. 2569\u{2013}31 ธ.ค. 2569).",
    ] {
        assert!(!month_date_ranges(text).is_empty(), "{text}");
    }
}

#[test]
fn every_enclosing_bracket_pair_counts_for_an_address() {
    // The innermost pair holds only prose; the pair around it is the file name.
    for text in [
        "docs/(รอบ [1 ม.ค. 2569\u{2013}31 ธ.ค. 2569] ฉบับร่าง).pdf",
        "(รอบ [1 ม.ค. 2569\u{2013}31 ธ.ค. 2569] ฉบับร่าง).docx",
        "/srv/data/{รอบ (1 ม.ค. 2569\u{2013}31 ธ.ค. 2569)}",
    ] {
        assert_eq!(month_date_ranges(text), [], "{text}");
    }
    // Nested prose with no address around it is still a range.
    for text in [
        "(รอบ [1 ม.ค. 2569\u{2013}31 ธ.ค. 2569] ฉบับร่าง)",
        "รอบ ([1 ม.ค. 2569\u{2013}31 ธ.ค. 2569]).",
    ] {
        assert!(!month_date_ranges(text).is_empty(), "{text}");
    }
}

#[test]
fn a_long_bracketed_file_name_and_a_nested_question_are_judged_by_their_own_tokens() {
    // The outer pair opens more than 200 code points before the range: still its file name.
    let long = format!(
        "docs/({} [1 ม.ค. 2569\u{2013}31 ธ.ค. 2569] ฉบับร่าง).pdf",
        "ร่าง ".repeat(45)
    );
    assert_eq!(month_date_ranges(&long), [], "{long}");
    // A question mark that ends a token of nested prose is not a URL query.
    for text in [
        "(รอบ [1 ม.ค. 2569\u{2013}31 ธ.ค. 2569 ภาพรวม]? ฉบับร่าง)",
        "(รอบ [1 ม.ค. 2569\u{2013}31 ธ.ค. 2569]?)",
    ] {
        assert!(!month_date_ranges(text).is_empty(), "{text}");
    }
    // A `?` inside a token is a query, with or without a mark of an address beside it.
    for text in [
        "(รอบ [1 ม.ค. 2569\u{2013}31 ธ.ค. 2569]?a=1)",
        "(รอบ [1 ม.ค. 2569\u{2013}31 ธ.ค. 2569]?flag)",
    ] {
        assert_eq!(month_date_ranges(text), [], "{text}");
    }
}

#[test]
fn a_chain_joined_by_a_slash_has_no_month_date_range() {
    // The scanner reads `1ม.ค.69/2ม.ค.69` as an interval: two dates, not one endpoint.
    for text in [
        "1ม.ค.69/2ม.ค.69\u{2013}3ม.ค.69",
        "1ม.ค.69\u{2013}2ม.ค.69/3ม.ค.69",
    ] {
        assert_eq!(month_date_ranges(text), [], "{text}");
    }
}

#[test]
fn a_chain_joined_by_an_arrow_or_a_range_word_has_no_month_date_range() {
    let dates = |between: &str| format!("1 ม.ค. 69{between}2 ม.ค. 69\u{2013}3 ม.ค. 69");
    for between in [
        "->",
        "\u{2192}",
        " จนถึง ",
        " จนกระทั่ง ",
        " ไปจนถึง ",
        " to ",
        " through ",
        " thru ",
        " till ",
        " until ",
        " up to ",
        " TO ",
    ] {
        assert_eq!(month_date_ranges(&dates(between)), [], "{between:?}");
    }
}

#[test]
fn spaces_around_the_dash_and_a_bare_first_day_are_a_month_date_range() {
    // The offset is after the dash and the spaces that follow it: the first piece ends with the
    // dash, the second starts at its date.
    let text = "1 ม.ค. 2569 \u{2013} 31 ธ.ค. 2569";
    let dash = text.chars().position(|c| c == '\u{2013}').unwrap();
    assert_eq!(
        month_date_ranges(text),
        [(0, text.chars().count(), dash + 2)]
    );
    let text = "1\u{2013}31 ม.ค. 2569";
    assert_eq!(month_date_ranges(text), [(0, text.chars().count(), 2)]);
}

#[test]
fn the_parts_of_a_date_are_no_figures_of_their_own_where_letters_touch_it() {
    // Without the filter the day of the date is a figure too, `-9` stays together and the dash
    // no longer breaks from the day; with it only the date is.
    assert_eq!(pieces("a-9/2/43"), ["a", "-", "9/2/43"]);
}

#[test]
fn letters_touching_a_figure_belong_to_it_and_a_long_word_with_a_digit_is_no_figure() {
    for run in [
        "USD1,234,567.89",
        "1920x1080x2160",
        "ID12345678",
        "THB1,000kg",
    ] {
        assert_eq!(pieces(run), [run], "{run}");
    }
    // `abcdefghij5klmnopqrst` is one `Code` span to the scanner, and breaks like any long word:
    // between every character.
    let word = pieces("abcdefghij5klmnopqrst");
    assert_eq!(word.len(), 21, "{word:?}");
}

#[test]
fn a_figure_inside_a_span_with_many_letters_stays_whole_and_only_the_letters_break() {
    for (run, whole) in [
        ("Total1,234,567.89", "1,234,567.89"),
        ("ABCDE12345678", "12345678"),
        ("123456789012kilograms", "123456789012"),
        ("abcdefghij12345678klmnop", "12345678"),
    ] {
        let found = pieces(run);
        assert!(found.iter().any(|p| p == whole), "{run}: {found:?}");
    }
    // A date is one figure, letters and all.
    assert_eq!(pieces("1Jan2024"), ["1Jan2024"]);
}

#[test]
fn a_short_unit_after_a_no_break_space_belongs_to_the_figure_before_it() {
    for run in [
        "123456789012\u{A0}kg",
        "123456789012\u{A0}%",
        "123456789012\u{A0}\u{2030}",
    ] {
        assert_eq!(pieces(run), [run], "{run}");
    }
}

#[test]
fn the_letters_between_digit_runs_of_a_word_break_and_join_no_run() {
    for run in [
        "62a7790e1e2f83f7a0d3919e7258ceffd7e6c548",
        "A1B2C3D4E5F6G7H8",
    ] {
        let found = pieces(run);
        assert!(
            found.iter().all(|p| p.chars().count() <= 4),
            "{run}: {found:?}"
        );
    }
}

#[test]
fn an_ordinary_word_after_a_no_break_space_is_no_unit_of_the_figure_before_it() {
    for word in ["and", "the", "of", "KG", "kgs", "mins"] {
        let run = format!("123456789012{}{word}", '\u{A0}');
        assert_eq!(pieces(&run)[0], "123456789012", "{run}");
    }
}

#[test]
fn a_unit_over_a_unit_after_a_figure_is_never_broken_inside() {
    // `12.5mg/kg`: the letters after the slash are a listed unit of the figure, not a word that
    // breaks at every character.
    for run in ["12.5mg/kg", "60km/h", "3m/s", "5.5kWh/m"] {
        assert_eq!(pieces(run), [run], "{run}");
    }
    // A longer word after a slash is still prose.
    assert!(
        pieces("12/abcdefgh").len() > 2,
        "{:?}",
        pieces("12/abcdefgh")
    );
}

#[test]
fn a_squared_unit_after_a_slash_is_never_broken_inside() {
    // A superscript digit after the unit is not the start of the next figure.
    for run in ["9.8m/s\u{00B2}", "2,000/m\u{00B2}", "12.5mg/m\u{00B2}"] {
        assert_eq!(pieces(run), [run], "{run}");
    }
}

#[test]
fn a_numeral_after_a_slash_unit_that_is_no_superscript_keeps_the_break() {
    // Only a superscript digit is the unit's power. Every other numeral starts the next figure
    // or a word, as before: the slash still ends the piece.
    for (run, expected) in [
        (
            "12.5mg/kg\u{0E51}\u{0E52}",
            ["12.5mg/", "kg\u{0E51}\u{0E52}"],
        ),
        ("12.5mg/kg12", ["12.5mg/", "kg12"]),
        ("5kg/m\u{00BD}", ["5kg/", "m\u{00BD}"]),
        ("10USD/m\u{2460}", ["10USD/", "m\u{2460}"]),
        ("2mg/L\u{2082}", ["2mg/", "L\u{2082}"]),
        (
            "5kg/m\u{FF12}\u{FF10}\u{FF10}",
            ["5kg/", "m\u{FF12}\u{FF10}\u{FF10}"],
        ),
        (
            "5kg/m\u{096B}\u{0966}\u{0966}",
            ["5kg/", "m\u{096B}\u{0966}\u{0966}"],
        ),
    ] {
        assert_eq!(pieces(run), expected, "{run}");
    }
}

#[test]
fn a_tilde_between_two_figures_is_a_range_and_never_leads_the_second() {
    // `5~10` is "5 to 10": a break goes after the tilde, never before it, which would show
    // `~10`, "about 10".
    assert_eq!(pieces("5~10"), ["5~", "10"]);
    assert_eq!(pieces("5%~10%"), ["5%~", "10%"]);
    // A tilde after a space still leads its figure (`about 10`).
    assert_eq!(pieces("5 ~10").last().map(String::as_str), Some("~10"));
}

#[test]
fn a_list_of_amounts_with_currency_codes_is_not_one_piece_and_a_slash_takes_only_a_real_denominator()
 {
    // The code of the next amount (`USD200`) is no denominator of the one before it; nor is a
    // letter that starts a figure or a word (`B2`, `M2`, `h2`).
    for (run, expected) in [
        ("USD100/USD200/USD300", vec!["USD100/", "USD200/", "USD300"]),
        (
            "1,000USD/2,000USD/3,000USD",
            vec!["1,000USD/", "2,000USD/", "3,000USD"],
        ),
        ("A1/B2/C3", vec!["A1/", "B2/", "C3"]),
        ("10/M2", vec!["10/", "M2"]),
        ("x5/h2", vec!["x5/", "h2"]),
    ] {
        assert_eq!(pieces(run), expected, "{run}");
    }
    // A denominator that ends the token or meets a separator still joins.
    for run in ["12.5mg/kg", "60km/h", "5,000/kg", "5mg/kg;6mg/kg"] {
        assert!(
            pieces(run).iter().all(|p| !p.ends_with('k') && p != "g"),
            "{run}: {:?}",
            pieces(run)
        );
    }
}

#[test]
fn a_spaced_compound_unit_is_whole_too() {
    // `12.5 mg/kg` reaches the breaker as `12.5<NBSP>mg/kg`.
    assert_eq!(pieces("12.5\u{A0}mg/kg"), ["12.5\u{A0}mg/kg"]);
}

#[test]
fn a_tilde_after_a_currency_unit_is_a_range_too() {
    assert_eq!(
        pieces("100\u{20AC}~200\u{20AC}~300\u{20AC}"),
        ["100\u{20AC}~", "200\u{20AC}~", "300\u{20AC}"]
    );
    assert_eq!(pieces("5\u{0E3F}~10\u{0E3F}"), ["5\u{0E3F}~", "10\u{0E3F}"]);
}

// ---- Thai mark order ----

const TYPED: &str = "ก\u{0E33}\u{0E48}";
const LOGICAL: &str = "ก\u{0E48}\u{0E33}";

fn doc_of(title: Option<&str>, blocks: serde_json::Value) -> DocContent {
    serde_json::from_value(json!({"title": title, "blocks": blocks})).unwrap()
}

#[test]
fn check_doc_puts_a_tone_mark_in_front_of_sara_am_in_every_text() {
    let mut content = doc_of(
        Some(TYPED),
        json!([
            {"type": "heading", "level": 1, "text": [TYPED]},
            {"type": "paragraph", "text": [TYPED, {"claim": {"text": TYPED, "kind": "fact",
                "cite": [CitationId::new()]}}]},
            {"type": "list", "ordered": false, "items": [[TYPED]]},
            {"type": "table", "header": [[TYPED]], "rows": [[[TYPED]]]},
        ]),
    );
    check_doc(&mut content).unwrap();
    let text = serde_json::to_string(&content).unwrap();
    assert!(!text.contains(TYPED), "{text}");
    assert_eq!(text.matches(LOGICAL).count(), 7, "{text}");
}

#[test]
fn check_doc_leaves_a_tone_mark_with_no_consonant_where_it_is() {
    let mut content = doc_of(
        None,
        json!([{"type": "paragraph", "text": [" \u{0E33}\u{0E48}"]}]),
    );
    check_doc(&mut content).unwrap();
    assert_eq!(
        serde_json::to_string(&content)
            .unwrap()
            .matches(" \u{0E33}\u{0E48}")
            .count(),
        1
    );
}

#[test]
fn check_sheets_puts_a_tone_mark_in_front_of_sara_am_in_text_and_claim_cells() {
    let mut sheets: Vec<SheetSpec> = serde_json::from_value(json!([{"name": "S", "rows": [
        [TYPED, {"claim": {"text": TYPED, "kind": "fact", "cite": [CitationId::new()]}}]]}]))
    .unwrap();
    check_sheets(&mut sheets).unwrap();
    let text = serde_json::to_string(&sheets).unwrap();
    assert!(!text.contains(TYPED), "{text}");
    assert_eq!(text.matches(LOGICAL).count(), 2, "{text}");
}

#[test]
fn a_doubled_thai_mark_is_refused_by_name_and_block() {
    let doubled = "ก\u{0E48}\u{0E48}";
    let refused = |title: Option<&str>, blocks: serde_json::Value| {
        let mut content = doc_of(title, blocks);
        check_doc(&mut content).unwrap();
        doubled_mark_in_doc(&content)
    };
    let want = |at: &str| Err(format!("doubled_thai_mark U+0E48 {at}"));
    assert_eq!(refused(Some(doubled), json!([])), want("block:0"));
    let para = |text: serde_json::Value| json!({"type": "paragraph", "text": [text]});
    assert_eq!(
        refused(None, json!([para(json!("ก")), para(json!(doubled))])),
        want("block:2")
    );
    let cited = json!({"claim": {"text": doubled, "kind": "fact", "cite": [CitationId::new()]}});
    assert_eq!(refused(None, json!([para(cited)])), want("block:1"));
    assert_eq!(
        refused(
            None,
            json!([para(json!("ก")), {"type": "list", "ordered": true,
            "items": [["x"], [doubled]]}])
        ),
        want("block:2")
    );
    assert_eq!(
        refused(
            None,
            json!([{"type": "table", "header": [], "rows": [[["x"], [doubled]]]}])
        ),
        want("block:1")
    );
    // A tone typed twice after SARA AM is doubled once the reorder has run.
    assert_eq!(
        refused(None, json!([para(json!("ก\u{0E33}\u{0E48}\u{0E48}"))])),
        want("block:1")
    );
    // Another mark, other than a tone mark, doubled.
    assert_eq!(
        refused(None, json!([para(json!("ก\u{0E34}\u{0E34}"))])),
        Err("doubled_thai_mark U+0E34 block:1".to_owned())
    );
    // The same mark on two bases, or two different marks on one base, is fine.
    for text in [
        "ก\u{0E48} ก\u{0E48}",
        "ก\u{0E48}ก\u{0E48}",
        "ก\u{0E34}\u{0E48}",
        "น้ำ",
        "ก\u{0E48}",
    ] {
        assert_eq!(
            refused(None, json!([para(json!(text))])),
            Ok(()),
            "{text:?}"
        );
    }
}

#[test]
fn a_doubled_thai_mark_in_a_workbook_is_refused_with_its_cell_or_sheet() {
    let doubled = "ก\u{0E49}\u{0E49}";
    let refused = |name: &str, rows: serde_json::Value| {
        let mut sheets: Vec<SheetSpec> =
            serde_json::from_value(json!([{"name": name, "rows": rows}])).unwrap();
        check_sheets(&mut sheets).unwrap();
        doubled_mark_in_sheets(&sheets)
    };
    assert_eq!(
        refused("S", json!([["x", "y"], ["z", doubled]])),
        Err("doubled_thai_mark U+0E49 cell:S!B2".to_owned())
    );
    let cited = json!({"claim": {"text": doubled, "kind": "fact", "cite": [CitationId::new()]}});
    assert_eq!(
        refused("S", json!([[cited]])),
        Err("doubled_thai_mark U+0E49 cell:S!A1".to_owned())
    );
    assert_eq!(
        refused(doubled, json!([["x"]])),
        Err(format!("doubled_thai_mark U+0E49 sheet:{doubled}"))
    );
    assert_eq!(refused("S", json!([["น้ำ", "ก\u{0E49}"]])), Ok(()));
}

#[test]
fn a_text_or_claim_inline_that_starts_with_a_thai_mark_is_refused_as_stray() {
    let refused = |title: Option<&str>, blocks: serde_json::Value| {
        let mut content = doc_of(title, blocks);
        check_doc(&mut content).unwrap();
        stray_start_in_doc(&content)
    };
    let want = |mark: &str, at: &str| Err(format!("stray_thai_mark {mark} {at}"));
    let para = |inlines: serde_json::Value| json!({"type": "paragraph", "text": inlines});
    let cited =
        |text: &str| json!({"claim": {"text": text, "kind": "fact", "cite": [CitationId::new()]}});
    assert_eq!(
        refused(Some("\u{0E48}ก"), json!([])),
        want("U+0E48", "block:0")
    );
    // A tone on a base in the previous inline is still refused: no inline is reordered or
    // joined across.
    assert_eq!(
        refused(None, json!([para(json!(["ก", "\u{0E48}"]))])),
        want("U+0E48", "block:1")
    );
    assert_eq!(
        refused(None, json!([para(json!(["ก\u{0E33}", "\u{0E48}x"]))])),
        want("U+0E48", "block:1")
    );
    assert_eq!(
        refused(
            None,
            json!([
                para(json!(["ok"])),
                para(json!(["ok", cited("\u{0E48}12.5")]))
            ])
        ),
        want("U+0E48", "block:2")
    );
    assert_eq!(
        refused(
            None,
            json!([{"type": "table", "header": [], "rows": [[["x"], ["\u{0E34}"]]]}])
        ),
        want("U+0E34", "block:1")
    );
    for ok in ["ก\u{0E48}", "น้ำ", "x", ""] {
        assert_eq!(refused(None, json!([para(json!([ok]))])), Ok(()), "{ok:?}");
    }
}

#[test]
fn a_cell_that_starts_with_a_thai_mark_is_refused_as_stray_with_its_cell() {
    let mut sheets: Vec<SheetSpec> = serde_json::from_value(json!([{"name": "S", "rows": [
        ["x", "\u{0E49}ก"]]}]))
    .unwrap();
    check_sheets(&mut sheets).unwrap();
    assert_eq!(
        stray_start_in_sheets(&sheets),
        Err("stray_thai_mark U+0E49 cell:S!B1".to_owned())
    );
}

#[test]
fn the_same_tone_on_both_sides_of_sara_am_is_doubled() {
    let mut content = doc_of(
        None,
        json!([{"type": "paragraph", "text": ["ก\u{0E48}\u{0E33}\u{0E48}"]}]),
    );
    check_doc(&mut content).unwrap();
    assert_eq!(
        doubled_mark_in_doc(&content),
        Err("doubled_thai_mark U+0E48 block:1".to_owned())
    );
}

#[test]
fn a_tone_after_sara_am_that_the_key_would_place_elsewhere_is_refused() {
    // `กำ่` then a mark: the match key moves the tone past the mark, the writer's reorder
    // cannot, so the text is refused rather than written in an order the key disagrees with.
    for tail in ["\u{0E47}", "\u{0E38}"] {
        let mut content = doc_of(
            None,
            json!([{"type": "paragraph", "text": [format!("{TYPED}{tail}")]}]),
        );
        assert_eq!(
            check_doc(&mut content),
            Err(ContentError("thai_mark_order")),
            "{tail:?}"
        );
    }
}

#[test]
fn check_sheets_puts_a_tone_mark_in_front_of_sara_am_in_a_sheet_name() {
    let mut sheets: Vec<SheetSpec> =
        serde_json::from_value(json!([{"name": TYPED, "rows": [["x"]]}])).unwrap();
    check_sheets(&mut sheets).unwrap();
    assert_eq!(sheets[0].name, LOGICAL);
}

#[test]
fn a_text_with_a_thanthakhat_after_the_tone_after_sara_am_is_written_in_logical_order() {
    let mut content = doc_of(
        None,
        json!([{"type": "paragraph", "text": [format!("{TYPED}\u{0E4C}")]}]),
    );
    check_doc(&mut content).unwrap();
    assert_eq!(
        serde_json::to_string(&content)
            .unwrap()
            .matches(&format!("{LOGICAL}\u{0E4C}"))
            .count(),
        1
    );
}

#[test]
fn an_inline_that_starts_with_sara_am_is_refused_as_stray() {
    let mut content = doc_of(
        None,
        json!([
            {"type": "paragraph", "text": ["ราคา น", "\u{0E33}\u{0E49} ดี"]},
            {"type": "paragraph", "text": ["ok"]},
        ]),
    );
    check_doc(&mut content).unwrap();
    assert_eq!(
        stray_start_in_doc(&content),
        Err("stray_thai_mark U+0E33 block:1".to_owned())
    );
    let cited = json!({"claim": {"text": "\u{0E33}", "kind": "fact", "cite": [CitationId::new()]}});
    let mut content = doc_of(None, json!([{"type": "paragraph", "text": ["ok", cited]}]));
    check_doc(&mut content).unwrap();
    assert_eq!(
        stray_start_in_doc(&content),
        Err("stray_thai_mark U+0E33 block:1".to_owned())
    );
    let mut sheets: Vec<SheetSpec> =
        serde_json::from_value(json!([{"name": "S", "rows": [["x", "\u{0E33}\u{0E49}"]]}]))
            .unwrap();
    check_sheets(&mut sheets).unwrap();
    assert_eq!(
        stray_start_in_sheets(&sheets),
        Err("stray_thai_mark U+0E33 cell:S!B1".to_owned())
    );
}

#[test]
fn a_year_span_whose_second_part_is_no_date_is_not_split() {
    // The scanner reads `FY2024\u{2013}26` as one date, and `26` alone holds none: the span stays
    // one piece, as before the date-range break.
    assert_eq!(pieces("FY2024\u{2013}26"), ["FY2024\u{2013}26"]);
}

#[test]
fn a_mark_after_a_zero_width_space_is_stray_in_a_doc_as_in_a_pdf() {
    // A ZWSP is not a base, so the tone under it has no consonant: the PDF writer refuses
    // this shape, and so must the DOCX one, in one inline or across two.
    for text in [
        json!(["ก\u{200B}\u{0E33}\u{0E48}"]),
        json!(["ก", "\u{200B}\u{0E33}\u{0E48}"]),
    ] {
        let mut content = doc_of(None, json!([{"type": "paragraph", "text": text}]));
        check_doc(&mut content).unwrap();
        assert_eq!(
            stray_mark_in_doc(&content),
            Err("stray_thai_mark U+0E48 block:1".to_owned())
        );
    }
    let mut content = doc_of(
        Some("ก\u{200B}\u{0E33}\u{0E48}"),
        json!([{"type": "paragraph", "text": ["ok"]}]),
    );
    check_doc(&mut content).unwrap();
    assert_eq!(
        stray_mark_in_doc(&content),
        Err("stray_thai_mark U+0E48 block:0".to_owned())
    );
    let mut sheets: Vec<SheetSpec> = serde_json::from_value(
        json!([{"name": "S", "rows": [["x", "ก\u{200B}\u{0E33}\u{0E48}"]]}]),
    )
    .unwrap();
    check_sheets(&mut sheets).unwrap();
    assert_eq!(
        stray_mark_in_sheets(&sheets),
        Err("stray_thai_mark U+0E48 cell:S!B1".to_owned())
    );
}

#[test]
fn a_sheet_name_of_marks_only_is_stray() {
    let mut sheets: Vec<SheetSpec> =
        serde_json::from_value(json!([{"name": "\u{0E33}\u{0E48}", "rows": [["x"]]}])).unwrap();
    check_sheets(&mut sheets).unwrap();
    assert_eq!(
        stray_mark_in_sheets(&sheets),
        Err("stray_thai_mark U+0E48 sheet:\u{0E33}\u{0E48}".to_owned())
    );
}

/// SplitMix64, seeded: the same texts on every run.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> usize {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        usize::try_from(z ^ (z >> 31)).unwrap()
    }

    fn pick<T: Copy>(&mut self, items: &[T]) -> T {
        items[self.next() % items.len()]
    }
}

/// One well-formed syllable or token: an optional leading vowel, a consonant, then an optional
/// vowel above or below it, an optional tone or other mark (a lone one too), SARA AM alone or
/// with a tone typed either way round, an optional final consonant; or a lone SARA AM after a
/// consonant, ๆ, ฯ, a Thai digit.
fn well_formed_token(rng: &mut Rng) -> String {
    let consonants = ['ก', 'ข', 'น', 'ท', 'ฤ', 'ฦ', 'ร', 'อ', 'ส'];
    let leading = ['เ', 'แ', 'โ', 'ไ', 'ใ'];
    let above_below = [
        '\u{0E31}', '\u{0E34}', '\u{0E35}', '\u{0E36}', '\u{0E37}', '\u{0E38}', '\u{0E39}',
    ];
    let marks = [
        '\u{0E47}', '\u{0E48}', '\u{0E49}', '\u{0E4A}', '\u{0E4B}', '\u{0E4C}', '\u{0E4D}',
    ];
    let tones = ['\u{0E48}', '\u{0E49}', '\u{0E4A}', '\u{0E4B}'];
    let mut text = String::new();
    match rng.next() % 12 {
        0 => text.push('ๆ'),
        1 => text.push('ฯ'),
        2 => text.push(rng.pick(&['๐', '๑', '๕', '๙'])),
        _ => {
            if rng.next().is_multiple_of(4) {
                text.push(rng.pick(&leading));
            }
            text.push(rng.pick(&consonants));
            match rng.next() % 8 {
                0 => text.push(rng.pick(&above_below)),
                1 => {
                    text.push(rng.pick(&above_below));
                    text.push(rng.pick(&tones));
                }
                2 => text.push(rng.pick(&marks)),
                3 => text.push('\u{0E3A}'),
                4 => text.push('\u{0E33}'),
                5 => {
                    text.push('\u{0E33}');
                    text.push(rng.pick(&tones));
                }
                6 => {
                    text.push(rng.pick(&tones));
                    text.push('\u{0E33}');
                }
                _ => {}
            }
            if rng.next().is_multiple_of(3) {
                text.push(rng.pick(&consonants));
            }
        }
    }
    text
}

fn well_formed_text(rng: &mut Rng) -> String {
    let gaps = ["", " ", "\u{200B}", "a", "1"];
    let mut text = String::new();
    for _ in 0..=rng.next() % 5 {
        text.push_str(&well_formed_token(rng));
        text.push_str(rng.pick(&gaps));
    }
    text
}

fn pdf_chain(content: &DocContent) -> Result<(), String> {
    let mut content = content.clone();
    crate::docs::typst_report::strip_word_joiners(&mut content);
    admit_pdf(content).map(drop)
}

fn docx_chain(content: &DocContent) -> Result<(), String> {
    admit_docx(content.clone()).map(drop)
}

fn xlsx_chain(sheets: &[SheetSpec]) -> Result<(), String> {
    admit_xlsx(sheets.to_vec()).map(drop)
}

fn inline_json(text: &str, cited: bool) -> serde_json::Value {
    if cited {
        json!({"claim": {"text": text, "kind": "fact", "cite": [CitationId::new()]}})
    } else {
        json!(text)
    }
}

#[test]
fn well_formed_thai_is_never_refused_by_any_writer() {
    let mut rng = Rng(0x273);
    for _ in 0..20_000 {
        let inlines: Vec<(String, bool)> = (0..=rng.next() % 3)
            .map(|_| (well_formed_text(&mut rng), rng.next().is_multiple_of(3)))
            .collect();
        // A cited claim is followed by `[n]`, so what comes after it must not need a base.
        let text: Vec<_> = inlines.iter().map(|(t, c)| inline_json(t, *c)).collect();
        let title = (rng.next().is_multiple_of(4)).then(|| well_formed_text(&mut rng));
        let content = doc_of(
            title.as_deref(),
            json!([{"type": "paragraph", "text": text}]),
        );
        assert_eq!(docx_chain(&content), Ok(()), "{inlines:?} {title:?}");
        assert_eq!(pdf_chain(&content), Ok(()), "{inlines:?} {title:?}");
        let (text, cited) = &inlines[0];
        let name = well_formed_text(&mut rng);
        let sheets: Vec<SheetSpec> = serde_json::from_value(
            json!([{"name": name, "rows": [[inline_json(text, *cited), text]]}]),
        )
        .unwrap();
        assert_eq!(xlsx_chain(&sheets), Ok(()), "{inlines:?} {name:?}");
    }
}

/// The name and code point of a refusal, without its place.
fn kind_of(result: &Result<(), String>) -> Option<String> {
    result.as_ref().err().map(|e| {
        let mut words = e.splitn(3, ' ');
        match (words.next(), words.next(), words.next()) {
            (Some(name), Some(mark), Some(_)) => format!("{name} {mark}"),
            _ => e.clone(),
        }
    })
}

/// Whether a writer's result is PDF's, by name and code point. With a word joiner in the text
/// an Office writer may refuse a SARA AM that PDF, which strips the joiner first, reorders (or
/// refuses later for another mark): it names `thai_mark_order`, the safe side. Without a joiner
/// the two must agree, a refusal PDF makes without a place included.
fn same_refusal(got: &Result<(), String>, pdf: &Result<(), String>, joiner: bool) -> bool {
    got == pdf || (joiner && got.as_ref().is_err_and(|e| e == "thai_mark_order"))
}

#[test]
fn the_three_writers_refuse_the_same_text_with_the_same_name_and_mark() {
    // Anything goes: well formed or not, marks, SARA AM, ZWSP and the word joiner.
    let soup = [
        'ก', 'น', 'เ', '\u{0E33}', '\u{0E31}', '\u{0E34}', '\u{0E38}', '\u{0E47}', '\u{0E48}',
        '\u{0E49}', '\u{0E4C}', '\u{0E4D}', '\u{0E3A}', 'ๆ', '๑', ' ', 'a', '\u{200B}', '\u{2060}',
        '\u{2060}',
    ];
    let mut rng = Rng(0x277);
    let (mut refused, mut accepted) = (0, 0);
    for _ in 0..30_000 {
        let inlines: Vec<(String, bool)> = (0..=rng.next() % 2)
            .map(|_| {
                let text: String = (0..=rng.next() % 5).map(|_| rng.pick(&soup)).collect();
                (text, rng.next().is_multiple_of(3))
            })
            .collect();
        let title = (rng.next().is_multiple_of(5)).then(|| rng.pick(&soup).to_string());
        let text: Vec<_> = inlines.iter().map(|(t, c)| inline_json(t, *c)).collect();
        let content = doc_of(
            title.as_deref(),
            json!([{"type": "paragraph", "text": text}]),
        );
        let pdf = pdf_chain(&content);
        let joiner = inlines.iter().any(|(t, _)| t.contains('\u{2060}'))
            || title.as_deref().is_some_and(|t| t.contains('\u{2060}'));
        let docx = docx_chain(&content);
        assert!(
            same_refusal(&docx, &pdf, joiner),
            "docx: {inlines:?} {title:?} {docx:?} {pdf:?}"
        );
        if pdf.is_ok() {
            accepted += 1
        } else {
            refused += 1
        }
        if inlines.len() == 1 && title.is_none() {
            let (text, cited) = &inlines[0];
            let sheets: Vec<SheetSpec> = serde_json::from_value(
                json!([{"name": "S", "rows": [[inline_json(text, *cited)]]}]),
            )
            .unwrap();
            let xlsx = xlsx_chain(&sheets);
            let (xk, pk) = (kind_of(&xlsx), kind_of(&pdf));
            assert!(
                same_refusal(&xk.map_or(Ok(()), Err), &pk.map_or(Ok(()), Err), joiner),
                "xlsx: {inlines:?} {xlsx:?} {pdf:?}"
            );
            if let Some(place) = xlsx.as_ref().err().filter(|e| e.contains(' ')) {
                assert!(place.ends_with("cell:S!A1"), "{place}");
            }
            // A sheet name is a run of its own: the same rules as a paragraph of that text,
            // a different place. A name another rule refuses (empty, too long) is skipped.
            let named: Vec<SheetSpec> =
                serde_json::from_value(json!([{"name": text, "rows": [["x"]]}])).unwrap();
            let name = xlsx_chain(&named);
            if name.as_ref().err().is_none_or(|e| e.contains("thai_mark")) {
                let plain = doc_of(None, json!([{"type": "paragraph", "text": [text]}]));
                let (nk, pk) = (kind_of(&name), kind_of(&pdf_chain(&plain)));
                assert!(
                    same_refusal(&nk.map_or(Ok(()), Err), &pk.map_or(Ok(()), Err), joiner),
                    "sheet name: {text:?} {name:?}"
                );
                if let Some(place) = name.as_ref().err().filter(|e| e.contains(' ')) {
                    assert!(place.contains("sheet:"), "{place}");
                }
            }
        }
    }
    assert!(refused > 2_000 && accepted > 2_000, "{refused} {accepted}");
}

#[test]
fn an_xlsx_sheet_name_is_refused_when_it_starts_with_sara_am_as_a_cell_is() {
    for (name, mark) in [
        ("\u{0E33}", "U+0E33"),
        ("\u{0E33}ก", "U+0E33"),
        ("\u{0E33}\u{0E48}", "U+0E48"),
    ] {
        let sheets: Vec<SheetSpec> =
            serde_json::from_value(json!([{"name": name, "rows": [["x"]]}])).unwrap();
        assert_eq!(
            xlsx_chain(&sheets),
            Err(format!("stray_thai_mark {mark} sheet:{name}")),
            "{name:?}"
        );
    }
}

#[test]
fn the_word_joiner_is_ignored_by_the_thai_checks_as_the_pdf_writer_ignores_it() {
    // The PDF writer strips U+2060 first: what it accepts the Office writers accept, and what
    // it refuses they refuse, by the same name.
    for (text, refusal) in [
        ("ก\u{2060}\u{0E34}\u{0E48}", None),
        ("xกกิ\u{2060}\u{0E48}", None),
        ("\u{2060}\u{0E33}", Some("stray_thai_mark U+0E33")),
        (
            "ก\u{0E49}\u{2060}\u{0E49}",
            Some("doubled_thai_mark U+0E49"),
        ),
        ("\u{2060}\u{0E48}", Some("stray_thai_mark U+0E48")),
    ] {
        let content = doc_of(None, json!([{"type": "paragraph", "text": [text]}]));
        let sheets: Vec<SheetSpec> =
            serde_json::from_value(json!([{"name": "S", "rows": [[text]]}])).unwrap();
        let named: Vec<SheetSpec> =
            serde_json::from_value(json!([{"name": text, "rows": [["x"]]}])).unwrap();
        for (writer, got) in [
            ("pdf", pdf_chain(&content)),
            ("docx", docx_chain(&content)),
            ("xlsx cell", xlsx_chain(&sheets)),
            ("xlsx name", xlsx_chain(&named)),
        ] {
            assert_eq!(kind_of(&got).as_deref(), refusal, "{writer}: {text:?}");
        }
    }
}

#[test]
fn the_run_rule_comes_before_the_start_rule_as_in_the_pdf_writer() {
    let content = doc_of(
        None,
        json!([{"type": "paragraph", "text": ["\u{0E33}\u{0E48}"]}]),
    );
    assert_eq!(
        docx_chain(&content),
        Err("stray_thai_mark U+0E48 block:1".to_owned())
    );
    // The title is a run of its own and is read first.
    let content = doc_of(
        Some("เ\u{0E48}"),
        json!([{"type": "paragraph", "text": ["\u{0E48}"]}]),
    );
    assert_eq!(
        docx_chain(&content),
        Err("stray_thai_mark U+0E48 block:0".to_owned())
    );
    let content = doc_of(
        Some("\u{0E33}"),
        json!([{"type": "paragraph", "text": ["\u{0E48}"]}]),
    );
    assert_eq!(
        docx_chain(&content),
        Err("stray_thai_mark U+0E48 block:1".to_owned())
    );
    let sheets: Vec<SheetSpec> =
        serde_json::from_value(json!([{"name": "S", "rows": [["\u{0E33}\u{0E48}"]]}])).unwrap();
    assert_eq!(
        xlsx_chain(&sheets),
        Err("stray_thai_mark U+0E48 cell:S!A1".to_owned())
    );
}

#[test]
fn a_cited_claim_is_read_by_the_run_rule_in_a_doc_and_a_workbook() {
    // The claim's own text is read: a ZWSP leaves the tone with no consonant.
    let content = doc_of(
        None,
        json!([{"type": "paragraph", "text": [inline_json("ก\u{200B}\u{0E33}\u{0E48}", true)]}]),
    );
    assert_eq!(
        docx_chain(&content),
        Err("stray_thai_mark U+0E48 block:1".to_owned())
    );
    // The footnote marker after a cited claim stands between it and the next inline.
    let content = doc_of(
        None,
        json!([{"type": "paragraph", "text": [inline_json("ก", true), "\u{0E33}\u{0E48}"]}]),
    );
    assert_eq!(
        docx_chain(&content),
        Err("stray_thai_mark U+0E48 block:1".to_owned())
    );
    let sheets: Vec<SheetSpec> = serde_json::from_value(
        json!([{"name": "S", "rows": [[inline_json("ก\u{200B}\u{0E33}\u{0E48}", true)]]}]),
    )
    .unwrap();
    assert_eq!(
        xlsx_chain(&sheets),
        Err("stray_thai_mark U+0E48 cell:S!A1".to_owned())
    );
}

#[test]
fn a_word_joiner_does_not_hide_a_sara_am_that_needs_a_reorder_in_any_office_path() {
    // PDF strips U+2060, reorders `กำ่` and refuses it as `thai_mark_order` when a mark follows
    // the tone. The Office writers keep the joiner in the text but refuse the same shapes.
    for text in [
        "ข้อ กำ\u{2060}\u{0E48}\u{0E34}",
        "ก\u{2060}ำ\u{0E48}\u{0E34}",
    ] {
        let doc = |inline: serde_json::Value| {
            doc_of(None, json!([{"type": "paragraph", "text": [inline]}]))
        };
        let sheet = |name: &str, cell: serde_json::Value| -> Vec<SheetSpec> {
            serde_json::from_value(json!([{"name": name, "rows": [[cell]]}])).unwrap()
        };
        let refused = Err("thai_mark_order".to_owned());
        assert_eq!(pdf_chain(&doc(json!(text))), refused, "pdf {text:?}");
        assert_eq!(docx_chain(&doc(json!(text))), refused, "docx text {text:?}");
        assert_eq!(
            docx_chain(&doc(inline_json(text, true))),
            refused,
            "docx cited {text:?}"
        );
        assert_eq!(
            xlsx_chain(&sheet("S", json!(text))),
            refused,
            "xlsx cell {text:?}"
        );
        assert_eq!(
            xlsx_chain(&sheet("S", inline_json(text, true))),
            refused,
            "xlsx cited {text:?}"
        );
        assert_eq!(
            xlsx_chain(&sheet(text, json!("x"))),
            refused,
            "xlsx name {text:?}"
        );
    }
}

fn word_joiner_doc() -> DocContent {
    doc_of(
        Some("T\u{2060}itle"),
        json!([
            {"type": "paragraph", "text": ["pa\u{2060}ra", inline_json("1\u{2060}2.5", true)]},
            {"type": "table", "header": [["h\u{2060}"]], "rows": [[["c\u{2060}ell"]]]},
        ]),
    )
}

fn all_texts(content: &DocContent) -> Vec<String> {
    let mut out: Vec<String> = content.title.iter().cloned().collect();
    let mut run = |inlines: &[Inline]| {
        for i in inlines {
            out.push(match i {
                Inline::Text(t) => t.clone(),
                Inline::Claim(c) => c.claim.text.clone(),
            });
        }
    };
    for block in &content.blocks {
        for r in block_runs(block) {
            run(r);
        }
    }
    out
}

#[test]
fn pdf_admission_strips_word_joiners_from_every_text() {
    let admitted = admit_pdf(word_joiner_doc()).expect("admitted");
    let texts = all_texts(&admitted);
    assert!(texts.iter().all(|t| !t.contains('\u{2060}')), "{texts:?}");
    assert!(texts.contains(&"12.5".to_owned()), "{texts:?}");
}

#[test]
fn office_admission_keeps_word_joiners_in_the_recorded_text() {
    let admitted = admit_docx(word_joiner_doc()).expect("docx admitted");
    assert!(all_texts(&admitted).contains(&"1\u{2060}2.5".to_owned()));
    let sheets: Vec<SheetSpec> =
        serde_json::from_value(json!([{"name": "S", "rows": [["a\u{2060}b"]]}])).unwrap();
    let admitted = admit_xlsx(sheets).expect("xlsx admitted");
    assert!(format!("{admitted:?}").contains("\\u{2060}"), "Debug escapes it");
}

#![allow(
    clippy::disallowed_methods,
    reason = "The shared writer environment drains SQL"
)]
//! The PDF report writer (SP2a Task 32).
#[path = "support/files.rs"]
mod files;
#[path = "support/pool.rs"]
mod pool;
#[path = "support/rss.rs"]
mod rss;
#[allow(dead_code)]
mod support;
#[path = "support/writers.rs"]
mod writers;

use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use std::{
    collections::BTreeSet,
    time::{Duration, Instant},
};

use katwork::{
    agent::{ToolError, ToolRegistry},
    artifacts::MediaType,
    docs::{
        self, DocError, DocLimits, Extracted, HiddenWhy, MediaKind, Rendered, TextLayer,
        content::DocContent,
        deadline,
        tools::{WritePdfReport, read_back},
        typst_report::{check_pdf_content, page_estimate, render_pdf_report, report_data},
        typst_world::ReportWorld,
    },
    evidence::{citation::CitationRow, source_ref::SourceRef},
    ids::*,
    types::SideEffect,
};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;
use writers::{Env, bounded, call, claim, code, doc_args, file_id, para};

// ---- Helpers ----

fn content(blocks: Value) -> DocContent {
    serde_json::from_value(json!({ "blocks": blocks })).unwrap()
}

fn titled(title: &str, blocks: Value) -> DocContent {
    serde_json::from_value(json!({ "title": title, "blocks": blocks })).unwrap()
}

/// A citation of fixed values but its id and the `display` its footnote shows.
fn row(id: CitationId, display: &str) -> CitationRow {
    let source_ref: SourceRef =
        serde_json::from_str(include_str!("fixtures/evidence/source_ref_pdf.json")).unwrap();
    CitationRow {
        id,
        span_id: SpanId::new(),
        artifact_id: ArtifactId::new(),
        job_id: JobId::new(),
        exact: "x".into(),
        source_ref,
        display: display.into(),
    }
}

fn render(c: &DocContent, rows: &[CitationRow]) -> Rendered {
    render_pdf_report(c, rows, &DocLimits::default()).unwrap()
}

fn pdf_text(bytes: &[u8]) -> Extracted {
    docs::extract(MediaKind::Pdf, bytes, &DocLimits::default()).unwrap()
}

fn key(text: &str) -> String {
    katwork_thai::match_key(text).text
}

/// Every font name in the PDF, subset tag removed.
fn font_names(bytes: &[u8]) -> BTreeSet<String> {
    let doc = lopdf::Document::load_mem(bytes).unwrap();
    let mut names = BTreeSet::new();
    for object in doc.objects.values() {
        let Ok(dict) = object.as_dict() else { continue };
        if dict.get(b"Type").and_then(|t| t.as_name()).ok() != Some(b"Font".as_slice()) {
            continue;
        }
        if let Ok(name) = dict.get(b"BaseFont").and_then(|n| n.as_name()) {
            let name = String::from_utf8_lossy(name).into_owned();
            let bare = match name.split_once('+') {
                Some((tag, rest))
                    if tag.len() == 6 && tag.bytes().all(|b| b.is_ascii_uppercase()) =>
                {
                    rest.to_owned()
                }
                _ => name,
            };
            names.insert(bare);
        }
    }
    names
}

const BUNDLED: [&str; 6] = [
    "Sarabun-Regular",
    "Sarabun-Bold",
    "Sarabun-Italic",
    "Sarabun-BoldItalic",
    "NotoSansThai-Regular",
    "NotoSansThai-Bold",
];

/// About `chars` Thai characters of words and spaces, varied by `seed`.
fn thai(chars: usize, seed: usize) -> String {
    const WORDS: [&str; 8] = [
        "รายงาน",
        "ผลการดำเนินงาน",
        "ประจำปี",
        "ของบริษัท",
        "เพิ่มขึ้น",
        "จากปีก่อน",
        "อย่างมีนัยสำคัญ",
        "ตามที่เสนอ",
    ];
    let mut out = String::new();
    let mut i = seed;
    while out.chars().count() < chars {
        out.push_str(WORDS[i % WORDS.len()]);
        out.push(if i.is_multiple_of(3) { ' ' } else { '\u{200B}' });
        i += 1 + seed % 3;
    }
    out.chars().take(chars).collect()
}

fn lines_of(extracted: &Extracted) -> Vec<String> {
    extracted.blocks.iter().map(|b| b.text.clone()).collect()
}

fn hidden(extracted: &Extracted) -> Vec<(HiddenWhy, String)> {
    extracted
        .blocks
        .iter()
        .filter_map(|b| b.hidden.map(|why| (why, b.text.chars().take(40).collect())))
        .collect()
}

/// The right edge of the widest line of the report, in points.
fn widest_line(extracted: &Extracted) -> f32 {
    extracted
        .blocks
        .iter()
        .flat_map(|b| b.lines.iter())
        .map(|line| line.rect[2])
        .fold(0.0, f32::max)
}

/// The right text margin of an A4 page with 2.5 cm margins, in points.
const RIGHT_MARGIN: f32 = 595.3 - 70.9;

fn one_column_table(rows: usize) -> DocContent {
    let rows: Vec<Value> = (0..rows).map(|_| json!([["x"]])).collect();
    content(json!([{"type": "table", "header": [], "rows": rows}]))
}

// ---- The renderer ----

#[test]
fn report_uses_only_bundled_fonts() {
    let c = content(json!([
        {"type": "heading", "level": 1, "text": ["หัวข้อ รายงาน"]},
        {"type": "paragraph", "text": ["รายได้รวม 1,250 ล้านบาท ˗ 2567"]},
        {"type": "paragraph", "text": ["English text and \u{02D7} a mark."]},
        {"type": "table", "header": [["ปี"], ["Total"]], "rows": [[["2567"], ["1,250"]]]},
    ]));
    let names = font_names(&render(&c, &[]).bytes);
    assert!(!names.is_empty());
    assert!(
        names.iter().all(|n| BUNDLED.contains(&n.as_str())),
        "{names:?}"
    );
    assert!(names.contains("NotoSansThai-Regular"), "{names:?}");
    assert!(names.contains("Sarabun-Bold"), "{names:?}");
}

#[test]
fn kat_text_with_typst_markup_is_literal() {
    let id = CitationId::new();
    let texts = [
        "#set text(red)",
        "#show: none",
        "*bold*",
        "_it_",
        "<label>",
        "@ref",
        "`code`",
        "a\\",
        "\\u{41}",
        "// c",
        "/* c */",
    ];
    let mut inlines: Vec<Value> = texts.iter().map(|t| json!(format!("{t} x"))).collect();
    inlines.push(claim("$x^2$ #eval(\"1\")", "fact", &[id]));
    let c = content(json!([
        {"type": "paragraph", "text": ["#import \"@preview/x:0.1.0\": *"]},
        {"type": "paragraph", "text": inlines},
    ]));
    let rows = [row(id, "src")];
    let rendered = render(&c, &rows);
    let all = key(&lines_of(&pdf_text(&rendered.bytes)).join(" "));
    for text in texts
        .iter()
        .chain(&["#import \"@preview/x:0.1.0\": *", "$x^2$ #eval(\"1\")"])
    {
        assert!(all.contains(&key(text)), "{text}");
    }
    let world = ReportWorld::new(report_data(&c, &rows).unwrap());
    typst::compile::<typst_layout::PagedDocument>(&world)
        .output
        .unwrap();
    assert_eq!(world.foreign_requests(), 0);
}

#[test]
fn footnotes_carry_citation_display() {
    let (a, b) = (CitationId::new(), CitationId::new());
    let c = content(json!([
        {"type": "paragraph", "text": [claim("one", "fact", &[a, b]), " and ", claim("two", "fact", &[a])]},
    ]));
    let rows = [
        row(a, "รายงาน 2567 หน้า 4.pdf"),
        row(b, "notes [draft] v2.docx"),
    ];
    let extracted = pdf_text(&render(&c, &rows).bytes);
    let all = key(&lines_of(&extracted).join(" "));
    for want in [
        "[1]รายงาน 2567 หน้า 4.pdf",
        "[2]notes [draft] v2.docx",
        "[3]รายงาน 2567 หน้า 4.pdf",
    ] {
        assert!(all.contains(&key(want)), "{want} in {all}");
    }
    // The claim with two citations is followed by both markers.
    assert!(all.contains(&key("one[1][2]")), "{all}");
}

#[test]
fn output_is_pdf_a_2b() {
    let bytes = render(&content(json!([para(vec![json!("x")])])), &[]).bytes;
    let doc = lopdf::Document::load_mem(&bytes).unwrap();
    let metadata = doc
        .catalog()
        .unwrap()
        .get(b"Metadata")
        .and_then(|m| doc.get_object(m.as_reference()?))
        .unwrap()
        .as_stream()
        .unwrap();
    let xmp = String::from_utf8_lossy(
        &metadata
            .decompressed_content()
            .unwrap_or_else(|_| metadata.content.clone()),
    )
    .into_owned();
    for (tag, value) in [("part", "2"), ("conformance", "B")] {
        assert!(
            xmp.contains(&format!("<pdfaid:{tag}>{value}</pdfaid:{tag}>"))
                || xmp.contains(&format!("pdfaid:{tag}=\"{value}\"")),
            "{xmp}"
        );
    }
}

/// The template text, with `//` and `/* */` comments removed.
fn template() -> String {
    let text = include_str!("../src/docs/report.typ");
    let mut out = String::new();
    let mut rest = text;
    while let Some(at) = rest.find("//") {
        out.push_str(&rest[..at]);
        rest = rest[at..].split_once('\n').map_or("", |(_, tail)| tail);
    }
    out.push_str(rest);
    out
}

fn has_word(text: &str, word: &str) -> bool {
    text.match_indices(word).any(|(at, _)| {
        let before = text[..at].chars().next_back();
        let after = text[at + word.len()..].chars().next();
        let part = |c: Option<char>| {
            c.is_some_and(|c| c.is_alphanumeric() || c == '_' || c == '-' || c == '.')
        };
        !part(before) && !part(after)
    })
}

#[test]
fn kat_text_never_turns_into_markup_in_the_template() {
    let template = template();
    for word in [
        "eval",
        "read",
        "include",
        "import",
        "plugin",
        "raw",
        "regex",
        "bibliography",
        "cite",
    ] {
        assert!(!has_word(&template, word), "the template uses `{word}`");
    }
    let literals: Vec<&str> = template
        .split('"')
        .skip(1)
        .step_by(2)
        .filter(|s| s.starts_with('/'))
        .collect();
    assert_eq!(literals, ["/data.json"]);
}

#[test]
fn world_serves_only_its_data_and_template() {
    use typst::{
        World,
        diag::FileError,
        syntax::{FileId, RootedPath, VirtualPath, VirtualRoot},
    };
    let world = ReportWorld::new(b"{}".to_vec());
    let id = |root: VirtualRoot, path: &str| -> FileId {
        RootedPath::new(root, VirtualPath::new(path).unwrap()).intern()
    };
    let data = id(VirtualRoot::Project, "/data.json");
    assert_eq!(world.file(data).unwrap().as_slice(), b"{}");
    assert!(matches!(
        world.file(world.main()),
        Err(FileError::NotFound(_))
    ));
    assert!(matches!(
        world.file(id(VirtualRoot::Project, "/other.json")),
        Err(FileError::NotFound(_))
    ));
    use std::str::FromStr;
    let package = typst::syntax::package::PackageSpec::from_str("@preview/x:0.1.0").unwrap();
    assert!(matches!(
        world.file(id(VirtualRoot::Package(package), "/data.json")),
        Err(FileError::NotFound(_))
    ));
    assert!(world.source(world.main()).is_ok());
    assert!(matches!(world.source(data), Err(FileError::NotFound(_))));
    assert_eq!(world.book().families().count(), 2);
    assert!(world.font(5).is_some());
    assert!(world.font(6).is_none());
    assert!(world.today(None).is_none());
}

/// Guards the quick-xml advisory ignores in deny.toml: quick-xml 0.38 comes only through
/// Typst's bibliography and CSL code, which nothing here may reach.
#[test]
fn katwork_never_loads_a_bibliography() {
    let template = template();
    assert!(!has_word(&template, "bibliography") && !has_word(&template, "cite"));
    let id = CitationId::new();
    let c = content(json!([
        {"type": "paragraph", "text": [
            "#bibliography(\"refs.bib\")", "#cite(<key>)", "@key", "{\"csl\": \"x.csl\"}",
            claim("#cite(<k>)", "fact", &[id]),
        ]},
    ]));
    let world = ReportWorld::new(report_data(&c, &[row(id, "s")]).unwrap());
    typst::compile::<typst_layout::PagedDocument>(&world)
        .output
        .unwrap();
    assert_eq!(world.foreign_requests(), 0);
    // No Rust file or manifest of this repository names those crates or types.
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let skipped = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/typst_report.rs");
    assert!(skipped.exists(), "the scan skips a file that must exist");
    let words: [&str; 4] = ["hayagr", "citationb", "Biblio", "CslSty"];
    let words = words.map(|w| match w {
        "hayagr" => "hayagriva",
        "citationb" => "citationberg",
        "Biblio" => "Bibliography",
        _ => "CslStyle",
    });
    fn walk(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        for entry in std::fs::read_dir(dir).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                if entry.file_name() != "target" {
                    walk(&path, out);
                }
            } else if matches!(
                path.extension().and_then(|e| e.to_str()),
                Some("rs" | "toml")
            ) {
                out.push(path);
            }
        }
    }
    let mut files = Vec::new();
    for sub in ["crates", "fuzz"] {
        walk(&root.join(sub), &mut files);
    }
    assert!(files.len() > 50, "the scan found {} files", files.len());
    for file in files
        .into_iter()
        .filter(|f| f.canonicalize().unwrap() != skipped.canonicalize().unwrap())
    {
        let text = std::fs::read_to_string(&file).unwrap();
        let is_toml = file.extension().is_some_and(|e| e == "toml");
        for line in text.lines() {
            let code = if is_toml || !line.trim_start().starts_with("//") {
                line
            } else {
                continue;
            };
            for word in words {
                let manifest_only = is_toml && !matches!(word, "hayagriva" | "citationberg");
                assert!(
                    manifest_only || !code.contains(word),
                    "{} names {word}",
                    file.display()
                );
            }
        }
    }
}

#[test]
fn claim_is_followed_by_a_bracket_marker() {
    let id = CitationId::new();
    let c = content(json!([para(vec![
        json!("revenue was "),
        claim("450", "number", &[id]),
        json!("5 units"),
    ])]));
    let extracted = pdf_text(&render(&c, &[row(id, "s")]).bytes);
    let text: String = lines_of(&extracted)
        .join(" ")
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '\u{200B}')
        .collect();
    assert!(text.contains("450[1]5units"), "{text}");
    assert!(!text.contains("4501"), "{text}");
    assert_eq!(key("450[4][5]"), "450[4][5]");
}

#[test]
fn claim_in_a_table_header_appears_once() {
    let id = CitationId::new();
    let rows: Vec<Value> = (0..120)
        .map(|i| json!([[format!("r{i}")], ["plain"]]))
        .collect();
    let c = content(json!([{
        "type": "table",
        "header": [[claim("รายได้ 1,250 ล้านบาท", "number", &[id])], ["col"]],
        "rows": rows,
    }]));
    let extracted = pdf_text(&render(&c, &[row(id, "ที่มา")]).bytes);
    assert!(
        extracted.pages.len() >= 2,
        "{} pages",
        extracted.pages.len()
    );
    let all = extracted
        .blocks
        .iter()
        .map(|b| key(&b.text))
        .collect::<Vec<_>>()
        .join("\n");
    assert_eq!(all.matches(&key("รายได้ 1,250 ล้านบาท")).count(), 1);
    assert_eq!(all.matches(&key("[1]ที่มา")).count(), 1);
}

#[test]
fn thai_digits_nbsp_minus_baht_and_zero_width_characters_render() {
    let texts = [
        "๐๑๒๓๔๕๖๗๘๙",
        "1\u{00A0}250",
        "\u{2212}5",
        "฿100",
        "ราคา 4\u{200B}50",
        "ก\u{200C}ข\u{200D}ค",
    ];
    let inlines: Vec<Value> = texts.iter().map(|t| json!(format!("{t} "))).collect();
    let extracted = pdf_text(&render(&content(json!([para(inlines)])), &[]).bytes);
    let all = key(&lines_of(&extracted).join(" "));
    for text in texts {
        assert!(all.contains(&key(text)), "{text}");
    }
}

// ---- Bounds ----

#[test]
fn footnote_flood_is_refused_before_layout() {
    let ids: Vec<CitationId> = (0..8).map(|_| CitationId::new()).collect();
    let rows: Vec<CitationRow> = ids.iter().map(|id| row(*id, "s")).collect();
    let inlines: Vec<Value> = (0..4_000)
        .map(|i| claim(&format!("fact {i}"), "fact", &ids))
        .collect();
    let c = content(json!([para(inlines)]));
    let limits = DocLimits {
        max_output_pages: 1_000,
        ..DocLimits::default()
    };
    // Let the page estimate pass. Entering layout would hit the expired job deadline.
    assert!(page_estimate(&c) <= limits.max_output_pages as usize * 3 / 2);
    assert_eq!(
        deadline::scope(Instant::now(), None, limits.max_read_bytes, || {
            render_pdf_report(&c, &rows, &limits)
        })
        .unwrap_err(),
        DocError::TooComplex("footnotes")
    );
}

/// Rows of a one-column table that lay out to 201 pages (measured with `max_output_pages`
/// 1,000: 59 rows a page: 11,830 rows are 201 pages).
const ROWS_FOR_201_PAGES: usize = 11_830;

#[test]
fn report_over_200_pages_is_refused_after_layout() {
    let c = one_column_table(ROWS_FOR_201_PAGES);
    let wide = DocLimits {
        max_output_pages: 1_000,
        ..DocLimits::default()
    };
    let long = render_pdf_report(&c, &[], &wide).unwrap();
    let pages = docs::extract(MediaKind::Pdf, &long.bytes, &wide)
        .unwrap()
        .pages
        .len();
    assert_eq!(pages, 201, "recalibrate ROWS_FOR_201_PAGES");
    assert_eq!(
        render_pdf_report(&c, &[], &DocLimits::default()).unwrap_err(),
        DocError::TooComplex("pages")
    );
    // The preflight let it through: the after-layout check is what refused it.
    assert!(page_estimate(&c) <= 300);
    // A 20,000-row table is past the estimate: refused with no compile. The proof is a count,
    // not a clock: a job whose very first `deadline::check` fails with `Timeout` is refused
    // with `pages` all the same, so it made no check; the 11,830-row table, which does compile,
    // fails that same job with `Timeout` (the control).
    let first_check_fails = |c: &DocContent| {
        deadline::scope(far(), None, u64::MAX, || {
            deadline::expire_after_checks(0);
            render_pdf_report(c, &[], &DocLimits::default())
        })
    };
    assert_eq!(
        first_check_fails(&c).unwrap_err(),
        DocError::Timeout,
        "a compile must check"
    );
    assert_eq!(
        first_check_fails(&one_column_table(20_000)).unwrap_err(),
        DocError::TooComplex("pages")
    );
}

/// A deadline no host reaches; the tests that count checks end a job by the count.
fn far() -> Instant {
    Instant::now() + Duration::from_secs(3_600)
}

#[test]
fn page_estimate_never_exceeds_the_real_page_count() {
    let wide = DocLimits {
        max_output_pages: 1_000,
        ..DocLimits::default()
    };
    let ids: Vec<CitationId> = (0..2).map(|_| CitationId::new()).collect();
    let rows: Vec<CitationRow> = ids.iter().map(|id| row(*id, "s")).collect();
    let flood: Vec<Value> = (0..2_000)
        .map(|i| claim(&format!("fact {i}"), "fact", &ids[..1]))
        .collect();
    let thai_pages: Vec<Value> = (0..30).map(|i| para(vec![json!(thai(600, i))])).collect();
    let cases = [
        content(json!(thai_pages)),
        one_column_table(3_000),
        content(json!([para(flood)])),
    ];
    for c in &cases {
        let real = docs::extract(
            MediaKind::Pdf,
            &render_pdf_report(c, &rows, &wide).unwrap().bytes,
            &wide,
        )
        .unwrap()
        .pages
        .len();
        assert!(page_estimate(c) <= real, "{} > {real}", page_estimate(c));
    }
}

#[test]
fn render_stops_soon_after_its_deadline() {
    let ids: Vec<CitationId> = (0..2).map(|_| CitationId::new()).collect();
    let rows: Vec<CitationRow> = ids.iter().map(|id| row(*id, "s")).collect();
    let inlines: Vec<Value> = (0..600)
        .map(|i| claim(&format!("fact {i}"), "fact", &ids))
        .collect();
    let c = content(json!([para(inlines)]));
    // Counted in `deadline::check` calls, the unit every loop that can grow makes, not seconds.
    let plain = deadline::scope(far(), None, u64::MAX, || {
        render_pdf_report(&c, &rows, &DocLimits::default()).unwrap();
        deadline::checks_made()
    });
    const EXPIRE_AFTER: u32 = 5;
    let (result, stopped) = deadline::scope(far(), None, u64::MAX, || {
        deadline::expire_after_checks(EXPIRE_AFTER);
        let result = render_pdf_report(&c, &rows, &DocLimits::default());
        (result, deadline::checks_made())
    });
    assert_eq!(result.unwrap_err(), DocError::Timeout);
    // It stopped at the first check past the limit, a fraction of a whole render's checks.
    assert!(stopped <= EXPIRE_AFTER + 1, "{stopped} checks");
    assert!(
        stopped < plain / 4,
        "{stopped} checks against a plain render's {plain}"
    );
}

#[test]
fn the_compile_itself_checks_the_deadline() {
    // `render_pdf_report` checks the deadline again after the compile, so a render that stops
    // early cannot tell whether the font hook inside the compile did it. Compile directly.
    let ids: Vec<CitationId> = (0..2).map(|_| CitationId::new()).collect();
    let rows: Vec<CitationRow> = ids.iter().map(|id| row(*id, "s")).collect();
    let inlines: Vec<Value> = (0..300)
        .map(|i| claim(&format!("fact {i}"), "fact", &ids))
        .collect();
    let c = content(json!([para(inlines)]));
    let world = ReportWorld::new(report_data(&c, &rows).unwrap());
    let unwound = deadline::scope(far(), None, u64::MAX, || {
        deadline::expire_after_checks(0);
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            typst::compile::<typst_layout::PagedDocument>(&world)
                .output
                .is_ok()
        }))
        .is_err()
    });
    assert!(unwound, "the compile made no deadline check");
    assert_eq!(world.failed(), Some(DocError::Timeout));
}

#[test]
fn the_pdf_extractor_is_version_two() {
    assert_eq!(docs::ExtractorId::PDF, files::pdf_extractor());
    assert_eq!(docs::ExtractorId::PDF.version, 2);
}

// ---- Characters, long runs, tables ----

#[test]
fn characters_without_a_glyph_are_refused_with_a_code() {
    for c in ['٤', '４', '①', '𝟎', '中', '😀', '₿', '\u{2011}', '\u{00AD}'] {
        let code = format!("unsupported_character U+{:04X}", c as u32);
        let text = format!("a{c}b");
        let id = CitationId::new();
        for (c, at) in [
            (content(json!([para(vec![json!(text)])])), "block:1"),
            (
                content(json!([para(vec![claim(&text, "fact", &[id])])])),
                "block:1",
            ),
            (
                content(json!([para(vec![json!("ok")]), para(vec![json!(text)])])),
                "block:2",
            ),
            (titled(&text, json!([])), "block:0"),
        ] {
            let want = format!("{code} {at}");
            assert_eq!(check_pdf_content(&c), Err(want.clone()));
            assert!(!want.contains(c_of(&text)));
        }
    }
    let id = CitationId::new();
    let c = content(json!([para(vec![claim("x", "fact", &[id])])]));
    let extracted = pdf_text(&render(&c, &[row(id, "٤ שלום \u{202E}x")]).bytes);
    let all = lines_of(&extracted).join(" ");
    assert!(all.contains("[1]?"), "{all}");
    assert!(!all.contains('٤') && !all.contains('\u{202E}'));
}

fn c_of(text: &str) -> &str {
    &text[1..text.len() - 1]
}

#[test]
fn long_runs_break_onto_the_next_line_and_a_claim_inside_one_reads_back() {
    let id = CitationId::new();
    let link = format!("https://example.test/{}", "a".repeat(300));
    let c = titled(
        &"T".repeat(200),
        json!([
            para(vec![json!(format!("see {link} end")), claim(&link, "fact", &[id])]),
            {"type": "list", "ordered": false, "items": [[link.clone()]]},
            {"type": "table", "header": [[link.clone()]], "rows": [[[link.clone()]]]},
        ]),
    );
    let rendered = render(&c, &[row(id, "s")]);
    let extracted = pdf_text(&rendered.bytes);
    assert_eq!(hidden(&extracted), vec![]);
    assert!(
        widest_line(&extracted) <= RIGHT_MARGIN + 2.0,
        "{}",
        widest_line(&extracted)
    );
    let all = key(&lines_of(&extracted).join(" "));
    assert!(all.contains(&key(&link)), "the link reads whole");
    // The claim reads back where the renderer put it.
    assert_eq!(rendered.claims[0].location, "page:1");
}

#[test]
fn runs_of_the_widest_glyphs_fit_the_page() {
    for glyph in ["W", "M", "@", "m"] {
        let run = |n: usize| glyph.repeat(n);
        let cell = |n: usize| -> Vec<Value> { (0..9).map(|_| json!([run(n)])).collect() };
        let c = titled(
            &run(30),
            json!([
                {"type": "heading", "level": 1, "text": [run(30)]},
                {"type": "heading", "level": 3, "text": [run(30)]},
                para(vec![json!(run(40))]),
                {"type": "list", "ordered": true, "items": [[run(40)]]},
                {"type": "table", "header": [], "rows": [cell(6)]},
            ]),
        );
        let extracted = pdf_text(&render(&c, &[]).bytes);
        assert_eq!(hidden(&extracted), vec![], "{glyph}");
        assert!(
            widest_line(&extracted) <= RIGHT_MARGIN + 2.0,
            "{glyph}: {}",
            widest_line(&extracted)
        );
    }
}

#[test]
fn a_thai_run_the_line_breaker_cannot_break_is_refused() {
    // Unbroken Thai letters with no word in them: the line breaker finds no break, the line
    // runs off the page and the reader hides it. The report is refused, not written with
    // text off the page.
    let c = content(json!([para(vec![json!("ก".repeat(200))])]));
    assert_eq!(
        render_pdf_report(&c, &[], &DocLimits::default()).unwrap_err(),
        DocError::TooComplex("overflow")
    );
}

#[test]
fn long_runs_get_break_opportunities_and_short_ones_and_thai_do_not() {
    let zws = '\u{200B}';
    let long = "b".repeat(41);
    let c = content(json!([para(vec![json!(format!(
        "{} {} {}",
        "a".repeat(40),
        long,
        thai(100, 1)
    )),])]));
    let data: Value = serde_json::from_slice(&report_data(&c, &[]).unwrap()).unwrap();
    let text = data["blocks"][0]["text"][0].as_str().unwrap().to_owned();
    assert!(
        text.starts_with(&format!("{} ", "a".repeat(40))),
        "40 characters stay whole"
    );
    let spread: String = long.chars().flat_map(|c| [c, zws]).collect();
    assert!(
        text.contains(spread.trim_end_matches(zws)),
        "41 characters break anywhere"
    );
    assert_eq!(
        text.matches(zws).count(),
        40 + thai(100, 1).matches(zws).count()
    );
}

#[test]
fn wide_tables_shrink_then_split_into_column_groups() {
    for width in [6usize, 9, 10, 16, 32, 63] {
        let cells = |claims: bool| -> Vec<Value> {
            (0..width)
                .map(|i| {
                    if claims && i == width - 1 {
                        json!([claim("1,250.00", "number", &[CitationId::new()])])
                    } else {
                        json!([format!("1,250.0{}", i % 10)])
                    }
                })
                .collect()
        };
        let rows: Vec<Value> = (0..5).map(|_| json!(cells(false))).collect();
        let c = content(json!([{"type": "table", "header": cells(false), "rows": rows}]));
        let extracted = pdf_text(&render(&c, &[]).bytes);
        assert_eq!(hidden(&extracted), vec![], "width {width}");
        assert!(
            widest_line(&extracted) <= RIGHT_MARGIN + 2.0,
            "width {width}"
        );
        // Every cell is drawn once: 6 rows of `width` cells.
        let all = key(&lines_of(&extracted).join(" "));
        assert_eq!(all.matches("1,250.0").count(), 6 * width, "width {width}");
    }
}

#[test]
fn a_figure_in_a_table_cell_is_never_broken_across_lines() {
    for (width, figure) in [(9usize, "-12,345,678.90"), (6, "1,234,567,890.12")] {
        for column in [0, width - 1] {
            let cells = |at: Option<usize>| -> Vec<Value> {
                (0..width)
                    .map(|i| json!([if Some(i) == at { figure } else { "x" }]))
                    .collect()
            };
            let c = content(json!([{
                "type": "table",
                "header": [],
                "rows": [cells(None), cells(Some(column))],
            }]));
            let extracted = pdf_text(&render(&c, &[]).bytes);
            assert!(
                lines_of(&extracted).iter().any(|l| l.contains(figure)),
                "{width} columns, column {column}: {:?}",
                lines_of(&extracted)
            );
        }
    }
}

#[test]
fn figures_that_cannot_fit_their_cells_refuse_the_report() {
    // Nine of these are wider than the text area at the table's font size.
    let row = |n: usize| -> Vec<Value> { (0..n).map(|_| json!(["-123,456,789,012.34"])).collect() };
    let c = content(json!([{"type": "table", "header": [], "rows": [row(9)]}]));
    assert_eq!(
        render_pdf_report(&c, &[], &DocLimits::default()).unwrap_err(),
        DocError::TooComplex("overflow")
    );
}

/// A row of `width` cells: `first` in the first, `neighbour` in the others. The report is either
/// refused as too complex or drawn with no two text boxes overlapping, and the figure is not
/// joined to the next cell's word.
fn figure_beside_words(width: usize, cited: bool, figure: &str, neighbour: &str) {
    let id = CitationId::new();
    let rows = [row(id, "s")];
    let first = if cited {
        json!([claim(figure, "number", &[id])])
    } else {
        json!([figure])
    };
    let cells: Vec<Value> = (0..width)
        .map(|i| {
            if i == 0 {
                first.clone()
            } else {
                json!([neighbour])
            }
        })
        .collect();
    let c = content(json!([{"type": "table", "header": [], "rows": [cells]}]));
    let rendered = match render_pdf_report(&c, &rows, &DocLimits::default()) {
        Ok(rendered) => rendered,
        Err(e) => {
            assert_eq!(e, DocError::TooComplex("overflow"), "{figure}");
            return;
        }
    };
    let extracted = pdf_text(&rendered.bytes);
    // Drawn, the figure is whole on one line: never split a character per line.
    assert!(
        lines_of(&extracted).iter().any(|l| l.contains(figure)),
        "{figure} is broken across lines: {:?}",
        lines_of(&extracted)
    );
    let boxes: Vec<_> = extracted.blocks.iter().flat_map(|b| &b.lines).collect();
    for (i, a) in boxes.iter().enumerate() {
        for b in &boxes[i + 1..] {
            let y = a.rect[3].min(b.rect[3]) - a.rect[1].max(b.rect[1]);
            let smaller = (a.rect[3] - a.rect[1]).min(b.rect[3] - b.rect[1]);
            let x = a.rect[2].min(b.rect[2]) - a.rect[0].max(b.rect[0]);
            assert!(
                a.page != b.page || y <= smaller / 2.0 || x <= 1.0,
                "{figure}: {:?} over {:?}",
                a.rect,
                b.rect
            );
        }
    }
    assert!(
        !lines_of(&extracted)
            .iter()
            .any(|l| l.contains(&format!("{figure}alpha"))
                || l.contains(&format!("{figure}[1]alpha"))),
        "{figure} runs into the next cell: {:?}",
        lines_of(&extracted)
    );
}

#[test]
fn a_cited_figure_in_a_narrow_column_is_never_drawn_over_the_next_cell() {
    // Round 1's probe: the table cannot give this column its figure's share, so the figure
    // either gets its width or the report is refused; it is never printed over the next cell.
    for figure in ["-12,345,678.90", "-123,456,789,012.34"] {
        figure_beside_words(
            9,
            true,
            figure,
            "alpha bravo charlie delta echo foxtrot golf hotel india juliet",
        );
    }
}

#[test]
fn a_plain_figure_that_overlaps_a_little_is_never_drawn_over_the_next_cell() {
    // 2 pt of overlap: the reader joins both into one line.
    let figure = "-1012,456.890,2";
    figure_beside_words(9, false, figure, "alpha bravo charlie delta echo foxtrot");
}

#[test]
fn a_cited_figure_that_overlaps_a_little_is_never_drawn_over_the_next_cell() {
    let figure = "-1012,456.890";
    figure_beside_words(9, true, figure, "alpha bravo charlie delta echo foxtrot");
}

#[test]
fn a_figure_with_a_minus_sign_or_thai_digits_in_a_narrow_column_is_whole_and_clear_or_refused() {
    // The template's figure set must hold every character `uncited_claims` reads as part of a
    // figure: U+2212 (a minus) and the Thai digits were outside it, so the column was not
    // widened and the figure was drawn over the next cell or one character per line.
    let words = "alpha bravo charlie delta echo foxtrot golf hotel india juliet";
    let thai = |s: &str| -> String {
        s.chars()
            .map(|c| match c {
                '0'..='9' => char::from_u32(0x0E50 + u32::from(c) - 48).unwrap(),
                c => c,
            })
            .collect()
    };
    let long = "-1012,456.890,2345,678";
    let figures = [
        "\u{2212}101".to_owned(),
        thai("-1012,456.84"),
        long.replacen('-', "\u{2212}", 1),
        thai(long),
    ];
    for width in [8, 9, 10] {
        for cited in [false, true] {
            for figure in &figures {
                figure_beside_words(width, cited, figure, words);
            }
        }
    }
}

#[test]
fn a_zero_width_character_inside_a_table_figure_is_dropped() {
    // Typst may break a line at U+200B, and the scanner reads `12<U+200B>345` as one figure: in a
    // cell it is dropped, so the figure cannot be split there. `match_key` ignores it, so the
    // claim still reads back whole. Outside a table it stays.
    for zw in ["\u{200B}", "\u{200C}", "\u{200D}"] {
        let c = content(json!([
            para(vec![json!(format!("12{zw}345"))]),
            {"type": "table", "header": [], "rows": [[[format!("12{zw}345")], ["x"]]]},
        ]));
        let data: Value = serde_json::from_slice(&report_data(&c, &[]).unwrap()).unwrap();
        assert_eq!(data["blocks"][0]["text"][0], format!("12{zw}345"));
        assert_eq!(data["blocks"][1]["rows"][0][0][0], "12345", "{zw:?}");
        assert_eq!(
            data["blocks"][1]["figures"][0][0],
            json!([[["12345"], false]])
        );
    }
}

#[test]
fn lines_on_one_baseline_that_a_fallback_font_shifts_still_count_as_overlapping() {
    // The neighbour's first line holds U+25CC, which only the fallback font has: it sits a
    // fraction of a point lower, and the two baselines round to different points.
    let figure = "-1012,456.890,234";
    figure_beside_words(8, false, figure, "\u{25CC} alpha bravo charlie delta echo");
}

#[test]
fn split_table_claims_are_placed_in_the_order_the_report_draws_them() {
    // 20 columns split into two groups of 10: the second group's cells come after the first's
    // rows, so the footnote numbers run group by group.
    let ids: Vec<CitationId> = (0..2).map(|_| CitationId::new()).collect();
    let rows_of = |a: &str, b: &str| -> Vec<Value> {
        (0..20)
            .map(|i| match i {
                0 => json!([claim(a, "fact", &ids[..1])]),
                19 => json!([claim(b, "fact", &ids[1..])]),
                _ => json!(["x"]),
            })
            .collect()
    };
    let c = content(json!([{
        "type": "table",
        "header": [],
        "rows": [rows_of("alpha", "beta"), rows_of("gamma", "delta")],
    }]));
    let sources = [row(ids[0], "first"), row(ids[1], "second")];
    let rendered = render(&c, &sources);
    let texts: Vec<&str> = rendered.claims.iter().map(|c| c.text.as_str()).collect();
    assert_eq!(texts, ["alpha", "beta", "gamma", "delta"]);
    assert_eq!(
        rendered
            .claims
            .iter()
            .map(|c| c.ordinal)
            .collect::<Vec<_>>(),
        [1, 2, 3, 4]
    );
    // Drawn group by group: alpha[1], gamma[2], then beta[3], delta[4].
    let all = key(&lines_of(&pdf_text(&rendered.bytes)).join(" "));
    for want in ["alpha[1]", "gamma[2]", "beta[3]", "delta[4]"] {
        assert!(all.contains(want), "{want} in {all}");
    }
}

// ---- Memory ----

#[test]
#[cfg(target_os = "linux")]
fn typst_memory_stays_flat_over_100_renders() {
    let printed = rss::run_child("typst_memory_child", &[]);
    let line = printed
        .lines()
        .find_map(|line| line.find("typst_rss ").map(|at| &line[at..]))
        .unwrap_or_else(|| panic!("{printed}"));
    println!("{line}");
    let field = |name: &str| -> u64 {
        line.split_whitespace()
            .find_map(|item| item.strip_prefix(name))
            .unwrap()
            .parse()
            .unwrap()
    };
    let growth = field("last_kib=") - field("first_kib=");
    assert!(growth < 50 * 1024, "{line}");
}

#[test]
#[ignore = "run by typst_memory_stays_flat_over_100_renders in a child process"]
fn typst_memory_child() {
    let ids: Vec<CitationId> = (0..2).map(|_| CitationId::new()).collect();
    let rows: Vec<CitationRow> = ids.iter().map(|id| row(*id, "s")).collect();
    let (mut first, mut last) = (0, 0);
    for i in 0..100usize {
        let paragraphs: Vec<Value> = (0..12usize)
            .map(|p| {
                let inlines = if p.is_multiple_of(2) {
                    vec![
                        json!(format!(
                            "{} {} ",
                            thai(300, p),
                            "Revenue grew in the period ".repeat(8)
                        )),
                        claim(&format!("รายได้ {} ล้านบาท", 1000 + i), "number", &ids[..1]),
                    ]
                } else {
                    vec![json!(thai(300, p))]
                };
                para(inlines)
            })
            .collect();
        let c = content(json!(paragraphs));
        // Odd renders, and every render from the 60th, fail after layout and export (output over `max_input_bytes`): the cache
        // is cleared on a failed render too.
        let failing = i % 2 == 1 || i >= 60;
        let limits = DocLimits {
            max_input_bytes: if failing {
                1
            } else {
                DocLimits::default().max_input_bytes
            },
            ..DocLimits::default()
        };
        let result = render_pdf_report(&c, &rows, &limits);
        if failing {
            assert_eq!(result.unwrap_err(), DocError::TooLarge("output"));
        } else {
            result.unwrap();
        }
        let peak = rss::peak_kib().unwrap();
        if i == 0 {
            first = peak;
        }
        last = peak;
    }
    println!("typst_rss first_kib={first} last_kib={last}");
}

// ---- Read-back of a whole Thai report ----

#[sqlx::test]
async fn thai_report_reads_back_with_ok_text_layer(opts: PgPoolOptions, conn: PgConnectOptions) {
    let pool = crate::pool::patient(opts, conn).await;
    let env = Env::with_limits(pool, patient_limits()).await;
    let ids: Vec<CitationId> = (0..3).map(|_| CitationId::new()).collect();
    let rows: Vec<CitationRow> = ids.iter().map(|id| row(*id, "รายงาน 2567.pdf")).collect();
    let mut blocks: Vec<Value> = Vec::new();
    for i in 0..30usize {
        if i == 7 {
            // A 3,000-character paragraph with a 500-character claim across the reader's
            // 1,500-character cut.
            let long_claim = format!("ข้อเท็จจริงสำคัญ {}", thai(480, 5));
            blocks.push(para(vec![
                json!(thai(1_400, 2)),
                claim(&long_claim, "fact", &ids[..2]),
                json!(thai(1_100, 4)),
            ]));
        } else if i.is_multiple_of(3) {
            blocks.push(para(vec![
                json!(thai(300, i)),
                claim(
                    &format!("ผลการดำเนินงานข้อที่ {i} ระบุว่ารายได้ {} ล้านบาท", 1_000 + i),
                    "fact",
                    &ids[2..],
                ),
                json!(thai(300, i + 1)),
            ]));
        } else {
            blocks.push(para(vec![json!(thai(1_000, i))]));
        }
    }
    let c = content(json!(blocks));
    let rendered = render(&c, &rows);
    let extracted = pdf_text(&rendered.bytes);
    assert!(
        extracted.pages.len() >= 6,
        "{} pages",
        extracted.pages.len()
    );
    assert!(
        extracted
            .pages
            .iter()
            .all(|p| p.text_layer == TextLayer::Ok),
        "{:?}",
        extracted
            .pages
            .iter()
            .map(|p| p.text_layer)
            .collect::<Vec<_>>()
    );
    assert!(
        rendered
            .claims
            .iter()
            .all(|c| c.location.starts_with("page:"))
    );
    read_back(
        MediaType::Pdf,
        &rendered.bytes,
        &rendered.claims,
        rendered.own_pdf.as_ref(),
        &env.deps(),
        env.tenant.workspace_id(),
        &CancellationToken::new(),
        tokio::time::Instant::now() + PATIENT,
    )
    .await
    .unwrap();
}

// ---- The tool ----

/// Far above any slow host's render: a test that proves a result, not a timeout, must not race
/// the call or job deadline (its own tests of the timeout set it to zero).
const PATIENT: Duration = Duration::from_secs(1_800);

fn patient_limits() -> DocLimits {
    DocLimits {
        call_timeout: PATIENT,
        ..DocLimits::default()
    }
}

fn patient_ctx(env: &Env) -> katwork::agent::ToolCtx {
    katwork::agent::ToolCtx {
        deadline: tokio::time::Instant::now() + PATIENT,
        ..env.ctx()
    }
}

fn pdf_tool(env: &Env) -> WritePdfReport {
    WritePdfReport::new(env.deps())
}

/// `paragraphs` Thai paragraphs of 600 characters each.
fn thai_paragraphs(paragraphs: usize) -> Vec<Value> {
    (0..paragraphs)
        .map(|i| para(vec![json!(thai(600, i))]))
        .collect()
}

#[sqlx::test]
async fn write_pdf_report_records_claims_with_page_locations(
    opts: PgPoolOptions,
    conn: PgConnectOptions,
) {
    let pool = crate::pool::patient(opts, conn).await;
    let env = Env::with_limits(pool, patient_limits()).await;
    let (_, a) = env.cited("แหล่ง 1").await;
    let (first, second) = ("รายได้ 1,250 ล้านบาท", "กำไรสุทธิ 987 ล้านบาท");
    let mut blocks = vec![para(vec![claim(first, "number", &[a])])];
    blocks.extend(thai_paragraphs(12));
    blocks.push(para(vec![claim(second, "number", &[a])]));
    let args = doc_args("report", blocks.clone());
    // The second figure is on page 2 only.
    let c = content(json!(blocks));
    let rendered = render(&c, &[row(a, "x")]);
    let extracted = pdf_text(&rendered.bytes);
    assert!(extracted.pages.len() >= 2);
    assert_eq!(rendered.claims[1].location, "page:2");
    let receipt = call(&pdf_tool(&env), &patient_ctx(&env), args)
        .await
        .unwrap();
    let stored = env.stored_claims(&file_id(&receipt)).await;
    let locations: Vec<&str> = stored.iter().map(|c| c.3.as_str()).collect();
    assert_eq!(locations, ["page:1", "page:2"]);
    assert!(stored.iter().all(|c| c.4));
    assert_eq!(receipt["cited_claims"], 2);
}

fn witness_free() -> katwork::docs::tools::RenderPdfFn {
    std::sync::Arc::new(|c, s, l| {
        render_pdf_report(c, s, l).map(|r| Rendered { own_pdf: None, ..r })
    })
}

#[sqlx::test]
async fn pdf_without_the_renderers_witness_keeps_the_suspect_rule(
    opts: PgPoolOptions,
    conn: PgConnectOptions,
) {
    let pool = crate::pool::patient(opts, conn).await;
    let env = Env::new(pool).await;
    let (_, a) = env.cited("แหล่ง 1").await;
    let tool = WritePdfReport::with_renderer(env.deps(), witness_free());
    let args = doc_args(
        "w",
        vec![para(vec![claim(
            "รายได้รวมของบริษัทเท่ากับ 1,250 ล้านบาท เพิ่มขึ้นจากปีก่อน",
            "fact",
            &[a],
        )])],
    );
    assert_eq!(
        code(call(&tool, &env.ctx(), args).await),
        "read_back_failed"
    );
    assert_eq!(env.output_versions().await, 0);
    assert_eq!(env.claims().await, 0);
}

#[sqlx::test]
async fn pdf_with_another_renders_witness_keeps_the_suspect_rule(
    opts: PgPoolOptions,
    conn: PgConnectOptions,
) {
    let pool = crate::pool::patient(opts, conn).await;
    let env = Env::new(pool).await;
    let (_, a) = env.cited("แหล่ง 1").await;
    let other = std::sync::Arc::new(content(json!([para(vec![json!("other")])])));
    let render: katwork::docs::tools::RenderPdfFn = std::sync::Arc::new(move |c, s, l| {
        let mine = render_pdf_report(c, s, l)?;
        let theirs = render_pdf_report(&other, &[], l)?;
        Ok(Rendered {
            own_pdf: theirs.own_pdf,
            ..mine
        })
    });
    let tool = WritePdfReport::with_renderer(env.deps(), render);
    let args = doc_args(
        "w",
        vec![para(vec![claim(
            "รายได้รวมของบริษัทเท่ากับ 1,250 ล้านบาท เพิ่มขึ้นจากปีก่อน",
            "fact",
            &[a],
        )])],
    );
    assert_eq!(
        code(call(&tool, &env.ctx(), args).await),
        "read_back_failed"
    );
    assert_eq!(env.output_versions().await, 0);
    assert_eq!(env.claims().await, 0);
}

#[sqlx::test]
async fn english_claim_in_a_pdf_reads_back_without_the_witness(
    opts: PgPoolOptions,
    conn: PgConnectOptions,
) {
    let pool = crate::pool::patient(opts, conn).await;
    let env = Env::new(pool).await;
    let (_, a) = env.cited("source one").await;
    let tool = WritePdfReport::with_renderer(env.deps(), witness_free());
    let args = json!({"name": "e", "content": {"blocks": [para(vec![
        json!("Revenue rose in the year. "), claim("Revenue rose", "fact", &[a])])]}});
    call(&tool, &env.ctx(), args).await.unwrap();
    assert_eq!(env.output_versions().await, 1);
}

#[sqlx::test]
async fn report_over_200_pages_is_too_complex(opts: PgPoolOptions, conn: PgConnectOptions) {
    let pool = crate::pool::patient(opts, conn).await;
    let limits = DocLimits {
        max_output_pages: 2,
        ..patient_limits()
    };
    let env = Env::with_limits(pool, limits).await;
    let args = doc_args("long", thai_paragraphs(14));
    assert_eq!(
        code(call(&pdf_tool(&env), &patient_ctx(&env), args).await),
        "file_too_complex"
    );
    assert_eq!(env.output_versions().await, 0);
    assert_eq!(env.claims().await, 0);
}

#[sqlx::test]
async fn render_runs_in_the_pool_and_times_out(opts: PgPoolOptions, conn: PgConnectOptions) {
    let pool = crate::pool::patient(opts, conn).await;
    let limits = DocLimits {
        // Zero: the call deadline has passed at the job's first check on any host, fast or slow.
        call_timeout: Duration::default(),
        ..DocLimits::default()
    };
    let env = Env::with_limits(pool, limits).await;
    let args = doc_args("slow", thai_paragraphs(10));
    // `bounded` is the hang guard (60 s): only a render that never stops fails, a slow host does not.
    let result = bounded(call(&pdf_tool(&env), &env.ctx(), args)).await;
    assert_eq!(code(result), "doc_timeout");
    assert_eq!(env.output_versions().await, 0);
    assert_eq!(env.claims().await, 0);
}

#[sqlx::test]
async fn write_pdf_report_cancelled_during_its_commit_leaves_pool_clean(
    opts: PgPoolOptions,
    conn: PgConnectOptions,
) {
    let pool = crate::pool::patient(opts, conn).await;
    use support::{assert_pool_clean, cancel_sql};
    let env = Env::new(pool.clone()).await;
    let (_, a) = env.cited("แหล่ง").await;
    let tool = pdf_tool(&env);
    let args = doc_args("k", vec![para(vec![claim("ข้อ", "fact", &[a])])]);
    for table in ["artifact_versions", "citations", "claims", "claim_refs"] {
        let ctx = env.ctx();
        let blobs = env.output_blobs().await;
        cancel_sql::drop_during_statement(&pool, table, || call(&tool, &ctx, args.clone())).await;
        assert_pool_clean(&pool).await;
        cancel_sql::probe_write(&pool).await;
        assert_eq!(env.output_versions().await, 0, "{table}");
        assert_eq!(env.claims().await, 0, "{table}");
        assert!(env.output_blobs().await <= blobs + 1, "{table}");
    }
    call(&tool, &env.ctx(), args).await.unwrap();
    assert_eq!(env.output_versions().await, 1);
}

#[sqlx::test]
async fn write_pdf_report_records_uncited_numbers(opts: PgPoolOptions, conn: PgConnectOptions) {
    let pool = crate::pool::patient(opts, conn).await;
    let env = Env::new(pool).await;
    let tool = pdf_tool(&env);
    let receipt = call(
        &tool,
        &env.ctx(),
        json!({"name": "u", "content": {"blocks": [para(vec![json!("งบประมาณ 3,450 บาท")])]}}),
    )
    .await
    .unwrap();
    let stored = env.stored_claims(&file_id(&receipt)).await;
    assert_eq!(stored.len(), 1, "{stored:?}");
    assert_eq!(
        (stored[0].1.as_str(), stored[0].3.as_str(), stored[0].4),
        ("number", "block:1", false)
    );
    assert_eq!(receipt["uncited"].as_array().unwrap().len(), 1);
    let table = json!({"type": "table", "header": [], "rows": [[["งบประมาณ 3,450 บาท"]]]});
    let receipt = call(
        &tool,
        &env.ctx(),
        json!({"name": "t", "content": {"blocks": [para(vec![json!("ก")]), table]}}),
    )
    .await
    .unwrap();
    let stored = env.stored_claims(&file_id(&receipt)).await;
    assert_eq!(stored.len(), 1);
    assert_eq!(stored[0].3, "block:2");
    let receipt = call(
        &tool,
        &env.ctx(),
        json!({"name": "y", "content": {"title": "ปี 2567", "blocks": []}}),
    )
    .await
    .unwrap();
    let stored = env.stored_claims(&file_id(&receipt)).await;
    assert_eq!(stored[0].3, "block:0");
}

/// Each block's pieces joined, as (page, text).
fn joined_blocks(extracted: &Extracted) -> Vec<(u32, String)> {
    let mut out: Vec<(u32, u32, String)> = Vec::new();
    for block in &extracted.blocks {
        let docs::Locator::PdfPage { page } = block.locator else {
            continue;
        };
        match out.last_mut() {
            Some((p, ordinal, text)) if *p == page && *ordinal == block.ordinal => {
                text.push_str(&block.text)
            }
            _ => out.push((page, block.ordinal, block.text.clone())),
        }
    }
    out.into_iter().map(|(p, _, t)| (p, t)).collect()
}

#[sqlx::test]
async fn write_pdf_report_places_a_claim_that_breaks_across_pages(
    opts: PgPoolOptions,
    conn: PgConnectOptions,
) {
    let pool = crate::pool::patient(opts, conn).await;
    let env = Env::new(pool).await;
    let (_, a) = env.cited("แหล่ง 1").await;
    let rows = [row(a, "x")];
    let second = format!("ข้อความที่ยาวและขึ้นหน้าใหม่ {}", thai(380, 3));
    let build = |k: usize| -> Vec<Value> {
        let mut blocks = vec![para(vec![claim("ข้อแรกของรายงาน", "fact", &[a])])];
        blocks.extend((0..k).map(|i| para(vec![json!(format!("บรรทัดที่ {}", thai(20, i)))])));
        blocks.push(para(vec![claim(&second, "fact", &[a])]));
        blocks
    };
    let want = key(&second);
    let mut found = None;
    for k in 1..=200 {
        let c = content(json!(build(k)));
        let rendered = render(&c, &rows);
        let extracted = pdf_text(&rendered.bytes);
        let whole = joined_blocks(&extracted)
            .iter()
            .any(|(page, text)| *page <= 2 && key(text).contains(&want));
        if !whole && rendered.claims[1].location == "page:1" {
            found = Some(k);
            break;
        }
    }
    let k = found.expect("no k broke the claim across pages");
    let receipt = call(&pdf_tool(&env), &env.ctx(), doc_args("b", build(k)))
        .await
        .unwrap();
    let stored = env.stored_claims(&file_id(&receipt)).await;
    assert_eq!(stored[1].3, "page:1");
}

#[sqlx::test]
async fn write_pdf_report_refuses_unknown_citations(opts: PgPoolOptions, conn: PgConnectOptions) {
    let pool = crate::pool::patient(opts, conn).await;
    let env = Env::new(pool).await;
    let args = doc_args(
        "f",
        vec![para(vec![claim("ข้อ", "fact", &[CitationId::new()])])],
    );
    assert_eq!(
        code(call(&pdf_tool(&env), &env.ctx(), args).await),
        "citation_unknown"
    );
    assert_eq!(env.output_versions().await, 0);
}

#[sqlx::test]
async fn write_pdf_report_replay_returns_the_stored_version(
    opts: PgPoolOptions,
    conn: PgConnectOptions,
) {
    let pool = crate::pool::patient(opts, conn).await;
    let env = Env::new(pool).await;
    let (_, a) = env.cited("แหล่ง 1").await;
    let tool = pdf_tool(&env);
    let ctx = env.ctx();
    let args = doc_args("r", vec![para(vec![claim("ข้อสรุป", "fact", &[a])])]);
    let first = call(&tool, &ctx, args.clone()).await.unwrap();
    let second = call(&tool, &ctx, args).await.unwrap();
    assert_eq!(first, second);
    assert_eq!(env.output_versions().await, 1);
    assert_eq!(env.claims().await, 1);
}

#[sqlx::test]
async fn write_pdf_report_is_trusted_output(opts: PgPoolOptions, conn: PgConnectOptions) {
    let pool = crate::pool::patient(opts, conn).await;
    let env = Env::new(pool).await;
    let registry = ToolRegistry::standard(&env.deps());
    let tool = registry.get("write_pdf_report").unwrap();
    assert_eq!(tool.side_effect(), SideEffect::Draft);
    assert_eq!(tool.output_trust(), katwork::agent::OutputTrust::Trusted);
}

#[sqlx::test]
async fn write_pdf_report_refuses_characters_without_a_glyph(
    opts: PgPoolOptions,
    conn: PgConnectOptions,
) {
    let pool = crate::pool::patient(opts, conn).await;
    let env = Env::new(pool).await;
    let args = doc_args("a", vec![para(vec![json!("٤٥٠")])]);
    let error = call(&pdf_tool(&env), &env.ctx(), args).await.unwrap_err();
    assert_eq!(error.code(), "invalid_args");
    let shown = format!("{error:?} {error}");
    assert!(shown.contains("unsupported_character U+0664"), "{shown}");
    assert!(!shown.contains('٤'));
    assert_eq!(env.output_versions().await, 0);
}

// ---- The claim cap, for the PDF writer ----

/// `figures` uncited figures, 34 to a paragraph.
fn flood_blocks(figures: usize) -> Vec<Value> {
    (0..figures)
        .step_by(34)
        .map(|at| para(vec![json!("1 ".repeat(34.min(figures - at)))]))
        .collect()
}

const LOW_CAP: usize = 100;

fn low_cap_limits() -> DocLimits {
    DocLimits {
        max_claims: LOW_CAP,
        ..patient_limits()
    }
}

#[sqlx::test]
async fn a_pdf_over_the_claim_cap_is_refused(opts: PgPoolOptions, conn: PgConnectOptions) {
    let pool = crate::pool::patient(opts, conn).await;
    let env = Env::with_limits(pool, low_cap_limits()).await;
    // The cap itself is allowed; one more figure is not.
    let ok = call(
        &pdf_tool(&env),
        &patient_ctx(&env),
        doc_args("at-cap", flood_blocks(LOW_CAP)),
    )
    .await;
    assert!(ok.is_ok(), "{ok:?}");
    assert_eq!(env.claims().await, LOW_CAP as i64);
    let over = call(
        &pdf_tool(&env),
        &patient_ctx(&env),
        doc_args("over", flood_blocks(LOW_CAP + 1)),
    )
    .await;
    assert_eq!(code(over), "invalid_args");
    assert_eq!(env.output_versions().await, 1);
}

// The refusal comes before the render: a renderer that fails (here with `Internal`) proves the
// refusal did not wait for it.
#[sqlx::test]
async fn the_pdf_claim_cap_refuses_before_the_render(opts: PgPoolOptions, conn: PgConnectOptions) {
    let pool = crate::pool::patient(opts, conn).await;
    let env = Env::with_limits(pool, low_cap_limits()).await;
    let tool = WritePdfReport::with_renderer(
        env.deps(),
        std::sync::Arc::new(|_, _, _| Err(katwork::docs::DocError::Internal)),
    );
    let over = call(
        &tool,
        &patient_ctx(&env),
        doc_args("over", flood_blocks(LOW_CAP + 1)),
    )
    .await;
    assert_eq!(code(over), "invalid_args");
    assert_eq!(env.output_versions().await, 0);
}

// A tone mark after SARA AM with no consonant before them has no base: the page's text layer is
// then `Suspect("marks")`, and a block Typst writes with `/ActualText` is no longer readable, so
// the claim after it could not be found and the write failed as `Internal`. It is refused by name.
#[sqlx::test]
async fn a_thai_mark_with_no_base_consonant_is_refused_by_name(
    opts: PgPoolOptions,
    conn: PgConnectOptions,
) {
    let pool = crate::pool::patient(opts, conn).await;
    let env = Env::new(pool).await;
    let (_, source) = env.cited("12.5").await;
    for text in [
        "\u{0E33}\u{0E48}",
        " \u{0E33}\u{0E48} ",
        "a\u{0E49}",
        "\u{0E48}",
    ] {
        let args = doc_args(
            "a",
            vec![para(vec![json!(text), claim("12.5", "number", &[source])])],
        );
        let error = call(&pdf_tool(&env), &env.ctx(), args).await.unwrap_err();
        assert_eq!(error.code(), "invalid_args", "{text:?}");
        // `{:?}` escapes Thai tone marks and `Display` is the bare code, so read the field.
        let (ToolError::InvalidArgs(shown) | ToolError::Refused(shown)) = &error else {
            panic!("{text:?}: {error:?}");
        };
        assert!(
            shown.contains("stray_thai_mark U+0E"),
            "{text:?}: {shown:?}"
        );
        assert!(
            !shown.contains("12.5") && !shown.contains(text.trim()),
            "{text:?}: {shown:?}"
        );
    }
    assert_eq!(env.output_versions().await, 0);
}

#[sqlx::test]
async fn a_thai_tone_mark_after_sara_am_on_a_consonant_still_renders(
    opts: PgPoolOptions,
    conn: PgConnectOptions,
) {
    let pool = crate::pool::patient(opts, conn).await;
    let env = Env::with_limits(pool, patient_limits()).await;
    let (_, source) = env.cited("12.5").await;
    // Consonant, SARA AM, tone mark; consonant, tone mark, SARA AM.
    let args = doc_args(
        "a",
        vec![
            para(vec![json!("ก\u{0E33}\u{0E48} ก\u{0E48}\u{0E33} น้ำ")]),
            para(vec![claim("12.5", "number", &[source])]),
        ],
    );
    let ok = call(&pdf_tool(&env), &patient_ctx(&env), args).await;
    assert!(ok.is_ok(), "{ok:?}");
    assert_eq!(env.output_versions().await, 1);
}

// A tone mark on a base in the previous inline is refused: no inline is reordered or joined
// across, whether the mark follows plain text, SARA AM or a cited claim.
#[sqlx::test]
async fn an_inline_that_starts_with_a_thai_mark_is_refused_as_stray_in_a_pdf_report(
    opts: PgPoolOptions,
    conn: PgConnectOptions,
) {
    let pool = crate::pool::patient(opts, conn).await;
    let env = Env::with_limits(pool, patient_limits()).await;
    let (_, source) = env.cited("12.5").await;
    for inlines in [
        vec![
            json!("ก"),
            json!("\u{0E48}"),
            claim("12.5", "number", &[source]),
        ],
        vec![
            json!("ก\u{0E33}"),
            json!("\u{0E48} ดี"),
            claim("12.5", "number", &[source]),
        ],
        vec![json!("ราค"), claim("\u{0E48}12.5", "number", &[source])],
    ] {
        let error = call(
            &pdf_tool(&env),
            &patient_ctx(&env),
            doc_args("a", vec![para(inlines)]),
        )
        .await
        .unwrap_err();
        assert_eq!(error.code(), "invalid_args");
        assert_eq!(
            error.model_text(),
            "invalid_args: stray_thai_mark U+0E48 block:1"
        );
    }
    assert_eq!(env.output_versions().await, 0);
}

#[sqlx::test]
async fn the_agent_is_told_the_mark_and_place_of_a_pdf_refusal(
    opts: PgPoolOptions,
    conn: PgConnectOptions,
) {
    let pool = crate::pool::patient(opts, conn).await;
    let env = Env::with_limits(pool, patient_limits()).await;
    let (_, source) = env.cited("12.5").await;
    let cases = [
        (
            "ก\u{0E48}\u{0E48}",
            "invalid_args: doubled_thai_mark U+0E48 block:2",
        ),
        (
            "ก\u{0E48}\u{0E33}\u{0E48}",
            "invalid_args: doubled_thai_mark U+0E48 block:2",
        ),
        (
            "\u{0E33}\u{0E48}",
            "invalid_args: stray_thai_mark U+0E48 block:2",
        ),
        ("x\u{0E48}", "invalid_args: stray_thai_mark U+0E48 block:2"),
        ("😀", "invalid_args: unsupported_character U+1F600 block:2"),
    ];
    for (text, want) in cases {
        let args = doc_args(
            "a",
            vec![
                para(vec![json!("ok")]),
                para(vec![json!(text), claim("12.5", "number", &[source])]),
            ],
        );
        let error = call(&pdf_tool(&env), &patient_ctx(&env), args)
            .await
            .unwrap_err();
        assert_eq!(error.model_text(), want, "{text:?}");
    }
}

// ---- Stray Thai marks, refused by name wherever they stand ----

fn stray(blocks: Value, title: Option<&str>) -> Result<(), String> {
    let c = match title {
        Some(t) => titled(t, blocks),
        None => content(blocks),
    };
    check_pdf_content(&c)
}

#[test]
fn a_stray_thai_mark_is_refused_in_the_title_and_in_every_kind_of_block() {
    let bad = "\u{0E33}\u{0E48}";
    let want = Err("stray_thai_mark U+0E48 block:1".to_owned());
    // No claim anywhere: a report with no claims is refused too.
    assert_eq!(
        stray(json!([]), Some(bad)),
        Err("stray_thai_mark U+0E48 block:0".to_owned()),
        "title"
    );
    assert_eq!(
        stray(
            json!([{"type": "heading", "level": 1, "text": [bad]}]),
            None
        ),
        want,
        "heading"
    );
    assert_eq!(
        stray(
            json!([{"type": "list", "ordered": false, "items": [[bad]]}]),
            None
        ),
        want,
        "list"
    );
    assert_eq!(
        stray(
            json!([{"type": "table", "header": [], "rows": [[[bad], ["x"]]]}]),
            None
        ),
        want,
        "table cell"
    );
    assert_eq!(
        stray(json!([para(vec![json!(bad)])]), None),
        want,
        "paragraph"
    );
    // The same text with a base consonant is fine.
    assert_eq!(
        stray(
            json!([para(vec![json!("ก\u{0E33}\u{0E48}")])]),
            Some("ก\u{0E48}")
        ),
        Ok(())
    );
}

#[test]
fn a_thai_mark_right_after_a_cited_claim_is_refused_but_after_an_uncited_one_on_a_consonant_is_not()
{
    // The drawn footnote marker `[1]` sits between the claim's last consonant and the mark.
    let id = CitationId::new();
    let after_cited = content(json!([para(vec![
        claim("ราคา 12.5 ก", "fact", &[id]),
        json!("\u{0E48}ต่อ")
    ])]));
    assert_eq!(
        check_pdf_content(&after_cited),
        Err("stray_thai_mark U+0E48 block:1".to_owned())
    );
    // With no citation nothing is drawn between them.
    let uncited = content(json!([para(vec![
        claim("ราคา 12.5 ก", "fact", &[]),
        json!("\u{0E48}ต่อ")
    ])]));
    assert_eq!(check_pdf_content(&uncited), Ok(()));
}

/// Every page of `bytes` reads back (`TextLayer::Ok`).
fn all_pages_ok(bytes: &[u8]) -> bool {
    pdf_text(bytes)
        .pages
        .iter()
        .all(|p| p.text_layer == TextLayer::Ok)
}

#[test]
fn a_stray_mark_in_a_footnote_text_is_replaced_and_the_page_still_reads_back() {
    // A file name the Kat cannot change: the footnote shows `?` for a mark with no consonant, so
    // the text layer stays `Ok` and every claim on the page is placed.
    for (display, drawn) in [
        ("\u{0E48}x", "?x"),
        ("a\u{0E33}\u{0E48}", "a\u{0E33}?"),
        ("ก\u{0E48} \u{0E49}", "ก\u{0E48} ?"),
    ] {
        let id = CitationId::new();
        let c = content(json!([para(vec![
            json!("ราคา "),
            claim("12.5", "number", &[id])
        ])]));
        let rendered = render_pdf_report(&c, &[row(id, display)], &DocLimits::default());
        assert!(rendered.is_ok(), "{display:?}: {:?}", rendered.err());
        let bytes = rendered.unwrap().bytes;
        assert!(
            all_pages_ok(&bytes),
            "{display:?}: {:?}",
            pdf_text(&bytes).pages
        );
        // The footnote draws `?` where the mark was.
        let lines = lines_of(&pdf_text(&bytes));
        assert!(
            lines.iter().any(|l| key(l).contains(&key(drawn))),
            "{display:?}: no {drawn:?} in {lines:?}"
        );
    }
}

#[test]
fn a_stray_mark_in_a_footnote_does_not_unplace_a_thai_claim_with_marks_on_the_page() {
    // Footnote 1 holds a stray mark; claim 2 is Thai text with marks. A suspect page drops the
    // Thai block (its text is written with /ActualText), and the claim was not found: `Internal`.
    let (a, b) = (CitationId::new(), CitationId::new());
    let c = content(json!([para(vec![
        claim("12.5", "number", &[a]),
        json!(" "),
        claim("ค่าน้ำ ๓๔ บาท", "fact", &[b]),
    ])]));
    let rows = [row(a, "\u{0E48}x"), row(b, "plain")];
    let rendered = render_pdf_report(&c, &rows, &DocLimits::default());
    assert!(rendered.is_ok(), "{:?}", rendered.err());
    let rendered = rendered.unwrap();
    assert!(all_pages_ok(&rendered.bytes));
    let lines = lines_of(&pdf_text(&rendered.bytes));
    assert!(
        lines.iter().any(|l| key(l).contains("?x")),
        "no ?x in {lines:?}"
    );
    let placed: Vec<(&str, &str)> = rendered
        .claims
        .iter()
        .map(|c| (c.text.as_str(), c.location.as_str()))
        .collect();
    assert_eq!(placed, [("12.5", "page:1"), ("ค่าน้ำ ๓๔ บาท", "page:1")]);
}

/// `shape` in the first cell of a `width`-column row, the others words: the report is refused as
/// too complex or drawn with every one of `figures` whole on one line, and a cited claim of it is
/// placed on its page.
fn shape_in_a_cell(width: usize, cited: bool, shape: &str, figures: &[&str]) {
    if let Some(problem) = shape_problem(width, cited, shape, figures) {
        panic!("{problem}");
    }
}

/// What `shape_in_a_cell` asserts, as a message instead of a panic.
fn shape_problem(width: usize, cited: bool, shape: &str, figures: &[&str]) -> Option<String> {
    let id = CitationId::new();
    let first = if cited {
        json!([claim(shape, "number", &[id])])
    } else {
        json!([shape])
    };
    let cells: Vec<Value> = (0..width)
        .map(|i| {
            if i == 0 {
                first.clone()
            } else {
                json!(["alpha bravo charlie"])
            }
        })
        .collect();
    let c = content(json!([{"type": "table", "header": [], "rows": [cells]}]));
    let rendered = match render_pdf_report(&c, &[row(id, "s")], &DocLimits::default()) {
        Ok(rendered) => rendered,
        Err(DocError::TooComplex("overflow")) => return None,
        Err(e) => return Some(format!("{shape} at {width} columns: {e:?}")),
    };
    // A word joiner is invisible and `match_key` drops it, as the zero-width space.
    let lines: Vec<String> = lines_of(&pdf_text(&rendered.bytes))
        .iter()
        .map(|l| l.replace('\u{2060}', ""))
        .collect();
    for figure in figures {
        if !lines.iter().any(|l| l.contains(figure)) {
            return Some(format!(
                "{shape} at {width} columns, cited {cited}: {figure} is broken across lines: {lines:?}"
            ));
        }
    }
    if !all_pages_ok(&rendered.bytes) {
        return Some(format!("{shape} at {width} columns: a page is not Ok"));
    }
    if cited && rendered.claims[0].location != "page:1" {
        return Some(format!("{shape}: claim not on page 1"));
    }
    None
}

#[test]
fn a_figure_the_scanner_reads_as_one_is_never_broken_at_a_symbol_inside_it() {
    // One figure each to the scanner: a break inside it is a figure split across lines.
    let shapes: [(&str, &[&str]); 9] = [
        ("1920\u{00D7}1080", &["1920\u{00D7}1080"]),
        ("12.5\u{00B1}0.3", &["12.5\u{00B1}0.3"]),
        ("1,234.5\u{00B1}12.25", &["1,234.5\u{00B1}12.25"]),
        (
            "25\u{00B0}30\u{2032}15\u{2033}",
            &["25\u{00B0}30\u{2032}15\u{2033}"],
        ),
        ("1,000\u{2026}2,000\u{2026}3,000", &["1,000\u{2026}2,000"]),
        (
            "3840\u{00D7}2160\u{00D7}60",
            &["3840\u{00D7}2160\u{00D7}60"],
        ),
        ("2019-05-12\u{00B1}2", &["2019-05-12"]),
        ("\u{00B1}5,000,000", &["\u{00B1}5,000,000"]),
        ("\u{2013}5,000,000", &["\u{2013}5,000,000"]),
    ];
    for (shape, figures) in shapes {
        for width in [4usize, 6, 8, 10] {
            for cited in [false, true] {
                shape_in_a_cell(width, cited, shape, figures);
            }
        }
    }
}

#[test]
fn a_long_run_of_separate_figures_breaks_between_them_and_is_accepted() {
    // The scanner reads each of these as separate figures: the row breaks between them instead of
    // being refused, and each stays whole.
    for joiner in ["\u{2013}", "\u{2192}", "-", "\u{2014}"] {
        for width in [6usize, 8, 10] {
            let figures: Vec<String> = (0..8).map(|i| format!("{}.5%", 10 + i)).collect();
            let run = figures.join(joiner);
            let refs: Vec<&str> = figures.iter().map(String::as_str).collect();
            // The first cell is a cited claim, the others plain text.
            let id = CitationId::new();
            let cells: Vec<Value> = (0..width)
                .map(|i| {
                    if i == 0 {
                        json!([claim(&run, "number", &[id])])
                    } else {
                        json!([run.clone()])
                    }
                })
                .collect();
            let c = content(json!([{"type": "table", "header": [], "rows": [cells]}]));
            let rendered = render_pdf_report(&c, &[row(id, "s")], &DocLimits::default());
            assert!(
                rendered.is_ok(),
                "{joiner:?} at {width}: {:?}",
                rendered.err()
            );
            let rendered = rendered.unwrap();
            assert_eq!(
                rendered.claims[0].location, "page:1",
                "{joiner:?} at {width}"
            );
            let lines = lines_of(&pdf_text(&rendered.bytes));
            for figure in &refs {
                assert!(
                    lines.iter().any(|l| l.contains(figure)),
                    "{joiner:?} at {width}: {figure} not whole: {lines:?}"
                );
            }
            // And it did break: no line holds the whole run.
            assert!(
                !lines.iter().any(|l| l.contains(&run)),
                "{joiner:?} at {width}"
            );
        }
    }
    // 2019-2023 and a dash used as a minus stay readable as figures.
    for (shape, figures) in [
        ("2019\u{2013}2023", vec!["2019", "2023"]),
        ("\u{2013}5\u{2013}6", vec!["5", "6"]),
    ] {
        for width in [6usize, 8, 10] {
            shape_in_a_cell(width, true, shape, &figures);
        }
    }
}

#[test]
fn a_sign_or_symbol_that_starts_a_figure_stays_on_its_line_with_its_digits() {
    // The break between two figures goes where the figures part, never between a leading sign,
    // dash or currency symbol and its digits: a minus left at the end of the line above reads as
    // a positive number.
    let shapes: [(&str, &[&str]); 9] = [
        (
            "1,000\u{2192}\u{2013}2,000\u{2192}\u{2013}3,000",
            &["\u{2013}2,000", "\u{2013}3,000"],
        ),
        (
            "5\u{2013}\u{2013}6\u{2013}\u{2013}7\u{2013}\u{2013}8",
            &["\u{2013}6", "\u{2013}7", "\u{2013}8"],
        ),
        (
            "10.5%\u{2192}\u{2013}12.5%\u{2192}\u{2013}14.5%\u{2192}\u{2013}16.5%",
            &["\u{2013}12.5%", "\u{2013}14.5%", "\u{2013}16.5%"],
        ),
        (
            "\u{20AC}1,000\u{2013}\u{20AC}2,000\u{2013}\u{20AC}3,000",
            &["\u{20AC}2,000", "\u{20AC}3,000"],
        ),
        (
            "12.5%\u{2013}+15.0%\u{2013}+17.5%\u{2013}+19.5%",
            &["+15.0%", "+17.5%", "+19.5%"],
        ),
        (
            "1,000\u{2192}\u{00B1}5\u{2192}\u{00B1}6\u{2192}\u{00B1}7",
            &["\u{00B1}5", "\u{00B1}6", "\u{00B1}7"],
        ),
        (
            "\u{2013}6\u{2192}\u{2013}7\u{2192}\u{2013}8\u{2192}\u{2013}9\u{2192}\u{2013}10",
            &["\u{2013}7", "\u{2013}8", "\u{2013}9"],
        ),
        // A symbol written after a figure stays with it, not with the next figure.
        (
            "100\u{20AC}\u{2013}200\u{20AC}\u{2013}300\u{20AC}",
            &["100\u{20AC}", "\u{2013}200\u{20AC}", "\u{2013}300\u{20AC}"],
        ),
        (
            "5\u{00A2}\u{2013}10\u{00A2}\u{2013}15\u{00A2}",
            &["5\u{00A2}", "\u{2013}10\u{00A2}", "\u{2013}15\u{00A2}"],
        ),
    ];
    let mut problems = Vec::new();
    for (shape, figures) in shapes {
        for width in [6usize, 8, 10] {
            for cited in [false, true] {
                problems.extend(shape_problem(width, cited, shape, figures));
            }
        }
    }
    assert!(
        problems.is_empty(),
        "{} of 54 renders: {:#?}",
        problems.len(),
        problems
    );
}

#[test]
fn figures_the_scanner_reads_as_overlapping_runs_are_never_cut_in_every_cell_of_a_row() {
    // `1\u{2013}2\u{2013}\u{2026}\u{2013}12` is one figure to the scanner and so is
    // `9\u{2013}10\u{2013}11\u{2013}12` inside it: a break between the figures it finds would
    // fall inside a figure. With the run in every cell the row is refused, not cut.
    let run = (1..=12)
        .map(|n| n.to_string())
        .collect::<Vec<_>>()
        .join("\u{2013}");
    for width in [6usize, 8, 10] {
        let cells: Vec<Value> = (0..width).map(|_| json!([run.clone()])).collect();
        let c = content(json!([{"type": "table", "header": [], "rows": [cells]}]));
        match render_pdf_report(&c, &[], &DocLimits::default()) {
            Err(e) => assert_eq!(e, DocError::TooComplex("overflow"), "{width}"),
            Ok(rendered) => {
                let lines = lines_of(&pdf_text(&rendered.bytes));
                assert!(
                    lines.iter().any(|l| l.contains(&run)),
                    "{width} columns: {run} is cut across lines: {lines:?}"
                );
            }
        }
    }
}

#[test]
fn a_very_long_chain_of_figures_in_one_cell_is_refused_by_name_before_the_render() {
    // `1\u{2013}` repeated is one figure to the scanner and cannot fit a cell: refused as
    // `overflow` at every length, never `Internal` (and never a panic in the PDF writer).
    for n in [12_000usize, 20_000] {
        let run = "1\u{2013}".repeat(n);
        let c = content(json!([{"type": "table", "header": [], "rows": [[[run], ["a"]]]}]));
        assert_eq!(
            render_pdf_report(&c, &[], &DocLimits::default()).err(),
            Some(DocError::TooComplex("overflow")),
            "{n}"
        );
    }
}

// ---- Table cell figures (#238, #239) ----

/// `shape` in the first cell of a `width`-column row (the others words), cited or not: `None` when
/// the report is refused by name, else the lines of the drawn PDF with the invisible joiners
/// removed. Any other error, a page that is not `Ok` or a cited claim off page 1 fails the test.
fn drawn(width: usize, cited: bool, shape: &str) -> Option<Vec<String>> {
    let id = CitationId::new();
    let first = if cited {
        json!([claim(shape, "number", &[id])])
    } else {
        json!([shape])
    };
    let cells: Vec<Value> = (0..width)
        .map(|i| {
            if i == 0 {
                first.clone()
            } else {
                json!(["alpha bravo charlie"])
            }
        })
        .collect();
    let c = content(json!([{"type": "table", "header": [], "rows": [cells]}]));
    let rendered = match render_pdf_report(&c, &[row(id, "s")], &DocLimits::default()) {
        Ok(rendered) => rendered,
        Err(DocError::TooComplex("overflow")) => return None,
        Err(e) => panic!("{shape} at {width} columns, cited {cited}: {e:?}"),
    };
    assert!(
        all_pages_ok(&rendered.bytes),
        "{shape} at {width}: a page is not Ok"
    );
    if cited {
        assert_eq!(rendered.claims[0].location, "page:1", "{shape} at {width}");
    }
    Some(
        lines_of(&pdf_text(&rendered.bytes))
            .iter()
            .map(|l| {
                l.replace(['\u{200B}', '\u{2060}'], "")
                    .replace('\u{A0}', " ")
            })
            .collect(),
    )
}

/// How many of the `widths` x cited-or-not renders of `shape` draw every one of `figures` whole on
/// a line. A refused render counts nowhere; one that draws a figure across lines fails the test.
fn whole_renders(widths: &[usize], shape: &str, figures: &[&str]) -> usize {
    let mut whole = 0;
    for &width in widths {
        for cited in [false, true] {
            let Some(lines) = drawn(width, cited, shape) else {
                continue;
            };
            for figure in figures {
                assert!(
                    lines.iter().any(|l| l.contains(figure)),
                    "{shape} at {width} columns, cited {cited}: {figure} is broken across lines: {lines:?}"
                );
            }
            whole += 1;
        }
    }
    whole
}

#[test]
fn a_figure_with_letters_attached_is_whole_or_refused_and_a_long_word_with_a_digit_still_breaks() {
    // The scanner reads each of these as one figure: drawn whole at 8 to 10 columns, cited or not.
    for shape in ["USD1,234,567.89", "1920x1080x2160", "ID12345678"] {
        assert!(
            whole_renders(&[8, 9, 10], shape, &[shape]) > 0,
            "{shape} is refused in every cell"
        );
    }
    // An ordinary long word with a digit in it is no figure: it breaks and is accepted.
    // Longer than any of these cells, so it must break to be drawn.
    let word = format!("abcdefghij5{}", "klmnopqrst".repeat(8));
    let word = word.as_str();
    for width in [8, 9, 10] {
        for cited in [false, true] {
            let lines = drawn(width, cited, word)
                .unwrap_or_else(|| panic!("{word} at {width} columns is refused"));
            assert!(
                !lines.iter().any(|l| l.contains(word)),
                "{word} at {width} columns was not broken: {lines:?}"
            );
        }
    }
}

#[test]
fn a_short_range_stays_whole_when_it_fits() {
    for width in [4, 6, 8] {
        assert_eq!(
            whole_renders(&[width], "2019\u{2013}2023", &["2019\u{2013}2023"]),
            2,
            "{width} columns"
        );
    }
}

#[test]
fn a_d_m_y_date_range_in_a_cell_is_whole_or_refused_by_name() {
    let range = "1/1/2024\u{2013}31/12/2024";
    for width in [4, 6, 8, 10] {
        whole_renders(&[width], range, &[range]);
    }
    assert!(
        whole_renders(&[4], range, &[range]) > 0,
        "refused at 4 columns"
    );
}

#[test]
fn a_long_run_of_digits_or_of_one_comma_pairs_is_refused_by_name_before_the_render() {
    for run in ["7".repeat(20_000), "1,".repeat(20_000), "7".repeat(4_001)] {
        let c = content(json!([{"type": "table", "header": [], "rows": [[[run], ["a"]]]}]));
        assert_eq!(
            render_pdf_report(&c, &[], &DocLimits::default()).err(),
            Some(DocError::TooComplex("overflow"))
        );
    }
}

#[test]
fn a_run_joined_by_zero_width_characters_is_measured_as_the_renderer_draws_it() {
    // The renderer drops a zero-width character between figure characters, so ten runs of 3,999
    // digits joined by one are a 39,990-digit run: refused by name, as one run of it is.
    for zw in ["\u{200B}", "\u{200C}", "\u{200D}"] {
        let run = ["7".repeat(3_999), zw.to_owned()].concat().repeat(10);
        let c = content(json!([{"type": "table", "header": [], "rows": [[[run], ["a"]]]}]));
        assert_eq!(
            render_pdf_report(&c, &[], &DocLimits::default()).err(),
            Some(DocError::TooComplex("overflow")),
            "{zw:?}"
        );
    }
}

#[test]
fn a_comparison_sign_stays_with_its_figure_in_a_narrow_cell() {
    for (shape, figures) in [
        (
            "5\u{2013}<6\u{2013}<7\u{2013}<8\u{2013}<9\u{2013}<10",
            &["<6", "<7", "<8", "<9"][..],
        ),
        (
            "5\u{2013}\u{2264}6\u{2013}\u{2264}7\u{2013}\u{2264}8\u{2013}\u{2264}9",
            &["\u{2264}6", "\u{2264}7", "\u{2264}8"][..],
        ),
        (
            "5\u{2013}\u{2248}6\u{2013}\u{2248}7\u{2013}\u{2248}8\u{2013}\u{2248}9",
            &["\u{2248}6", "\u{2248}7", "\u{2248}8"][..],
        ),
    ] {
        assert!(
            whole_renders(&[6, 8, 10], shape, figures) > 0,
            "{shape} is refused everywhere"
        );
    }
}

#[test]
fn figures_parted_by_a_slash_or_a_semicolon_break_between_them_and_stay_whole() {
    for (shape, figures) in [
        (
            "1,000/\u{2013}2,000/\u{2013}3,000/\u{2013}4,000",
            &["1,000", "\u{2013}2,000", "\u{2013}3,000"][..],
        ),
        ("11;22;33;44;55;66;77;88", &["11", "22", "33", "44"][..]),
        (
            "100\u{00A5}/200\u{00A5}",
            &["100\u{00A5}", "200\u{00A5}"][..],
        ),
        (
            "100\u{00A5}/200\u{00A5}/300\u{00A5}",
            &["100\u{00A5}", "200\u{00A5}", "300\u{00A5}"][..],
        ),
    ] {
        assert!(
            whole_renders(&[4, 6, 8, 9, 10], shape, figures) > 0,
            "{shape} is refused everywhere"
        );
    }
}

#[test]
fn a_sign_or_a_plus_minus_between_two_figures_leads_the_second_and_a_unit_stays_with_the_first() {
    for (shape, figures) in [
        ("5%+6%+7%+8%+9%", &["5%", "+6%", "+7%", "+8%"][..]),
        (
            "10%\u{00B1}2%\u{00B1}3%\u{00B1}4%\u{00B1}5%",
            &["10%", "\u{00B1}2%", "\u{00B1}3%"][..],
        ),
        (
            "100\u{20AC}+200\u{20AC}+300\u{20AC}+400\u{20AC}",
            &["100\u{20AC}", "+200\u{20AC}", "+300\u{20AC}"][..],
        ),
    ] {
        assert!(
            whole_renders(&[6, 8, 10], shape, figures) > 0,
            "{shape} is refused everywhere"
        );
    }
}

#[test]
fn a_long_footnote_file_name_of_thai_with_no_break_point_renders_instead_of_overflowing() {
    // A cited file name the Kat cannot change: a break is allowed between its syllables.
    let id = CitationId::new();
    let thai_claim = claim("ค่าน้ำ 12.5 บาท", "number", &[id]);
    for display in [
        "ก\u{0E48}".repeat(300),
        "ก".repeat(400),
        format!("รายงาน{}.pdf", "ก\u{0E48}".repeat(80)),
    ] {
        let c = content(json!([para(vec![json!("ผู้ใหญ่ "), thai_claim.clone()])]));
        let rendered = render_pdf_report(&c, &[row(id, &display)], &DocLimits::default())
            .unwrap_or_else(|e| panic!("{display}: {e:?}"));
        assert!(all_pages_ok(&rendered.bytes), "{display}");
        assert_eq!(rendered.claims[0].location, "page:1");
        // No line of the footnote runs past the right margin.
        assert!(widest_line(&pdf_text(&rendered.bytes)) <= RIGHT_MARGIN + 1.0);
    }
}

#[test]
fn a_footnote_name_nearly_full_before_a_long_thai_number_renders() {
    let id = CitationId::new();
    let thai_claim = claim("ค่าน้ำ 12.5 บาท", "number", &[id]);
    for (lead, digits) in [(39, 39), (39, 45), (39, 60)] {
        let display = format!("{}{}", "ก".repeat(lead), "๑".repeat(digits));
        let c = content(json!([para(vec![json!("ผู้ใหญ่ "), thai_claim.clone()])]));
        let rendered = render_pdf_report(&c, &[row(id, &display)], &DocLimits::default())
            .unwrap_or_else(|e| panic!("{lead}+{digits}: {e:?}"));
        assert!(all_pages_ok(&rendered.bytes), "{lead}+{digits}");
        assert!(widest_line(&pdf_text(&rendered.bytes)) <= RIGHT_MARGIN + 1.0);
    }
}

#[test]
fn a_footnote_name_main_renders_is_never_refused_by_the_word_aware_breaks() {
    // The line breaker sees one stretch of about 75 characters (Latin then Thai), the fallback
    // break counts Thai only and adds none, and the name overflows. Main's breaks (counted across
    // the whole name) are the last fallback, so what main drew is still drawn.
    let id = CitationId::new();
    let thai_claim = claim("ค่าน้ำ 12.5 บาท", "number", &[id]);
    let shape = |latin: usize, wide: usize| {
        format!("ผล{}ล่าสุด{}รายงาน", "A".repeat(latin), "ญ".repeat(wide))
    };
    let mut names: Vec<String> = [(33, 34), (30, 34), (33, 36), (36, 34), (36, 36)]
        .iter()
        .map(|&(latin, wide)| shape(latin, wide))
        .collect();
    names.push(format!("รายงานประจำปี{}{}", "W".repeat(20), "ญ".repeat(45)));
    for display in names {
        let c = content(json!([para(vec![json!("ผู้ใหญ่ "), thai_claim.clone()])]));
        let rendered = render_pdf_report(&c, &[row(id, &display)], &DocLimits::default())
            .unwrap_or_else(|e| panic!("{display}: {e:?}"));
        assert!(all_pages_ok(&rendered.bytes), "{display}");
        assert!(widest_line(&pdf_text(&rendered.bytes)) <= RIGHT_MARGIN + 1.0);
    }
}

#[test]
fn a_long_thai_number_after_a_glued_latin_prefix_renders() {
    // The line breaker sees the Latin and the digits as one stretch; main refuses this too.
    let id = CitationId::new();
    let thai_claim = claim("ค่าน้ำ 12.5 บาท", "number", &[id]);
    let display = format!(
        "RevenueMeasurementQ4{}{}.pdf",
        "W".repeat(20),
        "๘".repeat(39)
    );
    let c = content(json!([para(vec![json!("ผู้ใหญ่ "), thai_claim])]));
    let rendered = render_pdf_report(&c, &[row(id, &display)], &DocLimits::default())
        .unwrap_or_else(|e| panic!("{display}: {e:?}"));
    assert!(all_pages_ok(&rendered.bytes));
    assert!(widest_line(&pdf_text(&rendered.bytes)) <= RIGHT_MARGIN + 1.0);
}

/// A valid file name that takes one footnote line more with the word-aware breaks than with
/// main's: `ฉบับส่งมอบ`, 75 and 55 `ก` around a slash, `.pdf · p. 3`.
fn a_name_that_wraps_longer_with_word_aware_breaks() -> String {
    format!("ฉบับส่งมอบ{}/{}.pdf · p. 3", "ก".repeat(75), "ก".repeat(55))
}

#[test]
fn main_breaks_are_the_fallback_when_the_page_cap_refuses_the_word_aware_layout() {
    // The extra footnote line pushes the last paragraph onto a second page.
    let id = CitationId::new();
    let mut blocks: Vec<Value> = (0..31)
        .map(|_| para(vec![json!("A short line of ordinary prose.")]))
        .collect();
    blocks.push(para(vec![
        json!("ผู้ใหญ่ "),
        claim("ค่าน้ำ 12.5 บาท", "number", &[id]),
    ]));
    let c = content(Value::Array(blocks));
    let limits = DocLimits {
        max_output_pages: 1,
        ..DocLimits::default()
    };
    let display = a_name_that_wraps_longer_with_word_aware_breaks();
    let rendered =
        render_pdf_report(&c, &[row(id, &display)], &limits).unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(rendered.claims[0].location, "page:1");
}

#[test]
fn main_breaks_are_the_fallback_when_the_output_cap_refuses_the_word_aware_layout() {
    let id = CitationId::new();
    let c = content(json!([para(vec![
        json!("ผู้ใหญ่ "),
        claim("ค่าน้ำ 12.5 บาท", "number", &[id])
    ])]));
    let display = a_name_that_wraps_longer_with_word_aware_breaks();
    let rows = [row(id, &display)];
    let limits = DocLimits {
        max_input_bytes: 13_703,
        ..DocLimits::default()
    };
    let rendered = render_pdf_report(&c, &rows, &limits).unwrap_or_else(|e| panic!("{e:?}"));
    assert!(rendered.bytes.len() as u64 <= 13_703);
}

#[sqlx::test]
async fn a_word_joiner_in_report_content_is_stripped_not_refused(
    opts: PgPoolOptions,
    conn: PgConnectOptions,
) {
    let pool = crate::pool::patient(opts, conn).await;
    let env = Env::new(pool).await;
    let (_, source) = env.cited("12.5").await;
    let args = doc_args(
        "joiner",
        vec![para(vec![
            json!("net \u{2060}\u{2013}\u{2060}5,000 baht "),
            claim("1\u{2060}2.5", "number", &[source]),
        ])],
    );
    let receipt = call(&pdf_tool(&env), &env.ctx(), args).await.unwrap();
    let stored = env.stored_claims(&file_id(&receipt)).await;
    assert_eq!(stored.len(), 2, "{stored:?}");
    // `{:?}` escapes U+2060, so look at each stored text field itself.
    for (_, kind, text, location, _) in &stored {
        for field in [kind, text, location] {
            assert!(!field.contains('\u{2060}'), "{field:?} in {stored:?}");
        }
    }
    assert!(stored.iter().any(|s| s.2 == "12.5"), "{stored:?}");
}

#[test]
fn a_figure_with_unit_letters_in_it_that_cannot_be_broken_is_refused_by_name_before_the_render() {
    // Runs of 3,999 digits, none over the cap, joined by `x`: one figure to the scanner, kept whole
    // by the template and 19,999 characters wide, so it is refused as `overflow`, not `Internal`.
    let run = ["7".repeat(3_999), "x".to_owned()].concat().repeat(4) + &"7".repeat(3_999);
    let c = content(json!([{"type": "table", "header": [], "rows": [[[run], ["a"]]]}]));
    assert_eq!(
        render_pdf_report(&c, &[], &DocLimits::default()).err(),
        Some(DocError::TooComplex("overflow"))
    );
}

// ---- Fix round 1 of PR 243 ----

#[test]
fn a_figure_inside_a_word_is_whole_and_only_the_letters_break() {
    // The scanner reads each as one figure with more than four letters in it: the digits stay
    // whole, the letters may break. `1Jan2024\u{2013}31Dec2024` is one date.
    for (shape, figures) in [
        ("Total1,234,567.89", &["1,234,567.89"][..]),
        ("ABCDE12345678", &["12345678"][..]),
        ("123456789012kilograms", &["123456789012"][..]),
        (
            "1Jan2024\u{2013}31Dec2024",
            &["1Jan2024\u{2013}31Dec2024"][..],
        ),
    ] {
        assert!(
            whole_renders(&[6, 8, 10], shape, figures) > 0,
            "{shape} is refused everywhere"
        );
    }
}

#[test]
fn a_short_unit_after_a_space_stays_on_the_line_of_its_figure() {
    for shape in [
        "123456789012 kg",
        "123456789012 %",
        "123456789012 \u{2030}",
        "123456789012 THB",
    ] {
        assert!(
            whole_renders(&[6, 8, 10], shape, &[shape]) > 0,
            "{shape} is refused everywhere"
        );
    }
}

#[test]
fn a_run_of_zero_width_characters_inside_a_figure_is_dropped_before_layout() {
    // Six groups of 15 digits parted by two or three zero-width characters: one figure to the
    // scanner, so drawn whole on a line or refused, never on six lines.
    let figure = "123456789012345".repeat(6);
    for zw in [
        "\u{200B}\u{200B}",
        "\u{200B}\u{200C}\u{200D}",
        "\u{200D}\u{200D}\u{200D}",
    ] {
        let shape = ["123456789012345"; 6].join(zw);
        // 90 digits fit no cell: refused by name, and never drawn across lines.
        whole_renders(&[1, 6, 8], &shape, &[&figure]);
    }
}

#[test]
fn a_wide_chain_does_not_squeeze_a_table_of_unbreakable_thai_words_into_a_refusal() {
    // Main draws this table, the chain broken at the arrows.
    let word = "ประชาธิปไตยสมบูรณ์แบบ";
    let row = || -> Vec<Value> {
        let mut cells = vec![json!(["1,000\u{2192}\u{2013}2,000\u{2192}\u{2013}3,000"])];
        cells.extend((0..4).map(|_| json!([word])));
        cells
    };
    let c = content(json!([{"type": "table", "header": [], "rows": [row(), row()]}]));
    let rendered = render_pdf_report(&c, &[], &DocLimits::default())
        .unwrap_or_else(|e| panic!("the table is refused: {e:?}"));
    assert!(all_pages_ok(&rendered.bytes));
}

#[test]
fn a_cited_thai_claim_the_pdf_text_cannot_give_back_is_a_named_refusal_not_internal() {
    // U+0E35 twice around a tone mark: the extracted text differs from the claim.
    let thai = "\u{0E01}\u{0E49}\u{0E32}\u{0E01}\u{0E35}\u{0E49}\u{0E35}\u{0E01}\u{0E39}\u{0E49}";
    for table in [false, true] {
        let id = CitationId::new();
        let inline = json!([claim(thai, "number", &[id])]);
        let block = if table {
            json!({"type": "table", "header": [], "rows": [[inline]]})
        } else {
            para(vec![claim(thai, "number", &[id])])
        };
        let c = content(json!([block]));
        match render_pdf_report(&c, &[row(id, "s")], &DocLimits::default()) {
            Err(e) => assert_eq!(e, DocError::Malformed("claim_unreadable"), "table {table}"),
            Ok(_) => panic!("table {table}: the claim the PDF text cannot give back was placed"),
        }
    }
}

#[test]
fn a_hash_with_digit_runs_between_letters_is_a_word_that_breaks_and_is_accepted() {
    for hash in [
        "62a7790e1e2f83f7a0d3919e7258ceffd7e6c548",
        "A1B2C3D4E5F6G7H8",
    ] {
        for width in [6, 8, 10] {
            for cited in [false, true] {
                assert!(
                    drawn(width, cited, hash).is_some(),
                    "{hash} at {width} columns is refused"
                );
            }
        }
    }
}

/// The `drawn` lines of a one-row table: `cells` in order, none cited.
fn row_lines(cells: &[Value]) -> Result<Vec<String>, DocError> {
    let c = content(json!([{"type": "table", "header": [], "rows": [cells]}]));
    let rendered = render_pdf_report(&c, &[], &DocLimits::default())?;
    assert!(all_pages_ok(&rendered.bytes));
    Ok(lines_of(&pdf_text(&rendered.bytes))
        .iter()
        .map(|l| {
            l.replace(['\u{200B}', '\u{2060}'], "")
                .replace('\u{A0}', " ")
        })
        .collect())
}

#[test]
fn an_ordinary_word_after_a_figure_is_no_unit_and_may_wrap() {
    // 72 fives fill the line; `the` and `answer` are words, so they go to the next line.
    for text in [format!("{} the answer", "5".repeat(72)), "12 and 13".into()] {
        row_lines(&[json!([text])]).unwrap_or_else(|e| panic!("{text:?} is refused: {e:?}"));
    }
}

#[test]
fn a_chain_of_figures_beside_a_wide_label_is_drawn_where_the_old_layout_drew_it() {
    let chain = "100,000\u{2192}\u{2013}200,000\u{2192}\u{2013}300,000\u{2192}\u{2013}400,000\u{2192}\u{2013}500,000";
    let prose = "alpha bravo charlie delta echo foxtrot";
    let lines = row_lines(&[
        json!([chain]),
        json!(["WWWWWWWWW WWWWWWWWW WWWWWWWWW"]),
        json!([prose]),
        json!([prose]),
    ])
    .unwrap_or_else(|e| panic!("the table is refused: {e:?}"));
    // Every figure whole, whichever way the chain breaks.
    for figure in ["100,000", "200,000", "300,000", "400,000", "500,000"] {
        assert!(
            lines.iter().any(|l| l.contains(figure)),
            "{figure}: {lines:?}"
        );
    }
}

#[test]
fn a_range_that_fits_stays_on_one_line_beside_a_breakable_thai_cell() {
    let thai = "ภาษาไทย".repeat(10);
    let mut cells = vec![json!(["2019\u{2013}2023"]), json!([thai])];
    cells.extend((0..6).map(|_| json!(["alpha bravo"])));
    let lines = row_lines(&cells).unwrap_or_else(|e| panic!("the table is refused: {e:?}"));
    assert!(
        lines.iter().any(|l| l.contains("2019\u{2013}2023")),
        "the range is broken across lines: {lines:?}"
    );
}

/// Each drawn line with its text and box.
fn boxed_lines(extracted: &Extracted) -> Vec<(String, [f32; 4])> {
    extracted
        .blocks
        .iter()
        .flat_map(|b| {
            b.lines.iter().map(|l| {
                let text: String = b
                    .text
                    .chars()
                    .skip(l.start as usize)
                    .take((l.end - l.start) as usize)
                    .collect();
                (text, l.rect)
            })
        })
        .collect()
}

#[test]
fn a_thai_word_is_never_drawn_across_the_border_of_an_empty_neighbouring_cell() {
    let chain = "100,000\u{2192}\u{2013}200,000\u{2192}\u{2013}300,000\u{2192}\u{2013}400,000\u{2192}\u{2013}500,000";
    let word = "\u{0e01}\u{0e48}".repeat(20);
    let prose = "alpha bravo charlie delta echo foxtrot golf hotel india";
    let c = content(json!([{"type": "table", "header": [], "rows": [
        [[chain], [word], [""], [""]],
        [[""], [""], [prose], [prose]],
    ]}]));
    let rendered = match render_pdf_report(&c, &[], &DocLimits::default()) {
        Ok(rendered) => rendered,
        Err(e) => {
            assert_eq!(e, DocError::TooComplex("overflow"));
            return;
        }
    };
    let lines = boxed_lines(&pdf_text(&rendered.bytes));
    let third = lines
        .iter()
        .filter(|(t, _)| t.contains("alpha"))
        .map(|(_, r)| r[0])
        .fold(f32::MAX, f32::min);
    for (text, rect) in lines.iter().filter(|(t, _)| t.contains('\u{0e01}')) {
        assert!(
            rect[2] <= third + 0.5,
            "{text:?} ends at {} past the third column at {third}",
            rect[2]
        );
    }
}

#[test]
fn a_report_over_the_page_cap_with_the_wide_figure_columns_is_drawn_with_the_narrow_ones() {
    // The whole chain is one wide column and the prose beside it wraps onto a fourth page; with
    // the chain broken at its arrows the prose has room and the report is three pages.
    let chain = "123,456\u{2192}\u{2013}234,567\u{2192}\u{2013}345,678";
    let prose = "alpha bravo ".repeat(25);
    let rows: Vec<Value> = (0..30).map(|_| json!([[chain], [prose]])).collect();
    let c = content(json!([{"type": "table", "header": [], "rows": rows}]));
    let limits = DocLimits {
        max_output_pages: 3,
        ..DocLimits::default()
    };
    let rendered = render_pdf_report(&c, &[], &limits)
        .unwrap_or_else(|e| panic!("a report that fits three pages is refused: {e:?}"));
    assert_eq!(pdf_text(&rendered.bytes).pages.len(), 3);
}

#[test]
fn a_table_that_overflows_leaves_the_widths_of_the_other_tables_alone() {
    let thai = "ภาษาไทย".repeat(10);
    let mut healthy = vec![json!(["2019\u{2013}2023"]), json!([thai])];
    healthy.extend((0..6).map(|_| json!(["alpha bravo"])));
    let chain = "100,000\u{2192}\u{2013}200,000\u{2192}\u{2013}300,000\u{2192}\u{2013}400,000\u{2192}\u{2013}500,000";
    let prose = "alpha bravo charlie delta echo foxtrot";
    let wide = vec![
        json!([chain]),
        json!(["WWWWWWWWW WWWWWWWWW WWWWWWWWW"]),
        json!([prose]),
        json!([prose]),
    ];
    let c = content(json!([
        {"type": "table", "header": [], "rows": [healthy]},
        {"type": "table", "header": [], "rows": [wide]},
    ]));
    let rendered = render_pdf_report(&c, &[], &DocLimits::default())
        .unwrap_or_else(|e| panic!("the report is refused: {e:?}"));
    let lines: Vec<String> = lines_of(&pdf_text(&rendered.bytes))
        .iter()
        .map(|l| l.replace(['\u{200B}', '\u{2060}'], ""))
        .collect();
    assert!(
        lines.iter().any(|l| l.contains("2019\u{2013}2023")),
        "the range of the healthy table is broken across lines: {lines:?}"
    );
    assert!(
        lines.iter().any(|l| l.contains("500,000")),
        "the chain of the other table is not drawn whole: {lines:?}"
    );
}

// ---- Escalation round: a Thai run never crosses a cell border ----

const CHAIN: &str = "100,000\u{2192}\u{2013}200,000\u{2192}\u{2013}300,000\u{2192}\u{2013}400,000\u{2192}\u{2013}500,000";
const PROSE9: &str = "alpha bravo charlie delta echo foxtrot golf hotel india";
const PROSE6: &str = "alpha bravo charlie delta echo foxtrot";

/// How far the drawn Thai text reaches past the border before the third column: the third
/// column's text starts at the border plus the cell inset (`CELL_INSET_PT`, 2 pt). The lines
/// counted are those with a Thai letter, or those `filter` accepts when it is given.
fn thai_past_border(lines: &[(String, [f32; 4])], filter: Option<fn(&str) -> bool>) -> f32 {
    let border = lines
        .iter()
        .filter(|(t, _)| t.contains("alpha"))
        .map(|(_, r)| r[0])
        .fold(f32::MAX, f32::min)
        - 2.0;
    let is_thai = |t: &str| t.chars().any(|c| ('\u{0e00}'..='\u{0e7f}').contains(&c));
    lines
        .iter()
        .filter(|(t, _)| filter.map_or_else(|| is_thai(t), |f| f(t)))
        .map(|(_, r)| r[2] - border)
        .fold(f32::MIN, f32::max)
}

/// A table of a figure chain, a Thai word and two empty cells above two columns of prose.
fn thai_beside_a_chain(word: &str) -> DocContent {
    content(json!([{"type": "table", "header": [], "rows": [
        [[CHAIN], [word], [""], [""]],
        [[""], [""], [PROSE9], [PROSE9]],
    ]}]))
}

#[test]
fn an_ordinary_thai_name_beside_a_long_figure_is_drawn_inside_its_cell() {
    let c = thai_beside_a_chain("นายสมชายศรีสุวรรณวงศ์ชัยกุล");
    let rendered = render_pdf_report(&c, &[], &DocLimits::default())
        .unwrap_or_else(|e| panic!("the table is refused: {e:?}"));
    let past = thai_past_border(&boxed_lines(&pdf_text(&rendered.bytes)), None);
    assert!(past <= 0.5, "the name is drawn {past} pt across the border");
}

#[test]
fn a_thai_name_wider_than_its_cell_with_any_widths_is_refused_by_name() {
    let c = thai_beside_a_chain("กรุงเทพมหานครอมรรัตนโกสินทร์มหินทรายุธยามหาดิลกภพ");
    let refused = render_pdf_report(&c, &[], &DocLimits::default());
    assert_eq!(refused.map(|_| ()), Err(DocError::TooComplex("overflow")));
}

#[test]
fn a_report_under_a_page_cap_never_draws_thai_across_an_empty_cell() {
    let eight = [
        "100,000", "200,000", "300,000", "400,000", "500,000", "600,000", "700,000", "800,000",
    ]
    .join("\u{2192}\u{2013}");
    let thai = "ภาษาไทย".repeat(40);
    let word = "\u{0e01}\u{0e48}".repeat(24);
    let c = content(json!([
        {"type": "table", "header": [], "rows": [[[eight], [thai]]]},
        {"type": "table", "header": [], "rows": [
            [[CHAIN], [word], [""], [""]],
            [[""], [""], [PROSE6], [PROSE6]],
        ]},
    ]));
    let limits = DocLimits {
        max_output_pages: 1,
        ..DocLimits::default()
    };
    match render_pdf_report(&c, &[], &limits) {
        Ok(rendered) => {
            let text = pdf_text(&rendered.bytes);
            assert_eq!(text.pages.len(), 1);
            let past =
                thai_past_border(&boxed_lines(&text), Some(|t: &str| t.contains('\u{0e01}')));
            assert!(past <= 0.5, "Thai is drawn {past} pt across the border");
        }
        Err(e) => assert_eq!(e, DocError::TooComplex("overflow")),
    }
}

#[test]
fn a_lone_column_of_thai_that_breaks_once_is_drawn() {
    let word = format!("{}คน{}", "ก".repeat(40), "ก".repeat(40));
    let c = content(json!([{"type": "table", "header": [], "rows": [[[word]]]}]));
    render_pdf_report(&c, &[], &DocLimits::default())
        .unwrap_or_else(|e| panic!("the table is refused: {e:?}"));
}

// ---- Round B: a crossing is measured by ink, per line, and retried per column group ----

const NAME: &str = "ประภัสสรศิริวัฒนกุล";
const LONG: &str = "alpha bravo charlie delta echo foxtrot golf hotel india juliet kilo lima mike november oscar papa";

/// One table of one row of six cells: a long Thai name in the first, an empty second, then
/// four cells of prose and Thai that make the table too wide for `auto` columns.
fn six(name: &str, last: &str) -> DocContent {
    content(json!([{"type": "table", "header": [], "rows": [
        [[name], [""],
         ["Monthly operating expenses for the regional office including facilities and payroll"],
         ["Total expenditure after adjustments"],
         ["รายงานผลการดำเนินงานประจำเดือนสำหรับหน่วยงานในพื้นที่และสรุปค่าใช้จ่าย"],
         [last]],
    ]}]))
}

/// The name whose advance reaches a rule that its ink clears.
fn n6w() -> DocContent {
    six(NAME, "Warranty claims.")
}

/// A name that cannot break and does not fit its cell, so it crosses the rule.
fn n6() -> DocContent {
    six(NAME, "Annual income before tax and pension contributions")
}

/// A name ending in U+2215, whose advance stops short of the rule and whose ink does not.
fn n6s() -> DocContent {
    six(&format!("{NAME}\u{2215}"), "Annual income")
}

/// A figure followed by two spaces, in a column that is only as wide as the figure.
fn amt2() -> DocContent {
    content(
        json!([{"type": "table", "header": [["Amount"], ["Note"]], "rows": [
            [["1,234,567.89  "], [LONG]],
            [["7"], [LONG]],
        ]}]),
    )
}

/// A 16-column table, drawn as two groups of eight: the first group overflows alone.
fn g16() -> DocContent {
    let mut first = vec![json!(["2019\u{2013}2023"])];
    first.extend((0..7).map(|_| json!(["Monthly operating expenses for the regional office"])));
    first.push(json!([CHAIN]));
    first.push(json!(["\u{0e01}\u{0e48}".repeat(24)]));
    first.extend((0..6).map(|_| json!([""])));
    let mut second = vec![json!(["Monthly"])];
    second.extend((0..9).map(|_| json!([""])));
    second.push(json!([PROSE6]));
    second.push(json!([PROSE6]));
    second.extend((0..4).map(|_| json!([""])));
    content(json!([{"type": "table", "header": [], "rows": [first, second]}]))
}

/// What the first draw of a table shows around one text run, in page points: Typst's own ink
/// box of the line the run starts (runs whose advances meet to its right are joined), the first
/// vertical rule to its right on its baseline, and where the first run holding "Monthly" starts.
/// Expected values come from here, never from the renderer's scan.
#[derive(Debug)]
struct Ink {
    adv1: f64,
    ink0: f64,
    ink1: f64,
    rule: f64,
    half: f64,
    next_x0: f64,
}

struct Seen {
    rules: Vec<(f64, f64, f64, f64)>,
    runs: Vec<(String, f64, f64, f64, f64, f64)>,
}

fn walk_frame(seen: &mut Seen, frame: &typst::layout::Frame, ts: typst::layout::Transform) {
    use typst::{
        layout::{FrameItem, Transform},
        visualize::Geometry,
    };
    for (pos, item) in frame.items() {
        match item {
            FrameItem::Group(group) => {
                let inner = ts
                    .pre_concat(Transform::translate(pos.x, pos.y))
                    .pre_concat(group.transform);
                walk_frame(seen, &group.frame, inner);
            }
            FrameItem::Shape(shape, _) => {
                if let Geometry::Line(line) = &shape.geometry
                    && line.x.to_pt() == 0.0
                {
                    let at = pos.transform(ts);
                    let (y0, y1) = (at.y.to_pt(), at.y.to_pt() + line.y.to_pt() * ts.sy.get());
                    let half = shape
                        .stroke
                        .as_ref()
                        .map_or(0.0, |s| s.thickness.to_pt() / 2.0);
                    seen.rules
                        .push((at.x.to_pt(), y0.min(y1), y0.max(y1), half));
                }
            }
            FrameItem::Text(text) => {
                let at = pos.transform(ts);
                let (x0, sx) = (at.x.to_pt(), ts.sx.get());
                let bbox = text.bbox();
                seen.runs.push((
                    text.text.to_string(),
                    x0,
                    x0 + text.width().to_pt() * sx,
                    x0 + bbox.min.x.to_pt() * sx,
                    x0 + bbox.max.x.to_pt() * sx,
                    at.y.to_pt(),
                ));
            }
            _ => {}
        }
    }
}

fn first_draw_ink(c: &DocContent, needle: &str) -> Ink {
    first_draw_ink_next(c, needle, "Monthly")
}

/// `first_draw_ink`, with `next_needle` the text whose first run sets `next_x0`.
fn first_draw_ink_next(c: &DocContent, needle: &str, next_needle: &str) -> Ink {
    let world = ReportWorld::new(report_data(c, &[]).unwrap());
    let document = typst::compile::<typst_layout::PagedDocument>(&world)
        .output
        .unwrap();
    let mut seen = Seen {
        rules: Vec::new(),
        runs: Vec::new(),
    };
    walk_frame(
        &mut seen,
        &document.pages()[0].frame,
        typst::layout::Transform::identity(),
    );
    let at = seen
        .runs
        .iter()
        .position(|r| r.0.replace('\u{200b}', "").contains(needle))
        .unwrap_or_else(|| panic!("no run holds {needle:?}"));
    let (mut adv1, mut ink0, mut ink1, baseline) = (
        seen.runs[at].2,
        seen.runs[at].3,
        seen.runs[at].4,
        seen.runs[at].5,
    );
    for run in &seen.runs[at + 1..] {
        if (run.1 - adv1).abs() <= 0.01 && (run.5 - baseline).abs() < 0.5 {
            // A run with no ink has an empty box: its `min` is +inf and its `max` -inf.
            (adv1, ink0, ink1) = (run.2, ink0.min(run.3), ink1.max(run.4));
        }
    }
    let start = seen.runs[at].1;
    let (rule, _, _, half) = seen
        .rules
        .iter()
        .filter(|r| r.0 > start && r.1 <= baseline && baseline <= r.2)
        .copied()
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .expect("a rule right of the run");
    let next_x0 = seen
        .runs
        .iter()
        .find(|r| r.0.replace('\u{200b}', "").contains(next_needle))
        .map_or(f64::NAN, |r| r.1);
    Ink {
        adv1,
        ink0,
        ink1,
        rule,
        half,
        next_x0,
    }
}

fn without_joiners(extracted: &Extracted) -> Vec<String> {
    lines_of(extracted)
        .iter()
        .map(|l| l.replace(['\u{200B}', '\u{2060}'], ""))
        .collect()
}

#[test]
fn a_figure_followed_by_spaces_that_fills_its_column_is_drawn() {
    let ink = first_draw_ink(&amt2(), "1,234,567.89");
    assert!(
        ink.adv1 >= ink.rule && ink.rule - ink.half - ink.ink1 >= 1.0,
        "{ink:?}"
    );
    let rendered = render_pdf_report(&amt2(), &[], &DocLimits::default())
        .unwrap_or_else(|e| panic!("the table is refused: {e:?}"));
    let lines = without_joiners(&pdf_text(&rendered.bytes));
    assert!(
        lines.iter().any(|l| l.contains("1,234,567.89")),
        "{lines:?}"
    );
}

#[test]
fn a_name_whose_ink_clears_the_rule_is_drawn() {
    let ink = first_draw_ink(&n6w(), "ประ");
    assert!(
        ink.adv1 >= ink.rule && ink.rule - ink.half - ink.ink1 >= 0.2,
        "{ink:?}"
    );
    render_pdf_report(&n6w(), &[], &DocLimits::default())
        .unwrap_or_else(|e| panic!("the table is refused: {e:?}"));
}

#[test]
fn a_slash_whose_ink_crosses_the_rule_is_refused_or_drawn_inside() {
    let ink = first_draw_ink(&n6s(), "\u{2215}");
    assert!(
        ink.adv1 < ink.rule && ink.ink1 - (ink.rule + ink.half) >= 1.0,
        "{ink:?}"
    );
    match render_pdf_report(&n6s(), &[], &DocLimits::default()) {
        Err(e) => assert_eq!(e, DocError::TooComplex("overflow")),
        Ok(r) => {
            // The "Monthly" cell moved right by at least the ink past the stroke. Its later lines
            // start alone, so the smallest start of a line without the name is its column.
            let col2 = boxed_lines(&pdf_text(&r.bytes))
                .iter()
                .filter(|(t, _)| !t.contains("ประ"))
                .map(|(_, rect)| f64::from(rect[0]))
                .fold(f64::MAX, f64::min);
            assert!(
                col2 - ink.next_x0 >= ink.ink1 - ink.rule + ink.half,
                "the column starts at {col2}, it began at {}: {ink:?}",
                ink.next_x0
            );
        }
    }
}

#[test]
fn a_thai_name_table_with_no_figure_is_drawn() {
    let ink = first_draw_ink(&n6(), "ประ");
    assert!(ink.ink1 >= ink.rule - ink.half, "{ink:?}");
    let rendered = render_pdf_report(&n6(), &[], &DocLimits::default())
        .unwrap_or_else(|e| panic!("the table is refused: {e:?}"));
    let lines = lines_of(&pdf_text(&rendered.bytes));
    assert!(
        lines.iter().any(|l| l.contains("ประ") && l.contains("ฒนก")),
        "the name is broken: {lines:?}"
    );
}

#[test]
fn a_retry_of_one_column_group_leaves_the_other_group_alone() {
    let rendered = render_pdf_report(&g16(), &[], &DocLimits::default())
        .unwrap_or_else(|e| panic!("the table is refused: {e:?}"));
    let text = pdf_text(&rendered.bytes);
    assert_eq!(text.pages.len(), 1);
    assert!(
        without_joiners(&text)
            .iter()
            .any(|l| l.contains("2019\u{2013}2023"))
    );
}

const MONTHLY: &str =
    "Monthly operating expenses for the regional office including facilities and payroll";
const THAI_LINE: &str = "รายงานผลการดำเนินงานประจำเดือนสำหรับหน่วยงานในพื้นที่และสรุปค่าใช้จ่าย";

/// A figure with three trailing spaces beside a label: the advance of the spaces ends 0.01 pt
/// from the label's, so the two runs abut though the rule between the cells runs through the
/// spaces.
fn eight() -> DocContent {
    content(json!([{"type": "table", "header": [], "rows": [
        [["42   "], ["Control"], [CHAIN], [CHAIN], [""], [""], [""], [""]],
    ]}]))
}

/// Two long Thai names side by side: the first crosses its rule, and the second is 0.167 pt
/// clear of its own stroke until the retry shrinks its column.
fn two_names() -> DocContent {
    content(json!([{"type": "table", "header": [], "rows": [
        [[NAME], ["ประภัสจรศิริวัฒนกุง"], [""], [MONTHLY],
         ["Total expenditure after adjustments"], [THAI_LINE]],
    ]}]))
}

/// A name cut to 14 letters and given U+2215, whose advance stops 1.5 pt short of the stroke
/// and whose ink reaches 0.37 pt into it.
fn slash14() -> DocContent {
    let short: String = NAME.chars().take(14).collect();
    content(json!([{"type": "table", "header": [], "rows": [
        [[format!("{short}\u{2215}")], [""], [PROSE9], [PROSE9], [PROSE9], ["Annual income"]],
    ]}]))
}

#[test]
fn a_figure_with_trailing_spaces_beside_a_label_is_drawn() {
    let ink = first_draw_ink(&eight(), "42");
    // The fixture's premise: the old join of `42   ` and `Control` straddles the rule, though
    // the figure's own ink is inside its cell.
    assert!(
        ink.ink0 < ink.rule - ink.half && ink.ink1 > ink.rule + ink.half,
        "{ink:?}"
    );
    let rendered = render_pdf_report(&eight(), &[], &DocLimits::default())
        .unwrap_or_else(|e| panic!("the table is refused: {e:?}"));
    let lines = without_joiners(&pdf_text(&rendered.bytes));
    assert!(lines.iter().any(|l| l.contains("42")), "{lines:?}");
    // The label's column is 28 pt wide, so the word wraps (`Contr` / `ol`) in the drawn table.
    assert!(
        lines
            .iter()
            .any(|l| l.replace('\n', "").contains("Control")),
        "{lines:?}"
    );
}

#[test]
fn a_name_beside_a_name_that_needs_more_room_is_drawn_on_one_page() {
    let first = first_draw_ink_next(&two_names(), "ประภัสส", "Monthly");
    assert!(first.ink1 >= first.rule - first.half, "{first:?}");
    let second = first_draw_ink_next(&two_names(), "จรศ", "Monthly");
    assert!(second.rule - second.half - second.ink1 >= 0.1, "{second:?}");
    let rendered = render_pdf_report(&two_names(), &[], &DocLimits::default())
        .unwrap_or_else(|e| panic!("the table is refused: {e:?}"));
    assert_eq!(pdf_text(&rendered.bytes).pages.len(), 1);
}

#[test]
fn a_slash_whose_ink_reaches_the_rule_past_its_advance_is_redrawn() {
    let ink = first_draw_ink_next(&slash14(), "\u{2215}", "alpha");
    assert!(
        ink.adv1 < ink.rule - ink.half && ink.ink1 >= ink.rule - ink.half,
        "{ink:?}"
    );
    match render_pdf_report(&slash14(), &[], &DocLimits::default()) {
        Err(e) => assert_eq!(e, DocError::TooComplex("overflow")),
        Ok(r) => {
            // The prose column moved right: the smallest start of a line without the name.
            let col2 = boxed_lines(&pdf_text(&r.bytes))
                .iter()
                .filter(|(t, _)| !t.contains("ประ"))
                .map(|(_, rect)| f64::from(rect[0]))
                .fold(f64::MAX, f64::min);
            assert!(
                col2 - ink.next_x0 > 0.01,
                "the column starts at {col2}, it began at {}: {ink:?}",
                ink.next_x0
            );
        }
    }
}

// ---- Thai mark order: the claim text and the drawn text are one string ----

const TYPED: &str = "ก\u{0E33}\u{0E48}";
const LOGICAL: &str = "ก\u{0E48}\u{0E33}";

async fn shown_text(env: &Env, receipt: &Value) -> String {
    lines_of(&pdf_text(&env.bytes(&file_id(receipt)).await)).join("\n")
}

#[sqlx::test]
async fn a_tone_after_sara_am_in_a_cited_claim_is_recorded_and_drawn_in_logical_order(
    opts: PgPoolOptions,
    conn: PgConnectOptions,
) {
    let pool = crate::pool::patient(opts, conn).await;
    let env = Env::with_limits(pool, patient_limits()).await;
    let (_, source) = env.cited("ราคา 12.5 ก").await;
    let text = format!("ราคา 12.5 {TYPED}");
    let args = doc_args("a", vec![para(vec![claim(&text, "fact", &[source])])]);
    let receipt = call(&pdf_tool(&env), &patient_ctx(&env), args)
        .await
        .unwrap();
    let stored = env.stored_claims(&file_id(&receipt)).await;
    assert_eq!(stored.len(), 1, "{stored:?}");
    assert_eq!(stored[0].2, format!("ราคา 12.5 {LOGICAL}"));
    let shown = shown_text(&env, &receipt).await;
    assert!(
        shown.contains(LOGICAL) && !shown.contains(TYPED),
        "{shown:?}"
    );
}

#[sqlx::test]
async fn a_tone_after_sara_am_in_uncited_text_is_drawn_in_logical_order_and_its_figure_recorded(
    opts: PgPoolOptions,
    conn: PgConnectOptions,
) {
    let pool = crate::pool::patient(opts, conn).await;
    let env = Env::with_limits(pool, patient_limits()).await;
    let args = doc_args("a", vec![para(vec![json!(format!("{TYPED} 12.5"))])]);
    let receipt = call(&pdf_tool(&env), &patient_ctx(&env), args)
        .await
        .unwrap();
    let stored = env.stored_claims(&file_id(&receipt)).await;
    assert_eq!(stored.len(), 1, "{stored:?}");
    assert!(stored[0].2.contains("12.5") && !stored[0].4, "{stored:?}");
    let shown = shown_text(&env, &receipt).await;
    assert!(
        shown.contains(LOGICAL) && !shown.contains(TYPED),
        "{shown:?}"
    );
}

// The paragraph of #228: it ends with a tone mark after SARA AM with no consonant before them
// (after a space), which stays refused by name, never `Internal`.
#[sqlx::test]
async fn the_paragraph_of_the_sara_am_report_ends_in_a_refusal_or_a_render_never_internal(
    opts: PgPoolOptions,
    conn: PgConnectOptions,
) {
    let pool = crate::pool::patient(opts, conn).await;
    let env = Env::with_limits(pool, patient_limits()).await;
    let (_, source) = env.cited("12.5").await;
    let paragraph = " น้ำ ปั้น กี่ปี่ ผู้ใหญ่ ฐ ฎ ญ ฤๅ ฦๅ \u{0E33}\u{0E48} ";
    let args = doc_args(
        "a",
        vec![para(vec![
            json!(paragraph),
            claim("12.5", "number", &[source]),
        ])],
    );
    let error = call(&pdf_tool(&env), &patient_ctx(&env), args)
        .await
        .unwrap_err();
    assert_eq!(error.code(), "invalid_args");
    assert!(
        format!("{error:?}").contains("stray_thai_mark U+0E48"),
        "{error:?}"
    );
    // With a consonant before them it is reordered and written.
    let fixed = paragraph.replace(" \u{0E33}\u{0E48}", " ก\u{0E33}\u{0E48}");
    let (_, source) = env.cited("12.5").await;
    let args = doc_args(
        "b",
        vec![para(vec![json!(fixed), claim("12.5", "number", &[source])])],
    );
    let receipt = call(&pdf_tool(&env), &patient_ctx(&env), args)
        .await
        .unwrap();
    assert!(shown_text(&env, &receipt).await.contains(LOGICAL));
}

#[sqlx::test]
async fn a_doubled_thai_mark_is_refused_by_name_and_block_in_a_pdf_report(
    opts: PgPoolOptions,
    conn: PgConnectOptions,
) {
    let pool = crate::pool::patient(opts, conn).await;
    let env = Env::with_limits(pool, patient_limits()).await;
    let (_, source) = env.cited("12.5").await;
    for (blocks, at) in [
        (
            vec![
                para(vec![json!("ok")]),
                para(vec![json!("ก\u{0E48}\u{0E48}")]),
            ],
            "block:2",
        ),
        (
            vec![para(vec![claim("ก\u{0E48}\u{0E48}", "fact", &[source])])],
            "block:1",
        ),
        (
            vec![para(vec![json!("ก\u{0E33}\u{0E49}\u{0E49}")])],
            "block:1",
        ),
    ] {
        let error = call(&pdf_tool(&env), &patient_ctx(&env), doc_args("a", blocks))
            .await
            .unwrap_err();
        assert_eq!(error.code(), "invalid_args", "{at}");
        let shown = format!("{error:?} {error}");
        assert!(shown.contains("doubled_thai_mark U+0E4"), "{at}: {shown}");
        assert!(shown.contains(at), "{at}: {shown}");
        assert!(!shown.contains("ก"), "{shown}");
    }
    assert_eq!(env.output_versions().await, 0);
}

#[sqlx::test]
async fn a_sara_am_split_from_its_consonant_is_refused_as_stray_in_a_pdf_report(
    opts: PgPoolOptions,
    conn: PgConnectOptions,
) {
    let pool = crate::pool::patient(opts, conn).await;
    let env = Env::with_limits(pool, patient_limits()).await;
    let (_, source) = env.cited("12.5").await;
    let args = doc_args(
        "a",
        vec![para(vec![
            json!("ราคา น"),
            json!("\u{0E33}\u{0E49} ดี"),
            claim("12.5", "number", &[source]),
        ])],
    );
    let error = call(&pdf_tool(&env), &patient_ctx(&env), args)
        .await
        .unwrap_err();
    assert_eq!(
        error.model_text(),
        "invalid_args: stray_thai_mark U+0E33 block:1"
    );
    assert_eq!(env.output_versions().await, 0);
}

// ---- Follow-ups of issue 245 ----

#[test]
fn a_thai_unit_word_after_a_figure_in_a_table_cell_renders() {
    // The shape of the first refusal: a cited or plain figure beside wordy cells. The figure
    // needs its width reserved, but a plant that reserves none for cell figures does not turn
    // this red (the renderer's retry hides it); only the `cell_figures` lib test
    // (`a_figure_with_a_thai_unit_word_is_reserved_its_width`) does.
    let words = "alpha bravo charlie delta echo foxtrot golf hotel india";
    let id = CitationId::new();
    for figure in ["1,000บาท", "๑,๒๓๔บาท", "12,345,678บาท"] {
        for width in [1, 2, 4, 6, 8, 10, 12] {
            for cited in [false, true] {
                let first = if cited {
                    json!([claim(figure, "number", &[id])])
                } else {
                    json!([figure])
                };
                let cells: Vec<Value> = (0..width)
                    .map(|i| {
                        if i == 0 {
                            first.clone()
                        } else {
                            json!([words])
                        }
                    })
                    .collect();
                let c = content(json!([{"type": "table", "header": [], "rows": [cells]}]));
                let Ok(rendered) = render_pdf_report(&c, &[row(id, "s")], &DocLimits::default())
                else {
                    panic!("{figure} in {width} columns, cited {cited}: refused");
                };
                let lines = lines_of(&pdf_text(&rendered.bytes));
                assert!(
                    lines.iter().any(|l| key(l).contains(&key(figure))),
                    "{figure} in {width} columns, cited {cited}: {lines:?}"
                );
            }
        }
    }
}

#[test]
fn a_table_of_amounts_with_currency_codes_renders_in_narrow_cells() {
    // Main draws these in 6 and 8 columns; each amount is whole on its line.
    let figure = "USD100/USD200/USD300";
    for width in [6, 8] {
        let cells: Vec<Value> = (0..width).map(|_| json!([figure])).collect();
        let c = content(json!([{"type": "table", "header": [], "rows": [cells]}]));
        let rendered = render_pdf_report(&c, &[], &DocLimits::default())
            .unwrap_or_else(|e| panic!("{width} columns: {e:?}"));
        let lines = lines_of(&pdf_text(&rendered.bytes));
        for amount in ["USD100", "USD200", "USD300"] {
            assert!(
                lines
                    .iter()
                    .flat_map(|l| l.split('\n'))
                    .any(|l| key(l).contains(&key(amount))),
                "{width}: {amount}: {lines:?}"
            );
        }
    }
}

#[test]
fn a_row_of_date_ranges_renders_in_narrow_cells_with_each_date_whole() {
    // Main refuses these in 6 and 8 columns: the range had no break point a narrow cell could
    // use. It may now wrap at the dash, and each date stays on one line.
    let dates = ["1/2/2569", "31/12/2569"];
    let range = format!("{}\u{2013}{}", dates[0], dates[1]);
    for width in [4, 6, 8, 10] {
        let cells: Vec<Value> = (0..width).map(|_| json!([range])).collect();
        let c = content(json!([{"type": "table", "header": [], "rows": [cells]}]));
        let rendered = render_pdf_report(&c, &[], &DocLimits::default())
            .unwrap_or_else(|e| panic!("{width} columns: {e:?}"));
        let lines = lines_of(&pdf_text(&rendered.bytes));
        for date in dates {
            let whole: usize = lines
                .iter()
                .flat_map(|l| l.split('\n'))
                .map(|l| key(l).matches(&key(date)).count())
                .sum();
            assert_eq!(whole, width, "{width}: {date}: {lines:?}");
        }
    }
}

#[test]
fn a_row_of_thai_digit_date_ranges_renders_in_narrow_cells_with_each_date_whole() {
    // The Thai digits ended the run the break rule reads, so the range never reached it.
    let dates = [
        "\u{0E51}/\u{0E52}/\u{0E52}\u{0E55}\u{0E56}\u{0E59}",
        "\u{0E53}\u{0E51}/\u{0E51}\u{0E52}/\u{0E52}\u{0E55}\u{0E56}\u{0E59}",
    ];
    let range = format!("{}\u{2013}{}", dates[0], dates[1]);
    for width in [6, 8] {
        let cells: Vec<Value> = (0..width).map(|_| json!([range])).collect();
        let c = content(json!([{"type": "table", "header": [], "rows": [cells]}]));
        let rendered = render_pdf_report(&c, &[], &DocLimits::default())
            .unwrap_or_else(|e| panic!("{width} columns: {e:?}"));
        let lines = lines_of(&pdf_text(&rendered.bytes));
        for date in dates {
            let whole: usize = lines
                .iter()
                .flat_map(|l| l.split('\n'))
                .map(|l| key(l).matches(&key(date)).count())
                .sum();
            assert_eq!(whole, width, "{width}: {date}: {lines:?}");
        }
    }
}

/// A table whose header is `header` (bold) and whose body row starts with `pairs` pairs of a Thai
/// consonant and tone mark, which cross their rule on the first draw.
fn bold_header_beside_a_crossing_cell(header: Value, pairs: usize, body: [&str; 3]) {
    let a = "\u{0e01}\u{0e48}".repeat(pairs);
    let c = content(json!([{
        "type": "table",
        "header": header,
        "rows": [[[a], [body[0]], [body[1]], [body[2]]]],
    }]));
    let rendered = render_pdf_report(&c, &[], &DocLimits::default())
        .unwrap_or_else(|e| panic!("{header}: {e:?}"));
    let lines = lines_of(&pdf_text(&rendered.bytes));
    for date in ["1/2/2569", "31/12/2569"] {
        assert!(
            lines
                .iter()
                .flat_map(|l| l.split('\n'))
                .any(|l| key(l).contains(&key(date))),
            "{date}: {lines:?}"
        );
    }
}

#[test]
fn a_date_range_in_a_bold_header_beside_a_crossing_cell_renders() {
    // Main renders this: the range is one piece. Measured in the regular weight the pieces of the
    // bold header were narrower than drawn, and the retry crossed again.
    bold_header_beside_a_crossing_cell(
        json!([
            [""],
            [""],
            [""],
            [
                "WWWWWW alpha bravo charlie delta echo foxtrot golf hotel india 1/2/2569\u{2013}31/12/2569"
            ]
        ]),
        39,
        ["alpha bravo charlie", "", ""],
    );
}

#[test]
fn a_date_range_in_a_bold_header_with_a_wide_header_word_beside_it_renders() {
    bold_header_beside_a_crossing_cell(
        json!([
            [""],
            [""],
            ["1/2/2569\u{2013}31/12/2569"],
            ["WWWWWWWWWW alpha bravo charlie delta echo foxtrot golf hotel india"]
        ]),
        36,
        ["alpha bravo charlie", "", ""],
    );
}

/// Header figures in Thai digits, one for each shape the retry of a table must keep drawing:
/// percentages and amounts chained with a dash, amounts with commas, a baht sign or a unit.
const THAI_FIGURE_HEADERS: [&str; 7] = [
    "\u{0E51}\u{0E52}.\u{0E55}%\u{2013}\u{0E51}\u{0E55}.\u{0E50}%\u{2013}\u{0E51}\u{0E57}.\u{0E55}%",
    "\u{0E51}\u{0E52}.\u{0E55}%\u{2013}\u{0E51}\u{0E55}.\u{0E50}%",
    "\u{0E51}\u{0E50}\u{0E50},\u{0E50}\u{0E50}\u{0E50}\u{2013}\u{0E52}\u{0E50}\u{0E50},\u{0E50}\u{0E50}\u{0E50}\u{2013}\u{0E53}\u{0E50}\u{0E50},\u{0E50}\u{0E50}\u{0E50}",
    "\u{0E3F}\u{0E51},\u{0E52}\u{0E50}\u{0E50}\u{2013}\u{0E3F}\u{0E51},\u{0E55}\u{0E50}\u{0E50}\u{2013}\u{0E3F}\u{0E51},\u{0E58}\u{0E50}\u{0E50}",
    "\u{0E51},\u{0E52}\u{0E53}\u{0E54},\u{0E55}\u{0E56}\u{0E57}.\u{0E58}\u{0E59}",
    "\u{0E51},\u{0E52}\u{0E50}\u{0E50}\u{0E1A}\u{0E32}\u{0E17}\u{2013}\u{0E51},\u{0E55}\u{0E50}\u{0E50}\u{0E1A}\u{0E32}\u{0E17}",
    "\u{0E51}/\u{0E52}/\u{0E52}\u{0E55}\u{0E56}\u{0E59}\u{2013}\u{0E53}\u{0E51}/\u{0E51}\u{0E52}/\u{0E52}\u{0E55}\u{0E56}\u{0E59}",
];

/// A four-column table whose header holds `figure` (column `at`) beside a wide header word, over
/// a row whose first cell crosses its rule on the first draw.
fn thai_figure_header_beside_a_crossing_cell(
    figure: &str,
    at: usize,
    pairs: usize,
) -> Result<(), String> {
    let wide = "WWWWWWWWWW alpha bravo charlie delta echo foxtrot golf hotel india";
    let mut header = [json!([""]), json!([""]), json!([""]), json!([wide])];
    header[at] = json!([figure]);
    let c = content(json!([{
        "type": "table",
        "header": header,
        "rows": [[["\u{0e01}\u{0e48}".repeat(pairs)], ["alpha bravo charlie"], [""], [""]]],
    }]));
    let rendered =
        render_pdf_report(&c, &[], &DocLimits::default()).map_err(|e| format!("{e:?}"))?;
    assert!(all_pages_ok(&rendered.bytes), "{figure}");
    Ok(())
}

#[test]
fn a_bold_header_of_date_ranges_over_a_row_of_ranges_renders_in_six_columns() {
    // Main refuses this: the ranges have no break a narrow cell could use. The first draw breaks
    // them and is drawn as it is; the old widths a retry would use (and the bold header would
    // cross) are never tried for a table that did not cross.
    let range = "1/2/2569\u{2013}31/12/2569";
    let c = content(json!([{
        "type": "table",
        "header": [[range], [range], [range], [range], [range], [range]],
        "rows": [[["short"], ["1/1/2024\u{2013}31/12/2024"], ["1/1/2024\u{2013}31/12/2024"],
            ["1/1/2024\u{2013}31/12/2024"], ["1/1/2024\u{2013}31/12/2024"], ["1/1/2024\u{2013}31/12/2024"]]],
    }]));
    let rendered = render_pdf_report(&c, &[], &DocLimits::default()).unwrap();
    assert!(all_pages_ok(&rendered.bytes));
}

#[test]
fn a_thai_percentage_chain_in_a_header_beside_a_crossing_cell_renders() {
    // Main renders this: its retry gives the crossing column the width it measured. Joining the
    // Thai digits into a figure made the retry's piece widths differ, and it crossed again.
    thai_figure_header_beside_a_crossing_cell(THAI_FIGURE_HEADERS[0], 2, 36).unwrap();
}

#[test]
fn a_thai_figure_in_a_header_beside_a_crossing_cell_renders_wherever_main_does() {
    // (pairs in the crossing cell, header figure, header column): every one of these renders on
    // main, which is what this pins; main refuses the rest of the grid.
    const MAIN_RENDERS: [(usize, usize, usize); 47] = [
        (30, 0, 2),
        (30, 0, 1),
        (30, 1, 2),
        (30, 1, 1),
        (30, 2, 2),
        (30, 2, 1),
        (30, 3, 2),
        (30, 3, 1),
        (30, 4, 2),
        (30, 4, 1),
        (30, 5, 2),
        (30, 5, 1),
        (30, 6, 2),
        (30, 6, 1),
        (36, 0, 2),
        (36, 0, 1),
        (36, 1, 2),
        (36, 1, 1),
        (36, 2, 1),
        (36, 3, 2),
        (36, 3, 1),
        (36, 4, 2),
        (36, 4, 1),
        (36, 5, 2),
        (36, 5, 1),
        (36, 6, 2),
        (36, 6, 1),
        (40, 0, 2),
        (40, 0, 1),
        (40, 1, 2),
        (40, 1, 1),
        (40, 2, 1),
        (40, 3, 1),
        (40, 4, 2),
        (40, 4, 1),
        (40, 5, 2),
        (40, 5, 1),
        (40, 6, 1),
        (44, 0, 1),
        (44, 1, 2),
        (44, 1, 1),
        (44, 3, 1),
        (44, 4, 2),
        (44, 4, 1),
        (44, 5, 2),
        (44, 5, 1),
        (44, 6, 1),
    ];
    let mut refused = Vec::new();
    for (pairs, figure, at) in MAIN_RENDERS {
        if let Err(e) =
            thai_figure_header_beside_a_crossing_cell(THAI_FIGURE_HEADERS[figure], at, pairs)
        {
            refused.push(format!("{pairs} {figure} {at}: {e}"));
        }
    }
    assert_eq!(refused, Vec::<String>::new());
}

#[test]
fn a_footnote_name_of_a_leading_vowel_and_consonant_repeated_renders() {
    let id = CitationId::new();
    let thai_claim = claim("ค่าน้ำ 12.5 บาท", "number", &[id]);
    let digits: String = "๑".repeat(300);
    for display in ["เก".repeat(300), digits] {
        let c = content(json!([para(vec![json!("ผู้ใหญ่ "), thai_claim.clone()])]));
        let rendered = render_pdf_report(&c, &[row(id, &display)], &DocLimits::default())
            .unwrap_or_else(|e| panic!("{display}: {e:?}"));
        assert!(all_pages_ok(&rendered.bytes), "{display}");
        assert!(widest_line(&pdf_text(&rendered.bytes)) <= RIGHT_MARGIN + 1.0);
    }
}

#[test]
fn a_thai_digit_year_in_a_long_footnote_name_is_never_split() {
    let id = CitationId::new();
    let thai_claim = claim("ค่าน้ำ 12.5 บาท", "number", &[id]);
    let year = "๒๕๖๗";
    let names = (74..=80)
        .flat_map(|k| {
            [
                format!("{}{year}", "ก".repeat(k)),
                format!("{}เก{year}", "ก".repeat(k)),
            ]
        })
        .chain([format!("รายงานสรุปผลการดำเนินงานประจำปีงบประมาณ{year}")]);
    for display in names {
        let c = content(json!([para(vec![json!("ผู้ใหญ่ "), thai_claim.clone()])]));
        let rendered = render_pdf_report(&c, &[row(id, &display)], &DocLimits::default())
            .unwrap_or_else(|e| panic!("{display}: {e:?}"));
        let lines: Vec<String> = lines_of(&pdf_text(&rendered.bytes))
            .iter()
            .flat_map(|b| {
                b.split('\n')
                    .map(|l| l.replace('\u{200B}', ""))
                    .collect::<Vec<_>>()
            })
            .collect();
        assert!(
            lines.iter().any(|l| l.contains(year)),
            "{display}: {lines:?}"
        );
    }
}

/// Date ranges written with Thai month names, each as its two dates.
const THAI_MONTH_RANGES: [(&str, &str); 4] = [
    ("1 ม.ค. 2569", "31 ธ.ค. 2569"),
    ("5 ก.พ. 2568", "28 มี.ค. 2569"),
    ("1 ม.ค. 69", "31 ธ.ค. 69"),
    ("15 เม.ย. 2569", "9 พ.ค. 2569"),
];

/// A row of `width` cells of each of `THAI_MONTH_RANGES` (the dates written with `space` between
/// the day, the month and the year) renders, and every date of it is on one line.
fn thai_month_ranges_render_with_each_date_whole(space: &str, widths: [usize; 2]) {
    for (from, to) in THAI_MONTH_RANGES {
        let (from, to) = (from.replace(' ', space), to.replace(' ', space));
        let range = format!("{from}\u{2013}{to}");
        for width in widths {
            let cells: Vec<Value> = (0..width).map(|_| json!([range])).collect();
            let c = content(json!([{"type": "table", "header": [], "rows": [cells]}]));
            let rendered = render_pdf_report(&c, &[], &DocLimits::default())
                .unwrap_or_else(|e| panic!("{range} in {width} columns: {e:?}"));
            let lines = lines_of(&pdf_text(&rendered.bytes));
            for date in [&from, &to] {
                let whole: usize = lines
                    .iter()
                    .flat_map(|l| l.split('\n'))
                    .map(|l| key(l).matches(&key(date)).count())
                    .sum();
                assert_eq!(whole, width, "{width}: {date}: {lines:?}");
            }
        }
    }
}

#[test]
fn a_row_of_thai_month_date_ranges_renders_in_narrow_cells_with_each_date_whole() {
    // Main draws these with the dates cut at their spaces (`1 ม.ค.` over `2569–31` over `ธ.ค. 2569`):
    // the spaces and the Thai letters end the run the date-range break reads.
    thai_month_ranges_render_with_each_date_whole(" ", [6, 8]);
}

#[test]
fn a_row_of_thai_month_date_ranges_written_without_spaces_renders_in_narrow_cells() {
    // Main refuses these in 6 and 8 columns: the letters of the month are not in the width its
    // figures reserve, so the cell crosses its rule.
    thai_month_ranges_render_with_each_date_whole("", [6, 8]);
}

#[test]
fn an_uneven_table_beside_a_range_is_laid_out_as_before() {
    // Main draws the Approval column on two lines in every row (15 text lines in all); a computed
    // width for it drew four lines per cell.
    let approval = "Regional planning committee review pending";
    let c = content(
        json!([{"type": "table", "header": [["Period"], ["Approval"], ["Status and notes"]], "rows": [
            [["1 ม.ค. 2569\u{2013}31 ธ.ค. 2569"], [approval], ["The local planning committee reviewed comments from residents and approved a revised construction schedule for the community center"]],
            [["1234567890123456"], [approval], ["Approved"]],
            [["Current"], [approval], ["Pending"]],
        ]}]),
    );
    let rendered = render_pdf_report(&c, &[], &DocLimits::default()).unwrap();
    let lines = lines_of(&pdf_text(&rendered.bytes));
    let text_lines = lines.iter().flat_map(|l| l.split('\n')).count();
    assert!(text_lines <= 15, "{text_lines}: {lines:?}");
    // The split below is main's (cde1220), read from a run on main: the Approval text of each
    // of the three rows is cut after `committee`.
    let split = lines
        .join("\n")
        .matches("Regional planning committee\nreview pending")
        .count();
    assert_eq!(split, 3, "{lines:?}");
}

#[test]
fn a_spaced_range_in_a_bracketed_file_name_is_laid_out_as_before() {
    // The brackets and the spaces inside them do not hide the path before and the extension after:
    // main draws the name with no tie, with plain spaces.
    let words = "alpha bravo charlie delta echo foxtrot";
    let c = content(json!([{"type": "table", "header": [], "rows": [[
        ["docs/(รอบ 1 ม.ค. 2569\u{2013}31 ธ.ค. 2569 ฉบับร่าง).pdf"], [words], [words],
    ]]}]));
    let rendered = render_pdf_report(&c, &[], &DocLimits::default()).unwrap();
    let text = lines_of(&pdf_text(&rendered.bytes)).join("\n");
    assert!(!text.contains('\u{a0}'), "{text:?}");
}

#[test]
fn a_chain_of_month_dates_is_drawn_once_per_source_date() {
    // Main draws three months; a tied draw read each side of the chain as a range and drew the
    // whole span twice, gluing the last year to the repeated first day (`691`).
    let prose = "alpha bravo charlie delta echo foxtrot";
    let c = content(json!([{"type": "table", "header": [], "rows": [[
        ["1 ม.ค. 69\u{2013}2 ม.ค. 69\u{2013}3 ม.ค. 69"], [prose], [prose]
    ]]}]));
    let rendered = render_pdf_report(&c, &[], &DocLimits::default()).unwrap();
    let text = key(&lines_of(&pdf_text(&rendered.bytes)).join(" "));
    assert_eq!(text.matches(&key("ม.ค.")).count(), 3, "{text}");
    assert!(!text.contains("691"), "{text}");
}

#[test]
fn a_report_the_output_limit_allows_on_its_old_layout_is_not_refused_for_its_tied_one() {
    // Drawn old this table exports 13,369 bytes, drawn with its month ranges tied 13,370: a limit
    // between the two admits the report as it was before.
    let c = content(json!([{"type": "table", "header": [], "rows": [
        [["ช่วง ๗ ก.ย. ๒๕๗๐—๙ เม.ย. ๒๕๗๐ รวม"], ["ช่วง ๙ ต.ค. ๒๕๖๙—๒๕ พ.ค. ๒๕๗๐ รวม"], ["ช่วง ๒๒ ก.พ. ๒๕๗๐—๙ ต.ค. ๒๕๗๐ รวม"]],
        [["ช่วง ๒๒ ม.ค. ๒๕๗๐—๒๓ ก.ค. ๒๕๗๐ รวม"], ["ช่วง ๗ มี.ค. ๒๕๖๙—๑๖ พ.ย. ๒๕๖๘ รวม"], ["ช่วง ๑๔ พ.ย. ๒๕๗๐—๑๘ ก.ย. ๒๕๗๐ รวม"]]
    ]}]));
    let limits = DocLimits {
        max_input_bytes: 13_369,
        ..DocLimits::default()
    };
    let rendered = render_pdf_report(&c, &[], &limits).unwrap_or_else(|e| panic!("{e:?}"));
    assert!(rendered.bytes.len() <= 13_369, "{}", rendered.bytes.len());
}

#[test]
fn a_date_range_after_a_host_and_a_slash_is_laid_out_as_the_host_was_before() {
    // Main draws `example.com/1 ม.ค. 2569–31 ธ.ค. 2569` as `example`, `.com/1`, ...; the host is no
    // date of a table, and its break is cut in more places when the range is tied.
    let text = "example.com/1 ม.ค. 2569\u{2013}31 ธ.ค. 2569";
    for width in [6, 8] {
        let cells: Vec<Value> = (0..width).map(|_| json!([text])).collect();
        let c = content(json!([{"type": "table", "header": [], "rows": [cells]}]));
        let rendered = render_pdf_report(&c, &[], &DocLimits::default()).unwrap();
        let lines = lines_of(&pdf_text(&rendered.bytes));
        let whole: usize = lines
            .iter()
            .flat_map(|l| l.split('\n'))
            .filter(|l| key(l).contains(&key("example")))
            .count();
        assert_eq!(whole, width, "{width}: {lines:?}");
    }
}

#[test]
fn a_word_column_beside_tied_dates_keeps_its_thai_words_whole() {
    // The columns of the words are `auto` beside the fixed width of the dates: Typst may shrink them
    // to a syllable (`ราย` over `ได้`) where main keeps the words whole.
    let date = "27พ.ค.2570 \u{2013} 10พ.ค.2569";
    let row = [
        date,
        "ดำเนินการ รายได้",
        date,
        "โครงการ ผู้รับเหมา",
        date,
        "ค่าใช้จ่าย ระยะเวลา",
    ];
    let cells: Vec<Vec<Value>> = (0..3)
        .map(|_| row.iter().map(|text| json!([text])).collect())
        .collect();
    let c = content(json!([{"type": "table", "header": [], "rows": cells}]));
    let rendered = render_pdf_report(&c, &[], &DocLimits::default()).unwrap();
    let lines = lines_of(&pdf_text(&rendered.bytes));
    for word in ["รายได้", "ผู้รับเหมา", "ระยะเวลา"]
    {
        let whole: usize = lines
            .iter()
            .flat_map(|l| l.split('\n'))
            .filter(|l| key(l).contains(&key(word)))
            .count();
        assert_eq!(whole, 3, "{word}: {lines:?}");
    }
}

#[test]
fn a_quoted_month_date_range_is_tied_with_its_quotes() {
    // The quotes touch the range, so they are part of its two pieces: a piece measured without them
    // is too narrow for its line, and the report is laid out worse than main draws it (`“1` over
    // `ม.ค.`).
    let text = "\u{201C}1 ม.ค. 2569\u{2013}31 ธ.ค. 2569\u{201D}";
    let cells: Vec<Value> = (0..6).map(|_| json!([text])).collect();
    let c = content(json!([{"type": "table", "header": [], "rows": [cells]}]));
    let rendered = render_pdf_report(&c, &[], &DocLimits::default()).unwrap();
    let lines = lines_of(&pdf_text(&rendered.bytes));
    let together: usize = lines
        .iter()
        .flat_map(|l| l.split('\n'))
        .filter(|l| key(l).contains(&key("\u{201C}1 ม.ค.")))
        .count();
    assert_eq!(together, 6, "{lines:?}");
}

#[test]
fn url_columns_beside_a_range_are_laid_out_in_no_more_lines_than_before() {
    // Main leaves the URL columns `auto` and draws this row in 9 text lines; a share of the width
    // computed for them drew 13.
    let c = content(json!([{"type": "table", "header": [], "rows": [[
        ["ok"],
        ["สรุปผลการประเมิน"],
        ["งบประมาณ"],
        ["https://example.com/20กุมภาพันธ์2569~7พฤษภาคม2569,"],
        ["https://example.com/12 มกราคม 2569\u{2013}23 กันยายน 69/x"],
        ["\"25 ธ.ค. 2569\u{2013}13 ก.ค. 69,"],
    ]]}]));
    let rendered = render_pdf_report(&c, &[], &DocLimits::default()).unwrap();
    let lines = lines_of(&pdf_text(&rendered.bytes));
    let text_lines = lines.iter().flat_map(|l| l.split('\n')).count();
    assert!(text_lines <= 9, "{text_lines}: {lines:?}");
}

#[test]
fn a_spaced_dash_never_starts_a_line_in_narrow_cells() {
    // The space before the dash may break a line (UAX #14 allows a break between a space and a
    // dash), which leaves the dash first on its line: it is tied to its date, with either dash.
    for dash in ['\u{2013}', '\u{2014}'] {
        for width in [6, 8] {
            let range = format!("1 ม.ค. 2569 {dash} 31 ธ.ค. 2569");
            let cells: Vec<Value> = (0..width).map(|_| json!([range])).collect();
            let c = content(json!([{"type": "table", "header": [], "rows": [cells]}]));
            let rendered = render_pdf_report(&c, &[], &DocLimits::default()).unwrap();
            let lines = lines_of(&pdf_text(&rendered.bytes));
            assert!(
                !lines
                    .iter()
                    .flat_map(|l| l.split('\n'))
                    .any(|l| l.trim_start().starts_with(dash)),
                "{width}: {lines:?}"
            );
            for date in ["1 ม.ค. 2569", "31 ธ.ค. 2569"] {
                let whole: usize = lines
                    .iter()
                    .flat_map(|l| l.split('\n'))
                    .map(|l| key(l).matches(&key(date)).count())
                    .sum();
                assert_eq!(whole, width, "{width}: {date}: {lines:?}");
            }
        }
    }
}

#[test]
fn a_nested_bracketed_file_name_and_nested_prose_are_tied_as_they_should() {
    // The filename holds the range inside two bracket pairs: drawn as before, plain spaces. The
    // prose with the same nesting and no filename around it is tied.
    let words = "alpha bravo charlie delta echo foxtrot";
    let c = content(json!([{"type": "table", "header": [], "rows": [[
        ["docs/(รอบ [1 ม.ค. 2569\u{2013}31 ธ.ค. 2569] ฉบับร่าง).pdf"], [words], [words],
    ]]}]));
    let rendered = render_pdf_report(&c, &[], &DocLimits::default()).unwrap();
    let text = lines_of(&pdf_text(&rendered.bytes)).join("\n");
    assert!(!text.contains('\u{a0}'), "{text:?}");
    let cells: Vec<Value> = (0..6)
        .map(|_| json!(["(รอบ [1 ม.ค. 2569\u{2013}31 ธ.ค. 2569] ฉบับร่าง)"]))
        .collect();
    let c = content(json!([{"type": "table", "header": [], "rows": [cells]}]));
    let rendered = render_pdf_report(&c, &[], &DocLimits::default()).unwrap();
    let lines = lines_of(&pdf_text(&rendered.bytes));
    let whole: usize = lines
        .iter()
        .flat_map(|l| l.split('\n'))
        .map(|l| key(l).matches(&key("1 ม.ค. 2569")).count())
        .sum();
    assert_eq!(whole, 6, "{lines:?}");
}

#[test]
fn a_quoted_unspaced_month_range_keeps_both_quoted_dates_whole() {
    // The quotes are part of the pieces the tie measures: a date column measured without them
    // is too narrow, and the row crosses its rule (`overflow`).
    let text = "\u{201C}1ม.ค.2569\u{2013}31ธ.ค.2569\u{201D}";
    for width in [6, 8] {
        let cells: Vec<Value> = (0..width).map(|_| json!([text])).collect();
        let c = content(json!([{"type": "table", "header": [], "rows": [cells]}]));
        let rendered = render_pdf_report(&c, &[], &DocLimits::default())
            .unwrap_or_else(|e| panic!("{width} columns: {e:?}"));
        let lines = lines_of(&pdf_text(&rendered.bytes));
        for date in ["\u{201C}1ม.ค.2569", "31ธ.ค.2569\u{201D}"] {
            let whole: usize = lines
                .iter()
                .flat_map(|l| l.split('\n'))
                .map(|l| key(l).matches(&key(date)).count())
                .sum();
            assert_eq!(whole, width, "{width}: {date}: {lines:?}");
        }
    }
}

// ---- Tables in which every cell is cited ----

const CITED_ABBR: [&str; 12] = [
    "ม.ค.",
    "ก.พ.",
    "มี.ค.",
    "เม.ย.",
    "พ.ค.",
    "มิ.ย.",
    "ก.ค.",
    "ส.ค.",
    "ก.ย.",
    "ต.ค.",
    "พ.ย.",
    "ธ.ค.",
];
const SHORT_NAME: &str = "Source document";
const THAI_60: &str = "รายงานผลการดำเนินงานประจำปีของบริษัทเพิ่มขึ้นจากปีก่อนอย่างมีนัยสำคัญ.pdf";
const THAI_150: &str = "รายงานผลการดำเนินงานประจำปีของบริษัทเพิ่มขึ้นจากปีก่อนอย่างมีนัยสำคัญตามที่เสนอ รายงานผลการดำเนินงานประจำปีของบริษัทเพิ่มขึ้นจากปีก่อนอย่างมีนัยสำคัญตามที่เสนอ.pdf";

/// A table block of `rows` x `cols` cells, each a cited date range with its own citation (a row
/// of `sources`) named `display`.
fn every_cell_cited(
    rows: usize,
    cols: usize,
    spaced: bool,
    display: &str,
    sources: &mut Vec<CitationRow>,
) -> Value {
    let s = if spaced { " " } else { "" };
    let mut body = Vec::new();
    for r in 0..rows {
        let mut cells = Vec::new();
        for c in 0..cols {
            let id = CitationId::new();
            sources.push(row(id, display));
            let text = format!(
                "{}{s}{}{s}2569–{}{s}{}{s}2569",
                1 + (r + c) % 28,
                CITED_ABBR[(r + c) % 12],
                1 + (r * 3 + c) % 28,
                CITED_ABBR[(r + 2 * c) % 12]
            );
            cells.push(json!([claim(&text, "date", &[id])]));
        }
        body.push(Value::Array(cells));
    }
    json!({"type": "table", "header": [], "rows": body})
}

/// Every one of `shapes` (rows, columns, spaced, footnote name) renders with each claim read
/// back on a page whose text layer is `Ok`.
fn assert_cited_tables_render(shapes: &[(usize, usize, bool, &str)]) {
    let mut failed = Vec::new();
    for &(rows, cols, spaced, display) in shapes {
        let mut sources = Vec::new();
        let table = every_cell_cited(rows, cols, spaced, display, &mut sources);
        let c = content(json!([table]));
        let name = format!(
            "{rows}x{cols} spaced={spaced} name={}",
            display.chars().count()
        );
        match render_pdf_report(&c, &sources, &DocLimits::default()) {
            Ok(rendered) => {
                if rendered.claims.len() != rows * cols || !all_pages_ok(&rendered.bytes) {
                    failed.push(format!("{name}: rendered but not whole"));
                }
            }
            Err(e) => failed.push(format!("{name}: {e:?}")),
        }
    }
    assert!(failed.is_empty(), "{failed:#?}");
}

/// The two causes of #291, in the smallest tables that show them: a footnoted row split by a
/// page that the PDF writer cannot tag (`Internal`), and one whose claim is cut between two text
/// blocks (`claim_unreadable`).
#[test]
fn a_cited_row_split_by_a_page_renders_and_reads_back() {
    assert_cited_tables_render(&[(24, 4, false, SHORT_NAME), (12, 5, true, SHORT_NAME)]);
}

/// The full matrix of the issue: seven shapes main refuses as `Internal`, seven as
/// `claim_unreadable` (the issue's 8 columns, 90 rows among them).
#[test]
#[ignore = "full #291 matrix, about 7 min in debug: cargo test -p katwork --test typst_report -- --ignored the_cited_table_shapes_of_issue_291_render_and_read_back"]
fn the_cited_table_shapes_of_issue_291_render_and_read_back() {
    assert_cited_tables_render(&[
        (40, 4, false, SHORT_NAME),
        (90, 4, false, SHORT_NAME),
        (40, 4, false, THAI_60),
        (90, 4, false, THAI_60),
        (40, 4, false, THAI_150),
        (90, 4, false, THAI_150),
        (40, 4, true, THAI_150),
        (40, 5, true, SHORT_NAME),
        (40, 6, true, SHORT_NAME),
        (40, 7, true, SHORT_NAME),
        (90, 5, true, SHORT_NAME),
        (90, 8, true, SHORT_NAME),
        (40, 5, true, THAI_60),
        (40, 6, true, THAI_60),
    ]);
}

/// A row of 2 cells, each a cited date range with a citation of its own.
fn cited_pair(sources: &mut Vec<CitationRow>) -> Value {
    let (a, b) = (CitationId::new(), CitationId::new());
    sources.push(row(a, SHORT_NAME));
    sources.push(row(b, SHORT_NAME));
    json!([
        [claim("1 ม.ค. 2569–2 ก.พ. 2569", "date", &[a])],
        [claim("1 ม.ค. 2569–2 ก.พ. 2569", "date", &[b])]
    ])
}

/// A table of 2 columns: `before` cited rows, one row whose first cell is `words` uncited
/// words and whose second is cited, then `before` cited rows again.
fn cited_rows_around_a_long_cell(
    before: usize,
    words: usize,
    sources: &mut Vec<CitationRow>,
) -> Value {
    let mut rows: Vec<Value> = (0..before).map(|_| cited_pair(sources)).collect();
    let id = CitationId::new();
    sources.push(row(id, SHORT_NAME));
    rows.push(json!([
        ["alpha ".repeat(words)],
        [claim("1 ม.ค. 2569–2 ก.พ. 2569", "date", &[id])]
    ]));
    rows.extend((0..before).map(|_| cited_pair(sources)));
    json!({"type": "table", "header": [], "rows": rows})
}

/// A retry that fails ends as the first attempt's error, whatever error the retry itself ends
/// with.
#[test]
fn a_retry_that_typst_pdf_cannot_export_returns_the_first_error() {
    // The first table needs the retry (`Internal`); the retry reads back every claim of it but
    // not the paragraph's, which is `claim_unreadable` on its own: main's `Internal` is returned.
    let mut sources = Vec::new();
    let table = every_cell_cited(24, 4, false, SHORT_NAME, &mut sources);
    let id = CitationId::new();
    sources.push(row(id, SHORT_NAME));
    let unreadable =
        "\u{0E01}\u{0E49}\u{0E32}\u{0E01}\u{0E35}\u{0E49}\u{0E35}\u{0E01}\u{0E39}\u{0E49}";
    let c = content(json!([
        table,
        para(vec![claim(unreadable, "number", &[id])])
    ]));
    assert_eq!(
        render_pdf_report(&c, &sources, &DocLimits::default()).map(|_| ()),
        Err(DocError::Internal)
    );
    // The long cell holds a cited claim: main's first attempt ends as `claim_unreadable`. Kept
    // whole with the rows after it, the claims still do not read back: the limit that remains,
    // tracked in #297.
    let mut sources = Vec::new();
    let id = CitationId::new();
    sources.push(row(id, SHORT_NAME));
    let id2 = CitationId::new();
    sources.push(row(id2, SHORT_NAME));
    let words = [
        "budget",
        "Revenue",
        "alpha",
        "Cost",
        "รายได้",
        "period",
        "โครงการ",
        "ค่าใช้จ่าย",
    ];
    let tall: String = words
        .iter()
        .cycle()
        .take(100)
        .map(|w| format!("{w} "))
        .collect();
    let mut rows = vec![json!([
        [tall, claim("42", "number", &[id])],
        [claim("4ก.พ.2569–2ก.พ.2569", "date", &[id2])]
    ])];
    rows.extend((0..5).map(|_| cited_pair(&mut sources)));
    let c = content(json!([{"type": "table", "header": [], "rows": rows}]));
    assert_eq!(
        render_pdf_report(&c, &sources, &DocLimits::default()).map(|_| ()),
        Err(DocError::Malformed("claim_unreadable"))
    );
}

/// Two cited tables, only the first with a row the writer cannot tag: the retry keeps that row
/// whole and draws the second as main does. The second has cited rows around a tall plain cell
/// that a page splits and the writer tags: kept whole (with every other cited row), typst-pdf
/// fails on it, so a retry that kept more than the row it needs would not render.
#[test]
fn the_retry_keeps_only_the_split_row_whole_and_draws_a_later_cited_table_as_main_does() {
    let mut sources = Vec::new();
    let first = every_cell_cited(24, 4, false, SHORT_NAME, &mut sources);
    let second = cited_rows_around_a_long_cell(5, 100, &mut sources);
    let c = content(json!([first, second]));
    let rendered = render_pdf_report(&c, &sources, &DocLimits::default())
        .expect("only the row the writer cannot tag is kept whole");
    assert_eq!(rendered.claims.len(), 24 * 4 + 2 * 5 * 2 + 1);
    assert!(all_pages_ok(&rendered.bytes));
}

/// Only the rows with a cited cell are kept whole by the retry: a plain table after a cited one
/// that needs it still breaks its tall row across pages, as it does alone.
#[test]
fn the_retry_keeps_only_cited_rows_whole() {
    let mut sources = Vec::new();
    let first = every_cell_cited(12, 5, true, SHORT_NAME, &mut sources);
    let plain = json!({"type": "table", "header": [], "rows": [[["word ".repeat(2500)], ["x"]]]});
    let c = content(json!([first, plain]));
    let rendered = render_pdf_report(&c, &sources, &DocLimits::default())
        .expect("the tall plain row is not kept whole");
    assert!(all_pages_ok(&rendered.bytes));
}

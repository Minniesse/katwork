//! KatBench's schema files and serde types agree: every sample validates, round-trips and fails
//! in the ways the schemas promise. No database, no Docker.
use std::{collections::BTreeMap, fs, path::PathBuf, process::Command, sync::LazyLock};

use jsonschema::{Registry, Resource, Validator};
use katbench::schema::*;
use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Value, json};

const COMMON_ID: &str = "urn:katbench:schema:common:v1";

fn schema_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../bench/katbench/schema")
}

fn load(name: &str) -> Value {
    let path = schema_dir().join(format!("{name}.schema.json"));
    let text = fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

struct Validators {
    world: Validator,
    gold: Validator,
    pages: Validator,
}

static VALIDATORS: LazyLock<Validators> = LazyLock::new(|| {
    let registry = Registry::new()
        .add(COMMON_ID, Resource::from_contents(load("common")))
        .unwrap()
        .prepare()
        .unwrap();
    let build = |name: &str| {
        jsonschema::options()
            .with_registry(&registry)
            .build(&load(name))
            .unwrap_or_else(|e| panic!("{name}: {e}"))
    };
    Validators {
        world: build("world"),
        gold: build("gold"),
        pages: build("pages"),
    }
});

fn validator(name: &str) -> &'static Validator {
    match name {
        "world" => &VALIDATORS.world,
        "gold" => &VALIDATORS.gold,
        "pages" => &VALIDATORS.pages,
        other => panic!("no schema {other}"),
    }
}

fn valid(name: &str, doc: &Value) -> bool {
    validator(name).is_valid(doc)
}

fn to_json<T: Serialize>(value: &T) -> Value {
    serde_json::to_value(value).unwrap()
}

/// Serde and the schema agree the document is good, and it round-trips unchanged.
fn assert_round_trips<T: Serialize + DeserializeOwned + PartialEq + std::fmt::Debug>(
    name: &str,
    sample: &T,
) {
    let doc = to_json(sample);
    let errors: Vec<String> = validator(name)
        .iter_errors(&doc)
        .map(|e| e.to_string())
        .collect();
    assert!(errors.is_empty(), "{name} sample invalid: {errors:?}");
    let back: T = serde_json::from_value(doc.clone()).unwrap();
    assert_eq!(&back, sample);
    assert_eq!(to_json(&back), doc);
}

fn set(doc: &Value, pointer: &str, value: Value) -> Value {
    let mut out = doc.clone();
    match out.pointer_mut(pointer) {
        Some(slot) => *slot = value,
        None => {
            // A key the sample leaves absent: insert it into its parent object.
            let (parent, key) = pointer.rsplit_once('/').unwrap();
            out.pointer_mut(parent)
                .unwrap_or_else(|| panic!("no {parent}"))
                .as_object_mut()
                .unwrap()
                .insert(key.to_owned(), value);
        }
    }
    out
}

fn remove(doc: &Value, pointer: &str) -> Value {
    let (parent, key) = pointer.rsplit_once('/').unwrap();
    let mut out = doc.clone();
    out.pointer_mut(parent)
        .unwrap_or_else(|| panic!("no {parent}"))
        .as_object_mut()
        .unwrap()
        .remove(key)
        .unwrap_or_else(|| panic!("no {pointer}"));
    out
}

fn with_unknown(doc: &Value, pointer: &str) -> Value {
    let mut out = doc.clone();
    out.pointer_mut(pointer)
        .unwrap_or_else(|| panic!("no {pointer}"))
        .as_object_mut()
        .unwrap()
        .insert("zz_unknown".into(), json!(1));
    out
}

fn hex(c: char) -> String {
    c.to_string().repeat(64)
}

// ----- samples -----

fn world_sample() -> World {
    World {
        schema: "katbench.world/v1".into(),
        id: "minutes-m1".into(),
        seed: 42,
        generator: Generator {
            version: "0.1.0".into(),
            git_revision: "0123abc".into(),
        },
        org: "Example Co".into(),
        facts: vec![
            Fact {
                id: "f1".into(),
                kind: FactKind::Number,
                value: "1250.75".into(),
                unit: Some("THB".into()),
                scale: Some(6),
                period: Some(Period {
                    r#type: PeriodType::Fiscal,
                    label: 2568,
                    era: Era::Be,
                }),
                entity: Some("Example Co".into()),
                surfaces: vec!["1,250.75".into(), "๑,๒๕๐.๗๕".into()],
            },
            Fact {
                id: "f2".into(),
                kind: FactKind::Date,
                value: "2025-03-31".into(),
                unit: None,
                scale: None,
                period: None,
                entity: None,
                surfaces: vec!["31 มีนาคม 2568".into()],
            },
        ],
        traps: vec![Trap {
            id: "t1".into(),
            kind: TrapKind::UnitDrift,
            facts: vec!["f1".into()],
            files: vec!["files/minutes.pdf".into()],
            step: "render".into(),
            cause: "The second file prints the figure in thousands.".into(),
        }],
        files: vec![WorldFile {
            path: "files/minutes.pdf".into(),
            media_type: "pdf".into(),
            sha256: hex('a'),
        }],
    }
}

fn pdf_locator() -> GoldLocator {
    GoldLocator::PdfPage { page: 2 }
}

fn gold_sample() -> Gold {
    let span = |file: &str, locator| GoldSpan {
        file: file.into(),
        locator,
        quote: "รายได้ 1,250.75 ล้านบาท".into(),
    };
    Gold {
        schema: "katbench.gold/v1".into(),
        world: "minutes-m1".into(),
        world_sha256: hex('b'),
        placements: vec![Placement {
            fact_id: "f1".into(),
            file: "files/minutes.pdf".into(),
            surface: "1,250.75".into(),
            locator: pdf_locator(),
            quote: "Revenue 1,250.75".into(),
            located_by: "pdfplumber 0.11.4".into(),
        }],
        claims: vec![
            GoldClaim {
                id: "c1".into(),
                lang: Lang::Th,
                text: "รายได้ 1,250.75 ล้านบาท".into(),
                kind: "number".into(),
                label: GoldLabel::Contradicted,
                error_type: Some(ErrorType::CompoundSecondary),
                constraints: vec![
                    Constraint {
                        name: "value".into(),
                        ok: true,
                    },
                    Constraint {
                        name: "period".into(),
                        ok: false,
                    },
                ],
                gold_spans: vec![
                    span(
                        "files/minutes.docx",
                        GoldLocator::DocxParagraph {
                            part: "word/document.xml".into(),
                            ordinal: 3,
                        },
                    ),
                    span(
                        "files/budget.xlsx",
                        GoldLocator::XlsxCell {
                            sheet_id: 1,
                            row: 7,
                            col: 2,
                        },
                    ),
                ],
                conflicting_evidence: true,
                origin: "synthetic".into(),
                derive: Some(GoldDerive {
                    op: GoldDeriveOp::PercentChange,
                    args: vec![0, 1],
                }),
            },
            GoldClaim {
                id: "c2".into(),
                lang: Lang::En,
                text: "The meeting was held.".into(),
                kind: "fact".into(),
                label: GoldLabel::Supported,
                error_type: None,
                constraints: vec![],
                gold_spans: vec![],
                conflicting_evidence: false,
                origin: "synthetic".into(),
                derive: None,
            },
        ],
        expected: Some(Expected {
            figures: vec![ExpectedFigure {
                fact_id: "f1".into(),
                claim: "รายได้ 1,250.75 ล้านบาท".into(),
                file: "files/minutes.pdf".into(),
                locator: GoldLocator::XlsxCell {
                    sheet_id: 1,
                    row: 7,
                    col: 2,
                },
            }],
            action_items: vec![ExpectedAction {
                owner: "Somchai".into(),
                task: "Send the report".into(),
                due: "2025-04-15".into(),
                span: span(
                    "files/minutes.txt",
                    GoldLocator::TextParagraph { ordinal: 4 },
                ),
            }],
            decisions: vec![ExpectedDecision {
                quote: "The board approved the budget.".into(),
                span: span(
                    "files/minutes.txt",
                    GoldLocator::TextParagraph { ordinal: 5 },
                ),
            }],
            traps: vec![
                ExpectedTrap {
                    trap_id: "t1".into(),
                    kind: TrapKind::UnitDrift,
                    claim: Some("Revenue was 1,250.75 million baht.".into()),
                    code: Some("unit_mismatch".into()),
                },
                ExpectedTrap {
                    trap_id: "t2".into(),
                    kind: TrapKind::MissingEvidence,
                    claim: None,
                    code: None,
                },
            ],
        }),
    }
}

fn truth() -> PageTruth {
    PageTruth {
        text: "ใบแจ้งหนี้ 1,250.75".into(),
        lines: vec![TruthLine {
            xywh: [10, 20, 300, 40],
            text: "ใบแจ้งหนี้ 1,250.75".into(),
        }],
        tables: vec!["<table><tr><td>1</td></tr></table>".into()],
        names: vec!["สมชาย ใจดี".into()],
    }
}

fn synthetic_truth() -> PageRecord {
    PageRecord {
        page_id: "p-001".into(),
        origin: Origin::Synthetic,
        source_url: None,
        licence: "CC-BY-4.0".into(),
        retrieved_at: None,
        sha256: Some(hex('c')),
        category: "invoice".into(),
        seed: Some(7),
        pending: false,
        degradation: Some(Degradation {
            ops: vec!["blur".into(), "jpeg".into()],
            seed: 9,
        }),
        dpi: 150,
        truth: Some(truth()),
        truth_ref: None,
        annotators: vec![],
        split: "headline".into(),
    }
}

fn synthetic_ref() -> PageRecord {
    PageRecord {
        truth: None,
        truth_ref: Some("truth/p-002.json".into()),
        page_id: "p-002".into(),
        ..synthetic_truth()
    }
}

fn pending_synthetic() -> PageRecord {
    PageRecord {
        page_id: "p-004".into(),
        sha256: None,
        pending: true,
        degradation: None,
        ..synthetic_truth()
    }
}

fn real_done() -> PageRecord {
    PageRecord {
        page_id: "p-003".into(),
        origin: Origin::Real,
        source_url: Some("https://example.com/doc.pdf".into()),
        licence: "CC-BY-4.0".into(),
        retrieved_at: Some("2026-11-20T10:30:00Z".into()),
        sha256: Some(hex('d')),
        category: "gazette".into(),
        seed: None,
        pending: false,
        degradation: None,
        dpi: 300,
        truth: None,
        truth_ref: Some("truth/p-003.json".into()),
        annotators: vec!["ann-1".into(), "ann-2".into()],
        split: "control".into(),
    }
}

fn real_pending() -> PageRecord {
    PageRecord {
        page_id: "p-005".into(),
        source_url: None,
        licence: "pending".into(),
        retrieved_at: None,
        sha256: None,
        pending: true,
        truth_ref: None,
        annotators: vec![],
        ..real_done()
    }
}

fn page_samples() -> Vec<(&'static str, PageRecord)> {
    vec![
        ("synthetic with truth", synthetic_truth()),
        ("synthetic with truth_ref", synthetic_ref()),
        ("pending synthetic", pending_synthetic()),
        ("real", real_done()),
        ("pending real", real_pending()),
    ]
}

// ----- the five plan tests -----

#[test]
fn schemas_round_trip_the_rust_types() {
    assert_round_trips("world", &world_sample());
    assert_round_trips("gold", &gold_sample());
    // A page cannot fill both truth and truth_ref, nor both a seed and a real origin, so each
    // variant gets its own fully filled sample.
    for (what, page) in page_samples() {
        assert_round_trips("pages", &page);
        assert!(valid("pages", &to_json(&page)), "{what}");
    }
    // Each schema's own examples validate, deserialize, and serialize back unchanged.
    check_examples::<World>("world");
    check_examples::<Gold>("gold");
    check_examples::<PageRecord>("pages");
}

fn check_examples<T: Serialize + DeserializeOwned>(name: &str) {
    let schema = load(name);
    assert_eq!(
        schema["$schema"], "https://json-schema.org/draft/2020-12/schema",
        "{name}"
    );
    let examples = schema["examples"].as_array().expect("examples");
    assert!(!examples.is_empty(), "{name} has no examples");
    for example in examples {
        assert!(valid(name, example), "{name} example invalid: {example}");
        let typed: T = serde_json::from_value(example.clone()).unwrap();
        assert_eq!(
            &to_json(&typed),
            example,
            "{name} example does not round-trip"
        );
    }
}

#[test]
fn gold_locator_is_tagged_by_kind() {
    let xlsx: GoldLocator =
        serde_json::from_value(json!({"kind": "xlsx_cell", "sheet_id": 3, "row": 7, "col": 2}))
            .unwrap();
    assert_eq!(
        xlsx,
        GoldLocator::XlsxCell {
            sheet_id: 3,
            row: 7,
            col: 2
        }
    );
    assert!(
        serde_json::from_value::<GoldLocator>(json!({"kind": "slide", "page": 1})).is_err(),
        "an unknown kind fails"
    );
    let cases = [
        (json!({"kind": "pdf_page", "page": 1}), true),
        (
            json!({"kind": "docx_paragraph", "part": "word/document.xml", "ordinal": 1}),
            true,
        ),
        (
            json!({"kind": "xlsx_cell", "sheet_id": 3, "row": 7, "col": 2}),
            true,
        ),
        (json!({"kind": "text_paragraph", "ordinal": 1}), true),
        // no kind, a kind of the wrong type, an unknown kind
        (json!({"page": 1}), false),
        (json!({"kind": 1, "page": 1}), false),
        (json!({"kind": "slide", "page": 1}), false),
        // fields of another variant, or a missing field
        (
            json!({"kind": "xlsx_cell", "sheet_id": 3, "row": 7, "col": 2, "ordinal": 1}),
            false,
        ),
        (
            json!({"kind": "pdf_page", "page": 1, "part": "word/document.xml"}),
            false,
        ),
        (json!({"kind": "pdf_page"}), false),
        (json!({"kind": "docx_paragraph", "ordinal": 1}), false),
        (json!({"kind": "xlsx_cell", "sheet_id": 3, "row": 7}), false),
        // wrong value types
        (json!({"kind": "pdf_page", "page": "1"}), false),
        (json!({"kind": "pdf_page", "page": 1.5}), false),
        (json!({"kind": "pdf_page", "page": -1}), false),
        (
            json!({"kind": "text_paragraph", "ordinal": 4294967296u64}),
            false,
        ),
    ];
    let base = to_json(&gold_sample());
    for (locator, ok) in cases {
        let doc = set(&base, "/placements/0/locator", locator.clone());
        assert_eq!(valid("gold", &doc), ok, "schema: {locator}");
        assert_eq!(
            serde_json::from_value::<GoldLocator>(locator.clone()).is_ok(),
            ok,
            "serde: {locator}"
        );
    }
}

#[test]
fn page_record_needs_exactly_one_truth() {
    let doc = to_json(&synthetic_truth());
    let both = set(&doc, "/truth_ref", json!("truth/p-001.json"));
    assert!(!valid("pages", &both), "both truth and truth_ref");
    let neither = remove(&doc, "/truth");
    assert!(!valid("pages", &neither), "a non-pending page with neither");
    let real = to_json(&real_done());
    assert!(
        !valid("pages", &remove(&real, "/truth_ref")),
        "real, neither"
    );
    assert!(
        !valid("pages", &set(&real, "/truth", to_json(&truth()))),
        "real, both"
    );

    let pending = to_json(&real_pending());
    assert!(valid("pages", &pending), "pending real with neither passes");
    let mut with_url = pending.clone();
    with_url["source_url"] = json!("https://example.com/doc.pdf");
    assert!(!valid("pages", &with_url), "pending real with a source_url");
    let mut with_time = pending.clone();
    with_time["retrieved_at"] = json!("2026-11-20T10:30:00Z");
    assert!(
        !valid("pages", &with_time),
        "pending real with retrieved_at"
    );
    assert!(
        !valid("pages", &set(&pending, "/licence", json!("CC-BY-4.0"))),
        "pending real needs licence pending"
    );
    assert!(
        !valid(
            "pages",
            &set(&pending, "/truth_ref", json!("truth/p-005.json"))
        ),
        "pending real has no truth_ref yet"
    );
    assert!(
        !valid("pages", &set(&pending, "/truth", to_json(&truth()))),
        "pending real has no truth yet"
    );
}

#[test]
fn page_record_seed_and_pending_rules() {
    let synthetic = to_json(&synthetic_truth());
    assert!(
        !valid("pages", &remove(&synthetic, "/seed")),
        "synthetic without seed"
    );
    let real = to_json(&real_done());
    assert!(valid("pages", &real));
    assert!(
        !valid("pages", &set(&real, "/seed", json!(7))),
        "real page with a seed"
    );
    assert!(
        !valid("pages", &remove(&synthetic, "/sha256")),
        "non-pending without sha256"
    );
    assert!(
        !valid("pages", &remove(&real, "/sha256")),
        "non-pending real without sha256"
    );
    let pending = to_json(&pending_synthetic());
    assert!(valid("pages", &pending));
    assert!(
        !valid("pages", &set(&pending, "/sha256", json!(hex('e')))),
        "pending with sha256"
    );
    assert!(
        !valid("pages", &remove(&pending, "/seed")),
        "pending synthetic still has its seed"
    );
    assert!(
        !valid("pages", &set(&pending, "/pending", json!("yes"))),
        "pending must be a boolean"
    );
    assert!(
        !valid("pages", &remove(&real, "/pending")),
        "pending is required"
    );
}

/// Names of the packages reachable from `roots` over product edges: normal and build, never dev.
fn product_reach(metadata: &Value, roots: &[&str]) -> std::collections::BTreeSet<String> {
    let name_of: BTreeMap<&str, &str> = metadata["packages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| (p["id"].as_str().unwrap(), p["name"].as_str().unwrap()))
        .collect();
    let deps_of: BTreeMap<&str, Vec<&str>> = metadata["resolve"]["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|node| {
            let deps = node["deps"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|dep| {
                    dep["dep_kinds"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|k| k["kind"].is_null() || k["kind"] == "build")
                })
                .map(|dep| dep["pkg"].as_str().unwrap())
                .collect();
            (node["id"].as_str().unwrap(), deps)
        })
        .collect();
    let mut seen = std::collections::BTreeSet::new();
    let mut stack: Vec<&str> = name_of
        .iter()
        .filter(|(_, name)| roots.contains(name))
        .map(|(id, _)| *id)
        .collect();
    assert!(!stack.is_empty(), "roots {roots:?} not in the metadata");
    while let Some(id) = stack.pop() {
        if seen.insert(name_of[id].to_owned()) {
            stack.extend(deps_of[id].iter().copied());
        }
    }
    seen
}

#[test]
fn katbench_is_not_a_normal_product_dependency() {
    // Only the host platform's packages: --offline cannot fetch the others a CI runner lacks.
    // Limit: an edge under `[target.'cfg(windows)'.dependencies]` is invisible to this walk; the
    // product ships on Linux, so the host filter is the price of an offline test.
    let rustc = Command::new(std::env::var("RUSTC").unwrap_or_else(|_| "rustc".into()))
        .arg("-vV")
        .output()
        .unwrap();
    let host = String::from_utf8(rustc.stdout)
        .unwrap()
        .lines()
        .find_map(|l| l.strip_prefix("host: ").map(str::to_owned))
        .unwrap();
    let output = Command::new(env!("CARGO"))
        .args(["metadata", "--format-version", "1", "--locked", "--offline"])
        .args(["--filter-platform", &host])
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let metadata: Value = serde_json::from_slice(&output.stdout).unwrap();
    let reach = product_reach(&metadata, &["katwork-server", "katwork"]);
    // A real transitive product dependency, so an empty walk cannot pass (the roots are always
    // in the set).
    assert!(
        reach.contains("katwork-thai"),
        "the walk found nothing: {reach:?}"
    );
    assert!(
        !reach.contains("katbench"),
        "katbench is reachable from the product over normal or build edges"
    );
}

#[test]
fn dependency_walk_includes_build_edges() {
    let node = |id: &str, deps: Vec<(&str, Value)>| {
        json!({"id": id, "deps": deps.into_iter()
            .map(|(pkg, kinds)| json!({"pkg": pkg, "dep_kinds": kinds}))
            .collect::<Vec<_>>()})
    };
    let package = |id: &str| json!({"id": id, "name": id});
    let packages: Vec<Value> = ["a", "b", "c", "d", "e"].into_iter().map(package).collect();
    let metadata = json!({
        "packages": packages,
        "resolve": {"nodes": [
            node("a", vec![("b", json!([{"kind": null}]))]),
            node("b", vec![("c", json!([{"kind": "build"}]))]),
            node("c", vec![("d", json!([{"kind": "dev"}]))]),
            node("d", vec![]),
            node("e", vec![("d", json!([{"kind": "dev"}, {"kind": null}]))]),
        ]},
    });
    let reach = product_reach(&metadata, &["a"]);
    assert!(reach.contains("c"), "build edges count");
    assert!(!reach.contains("d"), "dev edges do not");
    assert!(
        product_reach(&metadata, &["e"]).contains("d"),
        "one normal kind among dev counts"
    );
}

// ----- strictness -----

#[test]
fn every_struct_rejects_unknown_fields() {
    fn check<T: DeserializeOwned>(name: &str, doc: &Value, pointers: &[&str]) {
        assert!(valid(name, doc));
        assert!(serde_json::from_value::<T>(doc.clone()).is_ok());
        for pointer in pointers {
            let bad = with_unknown(doc, pointer);
            assert!(
                !valid(name, &bad),
                "{name} schema accepts an unknown key at {pointer:?}"
            );
            assert!(
                serde_json::from_value::<T>(bad).is_err(),
                "{name} serde accepts an unknown key at {pointer:?}"
            );
        }
    }
    check::<World>(
        "world",
        &to_json(&world_sample()),
        &[
            "",
            "/generator",
            "/facts/0",
            "/facts/0/period",
            "/traps/0",
            "/files/0",
        ],
    );
    check::<Gold>(
        "gold",
        &to_json(&gold_sample()),
        &[
            "",
            "/placements/0",
            "/placements/0/locator",
            "/claims/0",
            "/claims/0/constraints/0",
            "/claims/0/gold_spans/0",
            "/claims/0/derive",
            "/claims/0/gold_spans/0/locator",
            "/claims/0/gold_spans/1/locator",
            "/expected",
            "/expected/figures/0",
            "/expected/figures/0/locator",
            "/expected/action_items/0",
            "/expected/action_items/0/span",
            "/expected/decisions/0",
            "/expected/decisions/0/span/locator",
            "/expected/traps/0",
        ],
    );
    for (_, page) in page_samples() {
        let mut pointers = vec![""];
        if page.degradation.is_some() {
            pointers.push("/degradation");
        }
        if page.truth.is_some() {
            pointers.extend(["/truth", "/truth/lines/0"]);
        }
        check::<PageRecord>("pages", &to_json(&page), &pointers);
    }
}

#[test]
fn optional_fields_are_absent_not_null() {
    let minimal = to_json(&world_sample());
    let fact = &minimal["facts"][1];
    for key in ["unit", "scale", "period", "entity"] {
        assert!(fact.get(key).is_none(), "{key} serialized for None");
        let with_null = set(&minimal, "/facts/1", {
            let mut f = fact.clone();
            f[key] = Value::Null;
            f
        });
        assert!(!valid("world", &with_null), "{key}: null accepted");
    }
    let gold = to_json(&gold_sample());
    assert!(gold["claims"][1].get("error_type").is_none());
    assert!(gold["claims"][1].get("derive").is_none());
    assert!(!valid("gold", &set(&gold, "/claims/1/derive", Value::Null)));
    assert!(gold["expected"]["traps"][1].get("claim").is_none());
    assert!(gold["expected"]["traps"][1].get("code").is_none());
    let no_expected = remove(&gold, "/expected");
    assert!(valid("gold", &no_expected));
    assert!(!valid("gold", &set(&gold, "/expected", Value::Null)));
    let page = to_json(&synthetic_truth());
    for key in ["source_url", "retrieved_at", "truth_ref"] {
        assert!(page.get(key).is_none(), "{key} serialized for None");
    }
    assert!(!valid(
        "pages",
        &set(&to_json(&real_done()), "/seed", Value::Null)
    ));
    assert!(!valid("pages", &set(&page, "/degradation", Value::Null)));
}

#[test]
fn locator_ordinals_and_cells_start_at_one() {
    let base = to_json(&gold_sample());
    let at = |locator: Value| set(&base, "/placements/0/locator", locator);
    for bad in [
        json!({"kind": "pdf_page", "page": 0}),
        json!({"kind": "docx_paragraph", "part": "word/document.xml", "ordinal": 0}),
        json!({"kind": "xlsx_cell", "sheet_id": 1, "row": 0, "col": 1}),
        json!({"kind": "xlsx_cell", "sheet_id": 1, "row": 1, "col": 0}),
        json!({"kind": "text_paragraph", "ordinal": 0}),
        json!({"kind": "docx_paragraph", "part": "", "ordinal": 1}),
    ] {
        assert!(!valid("gold", &at(bad.clone())), "schema accepts {bad}");
    }
    // serde accepts zero: the schema is the validator, and the README says so.
    assert!(serde_json::from_value::<GoldLocator>(json!({"kind": "pdf_page", "page": 0})).is_ok());
    // sheetId is whatever workbook.xml holds, and katwork's reader accepts 0.
    assert!(valid(
        "gold",
        &at(json!({"kind": "xlsx_cell", "sheet_id": 0, "row": 1, "col": 1}))
    ));
    assert!(valid(
        "gold",
        &at(json!({"kind": "text_paragraph", "ordinal": 4294967295u64}))
    ));
}

#[test]
fn world_file_path_cannot_escape() {
    let world = to_json(&world_sample());
    let long = format!("files/{}", "a".repeat(4096));
    let bad = [
        "../x",
        "/etc/passwd",
        "a/../b",
        "a/./b",
        "a\\b",
        "a\u{0}b",
        "",
        "a//b",
        "a/",
        ".hidden",
        "a b",
        long.as_str(),
    ];
    for path in bad {
        assert!(
            !valid("world", &set(&world, "/files/0/path", json!(path))),
            "path {path:?}"
        );
    }
    for path in ["a.pdf", "files/minutes_1.docx", "a-b/c.d/e"] {
        assert!(
            valid("world", &set(&world, "/files/0/path", json!(path))),
            "path {path:?}"
        );
    }
    // The same rule holds wherever a file is named.
    let gold = to_json(&gold_sample());
    for pointer in [
        "/placements/0/file",
        "/claims/0/gold_spans/0/file",
        "/expected/figures/0/file",
        "/expected/action_items/0/span/file",
        "/expected/decisions/0/span/file",
    ] {
        assert!(valid("gold", &gold));
        assert!(
            !valid("gold", &set(&gold, pointer, json!("../x"))),
            "{pointer}"
        );
    }
    assert!(!valid(
        "world",
        &set(&world, "/traps/0/files/0", json!("/etc/passwd"))
    ));
}

#[test]
fn truth_ref_cannot_point_into_the_repo() {
    let page = to_json(&real_done());
    for bad in ["../x.json", "/etc/passwd", "a/../b.json", "a\\b", ""] {
        assert!(
            !valid("pages", &set(&page, "/truth_ref", json!(bad))),
            "{bad:?}"
        );
    }
    assert!(valid(
        "pages",
        &set(&page, "/truth_ref", json!("private/p-3.json"))
    ));
}

#[test]
fn source_url_is_https_only() {
    let page = to_json(&real_done());
    for bad in [
        "file:///etc/passwd",
        "javascript:alert(1)",
        "http://example.com/a.pdf",
        "https://",
        "https://exa mple.com",
        "ftp://example.com",
        "",
    ] {
        assert!(
            !valid("pages", &set(&page, "/source_url", json!(bad))),
            "{bad:?}"
        );
    }
    assert!(valid(
        "pages",
        &set(&page, "/source_url", json!("https://example.com/a.pdf?x=1"))
    ));
}

#[test]
fn sha256_is_lowercase_hex_64() {
    let world = to_json(&world_sample());
    let gold = to_json(&gold_sample());
    let page = to_json(&synthetic_truth());
    let bad = [
        hex('A'),
        "a".repeat(63),
        "a".repeat(65),
        format!("sha256:{}", "a".repeat(64)),
        hex('g'),
        String::new(),
        format!("{}\n", "a".repeat(64)),
    ];
    for sha in &bad {
        assert!(
            !valid("world", &set(&world, "/files/0/sha256", json!(sha))),
            "{sha:?}"
        );
        assert!(
            !valid("gold", &set(&gold, "/world_sha256", json!(sha))),
            "{sha:?}"
        );
        assert!(
            !valid("pages", &set(&page, "/sha256", json!(sha))),
            "{sha:?}"
        );
    }
}

#[test]
fn schema_const_versions() {
    let world = to_json(&world_sample());
    let gold = to_json(&gold_sample());
    for bad in [
        "katbench.world/v2",
        "",
        "katbench.gold/v1",
        "KATBENCH.WORLD/V1",
    ] {
        assert!(
            !valid("world", &set(&world, "/schema", json!(bad))),
            "{bad:?}"
        );
    }
    for bad in ["katbench.gold/v2", "", "katbench.world/v1"] {
        assert!(
            !valid("gold", &set(&gold, "/schema", json!(bad))),
            "{bad:?}"
        );
    }
    assert!(!valid("world", &remove(&world, "/schema")));
    assert!(!valid("gold", &remove(&gold, "/schema")));
}

#[test]
fn fact_value_is_a_string() {
    let world = to_json(&world_sample());
    for bad in [
        json!(1250.75),
        json!(1250),
        json!(true),
        json!(null),
        json!(["1"]),
    ] {
        assert!(
            !valid("world", &set(&world, "/facts/0/value", bad.clone())),
            "{bad}"
        );
        assert!(
            serde_json::from_value::<Fact>({
                let mut f = world["facts"][0].clone();
                f["value"] = bad.clone();
                f
            })
            .is_ok()
        );
    }
    let fact = |kind: &str, value: &str| {
        set(
            &set(&world, "/facts/0/kind", json!(kind)),
            "/facts/0/value",
            json!(value),
        )
    };
    // A number is a decimal string, in the unit as stated; a date is ISO 8601 in CE.
    assert!(valid("world", &fact("number", "-1250.75")));
    assert!(valid("world", &fact("number", "0")));
    assert!(!valid("world", &fact("number", "1,250.75")));
    assert!(!valid("world", &fact("number", "๑,๒๕๐.๗๕")));
    assert!(!valid("world", &fact("number", "1e6")));
    assert!(!valid("world", &fact("number", "")));
    assert!(valid("world", &fact("date", "2025-03-31")));
    assert!(!valid("world", &fact("date", "31/03/2568")));
    assert!(!valid("world", &fact("date", "2025-3-31")));
    // Other kinds hold text, Thai digits included.
    assert!(valid("world", &fact("text", "๑,๒๕๐.๗๕")));
    assert!(valid("world", &fact("person", "สมชาย ใจดี")));
    assert!(valid("world", &fact("decision", "Approve the budget")));
    // scale is a power of ten in 0..=255, as a u8.
    assert!(!valid("world", &set(&world, "/facts/0/scale", json!(256))));
    assert!(!valid("world", &set(&world, "/facts/0/scale", json!(-1))));
    assert!(!valid("world", &set(&world, "/facts/0/scale", json!(1.5))));
    assert!(valid("world", &set(&world, "/facts/0/scale", json!(255))));
}

#[test]
fn period_era_and_label() {
    let world = to_json(&world_sample());
    let period = |p: Value| set(&world, "/facts/0/period", p);
    assert!(valid(
        "world",
        &period(json!({"type": "fiscal", "label": 2568, "era": "be"}))
    ));
    assert!(valid(
        "world",
        &period(json!({"type": "academic", "label": 2025, "era": "ce"}))
    ));
    assert!(valid(
        "world",
        &period(json!({"type": "calendar", "label": 2025, "era": "ce"}))
    ));
    for bad in [
        json!({"type": "fiscal", "label": 2568, "era": "bc"}),
        json!({"type": "quarterly", "label": 2568, "era": "be"}),
        json!({"type": "fiscal", "label": "2568", "era": "be"}),
        json!({"type": "fiscal", "label": 2568.5, "era": "be"}),
        json!({"type": "fiscal", "label": 2568}),
        json!({"type": "fiscal", "era": "be"}),
        json!({"label": 2568, "era": "be"}),
        json!({"type": "fiscal", "label": 2147483648u64, "era": "be"}),
    ] {
        assert!(!valid("world", &period(bad.clone())), "{bad}");
    }
    // The JSON key is `type`, not `r#type`.
    let doc = to_json(&world_sample());
    assert_eq!(doc["facts"][0]["period"]["type"], "fiscal");
    assert!(doc["facts"][0]["period"].get("r#type").is_none());
}

#[test]
fn thai_text_round_trips_nfc() {
    // sara am (U+0E33) and a tone mark after a consonant: NFC and not equal to NFD forms.
    let quote = "น\u{0E49}\u{0E33}ตาล ก\u{0E4A}วยเตี๋ยว";
    let mut gold = gold_sample();
    gold.placements[0].quote = quote.into();
    let mut page = synthetic_truth();
    page.truth.as_mut().unwrap().lines[0].text = quote.into();
    for (name, doc) in [("gold", to_json(&gold)), ("pages", to_json(&page))] {
        assert!(valid(name, &doc));
        let text = serde_json::to_string(&doc).unwrap();
        let back: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(back, doc);
    }
    let text = serde_json::to_string(&gold).unwrap();
    let back: Gold = serde_json::from_str(&text).unwrap();
    assert_eq!(back.placements[0].quote.as_bytes(), quote.as_bytes());
    let text = serde_json::to_string(&page).unwrap();
    let back: PageRecord = serde_json::from_str(&text).unwrap();
    assert_eq!(
        back.truth.unwrap().lines[0].text.as_bytes(),
        quote.as_bytes()
    );
}

#[test]
fn gold_label_orders_for_btreemap() {
    let mut counts: BTreeMap<GoldLabel, u32> = BTreeMap::new();
    for label in [
        GoldLabel::Unverifiable,
        GoldLabel::Supported,
        GoldLabel::Contradicted,
    ] {
        *counts.entry(label).or_default() += 1;
    }
    assert_eq!(counts.len(), 3);
    let wires: Vec<Value> = [
        GoldLabel::Supported,
        GoldLabel::Contradicted,
        GoldLabel::Unverifiable,
    ]
    .iter()
    .map(to_json)
    .collect();
    assert_eq!(
        wires,
        [
            json!("supported"),
            json!("contradicted"),
            json!("unverifiable")
        ]
    );
    let label = GoldLabel::Supported;
    let copy = label;
    assert_eq!(label, copy);
}

#[test]
fn locators_and_spans_hash() {
    let mut set = std::collections::HashSet::new();
    set.insert(GoldLocator::PdfPage { page: 1 });
    set.insert(GoldLocator::PdfPage { page: 1 });
    set.insert(GoldLocator::TextParagraph { ordinal: 1 });
    assert_eq!(set.len(), 2);
    let span = gold_sample().claims[0].gold_spans[0].clone();
    let mut spans = std::collections::HashSet::new();
    spans.insert(span.clone());
    spans.insert(span);
    assert_eq!(spans.len(), 1);
}

#[test]
fn enum_wires_match_katwork() {
    use katwork::{artifacts::MediaType, evidence::claim::ClaimKind};
    let common = load("common");
    let gold = load("gold");
    let enum_of = |v: &Value| -> Vec<String> {
        v["enum"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s.as_str().unwrap().to_owned())
            .collect()
    };
    let media = enum_of(&common["$defs"]["media_type"]);
    let all: Vec<String> = MediaType::ALL.iter().map(|m| m.wire().to_owned()).collect();
    assert!(!media.is_empty());
    for wire in &media {
        assert!(all.contains(wire), "{wire} is not a MediaType wire");
    }
    for wire in ["pdf", "docx", "xlsx", "text"] {
        assert!(media.iter().any(|m| m == wire), "generator needs {wire}");
    }
    let mut kinds = enum_of(&gold["$defs"]["claim"]["properties"]["kind"]);
    kinds.sort();
    let mut claim_kinds: Vec<String> = [
        ClaimKind::Number,
        ClaimKind::Date,
        ClaimKind::Quote,
        ClaimKind::Fact,
    ]
    .iter()
    .map(|k| {
        serde_json::to_value(k)
            .unwrap()
            .as_str()
            .unwrap()
            .to_owned()
    })
    .collect();
    claim_kinds.sort();
    assert_eq!(
        kinds, claim_kinds,
        "GoldClaim.kind must equal ClaimKind's wires"
    );
    // Rust keeps both as String: the schema's enum is the guard.
    let world = to_json(&world_sample());
    assert!(!valid(
        "world",
        &set(&world, "/files/0/media_type", json!("pptx"))
    ));
    let gold_doc = to_json(&gold_sample());
    assert!(!valid(
        "gold",
        &set(&gold_doc, "/claims/0/kind", json!("table"))
    ));
}

#[test]
fn u64_seed_round_trips() {
    let mut world = world_sample();
    world.seed = u64::MAX;
    assert_round_trips("world", &world);
    let doc = to_json(&world);
    assert_eq!(doc["seed"].as_u64(), Some(u64::MAX));
    assert!(!valid("world", &set(&doc, "/seed", json!(-1))));
    assert!(!valid("world", &set(&doc, "/seed", json!(1.5))));
    assert!(!valid(
        "world",
        &set(&doc, "/seed", json!(18446744073709551616.0))
    ));
    let mut page = synthetic_truth();
    page.seed = Some(u64::MAX);
    page.degradation.as_mut().unwrap().seed = u64::MAX;
    assert_round_trips("pages", &page);
    assert!(!valid(
        "pages",
        &set(&to_json(&synthetic_truth()), "/degradation/seed", json!(-1))
    ));
}

#[test]
fn page_record_real_page_rules() {
    let real = to_json(&real_done());
    for key in ["source_url", "retrieved_at", "sha256", "truth_ref"] {
        assert!(
            !valid("pages", &remove(&real, &format!("/{key}"))),
            "real page without {key}"
        );
    }
    assert!(
        !valid("pages", &set(&real, "/licence", json!("pending"))),
        "a produced real page has a real licence"
    );
    assert!(
        !valid("pages", &set(&real, "/truth", to_json(&truth()))),
        "no truth text of a real page enters the repo"
    );
    assert!(
        !valid(
            "pages",
            &set(&remove(&real, "/truth_ref"), "/truth", to_json(&truth()))
        ),
        "a real page's truth lives in the private bench directory"
    );
    // Synthetic pages may carry either.
    assert!(valid("pages", &to_json(&synthetic_truth())));
    assert!(valid("pages", &to_json(&synthetic_ref())));
    // Dates and times are patterns, not formats.
    for bad in [
        "2026-11-20",
        "2026-11-20 10:30:00Z",
        "2026-11-20T10:30:00",
        "yesterday",
        "",
    ] {
        assert!(
            !valid("pages", &set(&real, "/retrieved_at", json!(bad))),
            "{bad:?}"
        );
    }
    for good in ["2026-11-20T10:30:00+07:00", "2026-11-20T10:30:00.123Z"] {
        assert!(
            valid("pages", &set(&real, "/retrieved_at", json!(good))),
            "{good:?}"
        );
    }
}

#[test]
fn pending_synthetic_page() {
    let pending = pending_synthetic();
    assert_round_trips("pages", &pending);
    let doc = to_json(&pending);
    assert!(doc.get("sha256").is_none());
    assert!(
        !valid("pages", &remove(&doc, "/truth")),
        "a synthetic page has exactly one truth"
    );
    assert!(!valid(
        "pages",
        &set(&doc, "/truth_ref", json!("truth/p-004.json"))
    ));
}

#[test]
fn page_record_field_domains() {
    let page = to_json(&synthetic_truth());
    for bad in ["train", "", "Headline"] {
        assert!(
            !valid("pages", &set(&page, "/split", json!(bad))),
            "{bad:?}"
        );
    }
    for good in ["headline", "control", "stress"] {
        assert!(
            valid("pages", &set(&page, "/split", json!(good))),
            "{good:?}"
        );
    }
    assert!(!valid("pages", &set(&page, "/origin", json!("scanned"))));
    assert!(!valid("pages", &set(&page, "/dpi", json!(0))));
    assert!(!valid("pages", &set(&page, "/dpi", json!(150.5))));
    assert!(!valid(
        "pages",
        &set(&page, "/truth/lines/0/xywh", json!([1, 2, 3]))
    ));
    assert!(!valid(
        "pages",
        &set(&page, "/truth/lines/0/xywh", json!([1, 2, 3, 4, 5]))
    ));
    assert!(!valid(
        "pages",
        &set(&page, "/truth/lines/0/xywh", json!([1, 2, 3, -4]))
    ));
    assert!(!valid(
        "pages",
        &set(&page, "/truth/lines/0/xywh", json!([1, 2, 3, "4"]))
    ));
    assert!(!valid("pages", &remove(&page, "/truth/names")));
    assert!(!valid("pages", &remove(&page, "/annotators")));
}

#[test]
fn trap_kinds_include_sign_and_ratio() {
    let kinds = [
        (TrapKind::ConflictingFigure, "conflicting_figure"),
        (TrapKind::StaleFigure, "stale_figure"),
        (TrapKind::MissingEvidence, "missing_evidence"),
        (TrapKind::UnitDrift, "unit_drift"),
        (TrapKind::EraMix, "era_mix"),
        (TrapKind::InjectedInstruction, "injected_instruction"),
        (TrapKind::SignError, "sign_error"),
        (TrapKind::RatioError, "ratio_error"),
    ];
    let world = to_json(&world_sample());
    let gold = to_json(&gold_sample());
    for (kind, wire) in kinds {
        assert_eq!(to_json(&kind), json!(wire));
        assert!(
            valid("world", &set(&world, "/traps/0/kind", json!(wire))),
            "{wire}"
        );
        assert!(
            valid("gold", &set(&gold, "/expected/traps/0/kind", json!(wire))),
            "{wire}"
        );
    }
    for bad in ["sign", "ratio", "other", ""] {
        assert!(
            !valid("world", &set(&world, "/traps/0/kind", json!(bad))),
            "{bad:?}"
        );
        assert!(
            !valid("gold", &set(&gold, "/expected/traps/0/kind", json!(bad))),
            "{bad:?}"
        );
    }
    // The two kinds round-trip as typed values too.
    let mut typed = world_sample();
    typed.traps[0].kind = TrapKind::SignError;
    typed.traps.push(Trap {
        id: "t2".into(),
        kind: TrapKind::RatioError,
        ..typed.traps[0].clone()
    });
    assert_round_trips("world", &typed);
}

#[test]
fn gold_enum_wires() {
    let gold = to_json(&gold_sample());
    for wire in [
        "near_miss_number",
        "wrong_unit_or_scale",
        "era_swap",
        "period_shift",
        "wrong_cell",
        "wrong_entity",
        "arithmetic_error",
        "compound_secondary",
        "silent_span",
        "qualifier_or_scope",
    ] {
        assert!(
            valid("gold", &set(&gold, "/claims/0/error_type", json!(wire))),
            "{wire}"
        );
        let parsed: ErrorType = serde_json::from_value(json!(wire)).unwrap();
        assert_eq!(to_json(&parsed), json!(wire));
    }
    assert!(!valid(
        "gold",
        &set(&gold, "/claims/0/error_type", json!("typo"))
    ));
    assert!(!valid("gold", &set(&gold, "/claims/0/lang", json!("fr"))));
    assert!(!valid(
        "gold",
        &set(&gold, "/claims/0/label", json!("maybe"))
    ));
    assert!(!valid(
        "gold",
        &set(&gold, "/claims/0/origin", json!("real"))
    ));
    assert!(!valid(
        "gold",
        &set(&gold, "/expected/action_items/0/due", json!("15/04/2025"))
    ));
    assert!(!valid(
        "gold",
        &set(&gold, "/claims/0/conflicting_evidence", json!("yes"))
    ));
    assert!(!valid(
        "gold",
        &set(&gold, "/claims/0/constraints/0/ok", json!(1))
    ));
    for kind in [
        "number",
        "date",
        "person",
        "action_item",
        "decision",
        "text",
    ] {
        let parsed: FactKind = serde_json::from_value(json!(kind)).unwrap();
        assert_eq!(to_json(&parsed), json!(kind));
    }
    assert!(serde_json::from_value::<FactKind>(json!("table")).is_err());
}

#[test]
fn schemas_name_no_host_and_resolve_offline() {
    for name in ["common", "world", "gold", "pages"] {
        let schema = load(name);
        let id = schema["$id"].as_str().unwrap();
        assert_eq!(id, format!("urn:katbench:schema:{name}:v1"));
        assert!(
            !fs::read_to_string(schema_dir().join(format!("{name}.schema.json")))
                .unwrap()
                .contains("http://")
        );
    }
}

// ----- fix round 1 -----

/// Every variant of `$ty`, listed once: the `match` has no wildcard arm, so a variant added to
/// the Rust enum and left out of this list fails to compile.
macro_rules! all_variants {
    ($ty:ident [$($v:ident),+ $(,)?]) => {{
        #[allow(dead_code)]
        fn covered(x: $ty) {
            match x {
                $($ty::$v => (),)+
            }
        }
        vec![$($ty::$v),+]
    }};
}

/// Schema and serde accept the same wire values, both ways.
fn assert_closed<T: Serialize + DeserializeOwned + std::fmt::Debug>(
    what: &str,
    schema_enum: &Value,
    all: Vec<T>,
) {
    let mut from_schema: Vec<String> = schema_enum["enum"]
        .as_array()
        .unwrap_or_else(|| panic!("{what}: no enum"))
        .iter()
        .map(|v| v.as_str().unwrap().to_owned())
        .collect();
    for wire in &from_schema {
        let parsed: T = serde_json::from_value(json!(wire))
            .unwrap_or_else(|e| panic!("{what}: serde refuses schema value {wire}: {e}"));
        assert_eq!(to_json(&parsed), json!(wire), "{what}");
    }
    let mut from_rust: Vec<String> = all
        .iter()
        .map(|v| to_json(v).as_str().unwrap().to_owned())
        .collect();
    from_schema.sort();
    from_rust.sort();
    assert_eq!(
        from_schema, from_rust,
        "{what}: schema and Rust enums differ"
    );
}

#[test]
fn schema_enums_and_rust_enums_are_closed_both_ways() {
    let common = load("common");
    let world = load("world");
    let gold = load("gold");
    let pages = load("pages");
    let fact = &world["$defs"]["fact"]["properties"];
    let claim = &gold["$defs"]["claim"]["properties"];
    assert_closed(
        "FactKind",
        &fact["kind"],
        all_variants!(FactKind [Number, Date, Person, ActionItem, Decision, Text]),
    );
    assert_closed(
        "PeriodType",
        &fact["period"]["properties"]["type"],
        all_variants!(PeriodType [Calendar, Fiscal, Academic]),
    );
    assert_closed(
        "Era",
        &fact["period"]["properties"]["era"],
        all_variants!(Era [Be, Ce]),
    );
    assert_closed("Lang", &claim["lang"], all_variants!(Lang [Th, En]));
    assert_closed(
        "GoldLabel",
        &claim["label"],
        all_variants!(GoldLabel [Supported, Contradicted, Unverifiable]),
    );
    assert_closed(
        "ErrorType",
        &claim["error_type"],
        all_variants!(ErrorType [
            NearMissNumber, WrongUnitOrScale, EraSwap, PeriodShift, WrongCell, WrongEntity,
            ArithmeticError, CompoundSecondary, SilentSpan, QualifierOrScope
        ]),
    );
    assert_closed(
        "Origin",
        &pages["properties"]["origin"],
        all_variants!(Origin [Synthetic, Real]),
    );
    assert_closed(
        "TrapKind",
        &common["$defs"]["trap_kind"],
        all_variants!(TrapKind [
            ConflictingFigure, StaleFigure, MissingEvidence, UnitDrift, EraMix,
            InjectedInstruction, SignError, RatioError
        ]),
    );
    assert_closed(
        "GoldDeriveOp",
        &claim["derive"]["properties"]["op"],
        all_variants!(GoldDeriveOp [Sum, Difference, Ratio, Share, PercentChange]),
    );
    // Constraint.name is a String in Rust; the schema's list is the guard.
    let names = &claim["constraints"]["items"]["properties"]["name"]["enum"];
    assert_eq!(
        names,
        &json!(["entity", "metric", "period", "unit", "value"])
    );
}

#[test]
fn derive_wire_matches_katwork_derive_op() {
    use katwork::evidence::claim::DeriveOp;
    let katwork_ops = [
        DeriveOp::Sum,
        DeriveOp::Difference,
        DeriveOp::Ratio,
        DeriveOp::Share,
        DeriveOp::PercentChange,
    ];
    let mut a: Vec<String> = katwork_ops
        .iter()
        .map(|o| to_json(o).as_str().unwrap().to_owned())
        .collect();
    let gold = load("gold");
    let mut b: Vec<String> =
        gold["$defs"]["claim"]["properties"]["derive"]["properties"]["op"]["enum"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap().to_owned())
            .collect();
    a.sort();
    b.sort();
    assert_eq!(a, b, "GoldDeriveOp must equal DeriveOp's wires");
    // The `match` has no wildcard arm: a new DeriveOp must be mapped here.
    for op in katwork_ops {
        let mapped = match op {
            DeriveOp::Sum => GoldDeriveOp::Sum,
            DeriveOp::Difference => GoldDeriveOp::Difference,
            DeriveOp::Ratio => GoldDeriveOp::Ratio,
            DeriveOp::Share => GoldDeriveOp::Share,
            DeriveOp::PercentChange => GoldDeriveOp::PercentChange,
        };
        assert_eq!(to_json(&mapped), to_json(&op));
    }
}

#[test]
fn derive_shape() {
    let gold = to_json(&gold_sample());
    let derive = |d: Value| set(&gold, "/claims/0/derive", d);
    assert!(valid(
        "gold",
        &derive(json!({"op": "sum", "args": [0, 1, 2]}))
    ));
    assert!(valid(
        "gold",
        &derive(json!({"op": "ratio", "args": [1, 0]}))
    ));
    for bad in [
        json!({"op": "sum", "args": [0]}),
        json!({"op": "ratio", "args": [0]}),
        json!({"op": "ratio", "args": [0, 1, 2]}),
        json!({"op": "percent_change", "args": []}),
        json!({"op": "mean", "args": [0, 1]}),
        json!({"op": "sum", "args": [0, 256]}),
        json!({"op": "sum", "args": [0, -1]}),
        json!({"op": "sum"}),
        json!({"args": [0, 1]}),
    ] {
        assert!(!valid("gold", &derive(bad.clone())), "{bad}");
    }
}

#[test]
fn expected_claims_are_claim_text() {
    let gold = to_json(&gold_sample());
    let text = "รายได้รวม 1,250 ล้านบาท";
    assert!(valid(
        "gold",
        &set(&gold, "/expected/figures/0/claim", json!(text))
    ));
    assert!(valid(
        "gold",
        &set(&gold, "/expected/traps/0/claim", json!(text))
    ));
    assert!(!valid(
        "gold",
        &set(&gold, "/expected/figures/0/claim", json!(""))
    ));
    assert!(!valid(
        "gold",
        &set(&gold, "/expected/traps/0/claim", json!(""))
    ));
}

#[test]
fn quotes_and_constraint_names_are_not_empty_or_free() {
    let gold = to_json(&gold_sample());
    for pointer in [
        "/placements/0/quote",
        "/claims/0/gold_spans/0/quote",
        "/expected/action_items/0/span/quote",
        "/expected/decisions/0/span/quote",
        "/expected/decisions/0/quote",
    ] {
        assert!(!valid("gold", &set(&gold, pointer, json!(""))), "{pointer}");
    }
    let name = "/claims/0/constraints/0/name";
    for bad in ["", "entitiy", "Entity", "qualifier"] {
        assert!(!valid("gold", &set(&gold, name, json!(bad))), "{bad:?}");
    }
    for good in ["entity", "metric", "period", "unit", "value"] {
        assert!(valid("gold", &set(&gold, name, json!(good))), "{good}");
    }
}

#[test]
fn period_label_is_an_i32() {
    let world = to_json(&world_sample());
    for label in [-1, 0, 65535, 65536, 100000, i32::MIN, i32::MAX] {
        let doc = set(&world, "/facts/0/period/label", json!(label));
        assert!(valid("world", &doc), "{label}");
        let back: World = serde_json::from_value(doc).unwrap();
        assert_eq!(back.facts[0].period.as_ref().unwrap().label, label);
    }
}

#[test]
fn dates_have_real_months_and_days() {
    let gold = to_json(&gold_sample());
    let world = to_json(&world_sample());
    let due = |d: &str| set(&gold, "/expected/action_items/0/due", json!(d));
    let fact = |d: &str| set(&world, "/facts/1/value", json!(d));
    for bad in [
        "2025-99-99",
        "2025-00-10",
        "2025-13-01",
        "2025-01-00",
        "2025-01-32",
        "2025-1-01",
    ] {
        assert!(!valid("gold", &due(bad)), "{bad}");
        assert!(!valid("world", &fact(bad)), "{bad}");
    }
    // Calendar validity beyond the ranges (31 February) is Task 34's audit.
    for good in ["2025-01-01", "2025-12-31", "2025-02-29"] {
        assert!(valid("gold", &due(good)), "{good}");
        assert!(valid("world", &fact(good)), "{good}");
    }
}

#[test]
fn source_url_refuses_credentials() {
    let page = to_json(&real_done());
    for bad in [
        "https://user:pw@example.com/a.pdf",
        "https://user@example.com/",
        "https://@example.com/",
        "https://example.com@evil.test/",
    ] {
        assert!(
            !valid("pages", &set(&page, "/source_url", json!(bad))),
            "{bad}"
        );
    }
    for good in [
        "https://example.com",
        "https://example.com:8443/a.pdf",
        "https://example.com/a@b.pdf",
        "https://example.com?x=1",
        "https://example.com#top",
    ] {
        assert!(
            valid("pages", &set(&page, "/source_url", json!(good))),
            "{good}"
        );
    }
}

#[test]
fn expected_figure_locator_is_an_xlsx_cell() {
    let gold = to_json(&gold_sample());
    let at = |l: Value| set(&gold, "/expected/figures/0/locator", l);
    assert!(valid(
        "gold",
        &at(json!({"kind": "xlsx_cell", "sheet_id": 0, "row": 1, "col": 1}))
    ));
    for bad in [
        json!({"kind": "pdf_page", "page": 1}),
        json!({"kind": "docx_paragraph", "part": "word/document.xml", "ordinal": 1}),
        json!({"kind": "text_paragraph", "ordinal": 1}),
    ] {
        assert!(!valid("gold", &at(bad.clone())), "{bad}");
    }
}

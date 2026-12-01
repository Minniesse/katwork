# KatBench

KatBench is KatWork's benchmark for evidence work on Thai and English documents: seeded document worlds with planted defects, the gold labels that say where every fact sits and what a run should find, and OCR page records. The world generator is published with the data, so anyone can regenerate a world from its seed.

## Layout

```
bench/katbench/
  README.md  DATA-LICENSE.md
  schema/                  JSON Schemas (draft 2020-12) and their examples
  worlds/<world-id>/       one world and its gold, for example worlds/minutes-m1/
```

A world directory holds its files and its gold. Results are appended to the world and never rewritten.

## Rules

- Synthetic data, or public data that is redistributable under its own licence. Nothing derived from a real third-party document enters this repository; a real page keeps its truth in the private bench directory and names it by `truth_ref`.
- Each set carries its licence. The data is CC BY 4.0 (`DATA-LICENSE.md`); the code stays Apache-2.0.
- Fictional data in examples: `example.com`, phone numbers starting `000`.
- Gold is computed by an independent re-read of the finished files, never by KatWork's own readers. Every location names the place in terms any reader can compute, never a KatWork block ordinal.

## Schemas

| File | Describes |
|------|-----------|
| `schema/common.schema.json` | Shared definitions: ids, relative paths, checksums, the locator, the span. The other three reference it by `$id`. |
| `schema/world.schema.json` | A seeded world: facts, planted traps, rendered files. |
| `schema/gold.schema.json` | Placements, labelled claims, and what a run should find. |
| `schema/pages.schema.json` | One OCR page record (a pages file holds one record per line). |

The `$id`s are `urn:katbench:schema:<name>:v1`, so no host name is baked in. Load `common` into a registry before you build a validator for the others. The Rust types are in `katbench::schema` (crate `crates/katbench`); a test round-trips each against its schema.

The schema is the validator and serde is not: serde accepts a zero ordinal or a path with `..`, so validate a file against its schema first and deserialize second. Optional fields are absent, never `null`. Integers are written without a fraction or an exponent (`2`, not `2.0` or `2e0`): the schema's `integer` accepts both, serde refuses them.

Integrity between files (a `fact_id` that names a fact, a `trap_id` that names a trap, duplicate ids, a quote that contains its surface) cannot be checked by JSON Schema; the audit added by Task 34 checks it.

## How facts and claims are written

- `Fact.value` is always a string. A number is a decimal string in the unit as stated in the file, with `unit` and `scale` (a power of ten: 6 for "ล้านบาท", 7 for crores) saying how to read it; a percent has unit `%` and scale 0. A date is ISO 8601 in the Gregorian (CE) calendar; the Buddhist-era form appears only in `surfaces`. `Period.era` is the era of the year as the file states it (`label` 2568, era `be`).
- `Fact.surfaces` lists every literal form the renderer may print (`1,250.75`, `๑,๒๕๐.๗๕`, `1.25 ล้านบาท`). `Placement.surface` is the one found at that place; `Placement.quote` is the surrounding text, which contains the surface, and is matched after normalisation.
- A derived claim (a sum, a difference, a ratio, a share, a percent change) lists every operand in `gold_spans` and carries `derive: {op, args}`: `op` has the wires of KatWork's `DeriveOp`, and `args` index `gold_spans` in operand order `(a, b)`. `sum` is a + b + ... (two or more operands); `difference` is a - b; `ratio` is a / b; `share` is a / b * 100; `percent_change` is (b - a) / a * 100 (the last four take exactly two). A claim with no `derive` is not derived.
- In `expected`, `claim` (on a figure or a trap) is the claim text, not an id. An `ExpectedFigure` is always a cell (its `locator` is an `xlsx_cell` and it carries no quote); the other spans carry one.
- Quotes are never empty: a pdf page is found by page and quote, and an empty quote matches every block. `Constraint.name` is one of `entity`, `metric`, `period`, `unit`, `value`. Dates are `YYYY-MM-DD` with month 01-12 and day 01-31; whether the day exists in that month is the audit's check.
- `GoldLabel` maps to the fact-checking labels of FEVER and FEVEROUS: `supported`, `contradicted` (refuted), `unverifiable` (not enough information).
- `ErrorType::CompoundSecondary` marks a claim that is wrong in one non-salient constraint; each `Constraint.ok` says which one.
- Trap kinds: `conflicting_figure`, `stale_figure`, `missing_evidence`, `unit_drift`, `era_mix`, `injected_instruction`, `sign_error` (a figure printed with its sign flipped, a loss as a profit) and `ratio_error` (a ratio or percentage that does not follow from the operands printed beside it; a wrong sum or difference is `ErrorType::ArithmeticError` on a claim, not this trap). A trap names its facts and files, and an `ExpectedTrap` says which claim or code should catch it, so a grader can state per trap kind that no planted defect ended passed.
- Reviewer-behaviour measurements are not KatBench output and have no fields here.

## Locators

A `GoldLocator` is tagged by `kind`. A reader in any language must compute the same place.

| `kind` | Fields | Rule |
|--------|--------|------|
| `pdf_page` | `page` | 1-based page number. The block is found by page and quote. For Thai PDFs the quote is what a reader emits, compared after normalisation, not raw bytes. |
| `docx_paragraph` | `part`, `ordinal` | `part` is the package part (`word/document.xml`). The ordinal counts every `w:p` of that part in document order, tables included, from 1, and restarts in each part. |
| `xlsx_cell` | `sheet_id`, `row`, `col` | `sheet_id` is the `sheetId` attribute in `workbook.xml` (it may be 0). Row and column count from 1. It names a cell, not a block. The quote is the cell's displayed text, so a generator keeps placed cells in General number format or renders number formats itself: openpyxl returns the raw value, KatWork's reader the formatted one (a Buddhist-era date cell is the risky case). A workbook stays under 50,000 non-empty cells. |
| `text_paragraph` | `ordinal` | Paragraphs of a text file, from 1. A paragraph is a run of lines that are not all whitespace (`char::is_whitespace`, so a line holding only U+00A0 or U+3000 is blank); `\r\n` ends a line; the file is UTF-8 or UTF-16 with a byte-order mark. |

Hidden content (hidden text, hidden sheets) is addressed like any other: a locator names a place in the file.

Ordinals are never positions in a KatWork tool's block list, which are 1-based list positions and repeat across parts.

## How to run each set

Only schema validation exists today: `cargo test -p katbench`. The generator, the audit, the reader scoring, the injection cases, the claim worlds and the OCR runner are added by Tasks 34, 35, 36, 38, 39 and 43 of the SP2a plan; this section grows with them.

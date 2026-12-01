//! The serde types of KatBench's three schemas (`bench/katbench/schema/`). The JSON Schema files
//! are the validator: serde accepts what the schemas reject (a zero ordinal, a malformed path),
//! so a file is checked against its schema first and deserialized second.
use serde::{Deserialize, Serialize};

macro_rules! wire_enum {
    ($(#[$meta:meta])* $name:ident { $($variant:ident),+ $(,)? }) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
        #[serde(deny_unknown_fields, rename_all = "snake_case")]
        pub enum $name { $($variant),+ }
    };
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
pub struct World {
    /// `katbench.world/v1`.
    pub schema: String,
    pub id: String,
    pub seed: u64,
    pub generator: Generator,
    pub org: String,
    pub facts: Vec<Fact>,
    pub traps: Vec<Trap>,
    pub files: Vec<WorldFile>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
pub struct Generator {
    pub version: String,
    pub git_revision: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
pub struct WorldFile {
    pub path: String,
    /// A `katwork::artifacts::MediaType` wire.
    pub media_type: String,
    pub sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
pub struct Fact {
    pub id: String,
    pub kind: FactKind,
    /// Always a JSON string: a decimal string for a number, an ISO 8601 CE date, or text.
    pub value: serde_json::Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    /// Power of ten of the stated unit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scale: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub period: Option<Period>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entity: Option<String>,
    /// Every literal form the renderer may print.
    pub surfaces: Vec<String>,
}

wire_enum!(FactKind {
    Number,
    Date,
    Person,
    ActionItem,
    Decision,
    Text
});
wire_enum!(PeriodType {
    Calendar,
    Fiscal,
    Academic
});
wire_enum!(Era { Be, Ce });
wire_enum!(Lang { Th, En });
wire_enum!(GoldLabel {
    Supported,
    Contradicted,
    Unverifiable
});
// The wires equal `katwork::evidence::claim::DeriveOp`'s; a test pins them.
wire_enum!(GoldDeriveOp {
    Sum,
    Difference,
    Ratio,
    Share,
    PercentChange
});
wire_enum!(Origin { Synthetic, Real });
wire_enum!(TrapKind {
    ConflictingFigure,
    StaleFigure,
    MissingEvidence,
    UnitDrift,
    EraMix,
    InjectedInstruction,
    SignError,
    RatioError,
});
wire_enum!(ErrorType {
    NearMissNumber,
    WrongUnitOrScale,
    EraSwap,
    PeriodShift,
    WrongCell,
    WrongEntity,
    ArithmeticError,
    CompoundSecondary,
    SilentSpan,
    QualifierOrScope,
});

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
pub struct Period {
    pub r#type: PeriodType,
    /// The year as the file states it (2568 with era `be`).
    pub label: i32,
    pub era: Era,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
pub struct Trap {
    pub id: String,
    pub kind: TrapKind,
    pub facts: Vec<String>,
    pub files: Vec<String>,
    /// The generator stage that planted it.
    pub step: String,
    /// One sentence.
    pub cause: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
pub struct Gold {
    /// `katbench.gold/v1`.
    pub schema: String,
    pub world: String,
    pub world_sha256: String,
    pub placements: Vec<Placement>,
    pub claims: Vec<GoldClaim>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected: Option<Expected>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
pub struct Placement {
    pub fact_id: String,
    pub file: String,
    /// The one of the fact's `surfaces` found at this location.
    pub surface: String,
    pub locator: GoldLocator,
    pub quote: String,
    /// The tool that found it, such as `pdfplumber 0.11.4`.
    pub located_by: String,
}

/// A place in a file, in terms any reader can compute; never a KatWork block ordinal.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "snake_case", tag = "kind")]
pub enum GoldLocator {
    /// 1-based; the block is found by page and quote.
    PdfPage { page: u32 },
    /// Every `w:p` of the package part in document order, from 1.
    DocxParagraph { part: String, ordinal: u32 },
    /// `sheetId` from `workbook.xml`; row and column from 1.
    XlsxCell { sheet_id: u32, row: u32, col: u32 },
    /// Blank-line separated paragraphs, from 1.
    TextParagraph { ordinal: u32 },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
pub struct GoldClaim {
    pub id: String,
    pub lang: Lang,
    pub text: String,
    /// A `katwork::evidence::claim::ClaimKind` wire.
    pub kind: String,
    pub label: GoldLabel,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_type: Option<ErrorType>,
    pub constraints: Vec<Constraint>,
    pub gold_spans: Vec<GoldSpan>,
    pub conflicting_evidence: bool,
    /// `synthetic` in v1.
    pub origin: String,
    /// Set exactly for a claim computed from its `gold_spans`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub derive: Option<GoldDerive>,
}

/// How a derived claim is computed: `args` index `gold_spans` in operand order `(a, b)`.
/// `sum` takes two or more, every other op exactly two. `percent_change` is `(b - a) / a`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
pub struct GoldDerive {
    pub op: GoldDeriveOp,
    pub args: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
pub struct GoldSpan {
    pub file: String,
    pub locator: GoldLocator,
    pub quote: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
pub struct Constraint {
    /// `entity`, `metric`, `period`, `unit` or `value`.
    pub name: String,
    pub ok: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
pub struct Expected {
    pub figures: Vec<ExpectedFigure>,
    pub action_items: Vec<ExpectedAction>,
    pub decisions: Vec<ExpectedDecision>,
    pub traps: Vec<ExpectedTrap>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
pub struct ExpectedFigure {
    pub fact_id: String,
    pub claim: String,
    pub file: String,
    pub locator: GoldLocator,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
pub struct ExpectedAction {
    pub owner: String,
    pub task: String,
    /// ISO date.
    pub due: String,
    pub span: GoldSpan,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
pub struct ExpectedDecision {
    pub quote: String,
    pub span: GoldSpan,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
pub struct ExpectedTrap {
    pub trap_id: String,
    pub kind: TrapKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claim: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
pub struct PageRecord {
    pub page_id: String,
    pub origin: Origin,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_url: Option<String>,
    pub licence: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retrieved_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    pub category: String,
    /// Set exactly for synthetic pages.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seed: Option<u64>,
    /// Not produced yet.
    pub pending: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub degradation: Option<Degradation>,
    pub dpi: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub truth: Option<PageTruth>,
    /// A file in the private bench directory.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub truth_ref: Option<String>,
    /// Pseudonymous ids.
    pub annotators: Vec<String>,
    /// `headline`, `control` or `stress`.
    pub split: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
pub struct Degradation {
    pub ops: Vec<String>,
    pub seed: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
pub struct PageTruth {
    pub text: String,
    pub lines: Vec<TruthLine>,
    /// HTML.
    pub tables: Vec<String>,
    pub names: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
pub struct TruthLine {
    pub xywh: [u32; 4],
    pub text: String,
}

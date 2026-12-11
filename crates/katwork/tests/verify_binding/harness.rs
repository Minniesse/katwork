//! Helpers for the claim-binding corpus: the fixtures of `verify_numbers.rs` plus the `Want`
//! kinds a corpus row can ask for. Only the public `verify` re-exports are used.
use katwork::docs::{CellFacts, CellKind};
use katwork::evidence::claim::{ClaimKind, Derive, DeriveOp};
use katwork::evidence::codes::CODES;
use katwork::evidence::scan_ctx;
use katwork::evidence::verify::{
    Basis, CheckMethod, CheckOutcome, CheckVerdict, ClaimInput, ClaimStatus, RefQuality,
    ResolvedRef, check_claim, roll_up,
};

/// A full-quality ref whose quote is the first occurrence of `exact` in `block`.
pub fn in_block(exact: &str, block: &str) -> ResolvedRef {
    let chars: Vec<char> = block.chars().collect();
    let needle: Vec<char> = exact.chars().collect();
    let start = (0..=chars.len().saturating_sub(needle.len()))
        .find(|&i| chars[i..].starts_with(&needle))
        .unwrap_or_else(|| panic!("{exact:?} not in {block:?}"));
    ResolvedRef::Ok {
        exact: exact.into(),
        block_text: block.into(),
        quote_start: start as u32,
        quote_end: (start + needle.len()) as u32,
        unit_context: None,
        cell: None,
        sheet: None,
        quality: RefQuality::Full,
    }
}

/// A full-quality ref that quotes its whole block.
pub fn q(text: &str) -> ResolvedRef {
    in_block(text, text)
}

pub fn facts(kind: CellKind, cached: Option<&str>) -> CellFacts {
    CellFacts {
        kind,
        cached: cached.map(Into::into),
        displayed: cached.map(Into::into),
        formula: None,
        number_format: None,
        date1904: false,
        hidden: false,
        row_header: None,
        col_header: None,
        header_unit: None,
        cache_untrusted: false,
    }
}

/// A full-quality cell ref quoting `quote`, its whole block.
pub fn cell_quoting(quote: &str, c: CellFacts) -> ResolvedRef {
    let mut r = q(quote);
    if let ResolvedRef::Ok { cell, .. } = &mut r {
        *cell = Some(c);
    }
    r
}

pub fn number_cell(cached: &str) -> CellFacts {
    facts(CellKind::Number, Some(cached))
}

pub fn row(mut c: CellFacts, header: &str) -> CellFacts {
    c.row_header = Some(header.into());
    c
}

pub fn fmt(mut c: CellFacts, format: &str) -> CellFacts {
    c.number_format = Some(format.into());
    c
}

pub fn claim(kind: ClaimKind, text: &str, refs: Vec<ResolvedRef>) -> ClaimInput {
    ClaimInput {
        kind,
        text: text.into(),
        cited: !refs.is_empty(),
        derive: None,
        refs,
    }
}

/// A number claim against a block it quotes whole.
pub fn number(text: &str, src: &str) -> ClaimInput {
    claim(ClaimKind::Number, text, vec![q(src)])
}

/// A number claim against a quote cut out of a block.
pub fn number_in(text: &str, exact: &str, block: &str) -> ClaimInput {
    claim(ClaimKind::Number, text, vec![in_block(exact, block)])
}

/// A date claim against a block it quotes whole.
pub fn date(text: &str, src: &str) -> ClaimInput {
    claim(ClaimKind::Date, text, vec![q(src)])
}

/// A derived number claim; `args` are `0..n` in ref order.
pub fn derived(text: &str, op: DeriveOp, refs: Vec<ResolvedRef>) -> ClaimInput {
    let args = (0..refs.len() as u8).collect();
    ClaimInput {
        derive: Some(Derive { op, args }),
        ..claim(ClaimKind::Number, text, refs)
    }
}

/// What a corpus row must produce.
#[derive(Debug, Clone, Copy)]
pub enum Want {
    /// Roll-up `(Passed, "checked")`, and a check of this method is `Supported` with this basis.
    Pass(CheckMethod, Basis),
    /// Roll-up `(Unverified, code)`, and no figure check is `Supported`.
    Held(&'static str),
    /// Roll-up `(Unverified, "qualifier_mismatch")`, and a `Qualifier` check is `Inconclusive`
    /// with `detail.reason` equal to this.
    Joined(&'static str),
    /// Roll-up `(Failed, code)`.
    Fails(&'static str),
    /// A pinned known gap: the roll-up equals this.
    Gap(ClaimStatus, &'static str),
}

pub struct Case {
    pub id: String,
    pub claim: ClaimInput,
    pub want: Want,
    /// The block offsets `detail.owner.value` of the `Supported` number check must have.
    pub owner_value: Option<(u64, u64)>,
}

const FIGURE: [CheckMethod; 4] = [
    CheckMethod::Number,
    CheckMethod::Date,
    CheckMethod::Cell,
    CheckMethod::Arithmetic,
];

fn render(c: &ClaimInput, all: &[CheckOutcome]) -> String {
    let (st, code) = roll_up(c.cited, all);
    let checks: Vec<String> = all
        .iter()
        .filter(|o| o.method != CheckMethod::Resolve && o.method != CheckMethod::Quote)
        .map(|o| format!("{:?}/{:?}/{}/{}", o.method, o.verdict, o.code, o.detail))
        .collect();
    format!("{st:?} {code} :: {}", checks.join(" | "))
}

/// `Ok` when the row meets its want, else the roll-up and every check's method, verdict, code
/// and detail.
pub fn meets(case: &Case) -> Result<(), String> {
    let c = &case.claim;
    let all = check_claim(c, &scan_ctx());
    let (st, code) = roll_up(c.cited, &all);
    let supported_figure = || {
        all.iter()
            .any(|o| FIGURE.contains(&o.method) && o.verdict == CheckVerdict::Supported)
    };
    let ok = match case.want {
        Want::Pass(m, b) => {
            (st, code) == (ClaimStatus::Passed, "checked")
                && all
                    .iter()
                    .any(|o| o.method == m && o.verdict == CheckVerdict::Supported && o.basis == b)
        }
        Want::Held(want) => (st, code) == (ClaimStatus::Unverified, want) && !supported_figure(),
        Want::Joined(reason) => {
            (st, code) == (ClaimStatus::Unverified, "qualifier_mismatch")
                && all.iter().any(|o| {
                    o.method == CheckMethod::Qualifier
                        && o.verdict == CheckVerdict::Inconclusive
                        && o.detail["reason"] == reason
                })
        }
        Want::Fails(want) => (st, code) == (ClaimStatus::Failed, want),
        Want::Gap(s, want) => (st, code) == (s, want),
    };
    let owner_ok = match case.owner_value {
        None => true,
        Some((s, e)) => all.iter().any(|o| {
            o.method == CheckMethod::Number
                && o.verdict == CheckVerdict::Supported
                && o.detail["owner"]["value"] == serde_json::json!([s, e])
        }),
    };
    if ok && owner_ok {
        Ok(())
    } else {
        Err(format!(
            "{}: want {:?} owner {:?}, got {}",
            case.id,
            case.want,
            case.owner_value,
            render(c, &all)
        ))
    }
}

/// Every code a check of this row emits is a known code.
pub fn unknown_codes(c: &ClaimInput) -> Vec<&'static str> {
    check_claim(c, &scan_ctx())
        .iter()
        .map(|o| o.code)
        .filter(|code| !CODES.contains(code))
        .collect()
}

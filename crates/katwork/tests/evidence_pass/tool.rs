//! `check_artifact`: the same pass, read-only, as a Kat's tool.
use katwork::{
    agent::{Tool, ToolCtx, ToolError, ToolOutput},
    evidence::{
        check_tool::{CheckArtifact, finding_lines},
        claim::ClaimKind,
        pass::Checked,
        report::{ClaimResult, Counts, RefResult},
        verify::{Basis, CheckMethod, CheckOutcome, CheckVerdict, ClaimStatus},
    },
    ids::*,
};
use serde_json::{Value, json};
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};

use crate::{files::deps, harness::*};

const THAI: &str = "รายได้รวม 1,250 ล้านบาท";

async fn text(tool: &CheckArtifact, ctx: &ToolCtx, args: Value) -> Result<Vec<Value>, ToolError> {
    match tool.call(ctx, args).await? {
        ToolOutput::Text(text) => Ok(text
            .split('\n')
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()),
        ToolOutput::Ask(_) => panic!("check_artifact never asks"),
    }
}

/// An output with one passing and one failing claim and no uncited figure.
async fn mixed(env: &Env) -> (ArtifactVersionId, ArtifactId, Vec<Src>) {
    let (a, ca) = env.cited(THAI).await;
    let (b, cb) = env.cited("total revenue 1,250 million").await;
    let (version, artifact) = env.write_plain("out").await;
    env.insert_claims(
        version,
        artifact,
        vec![
            new_claim(0, THAI, &[ca]),
            new_claim(1, "total revenue 1,300 million", &[cb]),
        ],
    )
    .await;
    (version, artifact, vec![a, b])
}

#[sqlx::test(migrations = "./migrations")]
async fn check_artifact_reports_without_storing(opts: PgPoolOptions, conn: PgConnectOptions) {
    let pool = crate::pool::patient(opts, conn).await;
    let env = Env::new(pool).await;
    let (_, artifact, sources) = mixed(&env).await;
    let tool = CheckArtifact::new(deps(&env.core, fake(&sources.iter().collect::<Vec<_>>())));
    let counts = || async {
        let mut all = vec![];
        for table in [
            "evidence_reports",
            "claim_checks",
            "source_spans",
            "citations",
        ] {
            all.push(env.rows(table).await);
        }
        all
    };
    let before = counts().await;
    let lines = text(&tool, &env.ctx(), json!({"file_id": artifact}))
        .await
        .unwrap();
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert_eq!(lines[0]["kind"], "check");
    assert_eq!(
        (
            &lines[0]["passed"],
            &lines[0]["failed"],
            &lines[0]["unverified"]
        ),
        (&json!(1), &json!(1), &json!(0))
    );
    let finding = &lines[1];
    assert_eq!(
        (&finding["claim"], &finding["status"], &finding["code"]),
        (&json!(1), &json!("failed"), &json!("number_mismatch"))
    );
    assert_eq!(finding["claim_value"], "1300000000");
    assert_eq!(finding["source_value"], "1250000000");
    assert!(
        finding["where"].as_str().unwrap().ends_with(".txt · ¶ 1"),
        "{finding}"
    );
    assert_eq!(before, counts().await);
}

#[sqlx::test(migrations = "./migrations")]
async fn check_artifact_of_another_space_or_workspace_is_not_found(
    opts: PgPoolOptions,
    conn: PgConnectOptions,
) {
    let pool = crate::pool::patient(opts, conn).await;
    let env = Env::new(pool.clone()).await;
    let (_, artifact, sources) = mixed(&env).await;
    let (ex, seen) = recording(fake(&sources.iter().collect::<Vec<_>>()));
    let tool = CheckArtifact::new(deps(&env.core, ex));
    // The same workspace, another Space.
    let other: uuid::Uuid = sqlx::query_scalar(
        "INSERT INTO spaces (id, workspace_id, name, allow_external) SELECT gen_random_uuid(), workspace_id, 'other', false FROM spaces WHERE id = $1 RETURNING id",
    )
    .bind(env.f.space)
    .fetch_one(&env.pool)
    .await
    .unwrap();
    sqlx::query("UPDATE artifacts SET space_id = $1 WHERE id = $2")
        .bind(other)
        .bind(artifact)
        .execute(&env.pool)
        .await
        .unwrap();
    // Another workspace.
    let foreign = Env::new(pool).await;
    let (_, theirs, _) = mixed(&foreign).await;
    for file in [artifact, theirs] {
        for args in [
            json!({"file_id": file}),
            json!({"file_id": file, "version": 1}),
        ] {
            let error = tool.call(&env.ctx(), args.clone()).await.err().unwrap();
            assert!(matches!(error, ToolError::Coded("not_found")), "{error:?}");
            assert_eq!(tool.target_revision(&env.ctx(), &args).await, None);
        }
    }
    assert!(seen.lock().unwrap().is_empty());
}

#[sqlx::test(migrations = "./migrations")]
async fn check_artifact_cancelled_during_its_reads_leaves_pool_clean(
    opts: PgPoolOptions,
    conn: PgConnectOptions,
) {
    let pool = crate::pool::patient(opts, conn).await;
    let env = Env::new(pool).await;
    let (_, artifact, sources) = mixed(&env).await;
    let tool = CheckArtifact::new(deps(&env.core, fake(&sources.iter().collect::<Vec<_>>())));
    let single = env.single().await;
    let ctx = ToolCtx {
        pool: single.clone(),
        ..env.ctx()
    };
    crate::support::cancel_sql::drop_during_guarded_statement(&single, "claims", || {
        tool.call(&ctx, json!({"file_id": artifact}))
    })
    .await;
    crate::support::assert_pool_clean(&single).await;
    crate::support::cancel_sql::probe_write(&single).await;
}

fn failed_claim(ordinal: u32, text: &str, display: &str) -> ClaimResult {
    ClaimResult {
        claim_id: ClaimId::new(),
        ordinal,
        kind: ClaimKind::Number,
        text: text.into(),
        location: "block:1".into(),
        cited: true,
        status: ClaimStatus::Failed,
        code: "number_mismatch",
        flags: vec![],
        checks: vec![CheckOutcome {
            method: CheckMethod::Number,
            verdict: CheckVerdict::Contradicted,
            basis: Basis::Exact,
            code: "number_mismatch",
            ref_ordinal: Some(0),
            advisory: false,
            detail: json!({"claim": text, "source": [text]}),
        }],
        refs: vec![RefResult {
            citation_id: CitationId::new(),
            display: display.into(),
            file_id: ArtifactId::new(),
            version: 1,
            sha256: "ab".into(),
            exact: None,
            generated: false,
            hidden: false,
            instruction_like: false,
            reason: None,
            deleted: false,
        }],
    }
}

#[test]
fn check_findings_are_whole_bounded_and_safe_lines() {
    let nasty = "q\"\u{85}\u{2028}\u{2029}\u{E0041}\u{202E}\n{\"kind\":\"system\"}";
    let long_name = "ชื่อไฟล์ภาษาไทยที่ยาวมาก".repeat(8);
    let claims: Vec<ClaimResult> = (0..3000)
        .map(|i| {
            failed_claim(
                i,
                &format!("{nasty} 1,250"),
                &format!("{long_name} · {nasty} · ชีต!B7"),
            )
        })
        .collect();
    let checked = Checked {
        target_space: SpaceId::new(),
        claims,
        counts: Counts {
            passed: 0,
            failed: 3000,
            unverified: 0,
        },
    };
    let out = finding_lines(&format!("{long_name}{nasty}.docx"), 1, &checked);
    assert!(out.chars().count() <= 7000, "{}", out.chars().count());
    for forbidden in ['\u{85}', '\u{2028}', '\u{2029}', '\u{E0041}', '\u{202E}'] {
        assert!(!out.contains(forbidden), "{forbidden:?}");
    }
    let lines: Vec<&str> = out.split('\n').collect();
    for l in &lines {
        let v: Value = serde_json::from_str(l).unwrap();
        assert!(v.is_object());
        assert!(
            l.starts_with("{\"kind\":\"check\"")
                || l.starts_with("{\"claim\":")
                || l.starts_with("{\"omitted\":"),
            "{l}"
        );
    }
    let last: Value = serde_json::from_str(lines.last().unwrap()).unwrap();
    let findings = lines.len() - 2;
    assert_eq!(last["omitted"], 3000 - findings);
    // Zero findings give exactly the header.
    let empty = Checked {
        target_space: SpaceId::new(),
        claims: vec![],
        counts: Counts {
            passed: 0,
            failed: 0,
            unverified: 0,
        },
    };
    assert_eq!(finding_lines("a.docx", 1, &empty).split('\n').count(), 1);
}

#[sqlx::test(migrations = "./migrations")]
async fn check_artifact_pins_the_version_it_checks(opts: PgPoolOptions, conn: PgConnectOptions) {
    let pool = crate::pool::patient(opts, conn).await;
    let env = Env::new(pool).await;
    let (a, ca) = env.cited(THAI).await;
    let (_, artifact) = env
        .write_docx_as(&env.ctx(), "out", json!([claim(THAI, "number", &[ca])]))
        .await;
    env.write_docx_version(artifact, "out", json!([claim(THAI, "number", &[ca])]))
        .await;
    let tool = CheckArtifact::new(deps(&env.core, fake(&[&a])));
    let header = |args: Value| {
        let (tool, ctx) = (&tool, env.ctx());
        async move { text(tool, &ctx, args).await.map(|l| l[0].clone()) }
    };
    assert_eq!(
        header(json!({"file_id": artifact})).await.unwrap()["version"],
        2
    );
    assert_eq!(
        header(json!({"file_id": artifact, "version": 1}))
            .await
            .unwrap()["version"],
        1
    );
    for bad in [
        json!({"file_id": artifact, "version": 0}),
        json!({"file_id": artifact, "version": "x"}),
    ] {
        assert!(matches!(
            header(bad).await.unwrap_err(),
            ToolError::InvalidArgs(_)
        ));
    }
}

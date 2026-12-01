//! The comparison cap: 500 claims are compared, the rest are marked, and a source is read once.
use katwork::{
    evidence::{
        claim::{ClaimKind, NewClaim},
        pass,
    },
    ids::*,
};
use serde_json::json;
use sqlx::PgPool;

use crate::harness::*;

fn new_claim(ordinal: u32, text: &str, cite: &[CitationId]) -> NewClaim {
    NewClaim {
        ordinal,
        kind: if cite.is_empty() {
            ClaimKind::Fact
        } else {
            ClaimKind::Number
        },
        text: text.into(),
        location: format!("block:{ordinal}"),
        cited: !cite.is_empty(),
        derive: None,
        cite: cite.to_vec(),
    }
}

/// `count` claims: even ordinals uncited, odd ones citing one of two spans of source A, and
/// the last one (when it is even) citing source B.
async fn fixture(env: &Env, count: u32) -> (ArtifactVersionId, Src, Src) {
    let a = env
        .src(
            "a.txt",
            vec![
                crate::files::text_block(1, "รายได้รวม 1,250 ล้านบาท"),
                crate::files::text_block(2, "ต้นทุนรวม 800 ล้านบาท"),
            ],
        )
        .await;
    let b = env.text_src("รายได้รวม 1,250 ล้านบาท").await;
    let (c1, c2) = (
        env.cite_span(a.spans[0]).await,
        env.cite_span(a.spans[1]).await,
    );
    let cb = env.cite_span(b.spans[0]).await;
    let (version, artifact) = env.write_plain("out").await;
    let claims = (0..count)
        .map(|i| {
            if i == 500 {
                new_claim(i, "รายได้รวม 1,250 ล้านบาท", &[cb])
            } else if i % 2 == 0 {
                new_claim(i, &format!("note {i}"), &[])
            } else if i % 4 == 1 {
                new_claim(i, "รายได้รวม 1,250 ล้านบาท", &[c1])
            } else {
                new_claim(i, "ต้นทุนรวม 800 ล้านบาท", &[c2])
            }
        })
        .collect();
    env.insert_claims(version, artifact, claims).await;
    (version, a, b)
}

#[sqlx::test(migrations = "./migrations")]
async fn all_claims_survive_cap_and_repeated_sources_extract_once(pool: PgPool) {
    let env = Env::new(pool).await;
    let (version, a, b) = fixture(&env, 501).await;
    let (ex, seen) = recording(fake(&[&a, &b]));
    pass::verify_version(&env.env(&ex), version).await.unwrap();
    let seen = seen.lock().unwrap().clone();
    assert_eq!(seen, [sha_of(&a.bytes)]);
    let report = env.report_json(version).await;
    let claims = report["claims"].as_array().unwrap();
    assert_eq!(claims.len(), 501);
    let tail = &claims[500];
    assert_eq!(
        (&tail["status"], &tail["code"]),
        (&json!("unverified"), &json!("claim_cap"))
    );
    assert_eq!(tail["checks"], json!([]));
    assert_eq!(tail["refs"][0]["reason"], "claim_cap");
    assert!(tail["refs"][0]["exact"].is_null());
    let missing = report["missing"].as_array().unwrap();
    assert!(missing.contains(&json!(500)));
    for even in (0..500).step_by(2) {
        assert!(missing.contains(&json!(even)), "{even}");
    }
    let counts = &report["counts"];
    let total = counts["passed"].as_u64().unwrap()
        + counts["failed"].as_u64().unwrap()
        + counts["unverified"].as_u64().unwrap();
    assert_eq!(total, 501);
    let tail_id: uuid::Uuid = sqlx::query_scalar(
        "SELECT id FROM claims WHERE artifact_version_id = $1 AND ordinal = 500",
    )
    .bind(version)
    .fetch_one(&env.pool)
    .await
    .unwrap();
    let stored: i64 = sqlx::query_scalar("SELECT count(*) FROM claim_checks WHERE claim_id = $1")
        .bind(tail_id)
        .fetch_one(&env.pool)
        .await
        .unwrap();
    assert_eq!(stored, 0);
}

#[sqlx::test(migrations = "./migrations")]
async fn claim_499_is_compared_when_there_are_500(pool: PgPool) {
    let env = Env::new(pool).await;
    let (version, a, b) = fixture(&env, 500).await;
    let ex = fake(&[&a, &b]);
    pass::verify_version(&env.env(&ex), version).await.unwrap();
    let report = env.report_json(version).await;
    let claims = report["claims"].as_array().unwrap();
    assert!(!claims[499]["checks"].as_array().unwrap().is_empty());
    assert!(claims.iter().all(|c| c["code"] != "claim_cap"));
}

#[sqlx::test(migrations = "./migrations")]
async fn sixty_thousand_claims_are_all_reported(pool: PgPool) {
    let env = Env::new(pool).await;
    let (version, artifact) = env.write_plain("out").await;
    let claims = (0..60_000)
        .map(|i| new_claim(i, &format!("n {i}"), &[]))
        .collect();
    env.insert_claims(version, artifact, claims).await;
    let ex = fake(&[]);
    pass::verify_version(&env.env(&ex), version).await.unwrap();
    let report = env.report_json(version).await;
    assert_eq!(report["claims"].as_array().unwrap().len(), 60_000);
    assert_eq!(report["counts"]["unverified"], 60_000);
    assert_eq!(report["missing"].as_array().unwrap().len(), 60_000);
    assert_eq!(env.rows("claim_checks").await, 0);
    let claims = report["claims"].as_array().unwrap();
    assert!(claims[..500].iter().all(|c| c["code"] == "uncited"));
    assert!(claims[500..].iter().all(|c| c["code"] == "claim_cap"));
}

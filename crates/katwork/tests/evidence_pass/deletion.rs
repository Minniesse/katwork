//! A pass and a deletion: nothing of a deleted file is read, stored or shown.
use std::sync::Arc;

use katwork::{
    evidence::{
        claim::{ClaimKind, NewClaim},
        pass,
    },
    ids::*,
};
use serde_json::{Value, json};
use sqlx::PgPool;

use crate::harness::*;

const THAI: &str = "รายได้รวม 1,250 ล้านบาท";
const MARK: &str = "KW-MARK-RACE-2T 1,250 ล้านบาท";

fn gate() -> pass::test_hooks::Gate {
    pass::test_hooks::Gate {
        reached: Arc::new(tokio::sync::Notify::new()),
        release: Arc::new(tokio::sync::Notify::new()),
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn pass_of_a_deleted_output_stores_nothing(pool: PgPool) {
    let env = Env::new(pool).await;
    let (src, cite) = env.cited(THAI).await;
    let ex = fake(&[&src]);
    // (a) deleted before the pass
    let version = env
        .write_docx_claims("a", json!([claim(THAI, "number", &[cite])]))
        .await;
    env.delete(env.artifact_of(version).await).await;
    assert_eq!(
        pass::verify_version(&env.env(&ex), version)
            .await
            .unwrap_err()
            .code(),
        "not_found"
    );
    // (b) deleted after the sources were read
    let version = env
        .write_docx_claims("b", json!([claim(THAI, "number", &[cite])]))
        .await;
    let artifact = env.artifact_of(version).await;
    let g = gate();
    let run = async {
        let e = env.env(&ex);
        pass::test_hooks::pause_after_step_2(g.clone(), pass::verify_version(&e, version)).await
    };
    let remove = async {
        g.reached.notified().await;
        env.delete(artifact).await;
        g.release.notify_one();
    };
    let (result, ()) = tokio::join!(run, remove);
    assert_eq!(result.unwrap_err().code(), "not_found");
    assert_eq!(env.rows("evidence_reports").await, 0);
    assert_eq!(env.rows("claim_checks").await, 0);
    assert!(
        pass::verify_run(&env.env(&ex), RunId(env.f.run))
            .await
            .unwrap()
            .is_empty()
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn deleted_source_is_never_read(pool: PgPool) {
    let env = Env::new(pool).await;
    let (src, cite) = env.cited(THAI).await;
    let version = env
        .write_docx_claims("out", json!([claim(THAI, "number", &[cite])]))
        .await;
    env.delete(src.file.id).await;
    let (ex, seen) = recording(fake(&[&src]));
    pass::verify_version(&env.env(&ex), version).await.unwrap();
    assert!(!seen.lock().unwrap().contains(&sha_of(&src.bytes)));
    let report = env.report_json(version).await;
    let claim = Env::by_text(&report, "[deleted]");
    assert_eq!(claim["code"], "source_deleted");
    assert_eq!(claim["status"], "unverified");
}

#[sqlx::test(migrations = "./migrations")]
async fn mixed_refs_with_a_deleted_source_are_source_deleted(pool: PgPool) {
    let env = Env::new(pool).await;
    let (live, ca) = env.cited("total revenue 1,250 million").await;
    let (gone, cs) = env.cited("total revenue 1,250 million").await;
    let version = env
        .write_docx_claims(
            "out",
            json!([claim("total revenue 1,300 million", "number", &[ca, cs])]),
        )
        .await;
    env.delete(gone.file.id).await;
    let ex = fake(&[&live, &gone]);
    pass::verify_version(&env.env(&ex), version).await.unwrap();
    let report = env.report_json(version).await;
    let claim = Env::by_text(&report, "[deleted]");
    assert_eq!(
        (&claim["status"], &claim["code"]),
        (&json!("unverified"), &json!("source_deleted"))
    );
    assert_eq!(claim["flags"], json!([]));
    let row: (String, Option<i32>, Value, String) = sqlx::query_as(
        "SELECT method, ref_ordinal, detail, code FROM claim_checks k JOIN claims c ON c.id = k.claim_id
         WHERE c.artifact_version_id = $1 AND c.ordinal = $2",
    )
    .bind(version)
    .bind(claim["ordinal"].as_i64().unwrap() as i32)
    .fetch_one(&env.pool)
    .await
    .unwrap();
    assert_eq!(
        row,
        (
            "resolve".into(),
            Some(1),
            json!({"redacted": true}),
            "source_deleted".into()
        )
    );
    let refs = claim["refs"].as_array().unwrap();
    assert!(refs.iter().all(|r| r["exact"].is_null()));
    assert_eq!(refs[1]["display"], "");
}

#[sqlx::test(migrations = "./migrations")]
async fn pass_racing_a_deletion_stores_no_text_of_it(pool: PgPool) {
    for after_step_1 in [false, true] {
        let pool = pool.clone();
        racing(pool, after_step_1).await;
        // each run uses a fresh fixture in the same database
    }
}

async fn racing(pool: PgPool, after_step_1: bool) {
    let env = Env::new(pool).await;
    let (s, cs) = env.cited(MARK).await;
    let (a, ca) = env.cited(THAI).await;
    let (version, artifact) = env.write_plain("out").await;
    let mut claims = vec![
        new_claim(0, MARK, &[cs]),
        new_claim(1, "alpha and beta", &[ca, cs]),
        new_claim(2, THAI, &[ca]),
    ];
    for i in 3..=500 {
        claims.push(new_claim(i, &format!("filler {i}"), &[]));
    }
    claims.push(new_claim(501, "tail", &[cs]));
    env.insert_claims(version, artifact, claims).await;
    let (ex, seen) = recording(fake(&[&s, &a]));
    let g = gate();
    let e = env.env_bare(&ex);
    let run = async {
        if after_step_1 {
            pass::test_hooks::pause_after_step_1(g.clone(), pass::verify_version(&e, version)).await
        } else {
            pass::test_hooks::pause_after_step_2(g.clone(), pass::verify_version(&e, version)).await
        }
    };
    let remove = async {
        g.reached.notified().await;
        env.delete(s.file.id).await;
        g.release.notify_one();
    };
    let (result, ()) = tokio::join!(run, remove);
    result.unwrap();
    let report = env.report_json(version).await;
    for ordinal in [0, 1, 501] {
        let claim = Env::claim_of(&report, ordinal);
        assert_eq!(claim["text"], "[deleted]", "{ordinal}");
        assert_eq!(claim["code"], "source_deleted", "{ordinal}");
        assert_eq!(claim["flags"], json!([]));
        for r in claim["refs"].as_array().unwrap() {
            if r["fileId"] == json!(s.file.id) {
                assert!(r["exact"].is_null());
                assert_eq!(r["display"], "");
                assert!(r["citationId"].is_string() && r["sha256"].is_string());
            }
        }
    }
    let ok = Env::claim_of(&report, 2);
    assert_eq!(ok["status"], "passed");
    assert!(ok["refs"][0]["exact"].is_string());
    let in_reports: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM evidence_reports WHERE report::text LIKE '%KW-MARK-RACE-2T%'",
    )
    .fetch_one(&env.pool)
    .await
    .unwrap();
    let in_checks: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM claim_checks WHERE detail::text LIKE '%KW-MARK-RACE-2T%'",
    )
    .fetch_one(&env.pool)
    .await
    .unwrap();
    assert_eq!((in_reports, in_checks), (0, 0));
    let redacted: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM claim_checks k JOIN claims c ON c.id = k.claim_id
         WHERE c.artifact_version_id = $1 AND c.ordinal IN (0, 1, 501) AND k.detail <> '{\"redacted\": true}'::jsonb",
    )
    .bind(version)
    .fetch_one(&env.pool)
    .await
    .unwrap();
    assert_eq!(redacted, 0);
    if after_step_1 {
        assert!(!seen.lock().unwrap().contains(&sha_of(&s.bytes)));
    }
}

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

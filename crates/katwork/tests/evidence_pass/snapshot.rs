//! Reload: the messages snapshot carries the evidence cards a job's conclusion published.
use katwork::{
    chat::{Author, NewMessage, message},
    events::{EvidenceEvent, KatworkEvent, log},
    evidence::pass,
    ids::*,
};
use serde_json::json;
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};

use crate::{
    harness::*,
    worker::{Driven, Step, doc, seed, write_once},
};

const THAI: &str = "รายได้รวม 1,250 ล้านบาท";

fn kat_reply(env: &Env, job: Uuid, body: &str) -> NewMessage {
    NewMessage {
        id: None,
        author: Author::Kat(KatId(env.f.kat)),
        body: body.into(),
        client_msg_id: None,
        idempotency_key: Some(format!("test:{body}")),
        synthetic: false,
        stopped: false,
        question: None,
        meta: None,
        job_id: Some(JobId(job)),
    }
}

use uuid::Uuid;

#[sqlx::test(migrations = "./migrations")]
async fn snapshot_carries_evidence_cards(opts: PgPoolOptions, conn: PgConnectOptions) {
    let pool = crate::pool::patient(opts, conn).await;
    let s = seed(pool.clone()).await;
    let cite = s.cite;
    let steps = vec![
        Step::Write(Box::new(move |_| {
            doc("a.docx", vec![claim(THAI, "number", &[cite])])
        })),
        Step::Write(Box::new(|file| {
            let mut args = doc("a.docx", vec![json!("งบประมาณ 3,450 บาท")]);
            args["file_id"] = json!(file.unwrap());
            args
        })),
        Step::Write(Box::new(|_| {
            doc("b.docx", vec![json!("งบประมาณ 3,450 บาท")])
        })),
        Step::Answer,
    ];
    let (status, _) = s.run(fake_over_real(&[&s.src]), Driven::new(steps)).await;
    assert_eq!(status, "ready");
    let env = &s.env;
    let stored: Vec<EvidenceEvent> = s
        .events("katwork.evidence")
        .await
        .into_iter()
        .map(|(_, e)| serde_json::from_value(e["value"].clone()).unwrap())
        .collect();
    assert_eq!(stored.len(), 2);
    // A second job's reply in the same thread, which published nothing.
    let other = env.other_job().await;
    {
        let mut conn = pool.acquire().await.unwrap();
        message::append(
            &mut conn,
            &env.tenant,
            ThreadId(env.f.thread),
            kat_reply(env, other.job_id.0, "other"),
        )
        .await
        .unwrap();
    }
    let page1 = message::list(&pool, &env.tenant, ThreadId(env.f.thread), None, 50)
        .await
        .unwrap();
    let reply = page1
        .messages
        .iter()
        .find(|m| m.job_id == Some(JobId(env.f.job)) && matches!(m.author, Author::Kat(_)))
        .unwrap();
    assert_eq!(reply.evidence, stored);
    let user = page1
        .messages
        .iter()
        .find(|m| matches!(m.author, Author::User(_)))
        .unwrap();
    assert!(user.evidence.is_empty());
    assert!(
        serde_json::to_value(user)
            .unwrap()
            .get("evidence")
            .is_none()
    );
    let second = page1.messages.iter().find(|m| m.body == "other").unwrap();
    assert!(second.evidence.is_empty());
    // A later event for the same version replaces its card; the cursor moves with it.
    let mut newer = stored[0].clone();
    newer.passed = Some(99);
    let mut tx = pool.begin().await.unwrap();
    log::append(
        &mut tx,
        WorkspaceId(env.f.workspace),
        ThreadId(env.f.thread),
        Some(newer.run_id),
        &KatworkEvent::Evidence(newer.clone()).into(),
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let page2 = message::list(&pool, &env.tenant, ThreadId(env.f.thread), None, 50)
        .await
        .unwrap();
    let reply = page2
        .messages
        .iter()
        .find(|m| m.job_id == Some(JobId(env.f.job)) && matches!(m.author, Author::Kat(_)))
        .unwrap();
    assert_eq!(reply.evidence.len(), 2);
    assert_eq!(reply.evidence[0], newer);
    assert!(page2.event_seq > page1.event_seq);
    let newest: i64 = sqlx::query_scalar(
        "SELECT max(seq) FROM events WHERE thread_id = $1 AND kind = 'katwork.evidence'",
    )
    .bind(env.f.thread)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(newest <= page2.event_seq.0);
}

#[sqlx::test(migrations = "./migrations")]
async fn report_of_an_abandoned_run_shows_no_card(opts: PgPoolOptions, conn: PgConnectOptions) {
    let pool = crate::pool::patient(opts, conn).await;
    let env = Env::new(pool.clone()).await;
    let (src, cite) = env.cited(THAI).await;
    let version = env
        .write_docx_claims("out", json!([claim(THAI, "number", &[cite])]))
        .await;
    let ex = fake(&[&src]);
    pass::verify_version(&env.env(&ex), version).await.unwrap();
    assert_eq!(
        env.rows("evidence_reports WHERE job_id IS NOT NULL").await,
        1
    );
    let mut conn = pool.acquire().await.unwrap();
    message::append(
        &mut conn,
        &env.tenant,
        ThreadId(env.f.thread),
        kat_reply(&env, env.f.job, "abandoned"),
    )
    .await
    .unwrap();
    drop(conn);
    let page = message::list(&pool, &env.tenant, ThreadId(env.f.thread), None, 50)
        .await
        .unwrap();
    let reply = page
        .messages
        .iter()
        .find(|m| m.body == "abandoned")
        .unwrap();
    assert!(reply.evidence.is_empty());
}

#[sqlx::test(migrations = "./migrations")]
async fn an_event_published_after_the_cursor_is_not_in_the_page(
    opts: PgPoolOptions,
    conn: PgConnectOptions,
) {
    let pool = crate::pool::patient(opts, conn).await;
    use katwork::chat::message::test_hooks::{Gate, pause_after_cursor};
    let s = seed(pool.clone()).await;
    let (status, _) = s
        .run(fake_over_real(&[&s.src]), Driven::new(write_once(s.cite)))
        .await;
    assert_eq!(status, "ready");
    let env = &s.env;
    let stored: Vec<EvidenceEvent> = s
        .events("katwork.evidence")
        .await
        .into_iter()
        .map(|(_, e)| serde_json::from_value(e["value"].clone()).unwrap())
        .collect();
    let gate = Gate {
        reached: std::sync::Arc::new(tokio::sync::Notify::new()),
        release: std::sync::Arc::new(tokio::sync::Notify::new()),
    };
    let listing = pause_after_cursor(
        gate.clone(),
        message::list(&pool, &env.tenant, ThreadId(env.f.thread), None, 50),
    );
    let publish = async {
        gate.reached.notified().await;
        let mut newer = stored[0].clone();
        newer.passed = Some(99);
        let mut tx = pool.begin().await.unwrap();
        log::append(
            &mut tx,
            WorkspaceId(env.f.workspace),
            ThreadId(env.f.thread),
            Some(newer.run_id),
            &KatworkEvent::Evidence(newer).into(),
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();
        gate.release.notify_one();
    };
    let (page, ()) = tokio::join!(listing, publish);
    let page = page.unwrap();
    let reply = page
        .messages
        .iter()
        .find(|m| matches!(m.author, Author::Kat(_)))
        .unwrap();
    assert_eq!(
        reply.evidence, stored,
        "a card newer than the cursor was shown"
    );
}

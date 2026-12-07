//! The worker's pass and the job's conclusion: a job that wrote files ends `ready`, and its
//! evidence events are published before `RUN_FINISHED`.
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use std::{
    sync::{Arc, LazyLock, Mutex},
    time::Duration,
};

use async_trait::async_trait;
use futures::{StreamExt, stream::BoxStream};
use katwork::{
    agent::{ExtractFn, Initiator},
    docs::{DocError, MediaKind},
    events::EvidenceEvent,
    ids::*,
    jobs::{RouteRule, Routing, TaskInput, worker},
    models::*,
};
use serde_json::{Value, json};
use sqlx::{PgPool, types::Json};

use crate::harness::*;

const TTL: Duration = Duration::from_secs(60);
const THAI: &str = "รายได้รวม 1,250 ล้านบาท";

fn registry(provider: Arc<dyn ModelProvider>) -> Registry {
    Registry::from_entries(vec![(
        ModelEntry {
            provider_id: provider.id().into(),
            model: "test".into(),
            tier: katwork::types::ModelTier::Standard,
            capabilities: provider.capabilities(),
            max_output_tokens: 4096,
            temperature: None,
            price: None,
            timeouts: ModelTimeouts {
                first_chunk: Duration::from_secs(600),
                idle: Duration::from_secs(600),
                run_wall_clock: Duration::from_secs(600),
            },
        },
        provider,
    )])
}

fn turn(text: &str, calls: Vec<ToolCall>) -> FakeTurn {
    FakeTurn::Chunks(vec![
        ChatChunk::TextDelta(text.into()),
        ChatChunk::Done {
            stop: StopKind::EndTurn,
            turn: AssistantTurn {
                content: text.into(),
                tool_calls: calls,
                replay: None,
            },
        },
    ])
}

fn write_call(id: &str, args: Value) -> ToolCall {
    ToolCall {
        id: id.into(),
        name: "write_docx".into(),
        args_json: args.to_string(),
    }
}

pub fn doc(name: &str, inlines: Vec<Value>) -> Value {
    json!({"name": name, "content": {"title": "รายงาน",
        "blocks": [{"type": "paragraph", "text": inlines}]}})
}

/// One scripted step of `Driven`.
pub enum Step {
    Write(Box<dyn Fn(Option<String>) -> Value + Send + Sync>),
    /// A `check_artifact` call on the file the last write returned.
    Check,
    Answer,
    /// Tells the test the model is asked for its final answer, and gives it only once the test
    /// lets it.
    HoldThenAnswer(Arc<Hold>),
}

/// A pause before the final answer: `reached` is notified when the model is asked, and the
/// answer waits for `release`.
pub struct Hold {
    pub reached: tokio::sync::Notify,
    pub release: tokio::sync::Notify,
}

/// A provider whose writes may need the file id of the previous write's receipt.
pub struct Driven {
    steps: Vec<Step>,
    next: Mutex<usize>,
    requests: Mutex<usize>,
}

impl Driven {
    pub fn new(steps: Vec<Step>) -> Arc<Self> {
        Arc::new(Self {
            steps,
            next: Mutex::new(0),
            requests: Mutex::new(0),
        })
    }
}

#[async_trait]
impl ModelProvider for Driven {
    fn id(&self) -> &str {
        "driven"
    }
    fn capabilities(&self) -> Capabilities {
        Capabilities {
            tools: true,
            residency: Residency::Local,
            synthetic: false,
        }
    }
    async fn stream(
        &self,
        req: ChatRequest,
    ) -> Result<BoxStream<'static, Result<ChatChunk, ModelError>>, ModelError> {
        *self.requests.lock().unwrap() += 1;
        let k = {
            let mut next = self.next.lock().unwrap();
            let k = *next;
            *next += 1;
            k
        };
        let Some(step) = self.steps.get(k) else {
            return Err(ModelError::ProviderUnavailable);
        };
        let last_file = req.messages.iter().rev().find_map(|m| match m {
            ChatMsg::Tool { content, .. } => serde_json::from_str::<Value>(content)
                .ok()
                .and_then(|v| v["file_id"].as_str().map(str::to_owned)),
            _ => None,
        });
        if let Step::HoldThenAnswer(hold) = step {
            hold.reached.notify_one();
            hold.release.notified().await;
        }
        let turn = match step {
            Step::Write(args) => turn("", vec![write_call(&format!("call-{k}"), args(last_file))]),
            Step::Check => turn(
                "",
                vec![ToolCall {
                    id: format!("call-{k}"),
                    name: "check_artifact".into(),
                    args_json: json!({"file_id": last_file}).to_string(),
                }],
            ),
            Step::Answer | Step::HoldThenAnswer(_) => turn("Done", vec![]),
        };
        let FakeTurn::Chunks(chunks) = turn else {
            unreachable!("turns here are chunks")
        };
        Ok(futures::stream::iter(chunks.into_iter().map(Ok)).boxed())
    }
}

pub struct Seed {
    pub env: Env,
    pub src: Src,
    pub cite: CitationId,
}

/// A queued job (nobody has claimed it) whose Kat may call `write_docx`, with one source and a
/// citation of it for the job.
pub async fn seed(pool: PgPool) -> Seed {
    let env = Env::new(pool.clone()).await;
    let (src, cite) = env.cited(THAI).await;
    let f = &env.f;
    sqlx::query("DELETE FROM task_leases WHERE task_id = $1")
        .bind(f.task)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("UPDATE tasks SET state = 'queued', lease_epoch = 0, input = $2 WHERE id = $1")
        .bind(f.task)
        .bind(Json(TaskInput {
            thread_id: ThreadId(f.thread),
            request_message_id: MessageId(f.message),
            actor: UserId(f.user),
            initiator: Initiator::Person,
            routing: Routing {
                rule: RouteRule::Lead,
                ignored: vec![],
            },
        }))
        .execute(&pool)
        .await
        .unwrap();
    // The fixture's historical run is over; the worker starts its own.
    sqlx::query("UPDATE runs SET state='finished', ended_at=clock_timestamp() WHERE id=$1")
        .bind(f.run)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("UPDATE kats SET appearance='{\"avatar\":\"kat\",\"accent\":\"blue\"}', tool_allowlist = ARRAY['write_docx', 'check_artifact'] WHERE id=$1")
        .bind(f.kat)
        .execute(&pool)
        .await
        .unwrap();
    Seed { env, src, cite }
}

impl Seed {
    /// Runs the worker until the job has an outcome, then stops it.
    pub async fn run(
        &self,
        extract: ExtractFn,
        provider: Arc<dyn ModelProvider>,
    ) -> (String, Arc<katwork::runtime::Core>) {
        self.run_alongside(extract, provider, async {}).await
    }

    /// `run`, with `beside` driven concurrently until the job has an outcome.
    pub async fn run_alongside(
        &self,
        extract: ExtractFn,
        provider: Arc<dyn ModelProvider>,
        beside: impl std::future::Future<Output = ()>,
    ) -> (String, Arc<katwork::runtime::Core>) {
        let core = Arc::new(
            katwork::runtime::Core::new(self.env.pool.clone(), self.env.core.config.clone())
                .with_blob_store(self.env.core.blobs.clone())
                .with_docs(self.env.core.docs.clone())
                .with_extract(extract)
                .with_registry(registry(provider)),
        );
        let mut workers = worker::spawn_pool(core.clone(), 1, TTL);
        let deadline = std::time::Instant::now() + Duration::from_secs(120);
        let finished = async {
            loop {
                let status: Option<String> =
                    sqlx::query_scalar("SELECT status FROM jobs WHERE id = $1")
                        .bind(self.env.f.job)
                        .fetch_one(&self.env.pool)
                        .await
                        .unwrap();
                if let Some(s) = status.filter(|s| !matches!(s.as_str(), "queued" | "running")) {
                    return s;
                }
                assert!(
                    std::time::Instant::now() < deadline,
                    "the job never finished"
                );
                // Each pass awaits a query; a yield keeps the loop fair without a clock-sized pause.
                tokio::task::yield_now().await;
            }
        };
        let (status, ()) = tokio::join!(finished, beside);
        core.shutdown.cancel();
        while workers.join_next().await.is_some() {}
        (status, core)
    }

    pub async fn events(&self, kind: &str) -> Vec<(i64, Value)> {
        sqlx::query_as::<_, (i64, Json<Value>)>(
            "SELECT seq, payload FROM events WHERE thread_id = $1 AND payload->>'name' = $2 ORDER BY seq",
        )
        .bind(self.env.f.thread)
        .bind(kind)
        .fetch_all(&self.env.pool)
        .await
        .unwrap()
        .into_iter()
        .map(|(s, p)| (s, p.0))
        .collect()
    }

    async fn seq_of_type(&self, kind: &str) -> i64 {
        sqlx::query_scalar(
            "SELECT min(seq) FROM events WHERE thread_id = $1 AND payload->>'type' = $2",
        )
        .bind(self.env.f.thread)
        .bind(kind)
        .fetch_one(&self.env.pool)
        .await
        .unwrap()
    }
}

pub fn write_once(cite: CitationId) -> Vec<Step> {
    vec![
        Step::Write(Box::new(move |_| {
            doc("a.docx", vec![claim(THAI, "number", &[cite])])
        })),
        Step::Answer,
    ]
}

#[sqlx::test(migrations = "./migrations")]
async fn job_with_an_artifact_ends_ready_with_an_evidence_event(
    opts: PgPoolOptions,
    conn: PgConnectOptions,
) {
    let pool = crate::pool::patient(opts, conn).await;
    let s = seed(pool).await;
    let cite = s.cite;
    let steps = vec![
        Step::Write(Box::new(move |_| {
            doc("a.docx", vec![claim(THAI, "number", &[cite])])
        })),
        Step::Write(Box::new(|file| {
            let mut args = doc("a.docx", vec![json!("งบประมาณ 3,450 บาท")]);
            args["file_id"] = json!(file.expect("the first write's file id"));
            args
        })),
        Step::Write(Box::new(|_| {
            doc("b.docx", vec![json!("งบประมาณ 3,450 บาท")])
        })),
        Step::Answer,
    ];
    let (status, _) = s.run(fake_over_real(&[&s.src]), Driven::new(steps)).await;
    assert_eq!(status, "ready");
    let versions: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM artifact_versions v JOIN runs r ON r.id = v.run_id WHERE r.job_id = $1",
    )
    .bind(s.env.f.job)
    .fetch_one(&s.env.pool)
    .await
    .unwrap();
    assert_eq!(versions, 3);
    let decision = s.events("katwork.decision").await;
    assert_eq!(
        decision.last().unwrap().1["value"]["inputs"]["artifactsCreated"],
        3
    );
    let events = s.events("katwork.evidence").await;
    assert_eq!(events.len(), 2, "{events:?}");
    let values: Vec<EvidenceEvent> = events
        .iter()
        .map(|(_, e)| serde_json::from_value(e["value"].clone()).unwrap())
        .collect();
    let by_name = |name: &str| values.iter().find(|e| e.name == name).unwrap();
    assert_eq!(by_name("a.docx").version, 2);
    assert_eq!(by_name("b.docx").version, 1);
    for e in &values {
        assert!(e.report_id.is_some() && e.passed.is_some() && e.code.is_none());
    }
    let finished = s.seq_of_type("RUN_FINISHED").await;
    let kat_state = s.events("katwork.kat_state").await.last().unwrap().0;
    for (seq, _) in &events {
        assert!(
            *seq < finished && *seq > kat_state,
            "{seq} {kat_state} {finished}"
        );
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn a_deadline_spent_after_the_final_answer_still_ends_ready_with_unavailable_reports(
    opts: PgPoolOptions,
    conn: PgConnectOptions,
) {
    let pool = crate::pool::patient(opts, conn).await;
    let s = seed(pool).await;
    let cite = s.cite;
    // The job has 25 s left when the worker claims it: far more than two writes need.
    sqlx::query(
        "UPDATE jobs SET created_at = clock_timestamp() - interval '575 seconds' WHERE id = $1",
    )
    .bind(s.env.f.job)
    .execute(&s.env.pool)
    .await
    .unwrap();
    let hold = Arc::new(Hold {
        reached: tokio::sync::Notify::new(),
        release: tokio::sync::Notify::new(),
    });
    let steps = vec![
        Step::Write(Box::new(move |_| {
            doc("a.docx", vec![claim(THAI, "number", &[cite])])
        })),
        Step::Write(Box::new(|_| {
            doc("b.docx", vec![json!("งบประมาณ 3,450 บาท")])
        })),
        Step::HoldThenAnswer(hold.clone()),
    ];
    // Both outputs are written and the model is about to answer. The test takes the outputs'
    // table, gives the answer, and lets go only after the job's own deadline has passed (a lower
    // bound only: a slower host just waits longer), so the pass starts with nothing left.
    let beside = async {
        hold.reached.notified().await;
        let (mut holder, _) = lock_table(&s.env, "artifact_versions").await;
        hold.release.notify_one();
        // The database sleeps until the job's deadline: a wait on the condition, not a poll.
        sqlx::query(
            "SELECT pg_sleep(GREATEST(0, EXTRACT(EPOCH FROM created_at + interval '600 seconds' - clock_timestamp()))) FROM jobs WHERE id = $1",
        )
        .bind(s.env.f.job)
        .fetch_one(&s.env.pool)
        .await
        .unwrap();
        sqlx::query("ROLLBACK").execute(&mut holder).await.unwrap();
    };
    // Far above the slow path (the job's 25 s): if the run ends before the final answer, the
    // hold is never reached and the test must fail here, not hang.
    let (status, _) = tokio::time::timeout(
        std::time::Duration::from_secs(300),
        s.run_alongside(fake_over_real(&[&s.src]), Driven::new(steps), beside),
    )
    .await
    .expect("the run never reached its final answer, or the held table was never released");
    assert_eq!(status, "ready");
    let outcomes: Vec<(String, bool)> =
        sqlx::query_as("SELECT outcome, report IS NULL FROM evidence_reports ORDER BY outcome")
            .fetch_all(&s.env.pool)
            .await
            .unwrap();
    assert_eq!(
        outcomes,
        [
            ("unavailable".to_string(), true),
            ("unavailable".to_string(), true)
        ]
    );
    let events = s.events("katwork.evidence").await;
    assert_eq!(events.len(), 2, "{events:?}");
    for (_, e) in &events {
        assert_eq!(e["value"]["outcome"], "unavailable");
    }
    let mut names: Vec<&str> = events
        .iter()
        .map(|(_, e)| e["value"]["name"].as_str().unwrap())
        .collect();
    names.sort_unstable();
    assert_eq!(names, ["a.docx", "b.docx"]);
}

#[sqlx::test(migrations = "./migrations")]
async fn answered_job_without_outputs_has_no_evidence(opts: PgPoolOptions, conn: PgConnectOptions) {
    let pool = crate::pool::patient(opts, conn).await;
    let s = seed(pool).await;
    let (status, _) = s
        .run(fake_over_real(&[&s.src]), Driven::new(vec![Step::Answer]))
        .await;
    assert_eq!(status, "answered");
    assert!(s.events("katwork.evidence").await.is_empty());
    assert_eq!(s.env.rows("evidence_reports").await, 0);
}

#[sqlx::test(migrations = "./migrations")]
async fn failed_pass_stores_one_unavailable_outcome(opts: PgPoolOptions, conn: PgConnectOptions) {
    let pool = crate::pool::patient(opts, conn).await;
    let s = seed(pool).await;
    let broken: ExtractFn = Arc::new(|kind, bytes, limits| {
        if kind == MediaKind::Text {
            Err(DocError::Malformed("forced"))
        } else {
            katwork::docs::extract(kind, bytes, limits)
        }
    });
    let (status, _) = s.run(broken, Driven::new(write_once(s.cite))).await;
    assert_eq!(status, "ready");
    let rows: Vec<(String, Option<String>, Option<i32>, bool)> =
        sqlx::query_as("SELECT outcome, code, passed, report IS NULL FROM evidence_reports")
            .fetch_all(&s.env.pool)
            .await
            .unwrap();
    assert_eq!(
        rows,
        [(
            "unavailable".into(),
            Some("verification_unavailable".into()),
            None,
            true
        )]
    );
    let events = s.events("katwork.evidence").await;
    assert_eq!(events.len(), 1);
    let value = events[0].1["value"].as_object().unwrap();
    assert_eq!(value["outcome"], "unavailable");
    assert_eq!(value["code"], "verification_unavailable");
    for key in ["reportId", "passed", "failed", "unverified"] {
        assert!(!value.contains_key(key), "{key}");
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn report_is_built_without_any_model_call(opts: PgPoolOptions, conn: PgConnectOptions) {
    let pool = crate::pool::patient(opts, conn).await;
    let s = seed(pool).await;
    let provider = Driven::new(write_once(s.cite));
    let (status, _) = s.run(fake_over_real(&[&s.src]), provider.clone()).await;
    assert_eq!(status, "ready");
    assert_eq!(s.env.rows("evidence_reports").await, 1);
    assert_eq!(*provider.requests.lock().unwrap(), 2);
}

#[sqlx::test(migrations = "./migrations")]
async fn worker_lease_loss_during_the_pass_publishes_nothing(
    opts: PgPoolOptions,
    conn: PgConnectOptions,
) {
    let pool = crate::pool::patient(opts, conn).await;
    let s = seed(pool).await;
    let (reached_tx, reached_rx) = std::sync::mpsc::channel::<()>();
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
    let (returned_tx, returned_rx) = std::sync::mpsc::channel::<()>();
    let inner = fake_over_real(&[&s.src]);
    let (reached_tx, release_rx, returned_tx) = (
        Mutex::new(reached_tx),
        Mutex::new(release_rx),
        Mutex::new(returned_tx),
    );
    let pausing: ExtractFn = Arc::new(move |kind, bytes, limits| {
        if kind != MediaKind::Text {
            return katwork::docs::extract(kind, bytes, limits);
        }
        reached_tx.lock().unwrap().send(()).unwrap();
        release_rx
            .lock()
            .unwrap()
            .recv_timeout(Duration::from_secs(30))
            .unwrap();
        let out = inner(kind, bytes, limits);
        returned_tx.lock().unwrap().send(()).unwrap();
        out
    });
    // Later calls fail, so a recovery run can never write or answer.
    let provider = Driven::new(write_once(s.cite));
    let core = Arc::new(
        katwork::runtime::Core::new(s.env.pool.clone(), s.env.core.config.clone())
            .with_blob_store(s.env.core.blobs.clone())
            .with_docs(s.env.core.docs.clone())
            .with_extract(pausing)
            .with_registry(registry(provider)),
    );
    let mut workers = worker::spawn_pool(core.clone(), 1, TTL);
    tokio::task::spawn_blocking(move || reached_rx.recv_timeout(Duration::from_secs(30)))
        .await
        .unwrap()
        .unwrap();
    sqlx::query("UPDATE task_leases SET expires_at = clock_timestamp() - interval '1 second' WHERE task_id = $1")
        .bind(s.env.f.task)
        .execute(&s.env.pool)
        .await
        .unwrap();
    release_tx.send(()).unwrap();
    tokio::task::spawn_blocking(move || returned_rx.recv_timeout(Duration::from_secs(30)))
        .await
        .unwrap()
        .unwrap();
    core.shutdown.cancel();
    tokio::time::timeout(Duration::from_secs(30), async {
        while workers.join_next().await.is_some() {}
    })
    .await
    .unwrap();
    assert_eq!(s.env.rows("evidence_reports").await, 0);
    assert!(s.events("katwork.evidence").await.is_empty());
    let status: Option<String> = sqlx::query_scalar("SELECT status FROM jobs WHERE id = $1")
        .bind(s.env.f.job)
        .fetch_one(&s.env.pool)
        .await
        .unwrap();
    assert_ne!(status.as_deref(), Some("ready"));
}

static VALIDATOR: LazyLock<jsonschema::Validator> = LazyLock::new(|| {
    let schema: Value = serde_json::from_str(include_str!("../fixtures/agui/schema.json")).unwrap();
    jsonschema::draft202012::new(&schema).unwrap()
});

#[sqlx::test(migrations = "./migrations")]
async fn evidence_event_matches_the_agui_custom_schema(
    opts: PgPoolOptions,
    conn: PgConnectOptions,
) {
    let pool = crate::pool::patient(opts, conn).await;
    let s = seed(pool).await;
    s.run(fake_over_real(&[&s.src]), Driven::new(write_once(s.cite)))
        .await;
    let events = s.events("katwork.evidence").await;
    assert_eq!(events.len(), 1);
    for (_, payload) in events {
        assert!(VALIDATOR.is_valid(&payload), "{payload}");
        assert_eq!(payload["type"], "CUSTOM");
        let _: EvidenceEvent = serde_json::from_value(payload["value"].clone()).unwrap();
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn a_fault_listing_outputs_is_unavailable_never_no_output(
    opts: PgPoolOptions,
    conn: PgConnectOptions,
) {
    let pool = crate::pool::patient(opts, conn).await;
    let s = seed(pool).await;
    katwork::evidence::pass::test_hooks::fail(
        WorkspaceId(s.env.f.workspace),
        katwork::evidence::pass::test_hooks::Fault::Discovery,
    );
    let (status, _) = s
        .run(fake_over_real(&[&s.src]), Driven::new(write_once(s.cite)))
        .await;
    assert_eq!(status, "ready");
    let events = s.events("katwork.evidence").await;
    assert_eq!(events.len(), 1, "{events:?}");
    assert_eq!(events[0].1["value"]["outcome"], "unavailable");
    let rows: Vec<(String,)> = sqlx::query_as("SELECT outcome FROM evidence_reports")
        .fetch_all(&s.env.pool)
        .await
        .unwrap();
    assert_eq!(rows, [("unavailable".to_owned(),)]);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_fault_loading_a_pass_is_unavailable(opts: PgPoolOptions, conn: PgConnectOptions) {
    let pool = crate::pool::patient(opts, conn).await;
    let s = seed(pool).await;
    katwork::evidence::pass::test_hooks::fail(
        WorkspaceId(s.env.f.workspace),
        katwork::evidence::pass::test_hooks::Fault::Load,
    );
    let (status, _) = s
        .run(fake_over_real(&[&s.src]), Driven::new(write_once(s.cite)))
        .await;
    assert_eq!(status, "ready");
    let events = s.events("katwork.evidence").await;
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].1["value"]["outcome"], "unavailable");
}

#[sqlx::test(migrations = "./migrations")]
async fn an_output_never_ends_without_an_outcome_when_recording_fails(
    opts: PgPoolOptions,
    conn: PgConnectOptions,
) {
    let pool = crate::pool::patient(opts, conn).await;
    let s = seed(pool).await;
    // The first `unavailable` insert fails, once: the worker's record, not conclusion's.
    sqlx::query("CREATE SEQUENCE boom_once")
        .execute(&s.env.pool)
        .await
        .unwrap();
    sqlx::query(
        "CREATE FUNCTION boom() RETURNS trigger LANGUAGE plpgsql AS $$
         BEGIN
             IF NEW.outcome = 'unavailable' AND nextval('boom_once') = 1 THEN
                 RAISE EXCEPTION 'injected';
             END IF;
             RETURN NEW;
         END $$",
    )
    .execute(&s.env.pool)
    .await
    .unwrap();
    sqlx::query("CREATE TRIGGER boom BEFORE INSERT ON evidence_reports FOR EACH ROW EXECUTE FUNCTION boom()")
        .execute(&s.env.pool)
        .await
        .unwrap();
    let broken: ExtractFn = Arc::new(|kind, bytes, limits| {
        if kind == MediaKind::Text {
            Err(DocError::Malformed("forced"))
        } else {
            katwork::docs::extract(kind, bytes, limits)
        }
    });
    let (status, _) = s.run(broken, Driven::new(write_once(s.cite))).await;
    assert_eq!(status, "ready");
    let events = s.events("katwork.evidence").await;
    assert_eq!(events.len(), 1, "{events:?}");
    assert_eq!(events[0].1["value"]["outcome"], "unavailable");
    let rows: Vec<(String,)> = sqlx::query_as("SELECT outcome FROM evidence_reports")
        .fetch_all(&s.env.pool)
        .await
        .unwrap();
    assert_eq!(rows, [("unavailable".to_owned(),)]);
}

#[sqlx::test(migrations = "./migrations")]
async fn check_artifact_through_the_runner_is_untrusted_context(
    opts: PgPoolOptions,
    conn: PgConnectOptions,
) {
    let pool = crate::pool::patient(opts, conn).await;
    let s = seed(pool).await;
    let cite = s.cite;
    let steps = vec![
        Step::Write(Box::new(move |_| {
            doc("a.docx", vec![claim(THAI, "number", &[cite])])
        })),
        Step::Check,
        Step::Answer,
    ];
    let (status, _) = s.run(fake_over_real(&[&s.src]), Driven::new(steps)).await;
    assert_eq!(status, "ready");
    let (trust, state): (String, String) = sqlx::query_as(
        "SELECT output_trust, state FROM tool_calls WHERE tool_name = 'check_artifact'",
    )
    .fetch_one(&s.env.pool)
    .await
    .unwrap();
    assert_eq!((trust.as_str(), state.as_str()), ("untrusted", "succeeded"));
    let decision = s.events("katwork.decision").await;
    assert_eq!(
        decision.last().unwrap().1["value"]["inputs"]["contextUntrusted"],
        true
    );
}

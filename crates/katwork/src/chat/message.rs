use std::collections::HashMap;

use sqlx::{PgConnection, PgPool, Postgres, QueryBuilder, types::Json};

use super::{Appended, Author, Message, MessagePage, NewMessage};
use crate::{
    db,
    error::KatError,
    events::EvidenceEvent,
    ids::{EventSeq, JobId, MessageId, ThreadId},
    tenancy::{self, Tenant},
};

const SELECT: &str = include_str!("message_select.sql");

const EVENT_SEQ: &str = include_str!("event_seq.sql");

/// User bodies are capped at 32,768 UTF-8 bytes; client ids at 64 Unicode scalars.
pub fn validate_user_post(body: &str, client_msg_id: Option<&str>) -> Result<(), KatError> {
    if body.trim().is_empty() {
        return Err(KatError::MessageEmpty);
    }
    if body.contains('\0') {
        return Err(KatError::MessageInvalid);
    }
    if body.len() > 32_768 {
        return Err(KatError::MessageTooLarge);
    }
    if let Some(id) = client_msg_id {
        if id.chars().count() > 64 {
            return Err(KatError::ClientMsgIdTooLong);
        }
        if id.is_empty()
            || !id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._:-".contains(&b))
        {
            return Err(KatError::ClientMsgIdInvalid);
        }
    }
    Ok(())
}

/// Insert once or return the stored original. Callers must use Read Committed isolation.
pub async fn append(
    conn: &mut PgConnection,
    tenant: &Tenant,
    thread: ThreadId,
    new: NewMessage,
) -> Result<Appended, KatError> {
    // Check before the insert so a foreign thread cannot trigger even a foreign-key row lock.
    sqlx::query("SELECT id FROM threads WHERE workspace_id=$1 AND id=$2")
        .bind(tenant.workspace_id())
        .bind(thread)
        .fetch_optional(&mut *conn)
        .await?
        .ok_or(KatError::NotFound)?;
    let (kind, user, kat) = match new.author {
        Author::User(id) => {
            if id != tenant.user_id() {
                return Err(KatError::NotFound);
            }
            ("user", Some(id), None)
        }
        Author::Kat(id) => ("kat", None, Some(id)),
        Author::System => ("system", None, None),
    };
    let inserted: Option<MessageId> = sqlx::query_scalar("INSERT INTO messages
        (id,workspace_id,thread_id,author_kind,author_user_id,author_kat_id,body,client_msg_id,idempotency_key,synthetic,stopped,question,meta,job_id)
        SELECT $1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14
        WHERE $4<>'user' OR EXISTS (SELECT 1 FROM memberships WHERE workspace_id=$2 AND user_id=$5)
        ON CONFLICT DO NOTHING RETURNING id")
        .bind(new.id.unwrap_or_default()).bind(tenant.workspace_id()).bind(thread).bind(kind).bind(user).bind(kat)
        .bind(&new.body).bind(&new.client_msg_id).bind(&new.idempotency_key).bind(new.synthetic).bind(new.stopped)
        .bind(new.question.map(Json)).bind(new.meta.map(Json)).bind(new.job_id)
        .fetch_optional(&mut *conn).await?;
    let message: Message = if let Some(id) = inserted {
        QueryBuilder::<Postgres>::new(SELECT)
            .push(" AND m.id=$3")
            .build_query_as()
            .bind(tenant.workspace_id())
            .bind(thread)
            .bind(id)
            .fetch_one(&mut *conn)
            .await?
    } else {
        // A removed member cannot insert or retrieve a retry through a stale Tenant.
        if let Some(user) = user {
            tenancy::resolve(&mut *conn, user, tenant.workspace_id()).await?;
        }
        // A new statement sees a concurrent winner that INSERT's snapshot could not see.
        QueryBuilder::<Postgres>::new(SELECT)
            .push(" AND ((m.author_user_id=$3 AND m.client_msg_id=$4) OR m.idempotency_key=$5)")
            .build_query_as()
            .bind(tenant.workspace_id())
            .bind(thread)
            .bind(user)
            .bind(&new.client_msg_id)
            .bind(&new.idempotency_key)
            .fetch_one(&mut *conn)
            .await?
    };
    if inserted.is_none()
        && new.client_msg_id.is_some()
        && message.client_msg_id == new.client_msg_id
        && message.body != new.body
    {
        return Err(KatError::ClientMsgIdConflict);
    }
    Ok(Appended {
        message,
        created: inserted.is_some(),
    })
}

pub async fn set_job(
    conn: &mut PgConnection,
    tenant: &Tenant,
    message: MessageId,
    job: JobId,
) -> Result<(), KatError> {
    let result = sqlx::query(
        "UPDATE messages SET job_id=$3 WHERE workspace_id=$1 AND id=$2
        AND EXISTS (SELECT 1 FROM jobs WHERE workspace_id=$1 AND id=$3)",
    )
    .bind(tenant.workspace_id())
    .bind(message)
    .bind(job)
    .execute(conn)
    .await?;
    if result.rows_affected() == 0 {
        return Err(KatError::NotFound);
    }
    Ok(())
}

pub async fn list(
    pool: &PgPool,
    tenant: &Tenant,
    thread: ThreadId,
    before: Option<MessageId>,
    limit: u16,
) -> Result<MessagePage, KatError> {
    if limit == 0 {
        return Err(KatError::RequestInvalid);
    }
    db::guarded(pool, async |conn| {
        // Read the cursor first: a later commit can be replayed twice, never omitted from both
        // views. The cards are read at that cursor, so no card is newer than the snapshot.
        let event_seq: EventSeq = sqlx::query_scalar(EVENT_SEQ)
            .bind(tenant.workspace_id())
            .bind(thread)
            .fetch_optional(&mut *conn)
            .await?
            .ok_or(KatError::NotFound)?;
        #[cfg(feature = "test-support")]
        test_hooks::after_cursor().await;
        let mut messages: Vec<Message> = QueryBuilder::<Postgres>::new(SELECT)
            .push(" AND ($3::uuid IS NULL OR m.id<$3) ORDER BY m.id DESC LIMIT $4")
            .build_query_as()
            .bind(tenant.workspace_id())
            .bind(thread)
            .bind(before)
            .bind(i64::from(limit.min(200)))
            .fetch_all(&mut *conn)
            .await?;
        messages.reverse();
        attach_evidence(conn, tenant, thread, event_seq, &mut messages).await?;
        Ok(MessagePage {
            messages,
            event_seq,
        })
    })
    .await
}

/// Gives each Kat message with a job the cards that job's conclusion published, read from the
/// `katwork.evidence` events at or before `event_seq`: the last event per output version, in
/// the order the versions first appeared. A report that was written but never published (an
/// abandoned run) has no event, so it shows no card.
async fn attach_evidence(
    conn: &mut PgConnection,
    tenant: &Tenant,
    thread: ThreadId,
    event_seq: EventSeq,
    messages: &mut [Message],
) -> Result<(), KatError> {
    let jobs: Vec<JobId> = messages
        .iter()
        .filter(|m| matches!(m.author, Author::Kat(_)))
        .filter_map(|m| m.job_id)
        .collect();
    if jobs.is_empty() {
        return Ok(());
    }
    let rows: Vec<Json<EvidenceEvent>> = sqlx::query_scalar(
        "SELECT payload->'value' FROM events
         WHERE workspace_id = $1 AND thread_id = $2 AND kind = 'katwork.evidence' AND seq <= $3
           AND (payload->'value'->>'jobId')::uuid = ANY($4)
         ORDER BY seq",
    )
    .bind(tenant.workspace_id())
    .bind(thread)
    .bind(event_seq)
    .bind(&jobs)
    .fetch_all(conn)
    .await?;
    let mut cards: HashMap<JobId, Vec<EvidenceEvent>> = HashMap::new();
    for Json(event) in rows {
        let job = cards.entry(event.job_id).or_default();
        match job
            .iter_mut()
            .find(|c| c.artifact_version_id == event.artifact_version_id)
        {
            Some(card) => *card = event,
            None => job.push(event),
        }
    }
    for message in messages {
        if let (Author::Kat(_), Some(job)) = (message.author, message.job_id) {
            message.evidence = cards.get(&job).cloned().unwrap_or_default();
        }
    }
    Ok(())
}

/// A pause between the cursor read and the cards read of `list`, for a test that publishes an
/// event in between.
#[cfg(feature = "test-support")]
pub mod test_hooks {
    use std::{future::Future, sync::Arc};

    use tokio::sync::Notify;

    #[derive(Clone)]
    pub struct Gate {
        pub reached: Arc<Notify>,
        pub release: Arc<Notify>,
    }

    tokio::task_local! {
        static AFTER_CURSOR: Gate;
    }

    pub async fn pause_after_cursor<F: Future>(gate: Gate, fut: F) -> F::Output {
        AFTER_CURSOR.scope(gate, fut).await
    }

    pub(super) async fn after_cursor() {
        let Ok(gate) = AFTER_CURSOR.try_with(Gate::clone) else {
            return;
        };
        gate.reached.notify_one();
        gate.release.notified().await;
    }
}

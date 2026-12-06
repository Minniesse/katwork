use std::{path::Path, sync::Arc};

use axum::{
    Extension, Router,
    routing::{delete, get, post, put},
};
use katwork::runtime::Core;

use crate::{
    routes::{
        auth, events, evidence, files, health, jobs, kats, members, teams, threads, workspaces,
    },
    static_files,
};

pub use crate::routes::auth::{RESET_WORK_SLOTS, ResetWork};

#[derive(Clone)]
pub struct AppState {
    pub core: Arc<Core>,
}

pub fn build_router(state: AppState) -> Router {
    build_router_with(state, ResetWork::default())
}

/// `build_router` with the given background reset work, which tests wait on.
pub fn build_router_with(state: AppState, reset_work: ResetWork) -> Router {
    router(
        state,
        Path::new(static_files::DEFAULT_WEB_DIR),
        reset_work,
        auth::LoginLimiter::default(),
    )
}

/// `build_router` serving the web app from `web_dir` instead of the default.
pub fn build_router_with_web_dir(state: AppState, web_dir: &Path) -> Router {
    router(
        state,
        web_dir,
        ResetWork::default(),
        auth::LoginLimiter::default(),
    )
}

fn router(
    state: AppState,
    web_dir: &Path,
    reset_work: ResetWork,
    login_limiter: auth::LoginLimiter,
) -> Router {
    let config = state.core.config.clone();
    let router = Router::new()
        .route("/healthz", get(health::health))
        .route("/api/auth/login", post(auth::login))
        .route("/api/auth/logout", post(auth::logout))
        .route("/api/auth/reset/request", post(auth::request_reset))
        .route("/api/auth/reset/confirm", post(auth::confirm_reset))
        .route("/api/auth/invite/accept", post(auth::accept_invite))
        .route("/api/auth/me", get(auth::me))
        .route(
            "/api/workspaces",
            get(workspaces::list).post(workspaces::create),
        )
        .route(
            "/api/workspaces/{workspace_id}/spaces",
            get(workspaces::list_spaces).post(workspaces::create_space),
        )
        .route(
            "/api/workspaces/{workspace_id}/paused",
            put(workspaces::set_paused),
        )
        .route(
            "/api/workspaces/{workspace_id}/members",
            get(members::list).post(members::invite),
        )
        .route(
            "/api/workspaces/{workspace_id}/members/invite-options",
            get(members::invite_options),
        )
        .route(
            "/api/workspaces/{workspace_id}/members/{user_id}/role",
            put(members::set_role),
        )
        .route(
            "/api/workspaces/{workspace_id}/members/{user_id}",
            delete(members::remove),
        )
        .route(
            "/api/workspaces/{workspace_id}/spaces/{space_id}/kats",
            get(kats::list).post(kats::hire),
        )
        .route(
            "/api/workspaces/{workspace_id}/kats/{kat_id}",
            get(kats::get).patch(kats::update),
        )
        .route(
            "/api/workspaces/{workspace_id}/kats/{kat_id}/spaces/{space_id}",
            put(kats::grant).delete(kats::revoke),
        )
        .route(
            "/api/workspaces/{workspace_id}/spaces/{space_id}/teams",
            get(teams::list).post(teams::create),
        )
        .route(
            "/api/workspaces/{workspace_id}/teams/{team_id}",
            get(teams::get),
        )
        .route(
            "/api/workspaces/{workspace_id}/teams/{team_id}/members/{kat_id}",
            put(teams::add_member).delete(teams::remove_member),
        )
        .route(
            "/api/workspaces/{workspace_id}/threads",
            post(threads::create),
        )
        .route(
            "/api/workspaces/{workspace_id}/spaces/{space_id}/threads",
            get(threads::list),
        )
        .route(
            "/api/workspaces/{workspace_id}/threads/{thread_id}",
            get(threads::get),
        )
        .route(
            "/api/workspaces/{workspace_id}/threads/{thread_id}/messages",
            get(threads::messages).post(threads::post_message),
        )
        .route(
            "/api/workspaces/{workspace_id}/jobs/{job_id}",
            get(jobs::get),
        )
        .route(
            "/api/workspaces/{workspace_id}/jobs/{job_id}/cancel",
            post(jobs::cancel),
        )
        .route(files::UPLOAD_ROUTE, get(files::list))
        .route(files::CONTENT_ROUTE, get(files::download))
        .route(evidence::ROUTE, get(evidence::get))
        .fallback_service(static_files::service(web_dir.to_owned()))
        .layer(Extension(login_limiter))
        .layer(Extension(auth::ResetLimiter::default()))
        .layer(Extension(reset_work))
        .with_state(state.clone());
    let streams = Router::new()
        .route(
            "/api/workspaces/{workspace_id}/threads/{thread_id}/events",
            get(events::subscribe),
        )
        .layer(axum::middleware::from_fn(crate::guards::read_body))
        .with_state(state.clone());
    // An upload streams its body to disk: outside `bounded`, which reads a whole body into
    // memory under a 1 MiB limit and a 30 s timeout. The upload handler bounds itself.
    let uploads = Router::new()
        .route(files::UPLOAD_ROUTE, post(files::upload))
        .with_state(state);
    crate::guards::secure(
        crate::guards::bounded(router).merge(streams).merge(uploads),
        &config,
    )
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use sqlx::{PgPool, postgres::PgPoolOptions};

    use super::*;
    use crate::test_support as support;

    #[sqlx::test(migrations = "../katwork/migrations")]
    async fn database_errors_never_lock_out_login(pool: PgPool) {
        let (_, password) = support::user(&pool).await;
        let options = (*pool.connect_options()).clone();
        let normal = PgPoolOptions::new()
            .max_connections(1)
            .connect_with(options.clone())
            .await
            .unwrap();
        // The child cannot open a connection while its parent holds the only permit.
        let saturated = PgPoolOptions::new()
            .max_connections(1)
            .parent(normal.clone())
            .acquire_timeout(Duration::from_millis(100))
            .connect_lazy_with(options);
        // SQLx fixes the timeout at construction. Share the limiter across both pools so
        // recovery can use its normal database timeout and still sees every prior attempt.
        let limiter = auth::LoginLimiter::default();
        let app = |pool: &PgPool| {
            router(
                AppState {
                    core: Arc::new(Core::new(pool.clone(), Arc::new(support::config(None)))),
                },
                Path::new(static_files::DEFAULT_WEB_DIR),
                ResetWork::default(),
                limiter.clone(),
            )
        };
        let unavailable = app(&saturated);
        katwork::db::guarded(&normal, async |_| {
            for _ in 0..11 {
                support::assert_code(
                    support::login_on_real_clock(&unavailable, &password).await,
                    503,
                    "database_unavailable",
                )
                .await;
            }
            Ok(())
        })
        .await
        .unwrap();
        assert_eq!(
            support::login_on_real_clock(&app(&normal), &password)
                .await
                .status(),
            200
        );
        saturated.close().await;
        normal.close().await;
    }
}

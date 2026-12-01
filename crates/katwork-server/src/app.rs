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
    router(state, Path::new(static_files::DEFAULT_WEB_DIR), reset_work)
}

/// `build_router` serving the web app from `web_dir` instead of the default.
pub fn build_router_with_web_dir(state: AppState, web_dir: &Path) -> Router {
    router(state, web_dir, ResetWork::default())
}

fn router(state: AppState, web_dir: &Path, reset_work: ResetWork) -> Router {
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
        .layer(Extension(auth::LoginLimiter::default()))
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

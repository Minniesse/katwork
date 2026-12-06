//! The latest evidence report of one file version.
use axum::{
    Json,
    extract::{Path, State, rejection::PathRejection},
    http::{HeaderValue, header},
    response::{IntoResponse, Response},
};
use katwork::{
    evidence::report::{self, Latest},
    tenancy::Tenant,
};
use serde_json::json;

use super::files::ContentPath;
use crate::{app::AppState, error::ApiError, extract::path as route_path};

pub(crate) const ROUTE: &str =
    "/api/workspaces/{workspace_id}/files/{artifact_id}/versions/{version}/evidence";

/// `GET …/versions/{version}/evidence`: the newest row of that version, the stored report or
/// `{"outcome": "unavailable", "code"}`; no row, another workspace's file and a deleted file are
/// all 404. The report is the pass's record, never shown from a cache.
pub(crate) async fn get(
    State(state): State<AppState>,
    tenant: Tenant,
    path: Result<Path<ContentPath>, PathRejection>,
) -> Result<Response, ApiError> {
    let ContentPath {
        artifact_id,
        version,
    } = route_path(path)?;
    let body = match report::latest(&state.core.pool, &tenant, artifact_id, version).await? {
        Latest::Report(report) => report,
        Latest::Unavailable { code } => json!({"outcome": "unavailable", "code": code}),
    };
    Ok((
        [(
            header::CACHE_CONTROL,
            HeaderValue::from_static("private, no-store"),
        )],
        Json(body),
    )
        .into_response())
}

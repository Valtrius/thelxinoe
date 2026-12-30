//! Administrative observations never include credentials or arbitrary upstream payloads.

#[path = "storage/attention.rs"]
mod attention_storage;
#[path = "storage/operations.rs"]
mod storage;

#[derive(Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Severity {
    Info,
    Warning,
    Error,
}
#[derive(Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum AttentionTarget {
    Services,
    Server,
    Backups,
    Jobs,
    Online,
    Requests,
    Movies,
    Shows,
    Music,
    Analysis,
}
#[derive(Clone, PartialEq, Eq, serde::Serialize)]
pub(crate) struct AttentionItem {
    id: String,
    severity: Severity,
    message: String,
    target: AttentionTarget,
    resource: Option<String>,
    revision: String,
    dismissible: bool,
    media_ids: Vec<String>,
}

#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum ActivityState {
    Queued,
    Running,
    Unknown,
}
#[derive(serde::Serialize)]
pub(crate) struct ActivityItem {
    id: String,
    target: AttentionTarget,
    resource: Option<String>,
    state: ActivityState,
    message: String,
    media_ids: Vec<String>,
}
#[derive(serde::Serialize)]
pub(crate) struct AttentionSummary {
    items: Vec<AttentionItem>,
    activity: Vec<ActivityItem>,
}

#[derive(serde::Serialize)]
pub(crate) struct RequestAttention {
    pub(crate) id: String,
    pub(crate) revision: String,
}
pub(crate) fn native_request_revision(generation: &str, state: &str, updated: i64) -> String {
    format!("{generation}:{state}:{updated}")
}
pub(crate) fn seerr_request_state(row: &Value) -> &'static str {
    if row["media"]["status"] == 5 || row["media"]["status4k"] == 5 || row["status"] == 5 {
        "available"
    } else {
        match row["status"].as_i64() {
            Some(2) => "requested",
            Some(3) => "denied",
            Some(4) => "failed",
            _ => "pending",
        }
    }
}
pub(crate) fn seerr_request_attention(service: &str, row: &Value) -> Option<RequestAttention> {
    let id = row["id"].as_i64().filter(|id| *id > 0)?;
    Some(RequestAttention {
        id: format!("seerr:{service}:{id}"),
        revision: format!(
            "{}:{}:{}",
            seerr_request_state(row),
            row["updatedAt"]
                .as_str()
                .or_else(|| row["createdAt"].as_str())
                .unwrap_or(""),
            row["seasons"]
        ),
    })
}

use crate::{
    AppState,
    error::{ApiError, Result},
    security,
};
use axum::{
    Json, Router,
    extract::{Path, State},
    http::HeaderMap,
    routing::{get, put},
};
use rusqlite::{OptionalExtension, params};
use serde_json::{Value, json};
use thelxinoe_core::{Capability, now};
pub(crate) fn router() -> Router<AppState> {
    Router::new()
        .route("/api/v1/me/attention", get(attention))
        .route("/api/v1/me/attention/{id}", put(acknowledge))
        .route("/api/v1/admin/operations", get(dashboard))
        .route("/api/v1/admin/diagnostics", get(diagnostics))
        .route("/api/v1/admin/devices", get(devices))
        .route("/api/v1/users/{id}", put(change_user).delete(delete_user))
}
#[derive(serde::Deserialize)]
struct UserChange {
    role: thelxinoe_core::Role,
    password: Option<String>,
}
async fn change_user(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(key): Path<String>,
    Json(input): Json<UserChange>,
) -> Result<Json<Value>> {
    let p = security::require(&state, &headers, Capability::ManageUsers).await?;
    crate::authentication::require_fresh(&state, &p).await?;
    if input.password.is_some() {
        return Err(ApiError::bad(
            "Use an account recovery link to reset sign-in methods",
        ));
    }
    let status = storage::change_user(&state.db, key, input, p, None).await?;
    state.notify_attention();
    match status {
        404 => Err(ApiError::not_found()),
        409 => Err(ApiError::conflict("Keep at least one administrator")),
        _ => Ok(Json(json!({"saved":true}))),
    }
}
async fn delete_user(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(key): Path<String>,
) -> Result<Json<Value>> {
    let p = security::require(&state, &headers, Capability::ManageUsers).await?;
    crate::authentication::require_fresh(&state, &p).await?;
    if key == p.user.id {
        return Err(ApiError::conflict(
            "Use another administrator account to delete this account",
        ));
    }
    let _lease = state.media_operations.write().await;
    let result = storage::delete_user(&state.db, key, p)
        .await?
        .ok_or_else(ApiError::not_found)?;
    for session in result {
        state.playback.stop(&session).await;
    }
    state.emit(None, "users.changed", json!({})).await?;
    Ok(Json(json!({"deleted":true})))
}
async fn attention(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<AttentionSummary>> {
    let p = security::principal(&state, &headers).await?;
    Ok(Json(attention_storage::summary(&state.db, p).await?))
}
pub(crate) async fn attention_jobs(
    state: &AppState,
    principal: thelxinoe_core::Principal,
) -> anyhow::Result<Vec<String>> {
    attention_storage::jobs(&state.db, principal).await
}
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Acknowledgment {
    revision: String,
}
async fn acknowledge(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(key): Path<String>,
    Json(input): Json<Acknowledgment>,
) -> Result<Json<Value>> {
    let p = security::principal(&state, &headers).await?;
    let user = p.user.id.clone();
    if !attention_storage::acknowledge(&state.db, p, key, input.revision).await? {
        return Err(ApiError::not_found());
    }
    state
        .emit(Some(user), "attention.changed", json!({}))
        .await?;
    Ok(Json(json!({"saved":true})))
}
pub async fn run(state: AppState) -> anyhow::Result<()> {
    let mut next_health = tokio::time::Instant::now();
    loop {
        let _ = tokio::join!(
            crate::product::observe(&state),
            crate::backups::observe(&state)
        );
        if tokio::time::Instant::now() >= next_health {
            crate::managers::operational_health(&state).await?;
            // Read-only checks of Connected services keep their own longer interval.
            let _ = crate::managers::connected_health(&state).await;
            let _ = crate::managers::observe_requests(&state).await;
            next_health = tokio::time::Instant::now() + std::time::Duration::from_secs(30);
        }
        observe(&state).await?;
        tokio::time::sleep(std::time::Duration::from_secs(5)).await;
    }
}
/// Push attention changes as soon as a domain change commits. Bursts collapse
/// into one pending recomputation; the periodic check above covers expiry.
pub async fn watch(state: AppState) -> anyhow::Result<()> {
    loop {
        state.attention.notified().await;
        if observe(&state).await.is_err() {
            tracing::warn!("Attention could not be refreshed; the next change or check retries");
        }
    }
}
/// The digest of each user's last observed attention summary; `None` until the first
/// observation after start.
pub(crate) type AttentionDigests = Option<std::collections::HashMap<String, [u8; 32]>>;
/// Records where attention stands before clients connect, so a change made right after
/// a start is pushed like any other.
pub async fn prime_attention(state: &AppState) -> anyhow::Result<()> {
    observe(state).await
}
pub(crate) async fn observe(state: &AppState) -> anyhow::Result<()> {
    // Observers take turns, so each reads after the last one and compares with what it kept.
    let mut last = state.attention_digests.lock().await;
    let current = attention_storage::digests(&state.db).await?;
    // Every client refreshes all it shows when it reconnects after a restart, so the
    // first observation only records where attention stands.
    let changed = last.as_ref().map_or_else(Vec::new, |last| {
        current
            .iter()
            .filter(|(user, digest)| last.get(*user) != Some(*digest))
            .map(|(user, _)| user.clone())
            .collect()
    });
    // Replacing the map also forgets deleted users.
    *last = Some(current);
    drop(last);
    for user in changed {
        state
            .emit(Some(user), "attention.changed", json!({}))
            .await?;
    }
    Ok(())
}
pub(crate) async fn cache_seerr_requests(
    state: &AppState,
    service: String,
    rows: Vec<Value>,
) -> anyhow::Result<()> {
    attention_storage::cache_seerr(&state.db, service, rows).await
}
/// Bytes under a folder, and whether the total leaves something out because the
/// walk hit its entry limit or found something it could not read.
pub(crate) fn folder_size(path: &std::path::Path) -> (u64, bool) {
    // Playback and downloads add and remove cache files during the walk; what
    // vanished takes no space and is not an error.
    let unreadable = |error: std::io::Error| error.kind() != std::io::ErrorKind::NotFound;
    let mut pending = vec![path.to_path_buf()];
    let mut bytes = 0u64;
    let mut entries = 0;
    let mut partial = false;
    while let Some(dir) = pending.pop() {
        let items = match std::fs::read_dir(&dir) {
            Ok(items) => items,
            Err(error) => {
                partial |= unreadable(error);
                continue;
            }
        };
        for item in items {
            entries += 1;
            if entries > 100000 {
                return (bytes, true);
            }
            let item = match item {
                Ok(item) => item,
                Err(error) => {
                    partial |= unreadable(error);
                    continue;
                }
            };
            // The listing already knows each entry's type, so only files need a stat.
            match item.file_type() {
                Ok(kind) if kind.is_dir() => pending.push(item.path()),
                Ok(kind) if kind.is_file() => match item.metadata() {
                    Ok(meta) => bytes += meta.len(),
                    Err(error) => partial |= unreadable(error),
                },
                Ok(_) => {}
                Err(error) => partial |= unreadable(error),
            }
        }
    }
    (bytes, partial)
}
pub(crate) type FolderSizes = Option<(std::time::Instant, [(u64, bool); 2])>;
/// Walking the state and cache folders is slow on large or network-backed
/// volumes, so overviews within a minute reuse the last walk.
async fn folder_sizes(state: &AppState) -> anyhow::Result<[(u64, bool); 2]> {
    // Overviews opened together wait for one walk instead of starting their own.
    let mut last = state.folder_sizes.lock().await;
    if let Some((at, sizes)) = *last
        && at.elapsed() < std::time::Duration::from_secs(60)
    {
        return Ok(sizes);
    }
    let config = state.config.clone();
    let sizes = tokio::task::spawn_blocking(move || {
        [folder_size(&config.state), folder_size(&config.cache)]
    })
    .await?;
    *last = Some((std::time::Instant::now(), sizes));
    Ok(sizes)
}
async fn dashboard(State(state): State<AppState>, headers: HeaderMap) -> Result<Json<Value>> {
    security::require(&state, &headers, Capability::ManageServer).await?;
    let (mut result, [state_size, cache_size]) =
        tokio::try_join!(storage::dashboard(&state.db), folder_sizes(&state))?;
    let usage = |path: &std::path::Path, (bytes, partial): (u64, bool)| -> anyhow::Result<Value> {
        Ok(json!({"bytes":bytes,"partial":partial,"free_bytes":fs2::available_space(path)?}))
    };
    result["storage"] = json!({
        "state": usage(&state.config.state, state_size)?,
        "cache": usage(&state.config.cache, cache_size)?,
        // The media itself is too large to walk.
        "media": fs2::statvfs(&state.config.media)
            .ok()
            .map(|disk| json!({"free_bytes":disk.available_space(),"total_bytes":disk.total_space()})),
    });
    result["database"] = json!(state.db.metrics());
    Ok(Json(result))
}
async fn diagnostics(State(state): State<AppState>, headers: HeaderMap) -> Result<Json<Value>> {
    let p = security::require(&state, &headers, Capability::ManageServer).await?;
    let mut summary = storage::diagnostics(&state.db, p).await?;
    // Deliberate allowlist: no settings, identifiers, paths, error strings, user history or Docker specs.
    summary["database"] = json!(state.db.metrics());
    Ok(Json(summary))
}
async fn devices(State(state): State<AppState>, headers: HeaderMap) -> Result<Json<Value>> {
    security::require(&state, &headers, Capability::ManageUsers).await?;
    let items = storage::devices(&state.db).await?;
    Ok(Json(json!({"items":items})))
}

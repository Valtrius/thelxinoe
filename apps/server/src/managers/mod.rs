//! Media service adapters: managers, support services and their lifecycle. Docker evidence
//! stays behind the private controller socket.

#[path = "../storage/managers.rs"]
mod storage;

pub(crate) mod access;
mod bindings;
mod connections;
mod controls;
mod domain;
mod episodes;
mod failures;
mod indexers;
pub(crate) mod libraries;
mod media_service;
mod metadata;
mod movies;
mod music;
mod operations;
mod ownership;
mod quality;
mod recreation;
pub(crate) mod recyclarr;
mod requests;
mod retention;
mod season_view;
mod seerr;
mod service_releases;
pub(crate) mod status;
pub(crate) use seerr::observe_requests;
mod stack;
mod support;
mod transfers;
pub(crate) use connections::run as run_connections;
use media_service::{
    Connection, Credentials, Kind, Service, connected, connection_evidence, load_manager,
    manager_of,
};
pub(crate) use support::operational_health;
pub(crate) use transfers::{connected_health, run_job as transfer};
mod updates;
pub(crate) use retention::eligible as retention_eligible;
pub(crate) use retention::run as run_retention;
pub(crate) use stack::provision;
pub(crate) use updates::{run as run_updates, run_job as update_service};
mod view;
mod watch;
pub(crate) use watch::run as run_watch;
mod connection_settings;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod workflow_tests;
use crate::{
    AppState, controller,
    error::{ApiError, Result},
    security,
};
use axum::{
    Json, Router,
    extract::{Path, State},
    http::HeaderMap,
    routing::{get, post},
};
pub(crate) use metadata::can_refresh as can_refresh_metadata;
pub(crate) use metadata::run as run_metadata;
pub(crate) use requests::acquire;

pub(crate) async fn reconcile_after_scan(state: &AppState) {
    let _ = bindings::reconcile(state).await;
}
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::sync::Arc;
use thelxinoe_core::{Capability, id, now};
pub(crate) struct Runtime {
    http: reqwest::Client,
    proxy_http: reqwest::Client,
    music: music::Runtime,
    guard: thelxinoe_core::operation_locks::OperationLocks,
    maintenance: tokio::sync::Mutex<std::sync::Weak<tokio::sync::OwnedRwLockWriteGuard<()>>>,
    connection_locks:
        std::sync::Mutex<std::collections::HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    connection_wake: tokio::sync::Notify,
    recyclarr_tick: std::sync::atomic::AtomicI64,
    pub(crate) status: status::Store,
    libraries: libraries::Store,
    #[cfg(test)]
    pub(crate) docker: std::sync::Mutex<std::collections::HashMap<String, Value>>,
}
impl Runtime {
    // Service mutations share one media lease while retaining their own service
    // lock. Playback and media deletion still cannot race an idle preflight.
    async fn maintenance(&self, state: &AppState) -> Arc<tokio::sync::OwnedRwLockWriteGuard<()>> {
        let mut lease = self.maintenance.lock().await;
        if let Some(active) = lease.upgrade() {
            return active;
        }
        let active = Arc::new(state.media_operations.clone().write_owned().await);
        *lease = Arc::downgrade(&active);
        active
    }

    pub fn new() -> anyhow::Result<Self> {
        Ok(Self {
            proxy_http: reqwest::Client::builder()
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .connect_timeout(std::time::Duration::from_secs(10))
                .read_timeout(std::time::Duration::from_secs(90))
                .build()?,
            http: reqwest::Client::builder()
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(std::time::Duration::from_secs(20))
                .build()?,
            music: music::Runtime::new()?,
            guard: Default::default(),
            maintenance: Default::default(),
            connection_locks: std::sync::Mutex::new(std::collections::HashMap::new()),
            connection_wake: tokio::sync::Notify::new(),
            recyclarr_tick: std::sync::atomic::AtomicI64::new(0),
            status: Default::default(),
            libraries: Default::default(),
            #[cfg(test)]
            docker: std::sync::Mutex::new(std::collections::HashMap::new()),
        })
    }
}
pub(crate) fn router() -> Router<AppState> {
    Router::new()
        .merge(access::router())
        .merge(requests::router())
        .merge(music::router())
        .merge(bindings::router())
        .merge(controls::router())
        .merge(episodes::router())
        .merge(movies::router())
        .merge(quality::router())
        .merge(recyclarr::router())
        .merge(seerr::router())
        .merge(indexers::router())
        .merge(metadata::router())
        .merge(operations::router())
        .merge(support::router())
        .merge(connections::router())
        .merge(connection_settings::router())
        .merge(stack::router())
        .merge(transfers::router())
        .merge(updates::router())
        .merge(view::router())
        .merge(retention::router())
        .merge(status::router())
        .route("/api/v1/admin/managers/containers", get(containers))
        .route("/api/v1/admin/managers", get(list).post(register))
        .route("/api/v1/admin/managers/{id}/options", get(options))
        .route(
            "/api/v1/admin/managers/{id}/defaults",
            axum::routing::put(defaults),
        )
        .route("/api/v1/admin/managers/{id}/test", post(test))
}
fn unavailable() -> ApiError {
    ApiError(
        axum::http::StatusCode::CONFLICT,
        "dependency_unavailable",
        "Manager or its Docker evidence is unavailable; check the service and controller".into(),
    )
}
async fn docker(state: &AppState, path: &str) -> Result<Value> {
    controller::docker(state, path)
        .await
        .map_err(|error| match error.failure {
            controller::Failure::Missing => failures::container_missing(),
            _ => error.into(),
        })
}
async fn bounded(mut response: reqwest::Response, limit: usize) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| unavailable())? {
        if bytes.len() + chunk.len() > limit {
            return Err(ApiError::conflict(
                "Manager response exceeds the supported size",
            ));
        }
        bytes.extend(chunk);
    }
    Ok(bytes)
}
async fn read(response: reqwest::Response) -> Result<Value> {
    let bytes = bounded(response, 16 * 1024 * 1024).await?;
    if bytes.is_empty() {
        return Ok(Value::Null);
    }
    serde_json::from_slice(&bytes)
        .map_err(|_| ApiError::conflict("Manager returned an invalid response"))
}
fn clean_path(value: &str) -> bool {
    value.starts_with('/')
        && !value.contains('\\')
        && !value.contains('\0')
        && !value.split('/').any(|p| p == ".." || p == ".")
}
fn host_path(value: &str) -> Option<String> {
    if clean_path(value) {
        return Some(value.trim_end_matches('/').into());
    }
    let bytes = value.as_bytes();
    if bytes.len() > 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'\\' | b'/')
    {
        let path = value.replace('\\', "/").to_ascii_lowercase();
        if !path.contains('\0') && !path.split('/').any(|p| p == "." || p == "..") {
            return Some(path.trim_end_matches('/').into());
        }
    }
    None
}
fn suffix<'a>(path: &'a str, root: &str) -> Option<&'a str> {
    let root = root.trim_end_matches('/');
    if path == root {
        Some("")
    } else {
        path.strip_prefix(root).filter(|v| v.starts_with('/'))
    }
}
#[path = "storage_paths.rs"]
mod storage_paths;
fn shared_media_source(server: &Value, manager: &Value, media: &str) -> Result<String> {
    storage_paths::evidence(server, manager, media)
}
async fn containers(State(state): State<AppState>, headers: HeaderMap) -> Result<Json<Value>> {
    security::require(&state, &headers, Capability::ManageServer).await?;
    Ok(Json(docker(&state, "containers").await?))
}
async fn list(State(state): State<AppState>, headers: HeaderMap) -> Result<Json<Value>> {
    security::require(&state, &headers, Capability::ManageServer).await?;
    Ok(Json(listing(&state).await?))
}
async fn listing(state: &AppState) -> Result<Value> {
    let mut rows = storage::list(&state.db).await?;
    libraries::decorate(state, &mut rows);
    Ok(json!({"items":rows}))
}
#[derive(Deserialize)]
struct Register {
    name: String,
    kind: String,
    container_id: String,
    port: u16,
    api_key: String,
    #[serde(default)]
    url_base: String,
    /// A stopped container can only be registered after the administrator accepts that.
    #[serde(default)]
    allow_unverified: bool,
}
async fn register(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(input): Json<Register>,
) -> Result<Json<Value>> {
    let p = security::require(&state, &headers, Capability::ManageServer).await?;
    let kind = Kind::of(&input.kind)
        .filter(|kind| kind.is_manager())
        .ok_or_else(|| ApiError::bad("Choose Radarr, Sonarr or Lidarr"))?;
    let id = media_service::register(
        &state,
        media_service::Registration {
            name: input.name,
            kind,
            container: input.container_id,
            port: input.port,
            credentials: Credentials::key(input.api_key),
            url_base: input.url_base,
            native_url: String::new(),
            allow_unverified: input.allow_unverified,
            setup: None,
        },
        p.user.id,
    )
    .await?;
    Ok(Json(json!({"id":id})))
}
async fn options(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Value>> {
    security::require(&state, &headers, Capability::ManageServer).await?;
    let s = load_manager(&state, &id).await?;
    let c = Connection::open(&state, &s).await?;
    let roots = c.get("rootfolder").await?;
    let profiles = c.get("qualityprofile").await?;
    let guides = recyclarr::profiles(&state, &id).await?;
    let metadata = if s.kind == "lidarr" {
        c.get("metadataprofile").await?
    } else {
        json!([])
    };
    // Return only configuration choices, never whole manager settings or credentials.
    let summarize = |rows: Value, root: bool| {
        rows.as_array()
            .map(|v| {
                v.iter()
                    .map(|r| {
                        if root {
                            json!({"id":r["id"],"path":r["path"]})
                        } else {
                            let guide=guides.iter().find(|p|r["id"].as_i64()==Some(p.profile_id));
                            json!({"id":r["id"],"name":r["name"],"trash_id":guide.map(|p|&p.trash_id),"url":guide.and_then(|p|p.url.as_ref())})
                        }
                    })
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default()
    };
    Ok(Json(
        json!({"roots":summarize(roots,true),"profiles":summarize(profiles,false),"metadata_profiles":summarize(metadata,false),"defaults":load_manager(&state,&id).await?.defaults}),
    ))
}
#[derive(Deserialize, Serialize, Clone)]
struct Defaults {
    root_folder: String,
    quality_profile: i64,
    #[serde(default)]
    quality_profile_trash_id: Option<String>,
    metadata_profile: Option<i64>,
    #[serde(default = "yes")]
    monitored: bool,
}
fn yes() -> bool {
    true
}
async fn prepare_library(state: &AppState, s: &Service) -> Result<()> {
    let c = Connection::open(state, s).await?;
    let roots = c.get("rootfolder").await?;
    let root = canonical_root(&s.kind);
    if roots
        .as_array()
        .ok_or_else(unavailable)?
        .iter()
        .any(|r| r["path"] == root)
    {
        return Ok(());
    }
    let parent = tokio::fs::canonicalize(&state.config.media)
        .await
        .map_err(|_| ApiError::conflict("Media storage is unavailable"))?;
    let path = std::path::PathBuf::from(root);
    if !path.starts_with(&parent) {
        return Err(ApiError::conflict("Manager root is outside media storage"));
    }
    if tokio::fs::symlink_metadata(&path)
        .await
        .is_ok_and(|m| m.file_type().is_symlink())
    {
        return Err(ApiError::conflict(
            "Canonical media roots cannot be symbolic links",
        ));
    }
    tokio::fs::create_dir_all(&path).await.map_err(|_| {
        ApiError::conflict("The server needs permission to create the canonical library directory")
    })?;
    let mut body = json!({"path":root});
    if s.kind == "lidarr" {
        // Lidarr requires profiles on its root record even before any artist is added.
        let profiles = c.get("qualityprofile").await?;
        let metadata = c.get("metadataprofile").await?;
        let quality = profiles[0]["id"].as_i64().ok_or_else(unavailable)?;
        let metadata = metadata[0]["id"].as_i64().ok_or_else(unavailable)?;
        body = json!({"path":root,"name":"Thelxinoe music","defaultQualityProfileId":quality,
            "defaultMetadataProfileId":metadata,"defaultMonitorOption":"none","defaultTags":[]});
    }
    c.call(reqwest::Method::POST, "rootfolder", &[], Some(body))
        .await?;
    Ok(())
}
async fn defaults(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(mut input): Json<Defaults>,
) -> Result<Json<Value>> {
    let p = security::require(&state, &headers, Capability::ManageServer).await?;
    let kind = load_manager(&state, &id).await?.kind;
    let _guard = state.managers.guard.service(&kind).await;
    let s = load_manager(&state, &id).await?;
    input.quality_profile_trash_id = recyclarr::profiles(&state, &id)
        .await?
        .into_iter()
        .find(|p| p.profile_id == input.quality_profile)
        .map(|p| p.trash_id);
    let c = Connection::open(&state, &s).await?;
    if !clean_path(&input.root_folder)
        || !c.get("qualityprofile").await?.as_array().is_some_and(|a| {
            a.iter()
                .any(|r| r["id"].as_i64() == Some(input.quality_profile))
        })
    {
        return Err(ApiError::bad(
            "Choose an existing library folder and a valid quality profile",
        ));
    }
    if s.kind == "lidarr"
        && !c
            .get("metadataprofile")
            .await?
            .as_array()
            .is_some_and(|a| a.iter().any(|r| r["id"].as_i64() == input.metadata_profile))
    {
        return Err(ApiError::bad("Choose an existing metadata profile"));
    }
    if !c
        .get("rootfolder")
        .await?
        .as_array()
        .into_iter()
        .flatten()
        .any(|r| r["path"] == input.root_folder)
    {
        if input.root_folder != canonical_root(&s.kind) || !installed_here(&state, &s.id).await? {
            return Err(ApiError::bad("Choose an existing manager root folder"));
        }
        prepare_library(&state, &s).await?;
    }
    storage::defaults(&state.db, id, input, p).await?;
    state.managers.connection_wake.notify_one();
    Ok(Json(json!({"saved":true})))
}
async fn test(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Value>> {
    security::require(&state, &headers, Capability::ManageServer).await?;
    Ok(Json(media_service::test(&state, &id).await?))
}
fn canonical_root(kind: &str) -> &'static str {
    match kind {
        "radarr" => "/media/movies",
        "sonarr" => "/media/tv",
        _ => "/media/music",
    }
}
/// Owned, installed or transferred: either may receive Thelxinoe-managed settings.
async fn owned_here(state: &AppState, key: &str) -> Result<bool> {
    let key = key.to_owned();
    Ok(storage::owned_here(key, &state.db).await?)
}
async fn installed_here(state: &AppState, key: &str) -> Result<bool> {
    let key = key.to_owned();
    Ok(storage::installed_here(key, &state.db).await?)
}

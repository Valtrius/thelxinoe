//! Narrow admin adapters for subtitle, indexer and download services.

#[path = "../storage/managers/support.rs"]
mod storage;

use super::*;
use media_service::{Action, load_support};
pub(super) fn router() -> Router<AppState> {
    Router::new()
        .route("/api/v1/admin/support", get(list).post(register))
        .route("/api/v1/admin/support/{id}", get(inspect).post(action))
        .route("/api/v1/admin/support/{id}/login", post(login))
}
async fn login(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(key): Path<String>,
) -> Result<Json<Value>> {
    security::require(&state, &headers, Capability::ManageServer).await?;
    let service = load_support(&state, &key).await?;
    if service.kind != "nzbget" {
        return Err(ApiError::not_found());
    }
    let credentials = service.credentials(&state)?;
    Ok(Json(json!({
        "username": credentials.username,
        "password": credentials.secret,
    })))
}
#[derive(Deserialize)]
struct Register {
    name: String,
    kind: String,
    container_id: String,
    port: u16,
    credentials: Credentials,
    #[serde(default)]
    native_url: String,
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
        .filter(|kind| !kind.is_manager())
        .ok_or_else(|| ApiError::bad("Choose Bazarr, Prowlarr, NZBGet or Seerr"))?;
    let id = media_service::register(
        &state,
        media_service::Registration {
            name: input.name,
            kind,
            container: input.container_id,
            port: input.port,
            credentials: input.credentials,
            url_base: input.url_base,
            native_url: input.native_url,
            allow_unverified: input.allow_unverified,
            setup: None,
        },
        p.user.id,
    )
    .await?;
    Ok(Json(json!({"id":id})))
}
async fn list(State(state): State<AppState>, headers: HeaderMap) -> Result<Json<Value>> {
    security::require(&state, &headers, Capability::ManageServer).await?;
    Ok(Json(listing(&state).await?))
}
pub(super) async fn listing(state: &AppState) -> Result<Value> {
    Ok(json!({"items":storage::list(&state.db).await?}))
}
pub(crate) async fn operational_health(state: &AppState) -> anyhow::Result<()> {
    let rows = storage::operational_health_read_support_services(&state.db).await?;
    let mut items = Vec::new();
    for (key, kind) in rows {
        let result = async {
            let mut service = load_support(state, &key).await?;
            if kind == "nzbget" && service.credentials(state)?.secret.is_empty() {
                match media_service::ensure_password(state, &key).await {
                    Ok(_) => service = load_support(state, &key).await?,
                    Err(error) => {
                        tracing::warn!(error = %error.2, "NZBGet's control password is not set yet");
                    }
                }
            }
            Connection::open(state, &service).await?.snapshot(false).await
        }
        .await;
        let value = match result {
            Ok(data) => {
                let problem = kind == "prowlarr"
                    && (data["health"].as_array().is_some_and(|r| !r.is_empty())
                        || data["indexers"].as_array().is_some_and(|rows| {
                            rows.iter().any(|r| {
                                r["disabled_until"]
                                    .as_str()
                                    .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
                                    .is_some_and(|date| date.timestamp() > now())
                            })
                        }));
                json!({"id":key,"kind":kind,"problem":problem,"rate":data["rate"],"paused":data["paused"],"remaining_mb":data["remaining_mb"],"queue_count":data["queue"].as_array().map(Vec::len),"health_count":data["health"].as_array().map(Vec::len)})
            }
            Err(_) => json!({"id":key,"kind":kind,"problem":true,"unavailable":true}),
        };
        items.push(value);
    }
    storage::operational_health_write_settings(items, &state.db).await
}
async fn inspect(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(key): Path<String>,
) -> Result<Json<Value>> {
    security::require(&state, &headers, Capability::ManageServer).await?;
    let s = load_support(&state, &key).await?;
    if s.kind == "prowlarr" {
        super::indexers::ensure_hosts(&state, &key).await?;
    }
    let result = async { Connection::open(&state, &s).await?.snapshot(true).await }.await;
    let error = result.as_ref().err().map(|e| e.2.clone());
    storage::inspect(&state.db, key, error).await?;
    state.notify_attention();
    Ok(Json(result?))
}
async fn action(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(key): Path<String>,
    Json(input): Json<Action>,
) -> Result<Json<Value>> {
    let p = security::require(&state, &headers, Capability::ManageServer).await?;
    let kind = load_support(&state, &key).await?.kind;
    let _lease = state.managers.maintenance(&state).await;
    let _guard = state.managers.guard.service(&kind).await;
    let s = load_support(&state, &key).await?;
    let c = Connection::open(&state, &s).await?;
    c.act(&input).await?;
    storage::action(&state.db, input.action, p, s.id).await?;
    Ok(Json(json!({"accepted":true})))
}

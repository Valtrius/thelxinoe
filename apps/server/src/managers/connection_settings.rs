use super::*;
#[path = "../storage/managers/connection_settings.rs"]
mod storage;

pub(super) fn router() -> Router<AppState> {
    Router::new()
        .route(
            "/api/v1/admin/services/{id}/connection",
            get(settings).put(save),
        )
        .route("/api/v1/admin/services/{id}/connection/test", post(test))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Edit {
    port: u16,
    url_base: String,
    secret: Option<String>,
    username: Option<String>,
    /// Point the connection at another container, such as one recreated under a new name.
    #[serde(default)]
    container_id: Option<String>,
    #[serde(default)]
    allow_unverified: bool,
}
async fn settings(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(key): Path<String>,
) -> Result<Json<Value>> {
    security::require(&state, &headers, Capability::ManageServer).await?;
    let service = connected(&state, &key).await?;
    let username = if service.kind == Kind::Nzbget {
        Some(service.credentials(&state)?.username)
    } else {
        None
    };
    Ok(Json(json!({"username":username})))
}
async fn test(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(key): Path<String>,
    Json(input): Json<Edit>,
) -> Result<Json<Value>> {
    edit(state, headers, key, input, true).await
}
async fn save(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(key): Path<String>,
    Json(input): Json<Edit>,
) -> Result<Json<Value>> {
    edit(state, headers, key, input, false).await
}
async fn edit(
    state: AppState,
    headers: HeaderMap,
    key: String,
    input: Edit,
    test: bool,
) -> Result<Json<Value>> {
    let actor = security::require(&state, &headers, Capability::ManageServer).await?;
    let kind = connected(&state, &key).await?.kind;
    let _guard = state.managers.guard.service(&kind).await;
    let service = connected(&state, &key).await?;
    if input.port == 0 || (!access::supported(&kind) && !input.url_base.is_empty()) {
        return Err(ApiError::bad("Choose a valid internal port and URL Base"));
    }
    let mut credentials = service.credentials(&state)?;
    if let Some(secret) = input.secret {
        credentials.secret = secret;
    }
    if let Some(username) = input.username {
        if kind != Kind::Nzbget {
            return Err(ApiError::bad("This connection does not use a username"));
        }
        credentials.username = username;
    }
    kind.accept(&credentials)?;
    let container = input
        .container_id
        .clone()
        .filter(|container| !container.is_empty())
        .unwrap_or_else(|| service.container.clone());
    if container != service.container && super::storage::provisioned(&state.db, &service).await? {
        return Err(ApiError::conflict(format!(
            "Thelxinoe owns this {} container; review it in Media services instead of choosing another one",
            kind.label()
        )));
    }
    let endpoint = media_service::inspect(
        &state,
        kind,
        &container,
        input.port,
        &input.url_base,
        &credentials,
        test || input.allow_unverified,
    )
    .await?;
    if test {
        if !endpoint.running {
            return Err(ApiError::conflict(format!(
                "The {} container is stopped; start it before testing the connection",
                endpoint.container_name
            )));
        }
        return Ok(Json(json!({"healthy":true})));
    }
    let saved = storage::Saved {
        container,
        port: input.port,
        url_base: input.url_base,
        credential: credentials.seal(&state, kind, &key)?,
        endpoint,
    };
    if !storage::save(&state.db, service, saved, actor.user.id).await? {
        return Err(ApiError::conflict(
            "Finish the current installation, transfer, recovery or update before editing this connection, and choose a container no other service uses",
        ));
    }
    state.managers.connection_wake.notify_one();
    state
        .emit(None, "stack.changed", json!({"service_id":key}))
        .await?;
    Ok(Json(json!({"id":key})))
}

//! Follow a Connected service across Docker recreation without taking ownership of it.
//!
//! Compose, Watchtower and similar updaters replace a container while keeping its
//! name and mounts. Thelxinoe accepts the recreated container only when it keeps the recorded
//! name, the exact mount evidence and the same service API identity and credentials.
use super::*;

/// Return the container that now serves `id`, after `missing` disappeared from Docker.
pub(super) async fn follow(state: &AppState, id: &str, missing: &str) -> Result<String> {
    let s = connected(state, id).await?;
    let service = s.kind.label();
    if s.container != missing {
        // Another request already followed the recreated container.
        return Ok(s.container);
    }
    let lost = |detail: &str| {
        ApiError(
            axum::http::StatusCode::CONFLICT,
            "container_missing",
            format!("{service}'s container no longer exists. {detail}"),
        )
    };
    // Owned services keep the identity their controller records.
    if storage::provisioned(&state.db, &s).await? {
        return Err(lost("Review it in Media services."));
    }
    let name = s.container_name.as_str();
    if name.is_empty() {
        return Err(lost("Choose its current container in Edit connection."));
    }
    let containers = docker(state, "containers").await?;
    let Some(recreated) = containers["items"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|row| {
            row["names"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|n| n.as_str().map(|n| n.trim_start_matches('/')) == Some(name))
        })
        .and_then(|row| row["id"].as_str())
        .map(str::to_owned)
    else {
        return Err(lost(&format!(
            "No container is named {name} anymore; if it was recreated under another name, choose it in Edit connection."
        )));
    };
    let (base, media_source) = media_service::route(state, s.kind, &recreated, s.port).await?;
    if media_source != s.media_source {
        return Err(ApiError::conflict(format!(
            "{service}'s container was recreated as {name} with different storage mounts. Review the new layout in Edit connection before Thelxinoe uses it."
        )));
    }
    if docker(state, &format!("containers/{recreated}")).await?["running"] != true {
        return Err(ApiError(
            axum::http::StatusCode::CONFLICT,
            "dependency_unavailable",
            format!("{service}'s container was recreated as {name} and hasn't started yet"),
        ));
    }
    // The stored credential proves the recreated container serves the same application state.
    Connection::validation(
        state,
        base,
        s.url_base.clone(),
        s.credentials(state)?,
        s.kind,
    )
    .verify()
    .await?;
    if !storage::follow(
        &state.db,
        id.to_owned(),
        missing.to_owned(),
        recreated.clone(),
    )
    .await?
    {
        return match connected(state, id).await {
            Ok(current) if current.container != missing => Ok(current.container),
            _ => Err(lost(
                "Its recreated container already belongs to another service's connection; choose its container in Edit connection.",
            )),
        };
    }
    tracing::info!(service = %id, "Followed a recreated service container");
    state.managers.connection_wake.notify_one();
    state
        .emit(None, "stack.changed", json!({"service_id":id}))
        .await?;
    Ok(recreated)
}

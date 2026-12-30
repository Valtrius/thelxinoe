//! Administrator policy and durable orchestration; Docker journal remains authoritative.

#[path = "../storage/managers/updates.rs"]
mod storage;

use super::*;
use service_releases::ServiceRelease;
use thelxinoe_core::operations::ServiceUpdateStage;

#[cfg(test)]
#[path = "../storage/managers/update_tests.rs"]
mod tests;

pub(super) fn router() -> Router<AppState> {
    Router::new()
        .route("/api/v1/admin/service-updates", get(list))
        .route("/api/v1/admin/service-updates/policy/{id}", post(policy))
        .route("/api/v1/admin/service-updates/check", post(discover))
        .route(
            "/api/v1/admin/service-updates/preflight/{id}",
            post(preflight),
        )
        .route("/api/v1/admin/service-updates/{id}/{action}", post(action))
}
#[derive(Deserialize)]
struct Policy {
    policy: String,
    window_start: u8,
    window_end: u8,
}
async fn policy(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(key): Path<String>,
    Json(input): Json<Policy>,
) -> Result<Json<Value>> {
    let p = security::require(&state, &headers, Capability::ManageServer).await?;
    if uuid::Uuid::parse_str(&key).is_err()
        || !["automatic", "notify", "inherit"].contains(&input.policy.as_str())
        || input.window_start > 23
        || input.window_end > 23
    {
        return Err(ApiError::bad("Invalid update policy or maintenance window"));
    }
    storage::policy(&state.db, key, input, p).await?;
    Ok(Json(json!({"saved":true})))
}
async fn list(State(state): State<AppState>, headers: HeaderMap) -> Result<Json<Value>> {
    security::require(&state, &headers, Capability::ManageServer).await?;
    Ok(Json(listing(&state).await?))
}
pub(super) async fn listing(state: &AppState) -> Result<Value> {
    let server_policy = crate::product::configured_policy(state).await?;
    let mut value = storage::list(&state.db).await?;
    value["server_policy"] = json!(server_policy);
    if let Ok(observed) = controller::read(state, "/updates").await {
        for item in value["items"].as_array_mut().ok_or_else(unavailable)? {
            if let Some(current) = observed["items"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|v| v["id"] == item["id"])
            {
                item["classification"] = current["classification"].clone();
            }
        }
    }
    Ok(value)
}
async fn discover(State(state): State<AppState>, headers: HeaderMap) -> Result<Json<Value>> {
    security::require(&state, &headers, Capability::ManageServer).await?;
    check_releases(&state, true).await?;
    Ok(Json(json!({"checked":true})))
}
async fn preflight(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(service): Path<String>,
) -> Result<Json<Value>> {
    let p = security::require(&state, &headers, Capability::ManageServer).await?;
    let key = enqueue(&state, &service, Some(p.user.id)).await?;
    Ok(Json(json!({"id":key,"state":"queued"})))
}
async fn enqueue(state: &AppState, service: &str, actor: Option<String>) -> Result<String> {
    if uuid::Uuid::parse_str(service).is_err() {
        return Err(ApiError::bad("Invalid service"));
    }
    let service = service.to_owned();
    let key = id();
    let returned = key.clone();
    let inserted = storage::enqueue(service, key, &state.db, actor).await?;
    if !inserted {
        return Err(ApiError::conflict(
            "Service is unavailable or already has an active update",
        ));
    }
    Ok(returned)
}
async fn action(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((key, action)): Path<(String, String)>,
) -> Result<Json<Value>> {
    let p = security::require(&state, &headers, Capability::ManageServer).await?;
    if !["activate", "recover"].contains(&action.as_str()) {
        return Err(ApiError::bad("Unsupported update action"));
    }
    queue_action(&state, key, action, Some(p.user.id)).await?;
    Ok(Json(json!({"queued":true})))
}
async fn queue_action(
    state: &AppState,
    key: String,
    action: String,
    actor: Option<String>,
) -> Result<()> {
    let changed = storage::queue_action(&state.db, key, action, actor).await?;
    if !changed {
        return Err(ApiError::conflict("Update is not ready for that action"));
    }
    Ok(())
}
async fn progress(
    state: &AppState,
    key: &str,
    stage: &str,
    candidate: Option<String>,
    error: Option<String>,
) -> Result<()> {
    let key = key.to_owned();
    let stage = stage.to_owned();
    storage::progress(key, stage, &state.db, candidate, error).await?;
    Ok(())
}
async fn idle(state: &AppState, provision: &str) -> Result<()> {
    let provision = provision.to_owned();
    let (kind, service) = storage::idle_read_stack_provisions(provision.clone(), &state.db).await?;
    let active = storage::idle_read_playback_sessions(&state.db).await?;
    if active {
        return Err(ApiError::conflict(
            "Updates wait for active playback to finish",
        ));
    }
    let observed = controller::read(state, "").await?;
    let live = observed["items"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|item| item["id"] == provision)
        .ok_or_else(unavailable)?;
    if stack::confirmed_stopped(live)? {
        return Ok(());
    }
    if kind == "recyclarr" {
        return Err(ApiError::conflict(
            "Stop the Recyclarr job definition before updating",
        ));
    }
    media_service::ensure_idle(state, &service).await
}

pub(crate) async fn run_job(state: &AppState, job: &thelxinoe_jobs::Job) -> anyhow::Result<bool> {
    let key = job.payload["id"]
        .as_str()
        .ok_or_else(|| anyhow::anyhow!("Missing update identity"))?;
    let action = job.payload["action"].as_str().unwrap_or("");
    let lookup = key.to_owned();
    let server_policy = crate::product::configured_policy(state)
        .await
        .map_err(|e| anyhow::anyhow!("{}", e.2))?;
    let automatic = storage::run_job_read_service_updates(lookup, &state.db).await?;
    let kind = stack::service_kind(state, automatic.1.clone())
        .await?
        .ok_or_else(|| anyhow::anyhow!("Owned service no longer exists"))?;
    let _lease = state.managers.maintenance(state).await;
    let kinds = if kind == "recyclarr" {
        vec!["recyclarr", "radarr", "sonarr"]
    } else {
        vec![kind.as_str()]
    };
    let _guard = state.managers.guard.services(&kinds).await;
    let inherited = automatic
        .2
        .as_deref()
        .is_none_or(|policy| policy == "inherit");
    let mode = if inherited {
        server_policy.policy.clone()
    } else {
        automatic
            .2
            .clone()
            .unwrap_or_else(|| server_policy.policy.clone())
    };
    let start = if inherited {
        server_policy.window_start as u32
    } else {
        automatic.3.unwrap_or(server_policy.window_start as u32)
    };
    let end = if inherited {
        server_policy.window_end as u32
    } else {
        automatic.4.unwrap_or(server_policy.window_end as u32)
    };
    if automatic.0
        && ["queued", "queued-activate"].contains(&automatic.5.as_str())
        && action != "recover"
    {
        let wait = if crate::backups::holds_updates(state)
            .await
            .map_err(|e| anyhow::anyhow!("{}", e.2))?
        {
            Some("Waiting for the automatic backup to finish".to_owned())
        } else if mode != "automatic" {
            Some("Waiting for the Automatic update policy".to_owned())
        } else if !crate::timezones::in_server_window(state, start, end).await? {
            Some("Waiting for the maintenance window".to_owned())
        } else if let Err(error) = idle(state, &automatic.1).await {
            Some(format!("Waiting for an idle service: {}", error.2))
        } else {
            None
        };
        if let Some(reason) = wait {
            storage::postpone(job.id.clone(), key.into(), reason, Some(action), &state.db).await?;
            return Ok(false);
        }
    }
    let queued = automatic.5.starts_with("queued");
    let result = async {
        // A submitted attempt already recorded what it replaces.
        if queued && kind == "recyclarr" && matches!(action, "preflight" | "activate") {
            recyclarr::capture_update(state, &automatic.1).await?;
        }
        run_locked(state, key, action).await?;
        if kind == "recyclarr" {
            recyclarr::current_configuration(state, &automatic.1).await?;
        }
        Ok::<(), Stopped>(())
    }
    .await;
    if let Err(stopped) = result {
        let error = match stopped {
            // The journal shows on the next pass what became of the attempt.
            Stopped::Unknown(reason) => {
                storage::postpone(job.id.clone(), key.into(), reason, None, &state.db).await?;
                return Ok(false);
            }
            // Nothing was accepted, so the attempt is queued again.
            Stopped::Failed(error) if error.is_contended() => {
                storage::postpone(job.id.clone(), key.into(), error.2, Some(action), &state.db)
                    .await?;
                return Ok(false);
            }
            Stopped::Failed(error) => error,
        };
        progress(state, key, "blocked", None, Some(error.2.clone()))
            .await
            .map_err(|e| anyhow::anyhow!("{}", e.2))?;
        state
            .emit(None, "service.update.blocked", json!({"id":key}))
            .await?;
        anyhow::bail!("{}", error.2);
    }
    if action == "preflight" {
        // The minute scheduler retries what this could not queue.
        let _ = activate_ready(state).await;
    }
    Ok(true)
}
/// Why an attempt stopped before the controller settled it.
#[derive(Debug)]
enum Stopped {
    Failed(ApiError),
    /// The controller holds, or may hold, an attempt it couldn't report on.
    Unknown(String),
}
impl<E: Into<ApiError>> From<E> for Stopped {
    fn from(error: E) -> Self {
        Self::Failed(error.into())
    }
}
fn journal_unread(error: controller::Error) -> Stopped {
    if error.unsettled() {
        Stopped::Unknown(error.message)
    } else {
        error.into()
    }
}
async fn run_locked(state: &AppState, key: &str, action: &str) -> std::result::Result<(), Stopped> {
    let lookup = key.to_owned();
    let (service, stage, authorized, discovered, automatic) =
        storage::run_locked(lookup, &state.db).await?;
    if !authorized {
        return Err(ApiError::forbidden().into());
    }
    if matches!(
        ServiceUpdateStage::from(stage.as_str()),
        ServiceUpdateStage::Committed | ServiceUpdateStage::RolledBack
    ) {
        return Ok(());
    }
    let observed = controller::read(state, "/updates").await.map_err(|error| {
        if stage.starts_with("queued") {
            error.into()
        } else {
            journal_unread(error)
        }
    })?;
    let existing = observed["items"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|u| u["id"] == key)
        .cloned();
    // The controller refused this attempt before journaling it, so it changed nothing.
    if action == "recover" && existing.is_none() {
        progress(state, key, "rolled-back", None, None).await?;
        state
            .emit(
                None,
                "service.update.changed",
                json!({"id":key,"state":"rolled-back"}),
            )
            .await?;
        return Ok(());
    }
    let submit = match action {
        "preflight" => existing.is_none(),
        "activate" => existing.as_ref().is_some_and(|v| v["stage"] == "ready"),
        "recover" => true,
        _ => return Err(ApiError::bad("Unsupported update job").into()),
    };
    if submit {
        if action != "recover" {
            idle(state, &service).await?;
        }
        progress(state, key, "submitting", None, None).await?;
        let path = if action == "preflight" {
            format!("/{service}/preflight")
        } else {
            format!("/updates/{key}/{action}")
        };
        let mut body = json!({ "operation_id": key });
        if action == "preflight" {
            // The replacement is built later from this preflight's journal.
            body["timezone"] = json!(crate::timezones::server_zone_name(&state.db).await?);
            // Install what the scheduler and the administrator saw, not whatever the tag
            // points to by now.
            body["candidate"] = json!(discovered);
            body["automatic"] = json!(automatic);
        }
        controller::send(state, &path, body)
            .await
            .map_err(|error| match error.failure {
                controller::Failure::Unanswered => Stopped::Unknown(error.message),
                _ => error.into(),
            })?;
    }
    loop {
        let items = controller::read(state, "/updates")
            .await
            .map_err(journal_unread)?;
        let update = items["items"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|v| v["id"] == key)
            .ok_or_else(unavailable)?;
        let stage = ServiceUpdateStage::from(update["stage"].as_str().ok_or_else(unavailable)?);
        progress(
            state,
            key,
            stage.as_str(),
            update["candidate"].as_str().map(str::to_owned),
            update["error"].as_str().map(str::to_owned),
        )
        .await?;
        if matches!(
            stage,
            ServiceUpdateStage::Committed | ServiceUpdateStage::RuntimeFailure
        ) && update["container_id"].is_string()
        {
            reconnect(
                state,
                &service,
                update["container_id"].as_str().ok_or_else(unavailable)?,
            )
            .await?;
        }
        if stage.settled() {
            state
                .emit(
                    None,
                    "service.update.changed",
                    json!({"id":key,"state":stage}),
                )
                .await?;
            return Ok(());
        }
        if update["operation_active"] == false {
            progress(
                state,
                key,
                "recovery-required",
                None,
                Some("Controller operation was interrupted; explicit recovery is required".into()),
            )
            .await?;
            state
                .emit(
                    None,
                    "service.update.changed",
                    json!({"id":key,"state":"recovery-required"}),
                )
                .await?;
            return Ok(());
        }
        // Keep the playback lease until work is terminal or the controller proves its gate is free.
        // Missing ownership information is inconclusive, including with an older controller.
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    }
}
async fn reconnect(state: &AppState, provision: &str, container: &str) -> Result<()> {
    let provision = provision.to_owned();
    let container = container.to_owned();
    storage::reconnect(provision, container, &state.db).await?;
    Ok(())
}
async fn check_releases(state: &AppState, force: bool) -> Result<()> {
    let server_policy = crate::product::configured_policy(state).await?;
    let raw = storage::check_releases_read_stack_provisions(&state.db).await?;
    let rows = raw
        .into_iter()
        .map(|(id, kind, policy, start, end, checked)| {
            let inherited = policy.as_deref().is_none_or(|value| value == "inherit");
            let mode = if inherited {
                server_policy.policy.clone()
            } else {
                policy.unwrap_or_else(|| server_policy.policy.clone())
            };
            let start = if inherited {
                server_policy.window_start as u32
            } else {
                start.unwrap_or(server_policy.window_start as u32)
            };
            let end = if inherited {
                server_policy.window_end as u32
            } else {
                end.unwrap_or(server_policy.window_end as u32)
            };
            (id, kind, mode, start, end, checked)
        })
        .collect::<Vec<_>>();
    let pending: Vec<_> = rows
        .into_iter()
        .filter(|r| force || now() - r.5 >= 21600)
        .collect();
    if pending.is_empty() {
        return Ok(());
    }
    // Persist failed discovery too, so scheduled checks expose an error and
    // do not silently leave an old candidate looking current.
    let releases = controller::read(state, "/releases")
        .await
        .unwrap_or(Value::Null);
    let stack = controller::read(state, "").await?;
    // Metadata availability must never prevent discovery of an image update.
    let lookups = releases["items"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|r| pending.iter().any(|p| r["kind"] == p.1))
        .filter_map(|r| {
            let kind = r["kind"].as_str()?;
            let image = r["image"].as_str()?;
            Some(async move {
                let release = service_releases::metadata(kind, image, &r["labels"]).await;
                (kind, release)
            })
        });
    let metadata: std::collections::HashMap<_, _> = futures_util::future::join_all(lookups)
        .await
        .into_iter()
        .collect();
    for (service, kind, _, start, end, _) in pending {
        let discovered = releases["items"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|r| r["kind"] == kind);
        let candidate = discovered
            .and_then(|r| r["image"].as_str())
            .map(str::to_owned);
        let release = metadata
            .get(kind.as_str())
            .cloned()
            .flatten()
            .filter(|r| Some(r.image.as_str()) == candidate.as_deref());
        let current = stack["items"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|r| r["id"] == service)
            .and_then(|r| r["image"].as_str());
        let changed = current.is_some() && candidate.as_deref().is_some_and(|c| Some(c) != current);
        let key = service.clone();
        let found = candidate.clone();
        let mode = "inherit".to_owned();
        storage::check_releases_write_service_update_policy(
            start, end, key, found, release, mode, &state.db,
        )
        .await?;
        if changed {
            state
                .emit(
                    None,
                    "service.update.available",
                    json!({"service_id":service,"candidate":candidate}),
                )
                .await?;
        }
    }
    Ok(())
}

/// Seconds before an automatic attempt that ended blocked without a verdict on its
/// candidate (registry outage, busy service) is tried again: the next window, typically.
const UNVERIFIED_RETRY: i64 = 6 * 3600;

async fn schedule_updates(state: &AppState) -> Result<()> {
    let server_policy = crate::product::configured_policy(state).await?;
    let mut due = Vec::new();
    for candidate in storage::discovered_candidates(&state.db).await? {
        if candidate
            .blocked
            .as_ref()
            .is_some_and(|(_, updated)| now() - updated < UNVERIFIED_RETRY)
        {
            continue;
        }
        let inherited = candidate.policy == "inherit";
        let mode = if inherited {
            &server_policy.policy
        } else {
            &candidate.policy
        };
        let (start, end) = if inherited {
            (server_policy.window_start, server_policy.window_end)
        } else {
            (candidate.window_start, candidate.window_end)
        };
        if mode == "automatic"
            && crate::timezones::in_server_window(state, start.into(), end.into()).await?
        {
            due.push(candidate);
        }
    }
    if due.is_empty() || crate::backups::holds_updates(state).await? {
        return Ok(());
    }
    let stack = controller::read(state, "").await?;
    let verdicts = if due.iter().any(|candidate| candidate.blocked.is_some()) {
        controller::read(state, "/updates").await.ok()
    } else {
        None
    };
    for candidate in due {
        // A candidate that failed its checks stays blocked; without verdicts, keep waiting.
        if let Some((attempt, _)) = &candidate.blocked
            && verdicts.as_ref().is_none_or(|verdicts| {
                verdicts["items"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .any(|u| u["id"] == attempt.as_str() && u["classification"] == "incompatible")
            })
        {
            continue;
        }
        let current = stack["items"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|item| item["id"] == candidate.service_id)
            .and_then(|item| item["image"].as_str());
        if current.is_some_and(|image| image != candidate.image) {
            let _ = enqueue(state, &candidate.service_id, None).await;
        }
    }
    Ok(())
}

/// Queues activation of every prepared update its policy lets install now.
async fn activate_ready(state: &AppState) -> anyhow::Result<()> {
    let server_policy = crate::product::configured_policy(state)
        .await
        .map_err(|e| anyhow::anyhow!("{}", e.2))?;
    let raw = storage::run(&state.db).await?;
    let backup = crate::backups::holds_updates(state).await.unwrap_or(true);
    for (key, policy, start, end) in raw {
        let inherited = policy.as_deref().is_none_or(|value| value == "inherit");
        let mode = if inherited {
            server_policy.policy.as_str()
        } else {
            policy.as_deref().unwrap_or(server_policy.policy.as_str())
        };
        if backup || mode != "automatic" {
            continue;
        }
        let start = if inherited {
            server_policy.window_start as u32
        } else {
            start.unwrap_or(server_policy.window_start as u32)
        };
        let end = if inherited {
            server_policy.window_end as u32
        } else {
            end.unwrap_or(server_policy.window_end as u32)
        };
        if crate::timezones::in_server_window(state, start, end).await? {
            let _ = queue_action(state, key, "activate".into(), None).await;
        }
    }
    Ok(())
}
pub(crate) async fn run(state: AppState) -> anyhow::Result<()> {
    loop {
        // Failures remain visible in policy/update state; they never terminate the server.
        let _ = check_releases(&state, false).await;
        // Registry discovery and maintenance have separate clocks. Retain the
        // discovery until the window opens without locking service controls.
        let _ = schedule_updates(&state).await;
        activate_ready(&state).await?;
        tokio::time::sleep(std::time::Duration::from_secs(60)).await;
    }
}

#[cfg(test)]
mod offline_tests {
    use super::*;
    use crate::test_support::fixture;

    #[tokio::test]
    async fn stopped_update_requires_positive_docker_evidence_and_keeps_idle_guards() {
        let (_temp, state, _cookie) = fixture().await;
        let key = id();
        let insert = key.clone();
        state.db.write("test.offline_update",move|db| {
            db.execute("INSERT INTO stack_provisions(id,kind,actor_id,host_port,credential,state,container_id,service_id,created_at,updated_at) VALUES (?1,'radarr','alice',17878,X'01','complete','old','integration',1,1)",[insert])?;Ok(())
        }).await.unwrap();
        for (observed, allowed) in [
            (
                json!({"existence":"present","phase":"active","drift":false,"running":false}),
                true,
            ),
            (
                json!({"existence":"present","phase":"active","drift":false,"running":true}),
                false,
            ),
            (
                json!({"existence":"unknown","phase":"active","drift":null,"running":null}),
                false,
            ),
            (
                json!({"existence":"missing","phase":"active","drift":null,"running":false}),
                false,
            ),
            (
                json!({"existence":"present","phase":"active","drift":true,"running":false}),
                false,
            ),
        ] {
            let mut observed = observed;
            observed["id"] = json!(key);
            state
                .managers
                .docker
                .lock()
                .unwrap()
                .insert("stack".into(), json!({"items":[observed]}));
            assert_eq!(idle(&state, &key).await.is_ok(), allowed);
        }
    }
}

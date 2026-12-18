//! Journaled, isolated service updates. Production activation is an explicit one-way boundary.
use super::*;
use crate::recovery::{RollbackAction, RollbackPhase};
use reqwest::Method;
use std::{path::PathBuf, time::Duration};

#[derive(Clone, Serialize, Deserialize)]
struct Update {
    id: String,
    service: String,
    candidate: String,
    stage: String,
    classification: String,
    error: Option<String>,
    old: Managed,
    was_running: bool,
    snapshot_complete: bool,
    recovery_complete: bool,
    activation_crossed: bool,
    #[serde(default)]
    rollback_phase: Option<RollbackPhase>,
    candidate_container: Option<String>,
    replacement: Option<String>,
    #[serde(default)]
    replacement_intent: Option<creation::Intent>,
    #[serde(default)]
    configuration_revision: Option<String>,
    #[serde(default)]
    configuration_candidate_revision: Option<String>,
    /// The server's time zone at preflight; journals from earlier releases have none.
    #[serde(default)]
    timezone: Option<String>,
}
fn path(key: &str) -> PathBuf {
    store::root().join("updates").join(key)
}
fn read(key: &str) -> Result<Update> {
    id(key)?;
    let update: Update = persisted(store::read(&path(key).join("update.json")))?;
    validate_record(&update)?;
    Ok(update)
}
fn validate_record(u: &Update) -> Result<()> {
    crate::recovery::validate(u.rollback_phase, &u.stage)?;
    if u.rollback_phase == Some(RollbackPhase::Activating) && u.activation_crossed {
        return Err(conflict(
            "Recovery journal mixes replacement activation and original restart",
        ));
    }
    Ok(())
}
fn read_listed(key: &str) -> Result<Option<Update>> {
    id(key)?;
    // A different service can remove its update copies after directory discovery.
    let bytes = match std::fs::read(path(key).join("update.json")) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(unavailable()),
    };
    let update: Update = serde_json::from_slice(&bytes).map_err(|_| unavailable())?;
    validate_record(&update)?;
    Ok(Some(update))
}
fn write(u: &Update) -> Result<()> {
    validate_record(u)?;
    persisted(store::write_json(&path(&u.id).join("update.json"), u))
}
fn public(u: &Update) -> Value {
    json!({"id":u.id,"service_id":u.service,"candidate":u.candidate,"stage":u.stage,"classification":u.classification,"error":u.error,"activation_crossed":u.activation_crossed,"container_id":u.replacement})
}
pub(super) fn invalidate_recyclarr(service: &str) -> Result<()> {
    let root = store::root().join("updates");
    if !root.is_dir() {
        return Ok(());
    }
    for entry in std::fs::read_dir(root).map_err(|_| unavailable())? {
        let entry = entry.map_err(|_| unavailable())?;
        if !entry.path().join("update.json").is_file() {
            continue;
        }
        if let Some(mut update) = read_listed(&entry.file_name().to_string_lossy())?
            && update.service == service
            && update.stage == "ready"
        {
            update.stage = "blocked".into();
            update.classification = "stale-configuration".into();
            update.error = Some("Recyclarr configuration changed; run preflight again".into());
            write(&update)?;
        }
    }
    Ok(())
}
pub(super) async fn list(State(runtime): State<Runtime>) -> Result<Json<Value>> {
    let root = store::root().join("updates");
    let mut items = Vec::new();
    if root.exists() {
        for entry in std::fs::read_dir(root).map_err(|_| unavailable())? {
            let entry = entry.map_err(|_| unavailable())?;
            if entry.path().join("update.json").is_file()
                && let Some(update) = read_listed(&entry.file_name().to_string_lossy())?
            {
                // A free gate proves no worker can still copy or restart this service.
                // Reread under that gate so a worker's terminal write cannot be mistaken for an orphan.
                let guard = runtime.0.try_service(&update.old.kind).ok();
                let update = if guard.is_some() {
                    let Some(current) = read_listed(&entry.file_name().to_string_lossy())? else {
                        continue;
                    };
                    current
                } else {
                    update
                };
                let mut value = public(&update);
                value["operation_active"] = json!(guard.is_none());
                items.push(value);
            }
        }
    }
    Ok(Json(json!({"items":items})))
}
pub(super) async fn verified(s: &Managed, d: &Deployment) -> Result<Value> {
    let raw = engine(&format!("/containers/{}/json", s.container)).await?;
    verify_fingerprint(d, s, &raw).await?;
    Ok(raw)
}

pub(super) async fn retained_originals(d: &Deployment, service: &Managed) -> Result<Vec<String>> {
    let root = store::root().join("updates");
    let mut retained = Vec::new();
    if !root.exists() {
        return Ok(retained);
    }
    for entry in std::fs::read_dir(root).map_err(|_| unavailable())? {
        let entry = entry.map_err(|_| unavailable())?;
        if !entry.path().join("update.json").is_file() {
            continue;
        }
        let Some(update) = read_listed(&entry.file_name().to_string_lossy())? else {
            continue;
        };
        if update.service != service.id
            || update.old.container == service.container
            || !update.activation_crossed
            || !matches!(
                update.stage.as_str(),
                "activating" | "committed" | "runtime-failure"
            )
        {
            continue;
        }
        match verified(&update.old, d).await {
            Ok(raw) if raw["State"]["Running"] == false => retained.push(update.old.container),
            Err((StatusCode::NOT_FOUND, _)) => {}
            _ => {
                return Err(conflict(
                    "A retained update container is running or changed; stop and reconcile it before recovery",
                ));
            }
        }
    }
    Ok(retained)
}
pub(super) fn removable_updates(service: &str) -> Result<Vec<String>> {
    let root = store::root().join("updates");
    let mut keys = Vec::new();
    if root.exists() {
        for entry in std::fs::read_dir(root).map_err(|_| unavailable())? {
            let entry = entry.map_err(|_| unavailable())?;
            if !entry.path().join("update.json").is_file() {
                continue;
            }
            let Some(update) = read_listed(&entry.file_name().to_string_lossy())? else {
                continue;
            };
            if update.service == service {
                if !thelxinoe_core::service_update::finished(&update.stage) {
                    return Err(conflict(
                        "Finish or recover the service update before removal",
                    ));
                }
                keys.push(update.id);
            }
        }
    }
    Ok(keys)
}
#[derive(Deserialize)]
pub(super) struct Preflight {
    operation_id: String,
    #[serde(default)]
    timezone: Option<String>,
    /// The image the server discovered. Servers from earlier releases send none.
    #[serde(default)]
    candidate: Option<String>,
    #[serde(default)]
    automatic: bool,
}
/// Discovery and preflight would resolve the tag at different times, and a tag pushed in
/// between made each committed attempt differ from the discovered image the scheduler
/// compares, so it updated the service again every minute of its window.
async fn update_image(
    t: templates::Template,
    requested: Option<String>,
    current: &str,
    automatic: bool,
) -> Result<String> {
    let image = match (templates::pinned_image(t)?, requested) {
        (Some(pinned), Some(requested)) if pinned != requested => {
            return Err(conflict(
                "This image is no longer the curated release; check for updates again",
            ));
        }
        (Some(pinned), _) => pinned,
        (None, Some(requested)) if templates::pins_template_image(t, &requested) => requested,
        (None, Some(_)) => return Err(conflict("The requested image isn't one of this service's")),
        (None, None) => crate::stack::stable_image(t).await?,
    };
    // Manual preflight also qualifies configuration on the installed image.
    if automatic && image == current {
        return Err(conflict("The service already runs this image"));
    }
    Ok(image)
}
pub(super) async fn preflight(
    State(runtime): State<Runtime>,
    Path(key): Path<String>,
    Json(input): Json<Preflight>,
) -> Result<Json<Value>> {
    id(&input.operation_id)?;
    if load(&key)?.hold.is_some() {
        return Err(conflict(
            "Updates wait until the service's ownership transfer or recovery completes",
        ));
    }
    if path(&input.operation_id).join("update.json").exists() {
        let existing = read(&input.operation_id)?;
        if existing.service != key {
            return Err(conflict("Update identity belongs to another service"));
        }
        return Ok(Json(public(&existing)));
    }
    let guard = runtime
        .0
        .try_service(&load(&key)?.kind)
        .map_err(|_| conflict("This service or the deployment has an active operation"))?;
    let d = bootstrap().await?;
    let mut s = load(&key)?;
    if s.phase != "active" {
        return Err(conflict("Service requires recovery before an update"));
    }
    let raw = verified(&s, &d).await?;
    let t = templates::find(&s.kind).ok_or_else(unavailable)?;
    let candidate = update_image(t, input.candidate, &s.image, input.automatic).await?;
    let mut u = Update {
        id: input.operation_id,
        service: s.id.clone(),
        candidate,
        stage: "preparing".into(),
        classification: "pending".into(),
        error: None,
        old: s.clone(),
        was_running: raw["State"]["Running"] == true,
        snapshot_complete: false,
        recovery_complete: false,
        activation_crossed: false,
        rollback_phase: Some(RollbackPhase::Copying),
        candidate_container: None,
        replacement: None,
        replacement_intent: None,
        configuration_revision: None,
        configuration_candidate_revision: None,
        timezone: input.timezone,
    };
    write(&u)?;
    s.phase = "updating".into();
    s.active_update = Some(u.id.clone());
    save(&s)?;
    let result = public(&u);
    tokio::spawn(async move {
        let _guard = guard;
        if let Err(error) = check(&d, &mut u).await {
            u.stage = "blocked".into();
            u.classification = "unable-to-verify".into();
            u.error = Some(error.1.to_string());
            // The old container has not changed its spec or appdata during preflight.
            if cleanup_candidate(&u).await.is_ok()
                && verified(&u.old, &d).await.is_ok()
                && restart_old(&u).await.is_ok()
            {
                let _ = save(&u.old);
            }
            let _ = publish(&d, &u).await;
        }
    });
    Ok(Json(result))
}
pub(super) async fn current_image() -> Result<String> {
    let self_id = std::env::var("HOSTNAME").ok();
    #[cfg(test)]
    let self_id = crate::test_support::DOCKER
        .try_with(|_| "controller-fixture".to_owned())
        .ok()
        .or(self_id);
    let self_id = self_id.ok_or_else(unavailable)?;
    let c = engine(&format!("/containers/{self_id}/json")).await?;
    let image = immutable(&c)?;
    // Keep the trusted worker image addressable when the bootstrap tag advances.
    request(
        Method::POST,
        &format!(
            "/images/{image}/tag?repo=thelxinoe-controller-worker&tag={}",
            &image[7..]
        ),
        None,
    )
    .await?;
    Ok(image)
}
pub(super) async fn start(container: &str) -> Result<()> {
    request(
        Method::POST,
        &format!("/containers/{container}/start"),
        None,
    )
    .await
    .map(|_| ())
}
pub(super) async fn stop(container: &str) -> Result<()> {
    request(
        Method::POST,
        &format!("/containers/{container}/stop?t=30"),
        None,
    )
    .await
    .map(|_| ())
}
pub(super) async fn remove(container: &str) -> Result<()> {
    match request(
        Method::DELETE,
        &format!("/containers/{container}?force=true&v=false"),
        None,
    )
    .await
    {
        Ok(_) | Err((StatusCode::NOT_FOUND, _)) => Ok(()),
        Err(e) => Err(e),
    }
}
async fn restart_old(u: &Update) -> Result<()> {
    if u.was_running
        && engine(&format!("/containers/{}/json", u.old.container)).await?["State"]["Running"]
            != true
    {
        start(&u.old.container).await?;
    }
    Ok(())
}
fn host_path(d: &Deployment, u: &Update, leaf: &str) -> String {
    format!("{}/updates/{}/{leaf}", d.appdata_source, u.id)
}
async fn worker(
    d: &Deployment,
    u: &Update,
    source: &str,
    destination: &str,
    restore: bool,
    label: &str,
) -> Result<()> {
    copy_state(d, &u.id, source, destination, restore, label).await
}
pub(super) async fn copy_state(
    d: &Deployment,
    operation: &str,
    source: &str,
    destination: &str,
    restore: bool,
    label: &str,
) -> Result<()> {
    let source = json!({"Type":"bind","Source":source,"Target":"/source","ReadOnly":true});
    copy_state_inner(d, operation, source, destination, restore, label, None).await
}
/// Copy from an explicit bind or volume mount, read-only.
pub(super) async fn copy_mount(
    d: &Deployment,
    operation: &str,
    source: Value,
    destination: &str,
    label: &str,
) -> Result<()> {
    copy_state_inner(d, operation, source, destination, false, label, None).await
}

/// Server state, without what the server deletes at startup: an install it was
/// stopped during can hold links a snapshot must not copy.
pub(super) async fn copy_server_state(
    d: &Deployment,
    operation: &str,
    source: &str,
    destination: &str,
    label: &str,
) -> Result<()> {
    let disposable = Some(crate::state_copy::SERVER_DISPOSABLE);
    let source = json!({"Type":"bind","Source":source,"Target":"/source","ReadOnly":true});
    copy_state_inner(d, operation, source, destination, false, label, disposable).await
}

async fn copy_state_inner(
    d: &Deployment,
    operation: &str,
    source: Value,
    destination: &str,
    restore: bool,
    label: &str,
    disposable: Option<&str>,
) -> Result<()> {
    let name = format!("thelxinoe-state-{}-{label}", &operation[..8]);
    let command = vec![
        if restore {
            "snapshot-restore"
        } else {
            "snapshot-copy"
        }
        .to_owned(),
    ];
    let mut spec = json!({"Image":current_image().await?,"Cmd":command,"Healthcheck":{"Test":["NONE"]},"Labels":{"app.thelxinoe.update":operation,"app.thelxinoe.deployment":d.id},"HostConfig":{"NetworkMode":"none","ReadonlyRootfs":true,"CapDrop":["ALL"],"CapAdd":["CHOWN","FOWNER","DAC_OVERRIDE"],"SecurityOpt":["no-new-privileges:true"],"Mounts":[source,{"Type":"bind","Source":destination,"Target":"/destination"}]}});
    crate::docker::limit(&mut spec, 512 << 20, 1, 32);
    if let Some(rules) = disposable {
        spec["Env"] = json!([format!("THELXINOE_SNAPSHOT_DISPOSABLE={rules}")]);
    }
    // The worker reports progress beside the controller's own deployment mount.
    let progress = store::root().join("progress").join(&name);
    reset_progress(&progress)?;
    spec["HostConfig"]["Mounts"]
        .as_array_mut()
        .ok_or_else(unavailable)?
        .push(json!({"Type":"bind","Source":format!("{}/progress/{name}",d.appdata_source),"Target":"/progress"}));
    let value = request(
        Method::POST,
        &format!("/containers/create?name={name}"),
        Some(spec),
    )
    .await?;
    let container = value["Id"].as_str().ok_or_else(unavailable)?;
    let result = async {
        start(container).await?;
        wait_copy(container, &progress.join("progress.json")).await
    }
    .await;
    let cleaned = remove(container).await;
    let _ = std::fs::remove_dir_all(&progress);
    result?;
    cleaned
}
fn reset_progress(directory: &std::path::Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    match std::fs::remove_dir_all(directory) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(unavailable()),
        _ => {}
    }
    std::fs::create_dir_all(directory).map_err(|_| unavailable())?;
    std::fs::set_permissions(directory, std::fs::Permissions::from_mode(0o700))
        .map_err(|_| unavailable())
}
/// Large configuration may take hours to copy; only a worker that stops reporting progress fails.
const COPY_IDLE_LIMIT: Duration = Duration::from_secs(600);
const COPY_TIME_LIMIT: Duration = Duration::from_secs(12 * 3600);
async fn wait_copy(container: &str, report: &std::path::Path) -> Result<()> {
    let started = std::time::Instant::now();
    let mut seen = None;
    let mut advanced = started;
    loop {
        let raw = engine(&format!("/containers/{container}/json")).await?;
        if raw["State"]["Running"] == false {
            if raw["State"]["ExitCode"] == 0 {
                return Ok(());
            }
            let reason = std::fs::read(report)
                .ok()
                .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
                .and_then(|value| value["error"].as_str().map(str::to_owned));
            return Err(match reason {
                Some(reason) => conflict(reason),
                None => worker_failure(container, &raw).await,
            });
        }
        let current = std::fs::read(report).ok();
        if current.is_some() && current != seen {
            seen = current;
            advanced = std::time::Instant::now();
        }
        if advanced.elapsed() > COPY_IDLE_LIMIT {
            return Err(conflict("Isolated worker stopped making progress"));
        }
        if started.elapsed() > COPY_TIME_LIMIT {
            return Err(conflict("Isolated worker exceeded its time limit"));
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}
pub(super) async fn wait(container: &str, seconds: u64) -> Result<()> {
    for _ in 0..seconds {
        let raw = engine(&format!("/containers/{container}/json")).await?;
        if raw["State"]["Running"] == false {
            return if raw["State"]["ExitCode"] == 0 {
                Ok(())
            } else {
                Err(worker_failure(container, &raw).await)
            };
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    Err(conflict("Isolated worker exceeded its time limit"))
}
/// Whether a worker ran to its end and reported a broken contract.
pub(super) fn contract_failure(error: &Failure) -> bool {
    error.1.starts_with("Isolated worker failed its contract")
}
/// A worker exited unsuccessfully: log its last output and name its last line.
async fn worker_failure(container: &str, raw: &Value) -> Failure {
    let output = crate::docker::output_tail(container).await;
    if !output.is_empty() {
        eprintln!(
            "Worker {} exited with {}:\n  {}",
            raw["Name"].as_str().unwrap_or(container),
            raw["State"]["ExitCode"],
            output.join("\n  ")
        );
    }
    conflict(match output.last() {
        Some(line) => format!("Isolated worker failed its contract: {line}"),
        None => "Isolated worker failed its contract".into(),
    })
}
async fn snapshot(d: &Deployment, u: &Update, leaf: &str) -> Result<()> {
    let raw = verified(&u.old, d).await?;
    let config = mount(&raw, "/config")?["Source"]
        .as_str()
        .ok_or_else(unavailable)?;
    // Owned appdata is inside the dedicated deployment mount; anything else must
    // still exclude host system roots and media-overlapping trees.
    let installed = std::path::Path::new(config).starts_with(
        std::path::Path::new(&d.appdata_source)
            .join("services")
            .join(&u.service)
            .join("appdata"),
    );
    if !installed && !policy::appdata_isolated(config, &d.media_source) {
        return Err(conflict(
            "Appdata overlaps media or a host system directory",
        ));
    }
    if raw["State"]["Running"] == true {
        stop(&u.old.container).await?;
    }
    let stopped = engine(&format!("/containers/{}/json", u.old.container)).await?;
    if stopped["State"]["Running"] != false {
        return Err(conflict("Service did not stop for a consistent snapshot"));
    }
    let source = mount(&raw, "/config")?["Source"]
        .as_str()
        .ok_or_else(unavailable)?;
    persisted(std::fs::create_dir_all(path(&u.id).join(leaf)).map_err(Into::into))?;
    worker(d, u, source, &host_path(d, u, leaf), false, leaf).await
}
async fn check(d: &Deployment, u: &mut Update) -> Result<()> {
    let image = crate::docker::ensure_pinned_image(&u.candidate).await?;
    if image["Architecture"] != "amd64" || image["Os"] != "linux" {
        return Err(conflict("Candidate platform is unsupported"));
    }
    u.stage = "snapshotting".into();
    write(u)?;
    snapshot(d, u, "snapshot").await?;
    u.snapshot_complete = true;
    write(u)?;
    restart_old(u).await?;
    persisted(std::fs::create_dir_all(path(&u.id).join("clone")).map_err(Into::into))?;
    worker(
        d,
        u,
        &host_path(d, u, "snapshot"),
        &host_path(d, u, "clone"),
        false,
        "clone",
    )
    .await?;
    u.stage = "preflight".into();
    write(u)?;
    match candidate(d, u, &host_path(d, u, "clone")).await {
        Ok(()) => {
            u.classification = "compatible".into();
            u.stage = "ready".into();
        }
        Err(error) => {
            u.classification = "incompatible".into();
            u.stage = "blocked".into();
            u.error = Some(error.1.to_string());
        }
    }
    cleanup_candidate(u).await?;
    save(&u.old)?;
    publish(d, u).await
}
/// A settled preflight drops its copies before it says so. The service gate is held until
/// then, so a stage the server can act on must mean the gate is about to be free.
async fn publish(d: &Deployment, u: &Update) -> Result<()> {
    remove_copies(d, u).await;
    write(u)
}
async fn candidate(d: &Deployment, u: &mut Update, config: &str) -> Result<()> {
    if u.old.kind == "recyclarr" {
        let revision =
            recyclarr::configuration::read(&u.service)?.map(|configuration| configuration.revision);
        if u.stage == "preflight" {
            u.configuration_revision = revision;
            write(u)?;
        } else if revision != u.configuration_revision {
            return Err(conflict(
                "Recyclarr configuration changed; run preflight again",
            ));
        }
        recyclarr::qualify(d, &u.id, &u.old, &u.candidate, config).await?;
        let candidate_revision = recyclarr::configuration::prepared_revision(&u.id)?;
        if u.stage == "preflight" {
            u.configuration_candidate_revision = candidate_revision;
            write(u)?;
        } else if candidate_revision != u.configuration_candidate_revision {
            return Err(conflict(
                "Candidate defaults or resources changed; review a fresh preflight",
            ));
        }
        return Ok(());
    }
    let identity = Identity::service(&u.old.kind, &u.old.spec)?;
    let data = path(&u.id).join("scratch-data");
    for sub in ["movies", "tv", "music", "downloads"] {
        persisted(std::fs::create_dir_all(data.join(sub)).map_err(Into::into))?;
    }
    let mut spec = json!({"Image":u.candidate,"Env":[format!("PUID={}",identity.uid),format!("PGID={}",identity.gid),"TZ=UTC".to_owned()],"Labels":{"app.thelxinoe.update":u.id,"app.thelxinoe.deployment":d.id},"HostConfig":{"NetworkMode":"none","CapDrop":["ALL"],"CapAdd":["CHOWN","DAC_OVERRIDE","FOWNER","SETUID","SETGID","KILL"],"SecurityOpt":["no-new-privileges:true"],"Mounts":[{"Type":"bind","Source":config,"Target":"/config"},{"Type":"bind","Source":host_path(d,u,"scratch-data"),"Target":"/media"}]}});
    crate::docker::limit(&mut spec, 2 << 30, 2, 256);
    if u.old.kind == "seerr" {
        spec["User"] = json!(identity.user());
        spec["Env"] = json!(["CONFIG_DIRECTORY=/config", "TZ=UTC"]);
    }
    // Never inherit host ports, sockets, extra mounts, production networks or commands.
    spec["Healthcheck"] = json!({"Test":["NONE"]});
    let peers = ["radarr", "sonarr", "lidarr", "nzbget", "prowlarr"];
    let mut hosts = peers
        .iter()
        .map(|kind| format!("thelxinoe-{kind}:127.0.0.1"))
        .collect::<Vec<_>>();
    // Connections may use the retained container name instead of a template alias.
    // Resolve those names only to controlled fixtures inside the isolated namespace.
    for peer in services()? {
        if peer.phase == "active" && peers.contains(&peer.kind.as_str()) {
            hosts.push(format!("{}:127.0.0.1", peer.name));
        }
    }
    hosts.sort();
    hosts.dedup();
    spec["HostConfig"]["ExtraHosts"] = json!(hosts);
    let raw = request(
        Method::POST,
        &format!("/containers/create?name=thelxinoe-candidate-{}", &u.id[..8]),
        Some(spec),
    )
    .await?;
    let container = raw["Id"].as_str().ok_or_else(unavailable)?.to_owned();
    u.candidate_container = Some(container.clone());
    write(u)?;
    start(&container).await?;
    contract(d, u, config, &container, true).await
}
async fn contract(
    d: &Deployment,
    u: &Update,
    config: &str,
    container: &str,
    isolated: bool,
) -> Result<()> {
    let identity = Identity::service(&u.old.kind, &u.old.spec)?;
    let mut checker = json!({"Image":current_image().await?,"User":identity.user(),"Cmd":[if isolated {"adapter-contract"} else {"adapter-health"},u.old.kind],"Healthcheck":{"Test":["NONE"]},"Labels":{"app.thelxinoe.update":u.id,"app.thelxinoe.deployment":d.id},"HostConfig":{"NetworkMode":format!("container:{container}"),"ReadonlyRootfs":true,"CapDrop":["ALL"],"SecurityOpt":["no-new-privileges:true"],"Mounts":[{"Type":"bind","Source":config,"Target":"/config","ReadOnly":true}]}});
    crate::docker::limit(&mut checker, 256 << 20, 1, 32);
    let raw = request(
        Method::POST,
        &format!("/containers/create?name=thelxinoe-contract-{}", &u.id[..8]),
        Some(checker),
    )
    .await?;
    let checker = raw["Id"].as_str().ok_or_else(unavailable)?;
    let outcome = async {
        start(checker).await?;
        wait(checker, 200).await
    }
    .await;
    let removed = remove(checker).await;
    outcome?;
    removed
}
async fn cleanup_candidate(u: &Update) -> Result<()> {
    // Covers a crash between Docker creation and persistence of its returned ID.
    let containers = engine("/containers/json?all=true").await?;
    for c in containers.as_array().ok_or_else(unavailable)? {
        if c["Labels"]["app.thelxinoe.update"] == u.id {
            remove(c["Id"].as_str().ok_or_else(unavailable)?).await?;
        }
    }
    Ok(())
}

pub(super) async fn activate(
    State(runtime): State<Runtime>,
    Path(key): Path<String>,
) -> Result<Json<Value>> {
    let guard = runtime
        .0
        .try_service(&load(&read(&key)?.service)?.kind)
        .map_err(|_| conflict("This service or the deployment has an active operation"))?;
    let d = bootstrap().await?;
    let mut u = read(&key)?;
    let mut s = load(&u.service)?;
    if u.stage != "ready"
        || u.classification != "compatible"
        || s.phase != "active"
        || s.container != u.old.container
        || s.image != u.old.image
    {
        return Err(conflict("A current compatible preflight is required"));
    }
    let observed = verified(&s, &d).await?;
    if s.kind == "recyclarr"
        && recyclarr::configuration::read(&s.id)?.map(|configuration| configuration.revision)
            != u.configuration_revision
    {
        return Err(conflict(
            "Recyclarr configuration changed; run preflight again",
        ));
    }
    // Preflight may have happened hours ago. Preserve the running state at
    // activation, including a deliberate stop since the earlier snapshot.
    u.was_running = observed["State"]["Running"]
        .as_bool()
        .ok_or_else(unavailable)?;
    u.stage = "recovery-snapshot".into();
    write(&u)?;
    s.phase = "updating".into();
    s.active_update = Some(u.id.clone());
    save(&s)?;
    let result = public(&u);
    crate::recovery::spawn(async move {
        let _guard = guard;
        if let Err(error) = replace(&d, &mut u).await {
            u.error = Some(error.1.to_string());
            if u.activation_crossed {
                u.stage = "runtime-failure".into();
                let _ = write(&u);
                if let Err(error) = settle_crossed(&d, &mut u).await {
                    eprintln!("Service update {} needs recovery: {}", u.id, error.1);
                }
            } else if rollback(&d, &mut u).await.is_ok() {
                u.stage = "rolled-back".into();
            } else {
                u.stage = "recovery-required".into();
            }
            if let Err(error) = write(&u) {
                eprintln!("Service update recovery journal failed: {}", error.1);
            }
        } else {
            retire_older(&d, &u).await;
        }
        remove_copies(&d, &u).await;
    });
    Ok(Json(result))
}
async fn replace(d: &Deployment, u: &mut Update) -> Result<()> {
    snapshot(d, u, "recovery").await?;
    u.recovery_complete = true;
    u.stage = "isolated-live-validation".into();
    write(u)?;
    let raw = verified(&u.old, d).await?;
    let source = mount(&raw, "/config")?["Source"]
        .as_str()
        .ok_or_else(unavailable)?
        .to_owned();
    candidate(d, u, &source).await?;
    cleanup_candidate(u).await?;
    let container = prepare_replacement(d, u).await?;
    let spec = u
        .replacement_intent
        .as_ref()
        .ok_or_else(unavailable)?
        .service
        .spec
        .clone();
    u.stage = "activating".into();
    // Commit the boundary before any request that permits production side effects.
    u.activation_crossed = true;
    write(u)?;
    let started = if u.was_running {
        start(&container).await
    } else {
        Ok(())
    };
    let raw = engine(&format!("/containers/{container}/json")).await?;
    let mut accepted = u.old.clone();
    accepted.container = container.clone();
    accepted.image = u.candidate.clone();
    accepted.spec = spec;
    accepted.expected = policy::fingerprint(&raw);
    accepted.phase = if u.old.kind == "recyclarr" {
        "updating"
    } else {
        "active"
    }
    .into();
    if u.old.kind == "recyclarr" {
        accepted.active_update = Some(u.id.clone());
        recyclarr::configuration::activate_upgrade(d, &accepted, &u.id).await?;
    }
    save(&accepted)?;
    started?;
    if u.was_running && u.old.kind != "recyclarr" {
        contract(d, u, &source, &container, false).await?;
    }
    u.stage = "committed".into();
    write(u)?;
    if u.old.kind == "recyclarr" {
        accepted.phase = "active".into();
        save(&accepted)?;
    }
    // Keep the stopped original and recovery snapshot for explicit recovery, never automatic post-activation rollback.
    Ok(())
}

async fn prepare_replacement(d: &Deployment, u: &mut Update) -> Result<String> {
    let mut service = u.old.clone();
    service.image = u.candidate.clone();
    service.spec["Image"] = json!(u.candidate);
    if u.timezone.is_some() {
        follow_server_zone(&mut service.spec, u.timezone.as_deref());
    }
    let intent = creation::Intent::new(d, service, &u.id);
    u.replacement_intent = Some(intent.clone());
    u.stage = "creating-replacement".into();
    write(u)?;
    // Stopped original remains available until the accepted replacement is recorded.
    request(
        Method::POST,
        &format!(
            "/containers/{}/rename?name={}-prior-{}",
            u.old.container,
            u.old.name,
            &u.id[..8]
        ),
        None,
    )
    .await?;
    let container = intent.create(d).await?;
    u.replacement = Some(container.clone());
    u.stage = "replacement-created".into();
    write(u)?;
    Ok(container)
}
/// Containers created before Thelxinoe followed the server's time zone run in UTC; their
/// replacement adopts the server's. A zone taken from a transferred original is kept.
fn follow_server_zone(spec: &mut Value, zone: Option<&str>) {
    let Some(env) = spec["Env"].as_array_mut() else {
        return;
    };
    let utc = |v: &Value| v == "TZ=UTC";
    if env
        .iter()
        .any(|v| v.as_str().is_some_and(|v| v.starts_with("TZ=")) && !utc(v))
    {
        return;
    }
    env.retain(|v| !utc(v));
    env.push(json!(zone_env(zone)));
}
pub(super) async fn reconcile_recyclarr(key: &str) -> Result<()> {
    let mut service = load(key)?;
    if service.kind != "recyclarr" || service.phase != "updating" {
        return Ok(());
    }
    let Some(operation) = &service.active_update else {
        return Err(conflict("Recyclarr update journal is missing"));
    };
    let mut update = read(operation)?;
    if update.stage == "committed" {
        recyclarr::configuration::activate_upgrade(&bootstrap().await?, &service, &update.id)
            .await?;
        service.phase = "active".into();
        return save(&service);
    }
    // The service lease proves no CLI job could run while phase=updating. The
    // definition stays stopped, so its image/configuration boundary is recoverable.
    if update.old.kind == "recyclarr" && !update.was_running {
        update.activation_crossed = false;
        write(&update)?;
        rollback(&bootstrap().await?, &mut update).await?;
        update.stage = "rolled-back".into();
        write(&update)?;
    }
    Ok(())
}
async fn rollback(d: &Deployment, u: &mut Update) -> Result<()> {
    if u.activation_crossed {
        return Err(conflict(
            "Production activation requires explicit recovery planning",
        ));
    }
    let action = crate::recovery::plan(u.rollback_phase, u.recovery_complete)?;
    if u.rollback_phase == Some(RollbackPhase::Activating) {
        let raw = verified(&u.old, d).await?;
        if raw["Name"].as_str().unwrap_or("").trim_start_matches('/') != u.old.name {
            return Err(conflict("Original service identity changed after rollback"));
        }
        restart_old(u).await?;
        return save(&u.old);
    }
    u.rollback_phase = Some(RollbackPhase::Copying);
    u.stage = "rollback-copying".into();
    write(u)?;
    cleanup_candidate(u).await?;
    if let Some(intent) = &u.replacement_intent {
        if let Some(container) = intent.find(d).await? {
            if u.replacement
                .as_ref()
                .is_some_and(|saved| saved != &container)
            {
                return Err(conflict("Replacement differs from its recorded identity"));
            }
            let raw = engine(&format!("/containers/{container}/json")).await?;
            if raw["State"]["Running"] != false
                || raw["State"]["StartedAt"]
                    .as_str()
                    .is_none_or(|time| !time.starts_with("0001-01-01"))
            {
                return Err(conflict("Replacement may have performed production work"));
            }
            u.replacement = Some(container.clone());
            write(u)?;
            remove(&container).await?;
        }
    } else if u.replacement.is_some() {
        return Err(conflict(
            "Replacement intent is missing; explicit recovery is required",
        ));
    }
    let raw = verified(&u.old, d).await?;
    if matches!(action, RollbackAction::CopyRecovery) && raw["State"]["Running"] != false {
        return Err(conflict(
            "Original service resumed before recovery; explicit recovery is required",
        ));
    }
    stop(&u.old.container).await?;
    if matches!(action, RollbackAction::CopyRecovery) {
        let source = mount(&raw, "/config")?["Source"]
            .as_str()
            .ok_or_else(unavailable)?;
        worker(d, u, &host_path(d, u, "recovery"), source, true, "restore").await?;
    }
    if raw["Name"].as_str().unwrap_or("").trim_start_matches('/') != u.old.name {
        request(
            Method::POST,
            &format!("/containers/{}/rename?name={}", u.old.container, u.old.name),
            None,
        )
        .await?;
    }
    u.rollback_phase = Some(RollbackPhase::Activating);
    u.stage = "rollback-activating".into();
    write(u)?;
    restart_old(u).await?;
    save(&u.old)
}
pub(super) async fn recover(
    State(runtime): State<Runtime>,
    Path(key): Path<String>,
) -> Result<Json<Value>> {
    let _guard = runtime
        .0
        .try_service(&load(&read(&key)?.service)?.kind)
        .map_err(|_| conflict("This service or the deployment has an active operation"))?;
    let d = bootstrap().await?;
    let mut u = read(&key)?;
    let current = load(&u.service)?;
    if current.container != u.old.container
        || current.image != u.old.image
        || current.active_update.as_ref().is_some_and(|id| id != &u.id)
    {
        return Err(conflict(
            "A newer accepted service prevents recovery of this old attempt",
        ));
    }
    if u.activation_crossed || ["committed", "rolled-back", "ready"].contains(&u.stage.as_str()) {
        return Err(conflict("This update cannot use pre-activation recovery"));
    }
    rollback(&d, &mut u).await?;
    u.stage = "rolled-back".into();
    u.error = None;
    write(&u)?;
    remove_copies(&d, &u).await;
    Ok(Json(public(&u)))
}

/// Copies an attempt no longer needs. Its preflight copies go once it settles, and a rolled
/// back attempt keeps nothing. A committed attempt keeps its recovery copy and stopped
/// original until a newer update of the service commits.
async fn remove_copies(d: &Deployment, u: &Update) {
    let leaves: &[&str] = match u.stage.as_str() {
        "ready" | "blocked" | "committed" | "runtime-failure" => {
            &["snapshot", "clone", "scratch-data"]
        }
        "rolled-back" => &["snapshot", "clone", "scratch-data", "recovery"],
        _ => &[],
    };
    for leaf in leaves {
        let directory = path(&u.id).join(leaf);
        if directory.exists()
            && let Err(error) =
                removal::delete_directory(d, &u.service, &store::root(), &directory).await
        {
            eprintln!("Service update {} kept its {leaf} copy: {}", u.id, error.1);
        }
    }
}

/// Candidates a preflight readied for the installed image, or an attempt is still working
/// with. Settled attempts need only what their containers hold.
pub(super) fn retained_images() -> Result<Vec<String>> {
    let root = store::root().join("updates");
    let mut images = vec![];
    if !root.is_dir() {
        return Ok(images);
    }
    for entry in std::fs::read_dir(root).map_err(|_| unavailable())? {
        let entry = entry.map_err(|_| unavailable())?;
        let Some(u) = read_listed(&entry.file_name().to_string_lossy())? else {
            continue;
        };
        let retained = match u.stage.as_str() {
            "committed" | "blocked" | "rolled-back" | "runtime-failure" | "recovery-required" => {
                false
            }
            // Activation requires the service to still run the image the preflight started from.
            "ready" => load(&u.service).is_ok_and(|s| s.image == u.old.image),
            _ => true,
        };
        if retained {
            images.push(u.candidate);
        }
    }
    Ok(images)
}

/// Committed attempts of `newer`'s service other than it, newest last by journal time.
fn committed_before(newer: &Update) -> Vec<Update> {
    let Ok(entries) = std::fs::read_dir(store::root().join("updates")) else {
        return vec![];
    };
    entries
        .flatten()
        .filter_map(|entry| {
            read_listed(&entry.file_name().to_string_lossy())
                .ok()
                .flatten()
        })
        .filter(|u| u.id != newer.id && u.service == newer.service && u.stage == "committed")
        .collect()
}

/// Once an update commits, older committed attempts of the service can't be recovered to:
/// their recovery copies and stopped originals go. Anything running or changed is kept.
async fn retire_older(d: &Deployment, newer: &Update) {
    for older in committed_before(newer) {
        let retired = match verified(&older.old, d).await {
            Ok(raw) if raw["State"]["Running"] == false => request(
                Method::DELETE,
                &format!("/containers/{}?v=false", older.old.container),
                None,
            )
            .await
            .map(|_| ())
            .or_else(|error| {
                if error.0 == StatusCode::NOT_FOUND {
                    Ok(())
                } else {
                    Err(error)
                }
            }),
            Err((StatusCode::NOT_FOUND, _)) => Ok(()),
            Ok(_) => Err(conflict("It is running")),
            Err(error) => Err(error),
        };
        if let Err(error) = retired {
            eprintln!(
                "Service update {} kept its original {}: {}",
                older.id, older.old.container, error.1
            );
            continue;
        }
        let recovery = path(&older.id).join("recovery");
        if recovery.exists()
            && let Err(error) =
                removal::delete_directory(d, &older.service, &store::root(), &recovery).await
        {
            eprintln!(
                "Service update {} kept its recovery copy: {}",
                older.id, error.1
            );
        }
    }
}

/// An activation that crossed its boundary but never recorded its replacement: the
/// controller stopped, or the replacement couldn't be inspected after its start. Docker may
/// have run the replacement, so nothing rolls back automatically: the service moves to it,
/// as `replace` would have, and the attempt ends as a runtime failure for explicit review.
/// The stopped original is kept and never started.
async fn settle_crossed(d: &Deployment, u: &mut Update) -> Result<()> {
    if !u.activation_crossed
        || !matches!(u.stage.as_str(), "activating" | "runtime-failure")
        || u.old.kind == "recyclarr"
    {
        return Ok(());
    }
    let current = load(&u.service)?;
    if current.phase == "updating" && current.active_update.as_deref() == Some(u.id.as_str()) {
        let intent = u
            .replacement_intent
            .clone()
            .ok_or_else(|| conflict("The replacement's creation intent is missing"))?;
        let container = intent
            .find(d)
            .await?
            .ok_or_else(|| conflict("The replacement no longer exists"))?;
        let raw = engine(&format!("/containers/{container}/json")).await?;
        verify_recorded(d, &intent.service, &raw).await?;
        let mut accepted = u.old.clone();
        accepted.container = container.clone();
        accepted.image = u.candidate.clone();
        accepted.spec = intent.service.spec;
        accepted.expected = policy::fingerprint(&raw);
        accepted.phase = "active".into();
        save(&accepted)?;
        u.replacement = Some(container);
        u.error = Some(
            "Activation was interrupted after the replacement could start; it was kept without its health check".into(),
        );
    }
    if u.stage == "activating" {
        u.stage = "runtime-failure".into();
        u.error
            .get_or_insert_with(|| "Activation was interrupted".into());
    }
    write(u)
}

/// Startup: settle activations interrupted after their boundary, then remove copies earlier
/// attempts left behind. The newest committed attempt of each service keeps what its
/// recovery needs.
pub(super) async fn settle() -> Result<()> {
    let root = store::root().join("updates");
    if !root.exists() {
        return Ok(());
    }
    let d = bootstrap().await?;
    let mut newest = std::collections::BTreeMap::<String, (std::time::SystemTime, Update)>::new();
    for entry in std::fs::read_dir(root)
        .map_err(|_| unavailable())?
        .flatten()
    {
        let Some(mut u) = read_listed(&entry.file_name().to_string_lossy())? else {
            continue;
        };
        if let Err(error) = settle_crossed(&d, &mut u).await {
            eprintln!("Service update {} needs recovery: {}", u.id, error.1);
        }
        remove_copies(&d, &u).await;
        if u.stage == "committed" {
            let time = entry
                .path()
                .join("update.json")
                .metadata()
                .and_then(|meta| meta.modified())
                .map_err(|_| unavailable())?;
            if newest.get(&u.service).is_none_or(|(seen, _)| time > *seen) {
                newest.insert(u.service.clone(), (time, u));
            }
        }
    }
    for (_, u) in newest.values() {
        retire_older(&d, u).await;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn activation_boundary_rejects_automatic_rollback_before_any_docker_call() {
        let mut update:Update=serde_json::from_value(json!({"id":"test","service":"service","candidate":"candidate","stage":"runtime-failure","classification":"compatible","error":null,"old":{"id":"service","kind":"radarr","container":"old","name":"old","image":"old","phase":"active","spec":{},"expected":{}},"was_running":true,"snapshot_complete":true,"recovery_complete":true,"activation_crossed":true,"candidate_container":null,"replacement":"new"})).unwrap();
        let deployment:Deployment=serde_json::from_value(json!({"id":"deployment","generation":1,"version":"test","server":{},"controller":{},"network":"test","media_source":"/media","appdata_source":"/state"})).unwrap();
        assert_eq!(
            rollback(&deployment, &mut update).await.unwrap_err().0,
            StatusCode::CONFLICT
        );
    }

    #[tokio::test]
    async fn automatic_preflight_installs_the_discovered_image_and_never_the_running_one() {
        let radarr = templates::find("radarr").unwrap();
        let digest = |n: char| format!("sha256:{}", n.to_string().repeat(64));
        let discovered = format!("lscr.io/linuxserver/radarr@{}", digest('a'));
        let running = format!("lscr.io/linuxserver/radarr@{}", digest('b'));
        assert_eq!(
            update_image(radarr, Some(discovered.clone()), &running, true)
                .await
                .unwrap(),
            discovered
        );
        for requested in [
            discovered.clone(),
            format!("lscr.io/linuxserver/sonarr@{}", digest('c')),
            "lscr.io/linuxserver/radarr:latest".to_owned(),
        ] {
            assert_eq!(
                update_image(radarr, Some(requested.clone()), &discovered, true)
                    .await
                    .unwrap_err()
                    .0,
                StatusCode::CONFLICT,
                "{requested}"
            );
        }
    }

    #[tokio::test]
    async fn manual_preflight_can_qualify_the_installed_image_with_or_without_discovery() {
        let fixture = crate::test_support::Docker::new();
        fixture
            .scope(async {
                let radarr = templates::find("radarr").unwrap();
                let running = format!("lscr.io/linuxserver/radarr@sha256:{}", "b".repeat(64));
                assert_eq!(
                    update_image(radarr, None, &running, false).await.unwrap(),
                    running
                );
                assert_eq!(
                    update_image(radarr, Some(running.clone()), &running, false)
                        .await
                        .unwrap(),
                    running
                );
                let foreign = format!("lscr.io/linuxserver/sonarr@sha256:{}", "b".repeat(64));
                assert!(
                    update_image(radarr, Some(foreign), &running, false)
                        .await
                        .is_err()
                );
            })
            .await;
    }

    #[test]
    fn replacements_adopt_the_server_zone_over_utc_only() {
        let zone = Some("Europe/Paris");
        for (before, after) in [
            (
                json!(["PUID=1", "TZ=UTC"]),
                json!(["PUID=1", "TZ=Europe/Paris"]),
            ),
            (json!(["PUID=1"]), json!(["PUID=1", "TZ=Europe/Paris"])),
            (json!(["TZ=Asia/Tokyo"]), json!(["TZ=Asia/Tokyo"])),
        ] {
            let mut spec = json!({ "Env": before });
            follow_server_zone(&mut spec, zone);
            assert_eq!(spec["Env"], after);
        }
    }
}

#[cfg(test)]
#[path = "update_recovery_tests.rs"]
mod recovery_tests;

//! Backups: quiesced component copies in portable archives, independent of server SQLite.
use super::*;
use crate::recovery::{RollbackAction, RollbackPhase};
#[cfg(test)]
#[path = "backup_recovery_tests.rs"]
mod recovery_tests;
use std::{
    os::unix::fs::PermissionsExt,
    path::{Path as FsPath, PathBuf},
};
#[derive(Clone, Serialize, Deserialize)]
struct Component {
    key: String,
    container: String,
    source: String,
    running: bool,
    // Presentation only; restores match key, container and source.
    #[serde(default)]
    kind: String,
    #[serde(default)]
    name: String,
}
/// A held service left running and out of the archive.
#[derive(Clone, Serialize, Deserialize)]
struct Exclusion {
    key: String,
    kind: String,
    name: String,
    reason: String,
}
/// Plaintext archives skip encryption so external backup tools can deduplicate them.
#[derive(Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Format {
    #[default]
    Encrypted,
    Plaintext,
}
impl Format {
    const ALL: [Format; 2] = [Format::Encrypted, Format::Plaintext];
    fn extension(self) -> &'static str {
        match self {
            Format::Encrypted => "age",
            Format::Plaintext => "tar",
        }
    }
    fn archive(self, key: &str) -> String {
        format!("{key}.{}", self.extension())
    }
}
fn archive_path(key: &str, format: Format) -> PathBuf {
    archive_root().join(format.archive(key))
}
#[derive(Serialize, Deserialize)]
struct Manifest {
    format: u32,
    created_at: i64,
    deployment: Deployment,
    services: Vec<Managed>,
    components: Vec<Component>,
    #[serde(default)]
    excluded: Vec<Exclusion>,
}
#[derive(Serialize, Deserialize)]
struct Record {
    id: String,
    stage: String,
    created_at: i64,
    error: Option<String>,
    /// The working set of the latest backup or restore, used for recovery.
    components: Vec<Component>,
    #[serde(default)]
    recovery: Option<String>,
    #[serde(default)]
    recovery_ready: bool,
    #[serde(default)]
    rollback_phase: Option<RollbackPhase>,
    #[serde(default)]
    release_restore: Option<String>,
    #[serde(default)]
    automatic: bool,
    /// What the archive holds; a partial restore does not change it.
    #[serde(default)]
    contents: Vec<Component>,
    #[serde(default)]
    excluded: Vec<Exclusion>,
    /// The deployment generation the archive captured; restoring its server needs that release.
    #[serde(default)]
    generation: Option<u64>,
    /// Operations from before plaintext archives existed are encrypted.
    #[serde(default)]
    format: Format,
    /// SHA-256 of a plaintext archive, which has no authentication of its own.
    #[serde(default)]
    sha256: Option<String>,
}
#[derive(Deserialize)]
pub(super) struct Creation {
    /// Required for an encrypted backup; a plaintext one takes none.
    #[serde(default)]
    passphrase: Option<String>,
    #[serde(default)]
    format: Format,
    #[serde(default)]
    automatic: Option<Automatic>,
}
/// The server chooses the identity, so a lost response cannot start a second backup.
#[derive(Deserialize)]
struct Automatic {
    id: String,
    retain: usize,
}
const MAX_RETAINED: usize = 365;
#[derive(Deserialize)]
pub(super) struct RestoreInput {
    /// Required for an encrypted archive only.
    #[serde(default)]
    passphrase: Option<String>,
    /// Component keys to restore. Omitted: the server and every unheld Owned service.
    #[serde(default)]
    components: Option<Vec<String>>,
}
fn root() -> PathBuf {
    store::root().join("backups")
}
fn archive_root() -> PathBuf {
    std::env::var_os("THELXINOE_BACKUPS")
        .map(PathBuf::from)
        .unwrap_or_else(root)
}
fn work(key: &str) -> PathBuf {
    root().join(key)
}
fn record(r: &Record) -> Result<()> {
    validate_record(r)?;
    persisted(store::write_json(&work(&r.id).join("operation.json"), r))
}
fn validate_record(r: &Record) -> Result<()> {
    crate::recovery::validate(r.rollback_phase, &r.stage)?;
    if r.recovery_ready {
        let recovery = r
            .recovery
            .as_deref()
            .and_then(|v| v.strip_prefix("recovery-"))
            .ok_or_else(|| conflict("Recovery journal is missing its captured state"))?;
        id(recovery)?;
    }
    Ok(())
}
fn public(r: &Record) -> Value {
    let components = r
        .contents
        .iter()
        .map(|c| json!({"key":c.key,"kind":c.kind,"name":c.name}))
        .collect::<Vec<_>>();
    json!({"id":r.id,"stage":r.stage,"created_at":r.created_at,"error":r.error,
        "archive":r.format.archive(&r.id),"format":r.format,"automatic":r.automatic,
        "components":components,"excluded":r.excluded})
}
fn failure_stage(r: &Record) -> &'static str {
    // The restore attempt is persisted before quiescence, even if its snapshot never completes.
    if r.recovery.is_some() {
        "restore-failed"
    } else {
        "failed"
    }
}
fn private_dir(path: &FsPath) -> Result<()> {
    persisted(std::fs::create_dir_all(path).map_err(Into::into))?;
    persisted(
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).map_err(Into::into),
    )
}
fn host(d: &Deployment, key: &str, leaf: &str) -> String {
    format!("{}/backups/{key}/{leaf}", d.appdata_source)
}
pub(super) async fn list() -> Result<Json<Value>> {
    let mut items = vec![];
    if root().exists() {
        for entry in std::fs::read_dir(root()).map_err(|_| unavailable())? {
            let entry = entry.map_err(|_| unavailable())?;
            if entry.path().join("operation.json").is_file() {
                let r: Record = persisted(store::read(&entry.path().join("operation.json")))?;
                validate_record(&r)?;
                items.push(public(&r));
            }
        }
    }
    items.sort_by_key(|v| std::cmp::Reverse(v["created_at"].as_i64().unwrap_or(0)));
    if archive_root().exists() {
        for entry in std::fs::read_dir(archive_root()).map_err(|_| unavailable())? {
            let entry = entry.map_err(|_| unavailable())?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if let Some((key, format)) = Format::ALL.into_iter().find_map(|format| {
                name.strip_suffix(&format!(".{}", format.extension()))
                    .map(|key| (key, format))
            }) && id(key).is_ok()
                && !items.iter().any(|r| r["id"] == key)
            {
                items.push(
                    json!({"id":key,"stage":"imported","created_at":0,"archive":name,"format":format,
                        "error":null,"automatic":false,"components":[],"excluded":[]}),
                );
            }
        }
    }
    Ok(Json(
        json!({"items":items,"destination":archive_root().display().to_string()}),
    ))
}
async fn inspect(d: &Deployment) -> Result<(Vec<Managed>, Vec<Component>, Vec<Exclusion>)> {
    let server_id = d.server["Id"].as_str().ok_or_else(unavailable)?;
    let server = engine(&format!("/containers/{server_id}/json")).await?;
    if !product::deployment_matches(&d.server, &server) {
        return Err(conflict(
            "First-party deployment drift blocks backup and restore",
        ));
    }
    if server["HostConfig"]["AutoRemove"] == true {
        return Err(conflict(
            "Docker auto-remove deployments cannot be stopped for backup",
        ));
    }
    let source = mount(&server, "/var/lib/thelxinoe")?["Source"]
        .as_str()
        .ok_or_else(unavailable)?
        .to_owned();
    let source = policy::host_path(&source)
        .ok_or_else(|| conflict("Unsupported server state source"))?
        .to_string_lossy()
        .into_owned();
    if !state_isolated(&source, &server, d) || FsPath::new(&d.appdata_source).starts_with(&source) {
        return Err(conflict("Server state overlaps media or deployment state"));
    }
    let mut components = vec![Component {
        key: "server".into(),
        container: server_id.into(),
        source,
        running: server["State"]["Running"] == true,
        kind: "server".into(),
        name: server["Name"]
            .as_str()
            .unwrap_or_default()
            .trim_start_matches('/')
            .into(),
    }];
    let mut managed = services()?;
    managed.sort_by(|a, b| a.id.cmp(&b.id));
    let mut media_sources = Vec::new();
    let mut excluded = Vec::new();
    for service in &managed {
        let checked = async {
            if service.hold.is_some() {
                return Err(conflict("held"));
            }
            if service.phase != "active" {
                return Err(conflict("Finish service recovery before backing up"));
            }
            let raw = updates::verified(service, d).await?;
            let source = backup_source(&raw, d)?;
            Ok((raw, source))
        }
        .await;
        let (raw, source) = match checked {
            Ok(checked) => checked,
            // A transfer or recovery still owns this service's state; it stays out of the archive.
            Err((_, reason)) if service.hold.is_some() => {
                // It keeps running during the snapshot, so it must not write into captured state.
                if let Ok(raw) = engine(&format!("/containers/{}/json", service.container)).await {
                    for m in raw["Mounts"].as_array().into_iter().flatten() {
                        if let Some(source) = m["Source"].as_str().filter(|source| {
                            m["Type"] != "tmpfs" && policy::host_path(source).is_some()
                        }) {
                            media_sources.push(source.to_owned());
                        }
                    }
                }
                excluded.push(Exclusion {
                    key: service.id.clone(),
                    kind: service.kind.clone(),
                    name: service.name.clone(),
                    reason: format!(
                        "Its ownership transfer or recovery is still in progress ({reason})"
                    ),
                });
                continue;
            }
            Err(error) => return Err(error),
        };
        for m in raw["Mounts"].as_array().ok_or_else(unavailable)? {
            if m["Destination"] != "/config" && m["Type"] != "tmpfs" {
                media_sources.push(m["Source"].as_str().ok_or_else(unavailable)?.to_owned());
            }
        }
        components.push(Component {
            key: service.id.clone(),
            container: service.container.clone(),
            source,
            running: raw["State"]["Running"] == true,
            kind: service.kind.clone(),
            name: service.name.clone(),
        });
    }
    if components.iter().any(|c| {
        media_sources
            .iter()
            .any(|media| !policy::media_disjoint(&c.source, media))
    }) {
        return Err(conflict(
            "Component state overlaps another service's media or download storage",
        ));
    }
    Ok((managed, components, excluded))
}
async fn stop_all(components: &[Component]) -> Result<()> {
    for c in components {
        if c.running {
            updates::stop(&c.container).await?;
        }
        let raw = engine(&format!("/containers/{}/json", c.container)).await?;
        if raw["State"]["Running"] != false {
            return Err(conflict("Component did not stop for a consistent snapshot"));
        }
    }
    Ok(())
}
async fn restart(components: &[Component]) -> Result<()> {
    let mut failure = None;
    for c in components.iter().rev() {
        if !c.running {
            continue;
        }
        let result = async {
            // A registry-only release relinquishes this startup obligation as well.
            if c.key != "server"
                && service_path(&c.key).exists()
                && load(&c.key)?.phase == "returned"
            {
                return Ok(());
            }
            let raw = engine(&format!("/containers/{}/json", c.container)).await?;
            if !raw["Mounts"].as_array().is_some_and(|mounts| {
                mounts.iter().any(|m| {
                    m["Source"]
                        .as_str()
                        .and_then(policy::host_path)
                        .is_some_and(|source| source == FsPath::new(&c.source))
                })
            }) {
                return Err(conflict("Interrupted backup component storage changed"));
            }
            if raw["State"]["Running"] != true {
                updates::start(&c.container).await?;
            }
            Ok(())
        }
        .await;
        if let Err(error) = result {
            failure.get_or_insert(error);
        }
    }
    failure.map_or(Ok(()), Err)
}
async fn rollback_original(d: &Deployment, r: &mut Record, copy: bool) -> Result<()> {
    let action = crate::recovery::plan(r.rollback_phase, copy && r.recovery_ready)?;
    if matches!(action, RollbackAction::CopyRecovery) {
        r.stage = "rollback-copying".into();
        record(r)?;
        // A journal that still permits copying cannot authorize overwriting a resumed service.
        for c in &r.components {
            if engine(&format!("/containers/{}/json", c.container)).await?["State"]["Running"]
                != false
            {
                // Whatever it wrote since is kept: no later recovery may copy over it.
                r.rollback_phase = Some(RollbackPhase::Activating);
                r.stage = "recovery-required".into();
                record(r)?;
                return Err(conflict(
                    "A component resumed before recovery; its current data was kept",
                ));
            }
        }
        stop_all(&r.components).await?;
        let recovery = r.recovery.as_deref().ok_or_else(unavailable)?;
        let key = recovery.strip_prefix("recovery-").ok_or_else(unavailable)?;
        id(key)?;
        for (i, c) in r.components.iter().enumerate() {
            updates::copy_state(
                d,
                &r.id,
                &host(d, &r.id, &format!("{recovery}/{}", c.key)),
                &c.source,
                true,
                &format!("recover{i}"),
            )
            .await?;
        }
    }
    r.rollback_phase = Some(RollbackPhase::Activating);
    r.stage = "rollback-activating".into();
    record(r)?;
    restart(&r.components).await?;
    r.stage = failure_stage(r).into();
    record(r)
}
async fn capture(d: &Deployment, r: &Record, leaf: &str) -> Result<()> {
    for (i, c) in r.components.iter().enumerate() {
        private_dir(&work(&r.id).join(leaf).join(&c.key))?;
        let destination = host(d, &r.id, &format!("{leaf}/{}", c.key));
        let label = format!("b{i}");
        if c.key == "server" {
            updates::copy_server_state(d, &r.id, &c.source, &destination, &label).await?;
        } else {
            updates::copy_state(d, &r.id, &c.source, &destination, false, &label).await?;
        }
    }
    Ok(())
}
fn check_passphrase(passphrase: Option<&str>) -> Result<()> {
    if !passphrase.is_some_and(|passphrase| (16..=1024).contains(&passphrase.len())) {
        return Err(bad("Use a backup passphrase of 16 to 1024 bytes"));
    }
    Ok(())
}
/// An archive without a local record is encrypted unless only its plaintext file exists.
fn stored_format(key: &str) -> Result<Format> {
    let journal = work(key).join("operation.json");
    if journal.is_file() {
        return Ok(persisted(store::read::<Record>(&journal))?.format);
    }
    Ok(
        if !archive_path(key, Format::Encrypted).is_file()
            && archive_path(key, Format::Plaintext).is_file()
        {
            Format::Plaintext
        } else {
            Format::Encrypted
        },
    )
}
fn archived(stage: &str) -> bool {
    matches!(stage, "complete" | "restored" | "restore-failed")
}
/// The release images each kept archive's server restores with.
pub(super) fn retained_images() -> Result<Vec<String>> {
    let mut images = vec![];
    if !root().is_dir() {
        return Ok(images);
    }
    for entry in std::fs::read_dir(root()).map_err(|_| unavailable())? {
        let path = entry
            .map_err(|_| unavailable())?
            .path()
            .join("operation.json");
        if !path.is_file() {
            continue;
        }
        let r: Record = persisted(store::read(&path))?;
        let Some(generation) = r.generation else {
            continue;
        };
        if !archived(&r.stage) || !archive_path(&r.id, r.format).is_file() {
            continue;
        }
        // Without its accepted descriptor the archive can't be restored at all.
        let Ok(d) = store::read::<Deployment>(
            &store::root()
                .join("generations")
                .join(generation.to_string())
                .join("desired-state.json"),
        ) else {
            continue;
        };
        images.extend(
            [&d.server["Image"], &d.controller["Image"]]
                .into_iter()
                .filter_map(Value::as_str)
                .map(str::to_owned),
        );
    }
    Ok(images)
}
/// Removes automatic archives beyond the newest `retain`, and failed automatic attempts
/// older than `current`. Manual, imported and unfinished operations are never touched.
fn prune(current: &Record, retain: usize) -> Result<()> {
    let mut automatic = vec![];
    for entry in std::fs::read_dir(root()).map_err(|_| unavailable())? {
        let path = entry
            .map_err(|_| unavailable())?
            .path()
            .join("operation.json");
        if path.is_file() {
            let r: Record = persisted(store::read(&path))?;
            if r.automatic && r.id != current.id {
                automatic.push(r);
            }
        }
    }
    automatic.sort_by_key(|r| std::cmp::Reverse(r.created_at));
    let mut expired: Vec<&Record> = automatic.iter().filter(|r| r.stage == "failed").collect();
    // A failed attempt never costs an existing archive; a new archive counts toward the limit.
    if archived(&current.stage) {
        expired.extend(
            automatic
                .iter()
                .filter(|r| archived(&r.stage))
                .skip(retain.saturating_sub(1)),
        );
    }
    for r in expired {
        discard(&r.id)?;
    }
    Ok(())
}
/// Removes the archive first: an interruption leaves a record to retry, never an orphan.
fn discard(key: &str) -> Result<()> {
    id(key)?;
    for format in Format::ALL {
        match std::fs::remove_file(archive_path(key, format)) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(unavailable()),
            _ => (),
        }
    }
    match std::fs::remove_dir_all(work(key)) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(unavailable()),
        _ => Ok(()),
    }
}
/// Deletes a finished operation with its archive, or an imported archive. Unfinished
/// operations keep the journal and captures their recovery needs.
pub(super) async fn remove(
    State(runtime): State<Runtime>,
    Path(key): Path<String>,
) -> Result<Json<Value>> {
    id(&key)?;
    let _guard = runtime
        .0
        .try_lock_owned()
        .map_err(|_| conflict("Another Docker operation is active"))?;
    let journal = work(&key).join("operation.json");
    if journal.is_file() {
        let r: Record = persisted(store::read(&journal))?;
        if !matches!(
            r.stage.as_str(),
            "complete" | "failed" | "restored" | "restore-failed" | "imported"
        ) {
            return Err(conflict("Wait for this backup operation to finish"));
        }
    } else if !Format::ALL
        .into_iter()
        .any(|format| archive_path(&key, format).is_file())
    {
        return Err((StatusCode::NOT_FOUND, "Backup not found".into()));
    }
    discard(&key)?;
    Ok(Json(json!({"deleted":true})))
}
pub(super) async fn create(
    State(runtime): State<Runtime>,
    Json(input): Json<Creation>,
) -> Result<Json<Value>> {
    match input.format {
        Format::Encrypted => check_passphrase(input.passphrase.as_deref())?,
        // A passphrase that encrypts nothing would only suggest the archive is protected.
        Format::Plaintext if input.passphrase.is_some() => {
            return Err(bad("Plaintext backups take no passphrase"));
        }
        Format::Plaintext => {}
    }
    let key = match &input.automatic {
        Some(automatic) => {
            id(&automatic.id)?;
            if !(1..=MAX_RETAINED).contains(&automatic.retain) {
                return Err(bad("Keep 1 to 365 automatic backups"));
            }
            let path = work(&automatic.id).join("operation.json");
            if path.is_file() {
                // A retried request observes the original operation, even while it holds the lock.
                let r: Record = persisted(store::read(&path))?;
                validate_record(&r)?;
                return Ok(Json(public(&r)));
            }
            automatic.id.clone()
        }
        None => thelxinoe_core::id(),
    };
    let guard = runtime
        .0
        .try_lock_owned()
        .map_err(|_| conflict("Another Docker operation is active"))?;
    let d = bootstrap().await?;
    let (services, components, excluded) = inspect(&d).await?;
    private_dir(&root())?;
    private_dir(&archive_root())?;
    private_dir(&work(&key))?;
    let mut r = Record {
        id: key,
        stage: "queued".into(),
        created_at: thelxinoe_core::now(),
        error: None,
        components: components.clone(),
        recovery: None,
        recovery_ready: false,
        rollback_phase: None,
        release_restore: None,
        automatic: input.automatic.is_some(),
        contents: components,
        excluded,
        generation: Some(d.generation),
        format: input.format,
        sha256: None,
    };
    record(&r)?;
    let response = public(&r);
    let retain = input.automatic.map(|automatic| automatic.retain);
    crate::recovery::spawn(async move {
        let _guard = guard;
        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
        let result = async {
            r.stage = "quiescing".into();
            record(&r)?;
            stop_all(&r.components).await?;
            r.stage = "snapshotting".into();
            record(&r)?;
            capture(&d, &r, "snapshot").await?;
            let manifest = Manifest {
                format: 1,
                created_at: r.created_at,
                deployment: d,
                services,
                components: r.components.clone(),
                excluded: r.excluded.clone(),
            };
            persisted(store::write_json(
                &work(&r.id).join("snapshot/manifest.json"),
                &manifest,
            ))?;
            restart(&r.components).await?;
            r.stage = match r.format {
                Format::Encrypted => "encrypting",
                Format::Plaintext => "archiving",
            }
            .into();
            record(&r)?;
            let source = work(&r.id).join("snapshot");
            let output = archive_path(&r.id, r.format);
            r.sha256 = tokio::task::spawn_blocking(move || match input.passphrase {
                Some(passphrase) => {
                    thelxinoe_backup::encrypt(&source, &output, passphrase).map(|()| None)
                }
                None => thelxinoe_backup::pack(&source, &output).map(Some),
            })
            .await
            .map_err(|_| unavailable())?
            .map_err(|_| conflict("Writing the backup archive failed"))?;
            // Snapshots remain private until the archive has been written successfully.
            persisted(std::fs::remove_dir_all(work(&r.id).join("snapshot")).map_err(Into::into))?;
            Ok::<_, crate::docker::Failure>(())
        }
        .await;
        match result {
            Ok(()) => r.stage = "complete".into(),
            Err(e) => {
                r.stage = "failed".into();
                r.error = Some(e.1.to_string());
                if restart(&r.components).await.is_err() {
                    r.rollback_phase = Some(RollbackPhase::Activating);
                    r.stage = "rollback-activating".into();
                    r.error = Some("Backup failed; one or more components need restart".into());
                }
            }
        }
        if record(&r).is_ok() {
            if let Err(error) = discard_plaintext(&r) {
                eprintln!("Backup plaintext cleanup failed: {}", error.1);
            }
            if let Some(retain) = retain
                && let Err(error) = prune(&r, retain)
            {
                eprintln!("Automatic backup rotation failed: {}", error.1);
            }
        }
    });
    Ok(Json(response))
}
/// Without an explicit choice, the server and every recorded Owned service are restored.
fn selection(manifest: &Manifest, services: &[Managed], chosen: Option<&[String]>) -> Vec<String> {
    if let Some(chosen) = chosen {
        return chosen.to_vec();
    }
    manifest
        .components
        .iter()
        .filter(|c| c.key == "server" || services.iter().any(|s| s.id == c.key && s.hold.is_none()))
        .map(|c| c.key.clone())
        .collect()
}
pub(super) async fn restore(
    State(runtime): State<Runtime>,
    Path(key): Path<String>,
    Json(input): Json<RestoreInput>,
) -> Result<Json<Value>> {
    id(&key)?;
    let format = stored_format(&key)?;
    if format == Format::Encrypted {
        check_passphrase(input.passphrase.as_deref())?;
    }
    if let Some(chosen) = &input.components {
        let mut unique = chosen.clone();
        unique.sort();
        unique.dedup();
        if chosen.is_empty()
            || unique.len() != chosen.len()
            || chosen.iter().any(|key| key != "server" && id(key).is_err())
        {
            return Err(bad("Choose at least one component to restore"));
        }
    }
    let guard = runtime
        .0
        .try_lock_owned()
        .map_err(|_| conflict("Another Docker operation is active"))?;
    let d = bootstrap().await?;
    let (current_services, current, _) = inspect(&d).await?;
    private_dir(&work(&key))?;
    let mut r: Record = if work(&key).join("operation.json").exists() {
        persisted(store::read(&work(&key).join("operation.json")))?
    } else {
        Record {
            id: key.clone(),
            stage: "imported".into(),
            created_at: thelxinoe_core::now(),
            error: None,
            components: vec![],
            recovery: None,
            recovery_ready: false,
            rollback_phase: None,
            release_restore: None,
            automatic: false,
            contents: vec![],
            excluded: vec![],
            generation: None,
            format,
            sha256: None,
        }
    };
    if !matches!(
        r.stage.as_str(),
        "complete" | "restored" | "restore-failed" | "imported"
    ) {
        return Err(conflict("Backup is not ready to restore"));
    }
    let archive = archive_path(&key, r.format);
    let restore_id = thelxinoe_core::id();
    let stage = work(&key).join(&restore_id);
    private_dir(&stage)?;
    let (passphrase, chosen) = (input.passphrase, input.components);
    let (format, checksum) = (r.format, r.sha256.clone());
    // Whatever is extracted for a restore that never starts is discarded at once.
    let prepared = async {
        let output = stage.clone();
        tokio::task::spawn_blocking(move || match format {
            Format::Encrypted => {
                thelxinoe_backup::decrypt(&archive, &output, passphrase.unwrap_or_default())
            }
            Format::Plaintext => thelxinoe_backup::unpack(&archive, &output, checksum.as_deref()),
        })
        .await
        .map_err(|_| unavailable())?
        .map_err(|_| {
            conflict(match format {
                Format::Encrypted => "Passphrase or archive verification failed",
                Format::Plaintext => "Archive verification failed",
            })
        })?;
        let manifest: Manifest = persisted(store::read(&stage.join("manifest.json")))?;
        // An archive cannot introduce a new Docker spec: match its authenticated
        // descriptor against one previously accepted by this controller.
        let accepted: Deployment = persisted(store::read(
            &store::root()
                .join("generations")
                .join(manifest.deployment.generation.to_string())
                .join("desired-state.json"),
        ))?;
        // Services update, install and go away between backups, so only the components
        // being restored are matched below; the live registry stays authoritative for them.
        if manifest.format != 1
            || manifest.deployment.id != d.id
            || serde_json::to_value(&manifest.deployment).map_err(|_| unavailable())?
                != serde_json::to_value(&accepted).map_err(|_| unavailable())?
        {
            return Err(conflict(
                "Restore requires a backup of a previously accepted deployment",
            ));
        }
        let selected = selection(&manifest, &current_services, chosen.as_deref());
        for key in &selected {
            let archived = manifest
                .components
                .iter()
                .find(|c| &c.key == key)
                .ok_or_else(|| conflict("This backup does not contain the selected component"))?;
            let live = current.iter().find(|c| &c.key == key).ok_or_else(|| {
                conflict(
                    "A selected service can't be backed up or restored now; check it in Media services",
                )
            })?;
            // Updates replace a service's container; its configuration stays where it was.
            if archived.source != live.source {
                return Err(conflict(
                    "This service's configuration moved since the backup; it can't be restored over",
                ));
            }
        }
        // Keep the live order: the server first, so it restarts after its services.
        r.components = current
            .into_iter()
            .filter(|c| selected.contains(&c.key))
            .collect();
        if r.contents.is_empty() {
            // An archive without a local record takes its labels from the live registry.
            r.contents = manifest
                .components
                .iter()
                .map(|c| {
                    let mut c = c.clone();
                    if let Some(s) = current_services.iter().find(|s| s.id == c.key) {
                        (c.kind, c.name) = (s.kind.clone(), s.name.clone());
                    } else if c.key == "server" {
                        c.kind = "server".into();
                    }
                    c
                })
                .collect();
            r.excluded = manifest.excluded.clone();
        }
        r.stage = "restore-queued".into();
        r.error = None;
        r.recovery = Some(format!("recovery-{restore_id}"));
        r.recovery_ready = false;
        r.rollback_phase = Some(RollbackPhase::Copying);
        // Only server state is tied to its release; services restore under the current one.
        let change_release = selected.iter().any(|key| key == "server")
            && (manifest.deployment.server["Image"] != d.server["Image"]
                || manifest.deployment.controller["Image"] != d.controller["Image"]);
        if change_release {
            // Fail before stopping anything when a retained old image was removed.
            for raw in [&manifest.deployment.server, &manifest.deployment.controller] {
                engine(&format!("/images/{}/json", immutable(raw)?)).await?;
            }
        }
        r.release_restore = change_release.then(|| restore_id.clone());
        record(&r)?;
        Ok::<_, crate::docker::Failure>((manifest, change_release))
    }
    .await;
    let (manifest, change_release) = match prepared {
        Ok(prepared) => prepared,
        Err(error) => {
            let _ = std::fs::remove_dir_all(&stage);
            return Err(error);
        }
    };
    let response = public(&r);
    crate::recovery::spawn(async move {
        let _guard = guard;
        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
        let recovery = format!("recovery-{restore_id}");
        let mut captured = false;
        let mut crossed = false;
        let result = async {
            stop_all(&r.components).await?;
            capture(&d, &r, &recovery).await?;
            captured = true;
            r.recovery_ready = true;
            r.stage = "restoring".into();
            record(&r)?;
            for (i, c) in r.components.iter().enumerate() {
                crossed = true;
                updates::copy_state(
                    &d,
                    &key,
                    &host(&d, &key, &format!("{restore_id}/{}", c.key)),
                    &c.source,
                    true,
                    &format!("r{i}"),
                )
                .await?;
            }
            if change_release {
                r.stage = "release-handoff".into();
                record(&r)?;
                let source = r
                    .components
                    .iter()
                    .find(|c| c.key == "server")
                    .ok_or_else(unavailable)?
                    .source
                    .clone();
                product::restore_archive(
                    key.clone(),
                    restore_id.clone(),
                    manifest.deployment,
                    d.clone(),
                    source,
                )
                .await?;
                return Ok(());
            }
            r.stage = "restore-activating".into();
            record(&r)?;
            Ok::<_, crate::docker::Failure>(())
        }
        .await;
        match result {
            Ok(()) => {
                if change_release {
                    return;
                }
                // External work can resume after this boundary. Do not copy old state over running components.
                if restart(&r.components).await.is_ok() {
                    r.stage = "restored".into();
                } else {
                    r.stage = "restore-activating".into();
                    r.error = Some("State restored; component restart needs recovery".into());
                }
            }
            Err(e) => {
                if change_release && product::recovery_stage(&restore_id).is_some() {
                    r.stage = "release-handoff".into();
                    r.error = Some("State restored; resume deployment recovery in Server updates or through the private controller API".into());
                    let _ = record(&r);
                    return;
                }
                r.error = Some(e.1.to_string());
                if let Err(error) = rollback_original(&d, &mut r, crossed && captured).await {
                    r.error = Some(error.1.to_string());
                    if r.rollback_phase != Some(RollbackPhase::Activating) {
                        r.stage = "recovery-required".into();
                    }
                }
            }
        }
        if let Err(error) = record(&r) {
            eprintln!("Backup recovery journal failed: {}", error.1);
        } else if let Err(error) = discard_plaintext(&r) {
            eprintln!("Backup plaintext cleanup failed: {}", error.1);
        }
    });
    Ok(Json(response))
}
/// Snapshots, extracted archives and recovery captures hold service databases and
/// credentials in plaintext. Once an operation is final, only its journal and its
/// archive remain; interrupted and recovery-required work keeps them.
fn discard_plaintext(r: &Record) -> Result<()> {
    if !matches!(
        r.stage.as_str(),
        "complete" | "failed" | "restored" | "restore-failed"
    ) {
        return Ok(());
    }
    id(&r.id)?;
    let entries = match std::fs::read_dir(work(&r.id)) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(_) => return Err(unavailable()),
    };
    for entry in entries {
        let entry = entry.map_err(|_| unavailable())?;
        if entry.file_type().map_err(|_| unavailable())?.is_dir() {
            persisted(std::fs::remove_dir_all(entry.path()).map_err(Into::into))?;
        }
    }
    Ok(())
}
async fn remove_interrupted_workers(d: &Deployment, r: &Record) -> Result<()> {
    let all = engine("/containers/json?all=true").await?;
    for c in all.as_array().ok_or_else(unavailable)? {
        if c["Labels"]["app.thelxinoe.update"] == r.id
            && c["Labels"]["app.thelxinoe.deployment"] == d.id
        {
            updates::remove(c["Id"].as_str().ok_or_else(unavailable)?).await?;
        }
    }
    Ok(())
}
/// Whether a backup or restore still has recovery work that refers to its containers.
pub(super) fn interrupted() -> Result<bool> {
    if !root().exists() {
        return Ok(false);
    }
    for entry in std::fs::read_dir(root()).map_err(|_| unavailable())? {
        let journal = entry
            .map_err(|_| unavailable())?
            .path()
            .join("operation.json");
        if journal.is_file() {
            let r: Record = persisted(store::read(&journal))?;
            if !matches!(
                r.stage.as_str(),
                "complete" | "failed" | "restored" | "restore-failed" | "imported"
            ) {
                return Ok(true);
            }
        }
    }
    Ok(false)
}
pub(super) async fn recover_interrupted() -> Result<()> {
    if !root().exists() {
        return Ok(());
    }
    for entry in std::fs::read_dir(root()).map_err(|_| unavailable())? {
        let journal = entry
            .map_err(|_| unavailable())?
            .path()
            .join("operation.json");
        if !journal.exists() {
            continue;
        }
        // One operation never keeps the controller from starting: its journal says why it
        // stopped, and the next start tries again.
        if let Err(error) = recover_operation(&journal).await {
            eprintln!(
                "Backup recovery of {} stopped: {}",
                journal.display(),
                error.1
            );
            if let Ok(mut r) = persisted(store::read::<Record>(&journal)) {
                r.error = Some(error.1.to_string());
                let _ = record(&r);
            }
        }
    }
    // Includes operations that finished before a crash interrupted their cleanup.
    for entry in std::fs::read_dir(root()).map_err(|_| unavailable())? {
        let journal = entry
            .map_err(|_| unavailable())?
            .path()
            .join("operation.json");
        if journal.is_file()
            && let Err(error) =
                persisted(store::read::<Record>(&journal)).and_then(|r| discard_plaintext(&r))
        {
            eprintln!(
                "Backup cleanup of {} failed: {}",
                journal.display(),
                error.1
            );
        }
    }
    Ok(())
}
async fn recover_operation(journal: &FsPath) -> Result<()> {
    let mut r: Record = persisted(store::read(journal))?;
    validate_record(&r)?;
    if r.stage == "release-handoff" {
        match r
            .release_restore
            .as_deref()
            .and_then(product::recovery_stage)
            .as_deref()
        {
            Some("restored") => {
                let d = bootstrap().await?;
                let server = r
                    .components
                    .iter_mut()
                    .find(|c| c.key == "server")
                    .ok_or_else(unavailable)?;
                server.container = d.server["Id"].as_str().ok_or_else(unavailable)?.into();
                if let Err(error) = restart(&r.components).await {
                    r.error = Some(error.1.to_string());
                    record(&r)?;
                    return Ok(());
                }
                r.stage = "restored".into();
                r.error = None;
                record(&r)?;
                return Ok(());
            }
            Some(_) => return Ok(()),
            None => {
                r.stage = "restoring".into();
                record(&r)?;
            }
        }
    }
    if !matches!(
        r.stage.as_str(),
        "queued"
            | "quiescing"
            | "snapshotting"
            | "encrypting"
            | "archiving"
            | "restore-queued"
            | "restoring"
            | "restore-activating"
            | "rollback-activating"
            | "rollback-copying"
            | "recovery-required"
    ) {
        return Ok(());
    }
    id(&r.id)?;
    if r.recovery.is_none()
        || matches!(
            r.stage.as_str(),
            "restore-activating" | "rollback-activating"
        )
    {
        let terminal = if r.stage == "restore-activating" {
            "restored"
        } else {
            failure_stage(&r)
        };
        if terminal != "restored" {
            r.rollback_phase = Some(RollbackPhase::Activating);
            r.stage = "rollback-activating".into();
        }
        record(&r)?;
        let cleanup = async {
            let d = bootstrap().await?;
            remove_interrupted_workers(&d, &r).await
        }
        .await;
        let restarting = restart(&r.components).await;
        match cleanup.and(restarting) {
            Ok(()) => {
                r.stage = terminal.into();
                r.error = Some(
                    "Controller interrupted the operation; component startup recovered".into(),
                );
            }
            Err(error) => r.error = Some(error.1.to_string()),
        }
        record(&r)?;
        return Ok(());
    }
    let d = bootstrap().await?;
    let (_, current, _) = inspect(&d).await?;
    // A restore may cover only some components; each one must still be the same.
    if r.components.iter().any(|a| {
        !current
            .iter()
            .any(|b| a.key == b.key && a.container == b.container && a.source == b.source)
    }) {
        return Err(conflict("Interrupted backup component layout changed"));
    }
    remove_interrupted_workers(&d, &r).await?;
    let terminal = failure_stage(&r);
    let copy = matches!(
        r.stage.as_str(),
        "restoring" | "recovery-required" | "rollback-copying"
    );
    if let Err(error) = rollback_original(&d, &mut r, copy).await {
        if r.rollback_phase != Some(RollbackPhase::Activating) {
            return Err(error);
        }
        r.error = Some(error.1.to_string());
        record(&r)?;
        return Ok(());
    }
    r.stage = terminal.into();
    r.error = Some("Controller interrupted the operation; component startup recovered".into());
    record(&r)?;
    Ok(())
}

fn media_destination(destination: &str) -> bool {
    ["/media", "/movies", "/tv", "/music", "/downloads", "/data"]
        .iter()
        .any(|root| destination == *root || destination.starts_with(&format!("{root}/")))
}
/// Media and download storage is shared with Thelxinoe rather than backed up per service.
fn media_mount(m: &Value, d: &Deployment) -> bool {
    m["Destination"].as_str().is_some_and(media_destination)
        || m["Source"]
            .as_str()
            .is_some_and(|source| policy::overlapping(source, &d.media_source))
}
pub(super) fn state_isolated(source: &str, server: &Value, d: &Deployment) -> bool {
    policy::media_disjoint(source, &d.media_source)
        && server["Mounts"].as_array().is_some_and(|mounts| {
            mounts.iter().all(|m| {
                !m["Destination"].as_str().is_some_and(media_destination)
                    || m["Source"]
                        .as_str()
                        .is_some_and(|media| policy::media_disjoint(source, media))
            })
        })
}
/// The managed configuration folder of an Owned service, when nothing else holds its state.
pub(super) fn backup_source(raw: &Value, d: &Deployment) -> Result<String> {
    if raw["HostConfig"]["AutoRemove"] == true {
        return Err(conflict(
            "Docker auto-remove is enabled for this container, so it can't be stopped for a consistent backup",
        ));
    }
    let mounts = raw["Mounts"].as_array().ok_or_else(unavailable)?;
    let config = mounts
        .iter()
        .find(|m| m["Destination"] == "/config")
        .ok_or_else(|| conflict("Backups need the service configuration mounted at /config"))?;
    if config["Type"] != "bind" || config["RW"] != true {
        return Err(conflict(
            "Backups need /config to be a writable managed folder",
        ));
    }
    let source = config["Source"].as_str().ok_or_else(unavailable)?;
    if !state_isolated(source, &d.server, d) {
        return Err(conflict(format!(
            "/config ({source}) overlaps media storage; keep the service configuration outside media folders so backups never copy media"
        )));
    }
    let supplementary = format!("{}/.thelxinoe-supplementary/", source.trim_end_matches('/'));
    for m in mounts
        .iter()
        .filter(|m| m["Destination"] != "/config" && m["Type"] != "tmpfs")
    {
        let destination = m["Destination"].as_str().ok_or_else(unavailable)?;
        let other = m["Source"].as_str().unwrap_or_default();
        // Supplementary files are read-only copies inside the backed-up configuration.
        if m["RW"] == false && other.starts_with(&supplementary) {
            continue;
        }
        if !policy::media_disjoint(source, other) {
            return Err(conflict(format!(
                "The {destination} mount overlaps /config ({source}); keep configuration and other storage in separate folders"
            )));
        }
        if m["RW"] == true && !media_mount(m, d) {
            return Err(conflict(format!(
                "{destination} is writable and isn't a media or download folder, so backing up /config alone could miss service data stored there"
            )));
        }
    }
    Ok(policy::host_path(source)
        .ok_or_else(|| conflict(format!("/config uses an unsupported host path ({source})")))?
        .to_string_lossy()
        .into_owned())
}

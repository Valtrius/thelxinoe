use crate::docker::{Result, unavailable};
use axum::http::StatusCode;
use reqwest::Method;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Fault {
    CreateReply,
    CreateReplyAndInspection,
    JournalWrite,
    JournalBefore(&'static str),
    JournalAfter(&'static str),
    /// A recovery command's journal reaches `phase` on disk but its write reports failure.
    PhaseAfter(&'static str),
    StartBefore(&'static str),
    StartReply(&'static str),
}
struct Engine {
    containers: BTreeMap<String, Value>,
    /// Local images as `/images/json` lists them.
    images: Vec<Value>,
    /// Pending faults; each fires once, the first time its condition matches.
    faults: Vec<Fault>,
    disconnected: bool,
    creates: usize,
    deletes: usize,
    copies: usize,
    starts: usize,
}
pub(crate) struct Docker {
    root: tempfile::TempDir,
    engine: Arc<Mutex<Engine>>,
}
tokio::task_local! {
    pub(crate) static DOCKER: DockerContext;
}
#[derive(Clone)]
pub(crate) struct DockerContext {
    pub root: std::path::PathBuf,
    engine: Arc<Mutex<Engine>>,
}
impl Docker {
    pub(crate) fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("appdata");
        std::fs::create_dir(&source).unwrap();
        let original = json!({"Id":"original","Name":"/service","Image":"old-image","State":{"Running":false,"StartedAt":"0001-01-01T00:00:00Z"},"Config":{"Image":"old-image","Labels":{"app.thelxinoe.deployment":"deployment","app.thelxinoe.managed-id":"11111111-1111-1111-1111-111111111111"}},"Mounts":[{"Destination":"/config","Source":source}],"HostConfig":{},"NetworkSettings":{"Networks":{"media":{}}}});
        Self {
            root,
            engine: Arc::new(Mutex::new(Engine {
                containers: BTreeMap::from([("original".into(), original)]),
                images: Vec::new(),
                faults: Vec::new(),
                disconnected: false,
                creates: 0,
                deletes: 0,
                copies: 0,
                starts: 0,
            })),
        }
    }
    pub(crate) async fn scope<F: std::future::Future>(&self, future: F) -> F::Output {
        DOCKER
            .scope(
                DockerContext {
                    root: self.root.path().to_owned(),
                    engine: self.engine.clone(),
                },
                future,
            )
            .await
    }
    pub(crate) fn update<D: DeserializeOwned, U: DeserializeOwned>(&self) -> (D, U) {
        let old = self.engine.lock().unwrap().containers["original"].clone();
        (serde_json::from_value(json!({"id":"deployment","generation":1,"version":"test","server":{},"controller":{},"network":"media","media_source":"/media","appdata_source":"/state"})).unwrap(),
        serde_json::from_value(json!({"id":"22222222-2222-2222-2222-222222222222","service":"11111111-1111-1111-1111-111111111111","candidate":"candidate-image","stage":"isolated-live-validation","classification":"compatible","error":null,"old":{"id":"11111111-1111-1111-1111-111111111111","kind":"radarr","container":"original","name":"service","image":"old-image","phase":"active","spec":{"Image":"old-image","Labels":old["Config"]["Labels"],"HostConfig":{}},"expected":crate::policy::fingerprint(&old)},"was_running":true,"snapshot_complete":true,"recovery_complete":false,"activation_crossed":false,"candidate_container":null,"replacement":null})).unwrap())
    }
    /// Add a fault; several can be pending at once.
    pub(crate) fn fault(&self, fault: Fault) {
        self.engine.lock().unwrap().faults.push(fault);
    }
    pub(crate) fn backup_deployment<D: DeserializeOwned>(&self) -> D {
        let mut engine = self.engine.lock().unwrap();
        let server = engine.containers.get_mut("original").unwrap();
        server["Mounts"][0]["Destination"] = json!("/var/lib/thelxinoe");
        serde_json::from_value(json!({"id":"deployment","generation":1,"version":"test","server":server,"controller":{"Image":"controller-image"},"network":"media","media_source":"/media","appdata_source":self.root.path()})).unwrap()
    }
    pub(crate) fn root(&self) -> &std::path::Path {
        self.root.path()
    }
    pub(crate) fn copies(&self) -> usize {
        self.engine.lock().unwrap().copies
    }
    pub(crate) fn add_component(&self, id: &str) -> String {
        let source = self.root.path().join(id);
        std::fs::create_dir(&source).unwrap();
        let mut e = self.engine.lock().unwrap();
        let mut raw = e.containers["original"].clone();
        raw["Id"] = json!(id);
        raw["Name"] = json!(format!("/{id}"));
        raw["Mounts"][0]["Source"] = json!(source);
        e.containers.insert(id.into(), raw);
        source.to_string_lossy().into_owned()
    }
    pub(crate) fn reconnect(&self) {
        let mut e = self.engine.lock().unwrap();
        e.disconnected = false;
        e.faults.clear();
    }
    pub(crate) fn names(&self) -> Vec<String> {
        self.engine
            .lock()
            .unwrap()
            .containers
            .values()
            .map(|c| c["Name"].as_str().unwrap().into())
            .collect()
    }
    pub(crate) fn container(&self, id: &str) -> Value {
        self.engine.lock().unwrap().containers[id].clone()
    }
    pub(crate) fn starts(&self) -> usize {
        self.engine.lock().unwrap().starts
    }
    pub(crate) fn running(&self, id: &str) -> bool {
        self.engine.lock().unwrap().containers[id]["State"]["Running"] == true
    }
    pub(crate) fn started_at(&self, id: &str) -> Value {
        self.engine.lock().unwrap().containers[id]["State"]["StartedAt"].clone()
    }
    pub(crate) fn add_image(&self, image: Value) {
        self.engine.lock().unwrap().images.push(image);
    }
    pub(crate) fn image_ids(&self) -> Vec<String> {
        let e = self.engine.lock().unwrap();
        e.images
            .iter()
            .map(|image| image["Id"].as_str().unwrap().to_owned())
            .collect()
    }
    pub(crate) fn insert(&self, id: &str, container: Value) {
        self.engine
            .lock()
            .unwrap()
            .containers
            .insert(id.into(), container);
    }
    pub(crate) fn creates(&self) -> usize {
        self.engine.lock().unwrap().creates
    }
    pub(crate) fn deletes(&self) -> usize {
        self.engine.lock().unwrap().deletes
    }
    pub(crate) fn change_replacement(&self, spec: bool) {
        let mut e = self.engine.lock().unwrap();
        let c = e.containers.get_mut("replacement").unwrap();
        if spec {
            c["Config"]["Image"] = json!("foreign-image");
        } else {
            c["Config"]["Labels"] = json!({});
        }
    }
}
impl Engine {
    /// Consume the first pending fault that matches; true when one did.
    fn take(&mut self, matches: impl Fn(Fault) -> bool) -> bool {
        let found = self.faults.iter().position(|fault| matches(*fault));
        found.map(|index| self.faults.remove(index)).is_some()
    }
    /// Like Docker: a name goes alone, and the image with its last name; an ID removes only
    /// an image one name refers to, and nothing removes an image a container uses.
    fn remove_image(&mut self, name: &str) -> Result<Value> {
        let names = |image: &Value| -> Vec<String> {
            ["RepoTags", "RepoDigests"]
                .iter()
                .flat_map(|field| image[*field].as_array().cloned().unwrap_or_default())
                .filter_map(|name| name.as_str().map(str::to_owned))
                .collect()
        };
        let Some(index) = self
            .images
            .iter()
            .position(|image| image["Id"] == name || names(image).iter().any(|n| n == name))
        else {
            return Err((StatusCode::NOT_FOUND, "No such image".into()));
        };
        let image = &mut self.images[index];
        let by_id = image["Id"] == name;
        if by_id && names(image).len() > 1 {
            return Err((
                StatusCode::CONFLICT,
                "image is referenced in multiple repositories".into(),
            ));
        }
        if !by_id && names(image).len() > 1 {
            for field in ["RepoTags", "RepoDigests"] {
                if let Some(list) = image[field].as_array_mut() {
                    list.retain(|n| n != name);
                }
            }
            return Ok(Value::Null);
        }
        let id = image["Id"].clone();
        if self.containers.values().any(|c| c["Image"] == id) {
            return Err((
                StatusCode::CONFLICT,
                "image is being used by a container".into(),
            ));
        }
        self.images.remove(index);
        Ok(Value::Null)
    }
}
impl DockerContext {
    pub(crate) fn fail_write(&self, bytes: &[u8]) -> bool {
        let Ok(journal) = serde_json::from_slice::<Value>(bytes) else {
            return false;
        };
        self.engine.lock().unwrap().take(|fault| match fault {
            Fault::JournalWrite => journal["stage"] == "replacement-created",
            Fault::JournalBefore(stage) => journal["stage"] == stage,
            _ => false,
        })
    }
    pub(crate) fn fail_after_write(&self, bytes: &[u8]) -> bool {
        let Ok(journal) = serde_json::from_slice::<Value>(bytes) else {
            return false;
        };
        self.engine.lock().unwrap().take(|fault| match fault {
            Fault::JournalAfter(stage) => journal["stage"] == stage,
            Fault::PhaseAfter(phase) => journal["command"]["phase"] == phase,
            _ => false,
        })
    }
    pub(crate) fn request(
        &self,
        method: &Method,
        path: &str,
        body: Option<&Value>,
    ) -> Result<Value> {
        let mut e = self.engine.lock().unwrap();
        if e.disconnected {
            return Err(unavailable());
        }
        if path == "/containers/json?all=true" {
            return Ok(Value::Array(e.containers.values().map(|c|json!({"Id":c["Id"],"Names":[c["Name"]],"Image":c["Config"]["Image"],"ImageID":c["Image"],"Labels":c["Config"]["Labels"]})).collect()));
        }
        if path == "/distribution/lscr.io/linuxserver/radarr:latest/json" {
            return Ok(json!({"Descriptor":{"digest":format!("sha256:{}", "b".repeat(64))}}));
        }
        if !e.images.is_empty() {
            if path == "/images/json" {
                return Ok(Value::Array(e.images.clone()));
            }
            if method == Method::DELETE {
                return e.remove_image(path.strip_prefix("/images/").unwrap());
            }
        }
        if path.starts_with("/images/") {
            return Ok(
                json!({"Config":{},"Os":"linux","Architecture":"amd64","RepoDigests":[
                format!("lscr.io/linuxserver/radarr@sha256:{}", "b".repeat(64))]}),
            );
        }
        if path == "/info" {
            return Ok(json!({"ID":"engine"}));
        }
        if path == "/containers/controller-fixture/json" {
            return Ok(json!({"Image":format!("sha256:{}", "a".repeat(64))}));
        }
        let created = path
            .strip_prefix("/containers/create?name=")
            .map(str::to_owned)
            .or_else(|| {
                (path == "/containers/create").then(|| format!("unnamed-{}", e.creates + 1))
            });
        if let Some(name) = created {
            assert_eq!(method, Method::POST);
            let spec = body.unwrap();
            // Like Docker on a kernel without CFS bandwidth control (Synology).
            if spec["HostConfig"]["NanoCpus"]
                .as_u64()
                .is_some_and(|n| n > 0)
            {
                return Err((
                    StatusCode::CONFLICT,
                    "Docker refused to create container: NanoCPUs can not be set".into(),
                ));
            }
            e.creates += 1;
            assert!(
                !e.containers
                    .values()
                    .any(|c| c["Name"] == format!("/{name}"))
            );
            let mut config = spec.clone();
            config.as_object_mut().unwrap().remove("HostConfig");
            let id = match spec["Cmd"][0].as_str() {
                Some(c)
                    if c.starts_with("snapshot-")
                        || c == "transfer-digest"
                        || c == "appdata-remove" =>
                {
                    format!("worker-{}", e.creates)
                }
                Some("adapter-health") => format!("checker-{}", e.creates),
                _ => "replacement".into(),
            };
            e.containers.insert(id.clone(),json!({"Id":id,"Name":format!("/{name}"),"Image":spec["Image"],"Config":config,"HostConfig":spec["HostConfig"],"State":{"Running":false,"StartedAt":"0001-01-01T00:00:00Z"},"NetworkSettings":{"Networks":{"media":{}}}}));
            if e.take(|fault| fault == Fault::CreateReplyAndInspection) {
                e.disconnected = true;
                return Err(unavailable());
            }
            if e.take(|fault| fault == Fault::CreateReply) {
                return Err(unavailable());
            }
            return Ok(json!({"Id":id}));
        }
        // An exec shares its container's ID; `Exits` lists what each inspection reports.
        if let Some((id, action)) = path
            .strip_prefix("/exec/")
            .and_then(|tail| tail.split_once('/'))
        {
            if action == "start" {
                return Ok(Value::Null);
            }
            let exits = e.containers.get_mut(id).unwrap()["Exits"]
                .as_array_mut()
                .unwrap();
            let exit = exits.remove(0);
            return Ok(json!({"Running":exit.is_null(),"ExitCode":exit}));
        }
        let tail = path
            .strip_prefix("/containers/")
            .expect("unexpected Docker route");
        let (id, action) = tail
            .split_once('/')
            .unwrap_or((tail.split('?').next().unwrap(), ""));
        if method == Method::DELETE {
            e.deletes += 1;
            e.containers.remove(id);
            return Ok(Value::Null);
        }
        if !e.containers.contains_key(id) {
            return Err((StatusCode::NOT_FOUND, "missing".into()));
        }
        if action == "json" {
            return Ok(e.containers[id].clone());
        }
        if action == "exec" {
            let container = e.containers.get_mut(id).unwrap();
            if container["Exits"].is_null() {
                return Err(unavailable());
            }
            container["Checked"] = body.unwrap()["Cmd"].clone();
            return Ok(json!({ "Id": id }));
        }
        if let Some(name) = action.strip_prefix("rename?name=") {
            if e.containers
                .iter()
                .any(|(key, c)| key != id && c["Name"] == format!("/{name}"))
            {
                return Err(unavailable());
            }
            e.containers.get_mut(id).unwrap()["Name"] = json!(format!("/{name}"));
        } else if action.starts_with("stop") {
            e.containers.get_mut(id).unwrap()["State"]["Running"] = json!(false);
        } else if action == "update" {
            e.containers.get_mut(id).unwrap()["HostConfig"]["RestartPolicy"] =
                body.unwrap()["RestartPolicy"].clone();
        } else if action == "start" {
            if e.take(|fault| matches!(fault, Fault::StartBefore(target) if target == id)) {
                return Err(unavailable());
            }
            e.starts += 1;
            let started = format!("2026-10-03T22:00:{:02}Z", e.starts);
            e.containers.get_mut(id).unwrap()["State"]["StartedAt"] = json!(started);
            e.containers.get_mut(id).unwrap()["State"]["Running"] = json!(true);
            // Docker Engine before 26 adds the short ID alias on first start.
            let short = id.get(..12).unwrap_or(id).to_owned();
            if let Some(networks) =
                e.containers.get_mut(id).unwrap()["NetworkSettings"]["Networks"].as_object_mut()
            {
                for network in networks.values_mut() {
                    let aliases = network["Aliases"].as_array().cloned().unwrap_or_default();
                    if !aliases.contains(&json!(short)) {
                        network["Aliases"] = json!(
                            aliases
                                .into_iter()
                                .chain([json!(short)])
                                .collect::<Vec<_>>()
                        );
                    }
                }
            }
            let raw = e.containers[id].clone();
            // Like the workers, a subpath selects a folder inside the source mount.
            let subpath = raw["Config"]["Env"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .find_map(|v| v.strip_prefix("THELXINOE_SOURCE_SUBPATH="))
                .unwrap_or("")
                .to_owned();
            if raw["Config"]["Cmd"][0]
                .as_str()
                .is_some_and(|c| c.starts_with("snapshot-"))
            {
                let mounts = raw["HostConfig"]["Mounts"].as_array().unwrap();
                let source =
                    std::path::Path::new(mounts[0]["Source"].as_str().unwrap()).join(&subpath);
                let destination = std::path::Path::new(mounts[1]["Source"].as_str().unwrap());
                assert!(source.starts_with(&self.root) && destination.starts_with(&self.root));
                std::fs::create_dir_all(destination).unwrap();
                std::fs::copy(source.join("marker"), destination.join("marker")).unwrap();
                e.copies += 1;
                e.containers.get_mut(id).unwrap()["State"]["Running"] = json!(false);
                e.containers.get_mut(id).unwrap()["State"]["ExitCode"] = json!(0);
            }
            if raw["Config"]["Cmd"][0] == "transfer-digest" {
                let mounts = raw["HostConfig"]["Mounts"].as_array().unwrap();
                let source = |target: &str| {
                    let mount = mounts.iter().find(|m| m["Target"] == target).unwrap();
                    std::path::PathBuf::from(mount["Source"].as_str().unwrap())
                };
                let state = source("/state").join(&subpath);
                let report = if state.exists() {
                    tree_digest(&state)
                } else {
                    json!({"digest":null,"files":0,"bytes":0,"missing":true})
                };
                std::fs::write(
                    source("/progress").join("report.json"),
                    serde_json::to_vec(&report).unwrap(),
                )
                .unwrap();
                e.containers.get_mut(id).unwrap()["State"]["Running"] = json!(false);
                e.containers.get_mut(id).unwrap()["State"]["ExitCode"] = json!(0);
            }
            if raw["Config"]["Cmd"][0] == "appdata-remove" {
                let mounts = raw["HostConfig"]["Mounts"].as_array().unwrap();
                let destination = std::path::Path::new(mounts[0]["Source"].as_str().unwrap());
                assert!(destination.starts_with(&self.root));
                for entry in std::fs::read_dir(destination).unwrap() {
                    let path = entry.unwrap().path();
                    if path.is_dir() {
                        std::fs::remove_dir_all(path).unwrap();
                    } else {
                        std::fs::remove_file(path).unwrap();
                    }
                }
                e.containers.get_mut(id).unwrap()["State"]["Running"] = json!(false);
                e.containers.get_mut(id).unwrap()["State"]["ExitCode"] = json!(0);
            }
            // The replacement's authenticated health check passes at once.
            if raw["Config"]["Cmd"][0] == "adapter-health" {
                e.containers.get_mut(id).unwrap()["State"]["Running"] = json!(false);
                e.containers.get_mut(id).unwrap()["State"]["ExitCode"] = json!(0);
            }
            if let Some(source) = raw["Mounts"][0]["Source"].as_str() {
                std::fs::write(
                    std::path::Path::new(source).join("marker"),
                    "production-after-start",
                )
                .unwrap();
            }
            if e.take(|fault| matches!(fault, Fault::StartReply(target) if target == id)) {
                return Err(unavailable());
            }
        } else {
            panic!("Unexpected Docker operation {method} {path}");
        }
        Ok(Value::Null)
    }
}

/// A transfer worker's report for the tree at `root`: its files and their content.
fn tree_digest(root: &std::path::Path) -> Value {
    use sha2::{Digest, Sha256};
    let mut files = Vec::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(directory) = pending.pop() {
        for entry in std::fs::read_dir(directory).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                pending.push(path);
            } else {
                files.push(path);
            }
        }
    }
    files.sort();
    let mut hasher = Sha256::new();
    let mut bytes = 0;
    for file in &files {
        let content = std::fs::read(file).unwrap();
        hasher.update(
            file.strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .as_bytes(),
        );
        hasher.update(&content);
        bytes += content.len();
    }
    let digest: String = hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    json!({"digest":digest,"bytes":bytes,"files":files.len()})
}

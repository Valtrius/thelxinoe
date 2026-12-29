//! NZBGet speaks JSON-RPC under a control login instead of an HTTP API under a key.
use super::*;

pub(super) async fn rpc(c: &Connection<'_>, method: &str, params: Value) -> Result<Value> {
    // JSON-RPC uses POST for reads too; only the method decides whether NZBGet changes.
    if !ownership::nzbget_read_only(method) {
        c.authorize().await?;
    }
    let response = c
        .state
        .managers
        .http
        .post(format!("{}/jsonrpc", c.base))
        .basic_auth(&c.credentials.username, Some(&c.credentials.secret))
        .json(&json!({"method":method,"params":params,"id":1}))
        .send()
        .await
        .map_err(|error| failures::unreachable(c.kind, &c.base, &error))?;
    if !response.status().is_success() {
        return Err(failures::rejected(c.kind, "/jsonrpc", response.status()));
    }
    let result = read(response).await?;
    if !result["error"].is_null() {
        return Err(ApiError::conflict(format!(
            "NZBGet rejected the {method} command"
        )));
    }
    result.get("result").cloned().ok_or_else(unavailable)
}
pub(super) async fn version(c: &Connection<'_>) -> Result<Value> {
    rpc(c, "version", json!([])).await
}
pub(super) async fn idle(c: &Connection<'_>) -> Result<bool> {
    let status = rpc(c, "status", json!([])).await?;
    Ok(status["DownloadRate"].as_u64() == Some(0)
        && status["PostJobCount"].as_u64() == Some(0)
        && rpc(c, "listgroups", json!([0]))
            .await?
            .as_array()
            .is_some_and(Vec::is_empty))
}
pub(super) async fn snapshot(c: &Connection<'_>, history: bool) -> Result<Value> {
    let status = rpc(c, "status", json!([])).await?;
    let queue = rpc(c, "listgroups", json!([0])).await?;
    let history = if history {
        rpc(c, "history", json!([true])).await?
    } else {
        json!([])
    };
    let summarize = |rows: &Value| {
        rows.as_array()
            .into_iter()
            .flatten()
            .take(200)
            .map(|r| {
                json!({"id":r["NZBID"],"title":c.redacted(r.get("NZBName").unwrap_or(&r["Name"])),
                    "status":r["Status"],"category":r["Category"],"size_mb":r["FileSizeMB"],
                    "remaining_mb":r["RemainingSizeMB"],"paused_mb":r["PausedSizeMB"],
                    "downloaded_mb":r["DownloadedSizeMB"],"history_time":r["HistoryTime"]})
            })
            .collect::<Vec<_>>()
    };
    Ok(
        json!({"rate":status["DownloadRate"],"limit":status["DownloadLimit"],"paused":status["DownloadPaused"],
            "remaining_mb":status["RemainingSizeMB"],"free_mb":status["FreeDiskSpaceMB"],
            "queue":summarize(&queue),"history":summarize(&history)}),
    )
}
pub(super) async fn act(c: &Connection<'_>, input: &Action) -> Result<()> {
    let (method, params) = match input.action.as_str() {
        "pause_all" => ("pausedownload", json!([])),
        "resume_all" => ("resumedownload", json!([])),
        "rate" if input.value <= 1_000_000 => ("rate", json!([input.value])),
        "pause" | "resume" | "remove" if input.item_id > 0 => {
            let queue = rpc(c, "listgroups", json!([0])).await?;
            if !queue
                .as_array()
                .is_some_and(|a| a.iter().any(|r| r["NZBID"].as_i64() == Some(input.item_id)))
            {
                return Err(ApiError::conflict("Download is no longer in the queue"));
            }
            let command = match input.action.as_str() {
                "pause" => "GroupPause",
                "resume" => "GroupResume",
                _ => "GroupDelete",
            };
            ("editqueue", json!([command, "", [input.item_id]]))
        }
        _ => return Err(ApiError::bad("Unknown download action")),
    };
    if rpc(c, method, params).await? != true {
        return Err(ApiError::conflict("Download command was not accepted"));
    }
    Ok(())
}

/// Read the whole configuration, change it and wait for NZBGet to run with it. `change`
/// returns whether there is anything to save.
async fn configure<T>(
    c: &mut Connection<'_>,
    change: impl AsyncFnOnce(&mut Connection<'_>, &mut Vec<Value>) -> Result<Option<T>>,
) -> Result<Option<T>> {
    let mutex = connections::lock(c.state, &format!("nzbget-config:{}", c.grant.service));
    let _guard = mutex.lock().await;
    let mut config = rpc(c, "loadconfig", json!([])).await?;
    let rows = config
        .as_array_mut()
        .ok_or_else(|| ApiError::conflict("NZBGet configuration is unavailable"))?;
    let Some(result) = change(c, rows).await? else {
        return Ok(None);
    };
    if rpc(c, "saveconfig", json!([config])).await? != true {
        return Err(ApiError::conflict(
            "NZBGet did not save its new configuration",
        ));
    }
    rpc(c, "reload", json!([])).await?;
    let ready = async {
        loop {
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
            if c.identify().await.is_ok() {
                return;
            }
        }
    };
    tokio::time::timeout(std::time::Duration::from_secs(40), ready)
        .await
        .map_err(|_| {
            ApiError::conflict(
                "NZBGet is restarting with its new configuration; Thelxinoe will retry",
            )
        })?;
    Ok(Some(result))
}
fn named(row: &Value, name: &str) -> bool {
    row["Name"]
        .as_str()
        .is_some_and(|n| n.eq_ignore_ascii_case(name))
}
/// Owned NZBGet always has a control password, as fresh installations do. A missing one is
/// generated and recorded before NZBGet applies it: NZBGet without a password accepts any.
pub(in crate::managers) async fn ensure_password(state: &AppState, id: &str) -> Result<Value> {
    let s = load(state, id).await?;
    if s.kind != Kind::Nzbget || !owned_here(state, id).await? {
        return Ok(json!({"changed":false}));
    }
    let mut c = Connection::open(state, &s).await?;
    let username = configure(&mut c, async |c, rows| {
        let value = |name: &str| {
            rows.iter()
                .rev()
                .find(|r| named(r, name))
                .and_then(|r| r["Value"].as_str())
                .unwrap_or_default()
                .to_owned()
        };
        if !value("ControlPassword").is_empty() {
            return Ok(None);
        }
        if c.credentials.secret.is_empty() {
            let username = value("ControlUsername");
            c.credentials = Credentials {
                username: if username.is_empty() {
                    "thelxinoe".into()
                } else {
                    username
                },
                secret: thelxinoe_auth::token(),
            };
            let credential = c.credentials.seal(state, s.kind, id)?;
            if !storage::replace_credential(&state.db, &s, credential).await? {
                return Err(ApiError::conflict(
                    "NZBGet's connection changed while Thelxinoe secured it; it will retry",
                ));
            }
        }
        for (name, setting) in [
            ("ControlUsername", &c.credentials.username),
            ("ControlPassword", &c.credentials.secret),
        ] {
            rows.retain(|r| !named(r, name));
            rows.push(json!({"Name":name,"Value":setting}));
        }
        Ok(Some(c.credentials.username.clone()))
    })
    .await?;
    let Some(username) = username else {
        return Ok(json!({"changed":false}));
    };
    // Linked Radarr, Sonarr and Lidarr clients receive the new credentials.
    state.managers.connection_wake.notify_one();
    Ok(json!({"changed":true,"username":username}))
}
impl Connection<'_> {
    /// Give NZBGet a download category called `name`.
    pub(in crate::managers) async fn ensure_category(&mut self, name: &str) -> Result<()> {
        configure(self, async |_, rows| {
            if rows.iter().any(|r| {
                r["Name"]
                    .as_str()
                    .is_some_and(|n| n.starts_with("Category") && n.ends_with(".Name"))
                    && r["Value"] == name
            }) {
                return Ok(None);
            }
            // Allocate beyond every existing category field; never rewrite numbered
            // slots or custom category destinations belonging to the administrator.
            let slot = rows
                .iter()
                .filter_map(|r| r["Name"].as_str())
                .filter_map(|n| {
                    n.strip_prefix("Category")?
                        .split_once('.')?
                        .0
                        .parse::<u32>()
                        .ok()
                })
                .max()
                .unwrap_or(0)
                .checked_add(1)
                .ok_or_else(|| ApiError::conflict("NZBGet category limit reached"))?;
            rows.push(json!({"Name":format!("Category{slot}.Name"),"Value":name}));
            Ok(Some(()))
        })
        .await?;
        Ok(())
    }
}

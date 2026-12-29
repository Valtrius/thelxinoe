//! A media service Thelxinoe talks to over HTTP, whichever application it runs. Recyclarr
//! has no API: it is no [`Kind`] here, and the controller validates its job instead.

#[path = "../storage/managers/media_service.rs"]
pub(super) mod storage;

mod arr;
mod bazarr;
mod endpoint;
mod nzbget;
mod prowlarr;
mod registration;
mod seerr;

use super::*;
pub(super) use endpoint::{Endpoint, connection_evidence, docker_host, inspect, route};
pub(super) use nzbget::ensure_password;
pub(super) use registration::{Registration, register};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    Radarr,
    Sonarr,
    Lidarr,
    Prowlarr,
    Bazarr,
    Nzbget,
    Seerr,
}
impl Kind {
    pub(super) fn of(name: &str) -> Option<Self> {
        Some(match name {
            "radarr" => Self::Radarr,
            "sonarr" => Self::Sonarr,
            "lidarr" => Self::Lidarr,
            "prowlarr" => Self::Prowlarr,
            "bazarr" => Self::Bazarr,
            "nzbget" => Self::Nzbget,
            "seerr" => Self::Seerr,
            _ => return None,
        })
    }
    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::Radarr => "radarr",
            Self::Sonarr => "sonarr",
            Self::Lidarr => "lidarr",
            Self::Prowlarr => "prowlarr",
            Self::Bazarr => "bazarr",
            Self::Nzbget => "nzbget",
            Self::Seerr => "seerr",
        }
    }
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Radarr => "Radarr",
            Self::Sonarr => "Sonarr",
            Self::Lidarr => "Lidarr",
            Self::Prowlarr => "Prowlarr",
            Self::Bazarr => "Bazarr",
            Self::Nzbget => "NZBGet",
            Self::Seerr => "Seerr",
        }
    }
    pub(super) fn default_port(self) -> u16 {
        match self {
            Self::Radarr => 7878,
            Self::Sonarr => 8989,
            Self::Lidarr => 8686,
            Self::Prowlarr => 9696,
            Self::Bazarr => 6767,
            Self::Nzbget => 6789,
            Self::Seerr => 5055,
        }
    }
    /// Whether it acquires and organises a library, rather than supporting those that do.
    pub(super) fn is_manager(self) -> bool {
        matches!(self, Self::Radarr | Self::Sonarr | Self::Lidarr)
    }
    fn api(self) -> &'static str {
        match self {
            Self::Radarr | Self::Sonarr => "api/v3",
            Self::Lidarr | Self::Prowlarr | Self::Seerr => "api/v1",
            Self::Bazarr => "api",
            Self::Nzbget => "jsonrpc",
        }
    }
    fn needs_media(self) -> bool {
        !matches!(self, Self::Prowlarr | Self::Seerr)
    }
    /// Refuse credentials this kind of service can't have.
    pub(super) fn accept(self, credentials: &Credentials) -> Result<()> {
        let secret = credentials.secret.len();
        if secret > 1024 || credentials.username.len() > 100 {
            return Err(ApiError::bad(
                "Credentials are limited to a 100-character username and a 1024-character secret",
            ));
        }
        let malformed = [&credentials.username, &credentials.secret]
            .iter()
            .any(|value| value.chars().any(char::is_control));
        let expected = match self {
            // NZBGet without a control password accepts any.
            Self::Nzbget => true,
            _ if self.is_manager() => (16..=256).contains(&secret),
            _ => secret > 0,
        };
        if malformed || !expected {
            return Err(ApiError::bad(if self == Self::Nzbget {
                "Enter NZBGet's control username and password".to_owned()
            } else {
                format!(
                    "Enter the API key from {}'s Settings → General",
                    self.label()
                )
            }));
        }
        Ok(())
    }
}
/// A kind is stored, sent and compared by its name.
impl std::ops::Deref for Kind {
    type Target = str;
    fn deref(&self) -> &str {
        self.as_str()
    }
}
impl PartialEq<str> for Kind {
    fn eq(&self, name: &str) -> bool {
        self.as_str() == name
    }
}
impl PartialEq<&str> for Kind {
    fn eq(&self, name: &&str) -> bool {
        self.as_str() == *name
    }
}
impl std::fmt::Display for Kind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self)
    }
}
impl Serialize for Kind {
    fn serialize<S: serde::Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        s.serialize_str(self)
    }
}

/// NZBGet's control login; the other services only have an API key, their `secret`.
#[derive(Clone, Default, Deserialize, Serialize)]
pub(super) struct Credentials {
    #[serde(default)]
    pub(super) username: String,
    pub(super) secret: String,
}
impl Credentials {
    pub(super) fn key(secret: impl Into<String>) -> Self {
        Self {
            username: String::new(),
            secret: secret.into(),
        }
    }
    /// Encrypt them for the saved service `id`.
    pub(super) fn seal(&self, state: &AppState, kind: Kind, id: &str) -> Result<Vec<u8>> {
        let plaintext = if kind.is_manager() {
            self.secret.clone().into_bytes()
        } else {
            serde_json::to_vec(self).map_err(|_| unavailable())?
        };
        Ok(state.secrets.encrypt(&sealed_for(kind, id), &plaintext)?)
    }
    fn unseal(state: &AppState, kind: Kind, id: &str, sealed: &[u8]) -> Result<Self> {
        let plaintext = state.secrets.decrypt(&sealed_for(kind, id), sealed)?;
        if kind.is_manager() {
            Ok(Self::key(
                String::from_utf8(plaintext).map_err(|_| unavailable())?,
            ))
        } else {
            serde_json::from_slice(&plaintext).map_err(|_| unavailable())
        }
    }
}
fn sealed_for(kind: Kind, id: &str) -> String {
    let table = if kind.is_manager() {
        "manager"
    } else {
        "support"
    };
    format!("{table}:{id}")
}

/// A saved connection.
#[derive(Clone)]
pub(super) struct Service {
    pub(super) id: String,
    pub(super) name: String,
    pub(super) kind: Kind,
    pub(super) container: String,
    pub(super) container_name: String,
    pub(super) port: u16,
    pub(super) url_base: String,
    pub(super) access_revision: String,
    pub(super) generation: String,
    credential: Vec<u8>,
    pub(super) media_source: String,
    /// A manager's acquisition defaults.
    pub(super) defaults: Value,
    pub(super) scope: ownership::Scope,
}
impl Service {
    pub(super) fn credentials(&self, state: &AppState) -> Result<Credentials> {
        Credentials::unseal(state, self.kind, &self.id, &self.credential)
    }
}
/// An operational Owned service, or the one a running setup or transfer coordinates.
pub(super) async fn load(state: &AppState, id: &str) -> Result<Service> {
    let mut s = storage::load(&state.db, id.to_owned())
        .await?
        .ok_or_else(ApiError::not_found)?;
    match ownership::authority_for(id) {
        Some(scope) => s.scope = scope,
        None if s.scope != ownership::Scope::Operational => return Err(ownership::held(&s.kind)),
        None => {}
    }
    Ok(s)
}
/// [`load`], for work only a manager can do.
pub(super) async fn load_manager(state: &AppState, id: &str) -> Result<Service> {
    only(state, id, true).await
}
/// [`load`], for work only a support service can do.
pub(super) async fn load_support(state: &AppState, id: &str) -> Result<Service> {
    only(state, id, false).await
}
async fn only(state: &AppState, id: &str, manager: bool) -> Result<Service> {
    if connected(state, id).await?.kind.is_manager() != manager {
        return Err(ApiError::not_found());
    }
    load(state, id).await
}
/// The operational manager of `kind`; the schema allows one per kind.
pub(super) async fn manager_of(state: &AppState, kind: &str) -> Result<Option<Service>> {
    match storage::operational_manager(&state.db, kind.to_owned()).await? {
        Some(id) => Ok(Some(load(state, &id).await?)),
        None => Ok(None),
    }
}
/// Any saved connection, for read-only health and identity validation.
pub(super) async fn connected(state: &AppState, id: &str) -> Result<Service> {
    let mut s = storage::load(&state.db, id.to_owned())
        .await?
        .ok_or_else(ApiError::not_found)?;
    s.scope = ownership::Scope::Validation;
    Ok(s)
}
/// Read-only health and identity check of a saved connection, in any stage.
pub(super) async fn test(state: &AppState, id: &str) -> Result<Value> {
    let s = connected(state, id).await?;
    let result = async { Connection::open(state, &s).await?.verify().await }.await;
    storage::tested(
        &state.db,
        &s,
        result.as_ref().ok().cloned(),
        result.as_ref().err().map(|e| e.2.clone()),
    )
    .await?;
    state.notify_attention();
    Ok(json!({"healthy":true,"version":result?}))
}
/// Refuse while the service is working. Read-only: a Connected service may be checked before
/// a transfer stops it.
pub(super) async fn ensure_idle(state: &AppState, id: &str) -> Result<()> {
    let s = connected(state, id).await?;
    Connection::open(state, &s).await?.ensure_idle().await
}

/// An action on what a support service holds: a download, or an indexer.
#[derive(Deserialize)]
pub(super) struct Action {
    pub(super) action: String,
    #[serde(default)]
    item_id: i64,
    #[serde(default)]
    value: u32,
}

/// A media service reached at its current address.
pub(super) struct Connection<'a> {
    pub(super) state: &'a AppState,
    pub(super) base: String,
    pub(super) url_base: String,
    pub(super) credentials: Credentials,
    pub(super) kind: Kind,
    /// Authority for upstream mutations; reads are always permitted.
    pub(super) grant: ownership::Grant,
}
impl<'a> Connection<'a> {
    /// A connection for read-only checks of a draft or unsaved configuration.
    pub(super) fn validation(
        state: &'a AppState,
        base: String,
        url_base: String,
        credentials: Credentials,
        kind: Kind,
    ) -> Self {
        Connection {
            state,
            base,
            url_base,
            credentials,
            kind,
            grant: ownership::Grant::validation(),
        }
    }
    pub(super) async fn open(state: &'a AppState, s: &Service) -> Result<Self> {
        let (base, media_source) = match route(state, s.kind, &s.container, s.port).await {
            Err(error) if error.1 == "container_missing" => {
                let container = recreation::follow(state, &s.id, &s.container).await?;
                route(state, s.kind, &container, s.port).await?
            }
            route => route?,
        };
        if media_source != s.media_source {
            return Err(ApiError::conflict(format!(
                "{}'s storage mounts changed since it was connected. Save it again in Edit connection to accept the new layout",
                s.kind.label()
            )));
        }
        Ok(Connection {
            state,
            base,
            url_base: s.url_base.clone(),
            credentials: s.credentials(state)?,
            kind: s.kind,
            grant: ownership::Grant {
                scope: s.scope.clone(),
                service: s.id.clone(),
                generation: s.generation.clone(),
                container: s.container.clone(),
            },
        })
    }

    /// Confirm that the expected application answers, and return the version it reports.
    pub(super) async fn identify(&self) -> Result<String> {
        self.reported(match self.kind {
            Kind::Nzbget => nzbget::version(self).await?,
            Kind::Seerr => seerr::version(self).await?,
            Kind::Bazarr => bazarr::version(self).await?,
            Kind::Radarr | Kind::Sonarr | Kind::Lidarr | Kind::Prowlarr => {
                arr::status(self).await?["version"].clone()
            }
        })
    }
    /// [`Self::identify`], and confirm that it accepts the credentials and serves the
    /// connection's URL Base. Required before a connection is saved or trusted again.
    pub(super) async fn verify(&self) -> Result<String> {
        self.reported(match self.kind {
            Kind::Nzbget => nzbget::version(self).await?,
            Kind::Seerr => seerr::verify(self).await?,
            Kind::Bazarr => bazarr::verify(self).await?,
            Kind::Radarr | Kind::Sonarr | Kind::Lidarr | Kind::Prowlarr => {
                arr::verify(self).await?
            }
        })
    }
    fn reported(&self, version: Value) -> Result<String> {
        version
            .as_str()
            .filter(|v| !v.is_empty() && v.len() < 100)
            .map(str::to_owned)
            .ok_or_else(|| failures::identity(self.kind, &Value::Null))
    }
    fn serves(&self, reported: &str) -> Result<()> {
        if reported == self.url_base {
            return Ok(());
        }
        let shown = |value: &str| {
            if value.is_empty() {
                "no URL Base".to_owned()
            } else {
                value.to_owned()
            }
        };
        let service = self.kind.label();
        Err(ApiError::conflict(format!(
            "{service} uses {} but this connection uses {}; enter the URL Base from {service}'s Settings → General",
            shown(reported),
            shown(&self.url_base)
        )))
    }
    /// Refuse while the service is working, or while that can't be known.
    pub(super) async fn ensure_idle(&self) -> Result<()> {
        let idle = match self.kind {
            Kind::Radarr | Kind::Sonarr | Kind::Lidarr => {
                return arr::ensure_idle(self, None).await;
            }
            Kind::Nzbget => nzbget::idle(self).await?,
            Kind::Prowlarr => prowlarr::idle(self).await?,
            Kind::Seerr => seerr::idle(self).await?,
            Kind::Bazarr => bazarr::idle(self).await?,
        };
        if !idle {
            return Err(ApiError::conflict(
                "Service is busy or its idle state is unknown",
            ));
        }
        Ok(())
    }
    /// [`Self::ensure_idle`] for a manager about to change only these movies, series or
    /// artists: a stuck download of something else can't affect them.
    pub(super) async fn ensure_idle_for(&self, entities: &[i64]) -> Result<()> {
        arr::ensure_idle(self, Some(entities)).await
    }
    /// A support service's live state; `history` adds NZBGet's history, which health checks
    /// don't use.
    pub(super) async fn snapshot(&self, history: bool) -> Result<Value> {
        match self.kind {
            Kind::Nzbget => nzbget::snapshot(self, history).await,
            Kind::Prowlarr => prowlarr::snapshot(self).await,
            Kind::Seerr => seerr::snapshot(self).await,
            Kind::Bazarr => bazarr::snapshot(self).await,
            Kind::Radarr | Kind::Sonarr | Kind::Lidarr => Err(ApiError::not_found()),
        }
    }
    pub(super) async fn act(&self, input: &Action) -> Result<()> {
        match self.kind {
            Kind::Nzbget => nzbget::act(self, input).await,
            Kind::Prowlarr => prowlarr::act(self, input).await,
            Kind::Seerr => Err(ApiError::bad("Use the Seerr request controls")),
            Kind::Bazarr => Err(ApiError::bad("Unknown subtitle action")),
            Kind::Radarr | Kind::Sonarr | Kind::Lidarr => Err(ApiError::not_found()),
        }
    }
    /// A message from the service without its credentials or internal addresses.
    fn redacted(&self, value: &Value) -> String {
        let secret = &self.credentials.secret;
        let value = value.as_str().unwrap_or("");
        let value = if secret.is_empty() {
            value.to_owned()
        } else {
            value.replace(secret, "[redacted]")
        };
        value
            .split_whitespace()
            .map(|w| {
                if w.contains("://") || w.contains("apikey=") || w.contains("token=") {
                    "[service URL]"
                } else {
                    w
                }
            })
            .collect::<Vec<_>>()
            .join(" ")
            .chars()
            .take(500)
            .collect()
    }

    /// Authorize one upstream mutation immediately before it is sent.
    pub(super) async fn authorize(&self) -> Result<()> {
        ownership::authorize(self.state, &self.kind, &self.grant).await
    }
    /// The address of an API resource, below the connection's `base`.
    pub(super) fn endpoint(&self, path: &str) -> String {
        format!("{}/{}/{path}", self.url_base, self.kind.api())
    }
    pub(super) async fn call(
        &self,
        method: reqwest::Method,
        path: &str,
        query: &[(&str, String)],
        body: Option<Value>,
    ) -> Result<Value> {
        let response = self
            .send(&self.state.managers.http, method, path, query, body)
            .await?;
        if response.status() == reqwest::StatusCode::NO_CONTENT
            || response.content_length() == Some(0)
        {
            return Ok(Value::Null);
        }
        read(response).await
    }
    /// A read-only listing decoded straight into the fields its caller keeps. Whole
    /// libraries can exceed what `read` buffers as generic JSON.
    pub(super) async fn fetch<T: serde::de::DeserializeOwned>(
        &self,
        path: &str,
        query: &[(&str, String)],
    ) -> Result<T> {
        // Whole libraries can take longer than one request's 20 s budget to stream, so
        // full lists only bound the gap between reads.
        let response = self
            .send(
                &self.state.managers.proxy_http,
                reqwest::Method::GET,
                path,
                query,
                None,
            )
            .await?;
        let bytes = bounded(response, 128 * 1024 * 1024).await?;
        serde_json::from_slice(&bytes).map_err(|error| {
            tracing::warn!(kind = %self.kind, path, %error, "Manager response could not be read");
            ApiError::conflict("Manager returned an invalid response")
        })
    }
    async fn send(
        &self,
        client: &reqwest::Client,
        method: reqwest::Method,
        path: &str,
        query: &[(&str, String)],
        body: Option<Value>,
    ) -> Result<reqwest::Response> {
        if method != reqwest::Method::GET {
            self.authorize().await?;
        }
        let endpoint = self.endpoint(path);
        let mut request = client
            .request(method, format!("{}{endpoint}", self.base))
            .header("X-Api-Key", &self.credentials.secret)
            .query(query);
        if let Some(body) = body {
            request = request.json(&body)
        }
        let response = request
            .send()
            .await
            .map_err(|error| failures::unreachable(self.kind, &self.base, &error))?;
        if !response.status().is_success() {
            return Err(failures::rejected(self.kind, &endpoint, response.status()));
        }
        Ok(response)
    }
    pub(super) async fn get(&self, path: &str) -> Result<Value> {
        self.call(reqwest::Method::GET, path, &[], None).await
    }
    /// Call an NZBGet method.
    pub(super) async fn rpc(&self, method: &str, params: Value) -> Result<Value> {
        nzbget::rpc(self, method, params).await
    }
}

//! Where a service's container answers, and what Docker and the service say about it.
use super::*;

/// A container and the service it was verified to serve, as a saved connection records it.
pub(in crate::managers) struct Endpoint {
    pub(in crate::managers) container_name: String,
    pub(in crate::managers) media_source: String,
    pub(in crate::managers) version: String,
    pub(in crate::managers) engine: String,
    /// Read-only evidence for later review.
    pub(in crate::managers) evidence: Value,
    /// A stopped container can't be verified.
    pub(in crate::managers) running: bool,
}

/// Inspect a container and verify the service it serves before any connection to it is
/// saved. A stopped container is accepted only when the administrator allows that.
pub(in crate::managers) async fn inspect(
    state: &AppState,
    kind: Kind,
    container: &str,
    port: u16,
    url_base: &str,
    credentials: &Credentials,
    allow_unverified: bool,
) -> Result<Endpoint> {
    access::validate_base(&kind, url_base)?;
    let (base, media_source) = route(state, kind, container, port).await?;
    let observed = docker(state, &format!("containers/{container}")).await?;
    let container_name = observed["name"]
        .as_str()
        .unwrap_or_default()
        .trim_start_matches('/')
        .to_owned();
    let evidence = connection_evidence(&observed, &base);
    let version = if observed["running"] == false {
        if !allow_unverified {
            return Err(failures::stopped(&container_name));
        }
        "Unverified".to_owned()
    } else {
        Connection::validation(state, base, url_base.to_owned(), credentials.clone(), kind)
            .verify()
            .await?
    };
    Ok(Endpoint {
        container_name,
        media_source,
        version,
        engine: observed["engine"].as_str().unwrap_or_default().to_owned(),
        evidence,
        running: observed["running"] == true,
    })
}

/// Docker routing and mount evidence for a connection; never environment, commands or secrets.
pub(in crate::managers) fn connection_evidence(observed: &Value, route: &str) -> Value {
    json!({"engine":observed["engine"],"container":{"id":observed["id"],"name":observed["name"],"image":observed["image"],"image_id":observed["image_id"]},
        "route":route,"networks":observed["networks"],"mounts":observed["mounts"],"ports":observed["ports"],"network_mode":observed["network_mode"],
        "restart_policy":observed["restart_policy"],"compose":{"project":observed["compose_project"],"service":observed["compose_service"]},"observed_at":now()})
}

/// The address a container answers at on a Docker network it shares with Thelxinoe, and the
/// media storage it shares.
pub(in crate::managers) async fn route(
    state: &AppState,
    kind: Kind,
    container: &str,
    port: u16,
) -> Result<(String, String)> {
    let named_host = thelxinoe_core::service_gateway_auth(&kind);
    if !(12..=64).contains(&container.len())
        || !container.bytes().all(|b| b.is_ascii_hexdigit())
        || port == 0
    {
        return Err(ApiError::bad(
            "Select a local Docker container and its internal API port",
        ));
    }
    let own = std::env::var("HOSTNAME").unwrap_or_default();
    #[cfg(test)]
    let own = if state
        .managers
        .docker
        .lock()
        .unwrap()
        .contains_key("containers/self")
    {
        "self".into()
    } else {
        own
    };
    // Docker names a container's hostname after its ID unless Compose overrides it.
    #[cfg(not(test))]
    if !(12..=64).contains(&own.len()) || !own.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(ApiError::conflict(
            "Thelxinoe can't identify its own container because the server's hostname was customized; remove the hostname setting from the server container",
        ));
    }
    let server = docker(state, &format!("containers/{own}")).await?;
    let manager = docker(state, &format!("containers/{container}")).await?;
    if manager["id"].as_str().is_none_or(|id| id != container) {
        return Err(unavailable());
    }
    let name = manager["name"]
        .as_str()
        .map_or(container, |name| name.trim_start_matches('/'));
    let networks = server["networks"].as_array().ok_or_else(unavailable)?;
    let shared = manager["networks"]
        .as_array()
        .ok_or_else(unavailable)?
        .iter()
        .filter(|n| {
            networks
                .iter()
                .any(|s| s["id"].as_str().is_some_and(|id| !id.is_empty()) && s["id"] == n["id"])
        })
        .collect::<Vec<_>>();
    if shared.is_empty() {
        return Err(failures::isolated(state, &server, &manager, name).await);
    }
    if (named_host || manager["running"] == false) && shared.iter().all(|n| n["name"] == "bridge") {
        return Err(failures::default_bridge(&server, name));
    }
    let address = shared.iter().find_map(|n| {
        n["address"]
            .as_str()
            .and_then(|a| a.parse::<std::net::Ipv4Addr>().ok())
            .filter(|ip| ip.is_private() || ip.is_loopback())
            .map(|ip| ip.to_string())
    });
    let route = if named_host || manager["running"] == false {
        format!("http://{}:{port}", docker_host(&manager)?)
    } else if let Some(address) = address {
        format!("http://{address}:{port}")
    } else {
        let address = shared.iter().find_map(|n| {
            n["ipv6"]
                .as_str()
                .and_then(|a| a.parse::<std::net::Ipv6Addr>().ok())
                .filter(|a| a.is_unique_local() || a.is_loopback())
        });
        format!("http://[{}]:{port}", address.ok_or_else(unavailable)?)
    };
    Ok((
        route,
        if kind.needs_media() {
            shared_media_source(&server, &manager, &state.config.media.to_string_lossy())?
        } else {
            String::new()
        },
    ))
}
/// The name other containers on a shared network reach it by.
pub(in crate::managers) fn docker_host(observed: &Value) -> Result<&str> {
    let name = observed["name"]
        .as_str()
        .ok_or_else(unavailable)?
        .trim_start_matches('/');
    if name.is_empty()
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    {
        return Err(unavailable());
    }
    Ok(name)
}

//! Radarr, Sonarr and Lidarr. Prowlarr shares their identity check.
use super::*;

/// The application's own status, once it answered as the expected one.
pub(super) async fn status(c: &Connection<'_>) -> Result<Value> {
    let status = c.get("system/status").await?;
    if !status["appName"]
        .as_str()
        .is_some_and(|name| name.eq_ignore_ascii_case(&c.kind))
    {
        return Err(failures::identity(c.kind, &status["appName"]));
    }
    Ok(status)
}
pub(super) async fn verify(c: &Connection<'_>) -> Result<Value> {
    let status = status(c).await?;
    c.serves(status["urlBase"].as_str().unwrap_or(""))?;
    Ok(status["version"].clone())
}
/// Refuse while a manager runs commands, or has downloads that would import into `selected`:
/// the movies or series about to change, or everything it holds when `None`. A manager that
/// ignores the filter counts its whole queue, which only refuses more.
pub(super) async fn ensure_idle(c: &Connection<'_>, selected: Option<&[i64]>) -> Result<()> {
    let commands = c.get("command").await?;
    if commands
        .as_array()
        .ok_or_else(unavailable)?
        .iter()
        .any(|v| matches!(v["status"].as_str(), Some("queued" | "started")))
    {
        return Err(ApiError::conflict(
            "Manager is busy; retry after its active commands finish",
        ));
    }
    let filter = match (c.kind, selected) {
        (Kind::Radarr, Some(ids)) => Some(("movieIds", ids)),
        (Kind::Sonarr, Some(ids)) => Some(("seriesIds", ids)),
        _ => None,
    };
    let mut query = vec![(
        "pageSize",
        if selected.is_some() { "1" } else { "1000" }.to_owned(),
    )];
    if let Some((name, ids)) = filter {
        query.extend(ids.iter().map(|id| (name, id.to_string())));
    }
    let queue = c.call(reqwest::Method::GET, "queue", &query, None).await?;
    let busy = match (queue["totalRecords"].as_u64(), queue["records"].as_array()) {
        (Some(0), _) => false,
        // A download the manager can't import waits for someone and outlasts a restart
        // unchanged, so it must not hold a restart or an update back forever.
        (Some(total), Some(records)) if selected.is_none() && records.len() as u64 == total => {
            records.iter().any(|record| {
                !matches!(
                    record["trackedDownloadState"].as_str(),
                    Some("importBlocked" | "importFailed")
                )
            })
        }
        _ => true,
    };
    if busy {
        return Err(ApiError::conflict(if filter.is_some() {
            "Manager has a download queued for this title"
        } else {
            "Manager download queue is not empty"
        }));
    }
    Ok(())
}

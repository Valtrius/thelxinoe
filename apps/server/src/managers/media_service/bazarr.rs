use super::*;

pub(super) async fn version(c: &Connection<'_>) -> Result<Value> {
    Ok(c.get("system/status").await?["data"]["bazarr_version"].clone())
}
pub(super) async fn verify(c: &Connection<'_>) -> Result<Value> {
    let version = version(c).await?;
    if !version.as_str().is_some_and(|v| !v.is_empty()) {
        return Err(failures::identity(c.kind, &Value::Null));
    }
    let settings = c.get("system/settings").await?;
    c.serves(
        settings["general"]["base_url"]
            .as_str()
            .unwrap_or_default()
            .trim_end_matches('/'),
    )?;
    Ok(version)
}
pub(super) async fn idle(c: &Connection<'_>) -> Result<bool> {
    Ok(c.get("system/tasks").await?["data"]
        .as_array()
        .is_some_and(|tasks| tasks.iter().all(|v| v["job_running"] == false)))
}
pub(super) async fn snapshot(c: &Connection<'_>) -> Result<Value> {
    let health = c.get("system/health").await?;
    let health = health["data"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|r| c.redacted(&r["issue"]))
        .collect::<Vec<_>>();
    Ok(json!({"health":health}))
}

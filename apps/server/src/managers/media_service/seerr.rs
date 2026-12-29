use super::*;

pub(super) async fn version(c: &Connection<'_>) -> Result<Value> {
    Ok(c.get("status").await?["version"].clone())
}
pub(super) async fn verify(c: &Connection<'_>) -> Result<Value> {
    let version = version(c).await?;
    // Its status is public, and a Seerr still being set up has no administrator
    // its API key could act as, so only an initialized one can prove the key.
    if initialized(c).await? == true {
        c.get("settings/main").await?;
    }
    Ok(version)
}
async fn initialized(c: &Connection<'_>) -> Result<Value> {
    Ok(c.get("settings/public").await?["initialized"].clone())
}
pub(super) async fn idle(c: &Connection<'_>) -> Result<bool> {
    Ok(c.get("settings/jobs")
        .await?
        .as_array()
        .is_some_and(|jobs| jobs.iter().all(|job| job["running"] == false)))
}
pub(super) async fn snapshot(c: &Connection<'_>) -> Result<Value> {
    Ok(json!({"initialized":initialized(c).await?,"health":[]}))
}

use super::*;

pub(super) async fn idle(c: &Connection<'_>) -> Result<bool> {
    Ok(c.get("command").await?.as_array().is_some_and(|commands| {
        commands.iter().all(|v| {
            matches!(
                v["status"].as_str(),
                Some("completed" | "failed" | "aborted" | "cancelled")
            )
        })
    }))
}
pub(super) async fn snapshot(c: &Connection<'_>) -> Result<Value> {
    let health = c.get("health").await?;
    let indexers = c.get("indexer").await?;
    let status = c.get("indexerstatus").await?;
    let health = health
        .as_array()
        .into_iter()
        .flatten()
        .map(|r| json!({"source":r["source"],"type":r["type"],"message":c.redacted(&r["message"])}))
        .collect::<Vec<_>>();
    let indexers = indexers
        .as_array()
        .ok_or_else(unavailable)?
        .iter()
        .map(|r| {
            let status = status
                .as_array()
                .into_iter()
                .flatten()
                .find(|v| v["indexerId"] == r["id"]);
            json!({"id":r["id"],"name":r["name"],"enabled":r["enable"],"protocol":r["protocol"],
                "disabled_until":status.map(|s| &s["disabledTill"])})
        })
        .collect::<Vec<_>>();
    Ok(json!({"health":health,"indexers":indexers}))
}
pub(super) async fn act(c: &Connection<'_>, input: &Action) -> Result<()> {
    if input.item_id <= 0 || !matches!(input.action.as_str(), "test" | "enable" | "disable") {
        return Err(ApiError::bad("Choose an indexer action"));
    }
    let path = format!("indexer/{}", input.item_id);
    let mut indexer = c.get(&path).await?;
    if input.action == "test" {
        c.call(reqwest::Method::POST, "indexer/test", &[], Some(indexer))
            .await?;
    } else {
        indexer["enable"] = json!(input.action == "enable");
        c.call(reqwest::Method::PUT, &path, &[], Some(indexer))
            .await?;
    }
    Ok(())
}

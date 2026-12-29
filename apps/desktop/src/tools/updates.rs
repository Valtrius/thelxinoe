use super::*;

impl ToolManager {
    pub async fn refresh_catalog(&self) -> AppResult<()> {
        let _refresh = self.refresh.lock().await;
        let state = self.state();
        let now = chrono::Utc::now();
        if let Some(until) = state
            .upstream_retry_at
            .as_deref()
            .and_then(upstream::timestamp)
            && until > now
        {
            return Err(AppError::validation(format!(
                "GitHub update checks are paused until {until}."
            )));
        }
        if state.catalog_error.is_none()
            && state
                .last_checked
                .as_deref()
                .and_then(upstream::timestamp)
                .is_some_and(|last| now.signed_duration_since(last).num_minutes() < 15)
        {
            return Ok(());
        }
        let checked = now.to_rfc3339();
        let mut github = upstream::Github {
            client: &self.client,
            retry_at: None,
        };
        let mut errors = Vec::new();
        for tool in ToolId::ALL {
            if self.closing.load(Ordering::SeqCst) {
                break;
            }
            let previous: Vec<_> = state
                .catalog
                .as_ref()
                .map(|c| {
                    c.packages
                        .iter()
                        .filter(|p| p.tool == tool)
                        .cloned()
                        .collect()
                })
                .unwrap_or_default();
            match github
                .discover(
                    tool,
                    &previous,
                    state.upstream_etags.get(&tool).map(String::as_str),
                )
                .await
            {
                Ok(discovered) => self.edit(|state| {
                    upstream::merge(state, tool, discovered, &checked);
                    Ok(())
                })?,
                Err(error) => errors.push(format!("{}: {}", tool.key(), error.message)),
            }
        }
        let error = (!errors.is_empty()).then(|| errors.join("\n"));
        self.edit(|state| {
            state.last_checked = Some(checked);
            state.catalog_error = error.clone();
            state.upstream_retry_at = github.retry_at;
            Ok(())
        })?;
        error.map_or(Ok(()), |e| Err(AppError::validation(e)))
    }

    pub(super) fn latest(&self, tool: ToolId) -> Option<String> {
        self.state()
            .catalog?
            .packages
            .into_iter()
            .find(|p| p.tool == tool && p.recommended)
            .map(|p| p.id)
    }

    /// Installs the current version of a tool and turns it on.
    pub async fn install_latest(&self, tool: ToolId) -> AppResult<()> {
        if self.latest(tool).is_none()
            && let Err(error) = self.refresh_catalog().await
            && self.latest(tool).is_none()
        {
            return Err(error);
        }
        let _operation = self.operations.lock().await;
        let id = self
            .latest(tool)
            .ok_or_else(|| AppError::validation("No version is available to install."))?;
        self.install_locked(&id).await?;
        if tool.plugin() {
            self.edit(|state| {
                if let Some(preference) = state.tools.get_mut(&tool) {
                    preference.enabled = true;
                }
                Ok(())
            })?;
        }
        Ok(())
    }

    pub async fn auto_update(&self) {
        let state = self.state();
        let retry_hours = if state.catalog_error.is_some() { 1 } else { 24 };
        let last = state.last_checked.as_deref().and_then(upstream::timestamp);
        if last
            .is_some_and(|d| chrono::Utc::now().signed_duration_since(d).num_hours() < retry_hours)
        {
            return;
        }
        // A failed provider keeps its cache; other freshly checked tools can update.
        let started = chrono::Utc::now();
        let _ = self.refresh_catalog().await;
        let state = self.state();
        if state
            .last_checked
            .as_deref()
            .and_then(upstream::timestamp)
            .is_none_or(|checked| checked < started)
        {
            return;
        }
        for id in ToolId::ALL {
            if let Err(e) = self
                .auto_update_tool(id, state.last_checked.as_deref())
                .await
            {
                tracing::warn!(tool=id.key(),code=%e.code,"automatic tool update failed");
            }
        }
    }

    /// Plugins follow the managed MPV that loads them.
    fn updates_itself(state: &Registry, id: ToolId) -> bool {
        let tool = Self::preference(state, id);
        let mpv = Self::preference(state, ToolId::Mpv);
        tool.source == ToolSource::Managed
            && (!id.plugin() || tool.enabled)
            && mpv.source == ToolSource::Managed
            && mpv.update_policy == UpdatePolicy::Automatic
    }

    pub(super) async fn auto_update_tool(
        &self,
        id: ToolId,
        checked: Option<&str>,
    ) -> AppResult<()> {
        let _operation = self.operations.lock().await;
        // A queued preference change or rollback must take effect before selecting a package.
        let state = self.state();
        let p = Self::preference(&state, id);
        if checked.is_none()
            || state.last_checked.as_deref() != checked
            || state.upstream_checked.get(&id).map(String::as_str) != checked
            || !Self::updates_itself(&state, id)
        {
            return Ok(());
        }
        if let Some(package) = state.catalog.as_ref().and_then(|c| {
            c.packages
                .iter()
                .find(|v| v.tool == id && upstream::update_available(v, &p, &state.installed))
        }) {
            self.install_locked(&package.id).await?;
        }
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::test_support::fake_install;
    #[test]
    fn plugins_follow_the_automatic_updates_of_a_managed_mpv() {
        let managed = |policy, enabled| ToolPreference {
            source: ToolSource::Managed,
            update_policy: policy,
            enabled,
            ..Default::default()
        };
        let updates = |mpv: ToolPreference, plugin: ToolPreference| {
            let state = Registry {
                tools: BTreeMap::from([(ToolId::Mpv, mpv), (ToolId::Thumbfast, plugin)]),
                ..Default::default()
            };
            ToolManager::updates_itself(&state, ToolId::Thumbfast)
        };
        use UpdatePolicy::{Automatic, Manual};
        assert!(updates(managed(Automatic, false), managed(Manual, true)));
        assert!(!updates(managed(Manual, false), managed(Automatic, true)));
        assert!(!updates(managed(Automatic, false), managed(Manual, false)));
        assert!(!updates(ToolPreference::default(), managed(Manual, true)));
    }

    #[tokio::test]
    async fn automatic_updates_recheck_queued_preference_changes() {
        use std::{future::Future, task::Poll};

        for change in ["source", "policy", "rollback", "active"] {
            let directory = tempfile::tempdir().unwrap();
            let completed = Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let events = Arc::clone(&completed);
            let manager = ToolManager::new(
                directory.path().to_path_buf(),
                Some(Box::new(move |operation| {
                    if operation.phase == "complete" {
                        events.fetch_add(1, Ordering::SeqCst);
                    }
                })),
            )
            .unwrap();
            let checked = "2026-09-12T07:00:00Z";
            for version in ["old", "new"] {
                fake_install(&manager, ToolId::Mpv, version);
            }
            manager.activate(ToolId::Mpv, "old").await.unwrap();
            if change == "rollback" {
                manager.activate(ToolId::Mpv, "new").await.unwrap();
            }
            manager
                .edit(|state| {
                    state.catalog = Some(Catalog {
                        packages: vec![
                            state
                                .installed
                                .iter()
                                .find(|i| i.package.id == "new")
                                .unwrap()
                                .package
                                .clone(),
                        ],
                    });
                    state.last_checked = Some(checked.into());
                    state.upstream_checked.insert(ToolId::Mpv, checked.into());
                    Ok(())
                })
                .unwrap();
            let guard = manager.operations.lock().await;
            let preference_change = async {
                if change == "rollback" {
                    return manager.rollback(ToolId::Mpv).await;
                }
                if change == "active" {
                    return manager.activate(ToolId::Mpv, "new").await;
                }
                let mut p = manager.state().tools[&ToolId::Mpv].clone();
                match change {
                    "source" => p.source = ToolSource::System,
                    "policy" => p.update_policy = UpdatePolicy::Manual,
                    _ => unreachable!(),
                }
                manager.set_preference(ToolId::Mpv, p).await
            };
            // Preferences and local selections do not wait behind a package download.
            tokio::time::timeout(Duration::from_secs(10), preference_change)
                .await
                .unwrap()
                .unwrap();
            let mut automatic = Box::pin(manager.auto_update_tool(ToolId::Mpv, Some(checked)));
            assert!(
                std::future::poll_fn(|cx| Poll::Ready(automatic.as_mut().poll(cx).is_pending()))
                    .await
            );
            drop(guard);
            automatic.await.unwrap();
            assert_eq!(
                manager.state().tools[&ToolId::Mpv].active.as_deref(),
                Some(if change == "active" { "new" } else { "old" }),
                "{change}"
            );
            assert_eq!(completed.load(Ordering::SeqCst), 0, "{change}");
        }
    }

    #[tokio::test]
    async fn automatic_update_installs_a_current_eligible_candidate_only() {
        let directory = tempfile::tempdir().unwrap();
        let manager = ToolManager::new(directory.path().to_path_buf(), None).unwrap();
        let checked = "2026-09-12T07:00:00Z";
        for version in ["old", "new"] {
            fake_install(&manager, ToolId::Mpv, version);
        }
        manager.activate(ToolId::Mpv, "old").await.unwrap();
        manager
            .edit(|state| {
                state.catalog = Some(Catalog {
                    packages: vec![
                        state
                            .installed
                            .iter()
                            .find(|i| i.package.id == "new")
                            .unwrap()
                            .package
                            .clone(),
                    ],
                });
                state.last_checked = Some(checked.into());
                state.upstream_checked.insert(ToolId::Mpv, checked.into());
                Ok(())
            })
            .unwrap();
        manager
            .auto_update_tool(ToolId::Mpv, Some("outdated check"))
            .await
            .unwrap();
        assert_eq!(
            manager.state().tools[&ToolId::Mpv].active.as_deref(),
            Some("old")
        );
        manager
            .auto_update_tool(ToolId::Mpv, Some(checked))
            .await
            .unwrap();
        let state = manager.state();
        assert_eq!(state.tools[&ToolId::Mpv].active.as_deref(), Some("new"));
        assert_eq!(state.tools[&ToolId::Mpv].previous.as_deref(), Some("old"));
    }

    #[tokio::test]
    async fn rate_limit_cooldown_survives_restart_without_touching_cached_packages() {
        let directory = tempfile::tempdir().unwrap();
        let manager = ToolManager::new(directory.path().to_path_buf(), None).unwrap();
        manager
            .edit(|s| {
                upstream::merge(
                    s,
                    ToolId::Mpv,
                    upstream::Discovery {
                        packages: vec![providers::test_package(ToolId::Mpv)],
                        etag: None,
                    },
                    &crate::utils::utc_now(),
                );
                s.upstream_retry_at =
                    Some((chrono::Utc::now() + chrono::Duration::hours(1)).to_rfc3339());
                Ok(())
            })
            .unwrap();
        let cached = serde_json::to_value(manager.state().catalog).unwrap();
        drop(manager);
        let manager = ToolManager::new(directory.path().to_path_buf(), None).unwrap();
        assert!(
            manager
                .refresh_catalog()
                .await
                .unwrap_err()
                .message
                .contains("paused")
        );
        assert_eq!(
            serde_json::to_value(manager.state().catalog).unwrap(),
            cached
        );
        assert_eq!(manager.state().upstream_checked.len(), 1);
    }
}

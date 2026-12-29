use super::*;
use crate::tools::{
    discovery::executable_candidates,
    models::{SetupConfiguration, ToolPreference},
};
use std::collections::BTreeMap;

/// The configuration and plugin choices an import replaced.
pub(in crate::tools) struct ImportUndo {
    configuration: Option<PathBuf>,
    plugins: BTreeMap<ToolId, ToolPreference>,
}

pub(in crate::tools) fn holds_configuration(directory: &Path) -> bool {
    ["mpv.conf", "input.conf", "scripts", "script-opts"]
        .iter()
        .any(|name| directory.join(name).exists())
}

fn plugins() -> impl Iterator<Item = ToolId> {
    ToolId::ALL.into_iter().filter(|id| id.plugin())
}

impl ToolManager {
    /// The folder MPV reads by itself, in the order it looks for one.
    pub(in crate::tools) fn own_configuration(&self, state: &Registry) -> Option<PathBuf> {
        let variable = |name| std::env::var_os(name).map(PathBuf::from);
        let mut directories = vec![variable("MPV_HOME")];
        if cfg!(windows) {
            let custom = Self::preference(state, ToolId::Mpv)
                .custom_path
                .filter(|path| Path::new(path).is_file());
            directories.extend(
                executable_candidates("mpv", custom.as_deref())
                    .into_iter()
                    .map(|(path, _)| Some(path.parent()?.join("portable_config"))),
            );
            directories.push(variable("APPDATA").map(|path| path.join("mpv")));
        } else {
            let home = variable("HOME");
            let in_home = |path| home.as_ref().map(|home| home.join(path));
            directories.extend([
                variable("XDG_CONFIG_HOME")
                    .or_else(|| in_home(".config"))
                    .map(|path| path.join("mpv")),
                in_home(".mpv"),
                in_home(".var/app/io.mpv.Mpv/config/mpv"),
            ]);
        }
        directories
            .into_iter()
            .flatten()
            .find(|directory| holds_configuration(directory))
    }

    /// Installs MPV, starting from the chosen configuration.
    pub async fn setup(
        &self,
        configuration: SetupConfiguration,
        directory: Option<&str>,
    ) -> AppResult<()> {
        match configuration {
            SetupConfiguration::Keep => {}
            SetupConfiguration::New => {
                let _guard = self.configuration.lock().await;
                self.replace_config(None)?;
            }
            SetupConfiguration::Import => {
                self.import_config(directory.ok_or_else(|| {
                    AppError::validation("Choose the configuration folder to import.")
                })?)
                .await?;
            }
        }
        if let Err(error) = self.install_latest(ToolId::Mpv).await {
            if configuration != SetupConfiguration::Keep {
                self.undo_import().await?;
            }
            return Err(error);
        }
        self.forget_undo();
        if configuration == SetupConfiguration::New {
            for plugin in [ToolId::Uosc, ToolId::Thumbfast] {
                if let Err(error) = self.install_latest(plugin).await {
                    tracing::warn!(tool = plugin.key(), message = %error.message, "plugin was not installed with MPV");
                }
            }
        }
        Ok(())
    }

    /// Replaces the managed configuration with a copy of a folder, and its plugins with
    /// the ones in that folder.
    pub async fn import_config(&self, source: &str) -> AppResult<()> {
        let _guard = self.configuration.lock().await;
        let source = Path::new(source).canonicalize()?;
        let root = self.root.canonicalize()?;
        if source.starts_with(&root) || root.starts_with(&source) {
            return Err(AppError::validation(
                "Choose a configuration directory outside managed tool storage.",
            ));
        }
        if !holds_configuration(&source) {
            return Err(AppError::validation(
                "This folder does not hold an MPV configuration.",
            ));
        }
        let staging = self
            .root
            .join("staging")
            .join(uuid::Uuid::new_v4().to_string());
        fs::create_dir(&staging)?;
        let result =
            copy_tree(&source, &staging).and_then(|()| self.replace_config(Some(&staging)));
        if staging.exists() {
            let _ = self.remove_owned(&staging);
        }
        result
    }

    fn replace_config(&self, staging: Option<&Path>) -> AppResult<()> {
        let _selection = self.selection.lock().unwrap_or_else(|e| e.into_inner());
        let config = self.config_root();
        let backup = config.with_file_name(format!("mpv-backup-{}", uuid::Uuid::new_v4()));
        let replaced = config.exists();
        if replaced {
            fs::rename(&config, &backup)?;
        }
        let placed = match staging {
            Some(staging) => fs::create_dir_all(self.root.join("config"))
                .and_then(|()| fs::rename(staging, &config)),
            None => fs::create_dir_all(&config),
        };
        if let Err(error) = placed {
            if replaced {
                let _ = fs::rename(&backup, &config);
            }
            return Err(error.into());
        }
        let previous = self.edit(|state| {
            let mut previous = BTreeMap::new();
            for id in plugins() {
                let mut preference = Self::preference(state, id);
                previous.insert(id, preference.clone());
                preference.enabled = !self.imported_plugin_paths(id).is_empty();
                if preference.enabled {
                    preference.source = ToolSource::Custom;
                }
                state.tools.insert(id, preference);
            }
            Ok(previous)
        })?;
        *self.import_undo.lock().unwrap_or_else(|e| e.into_inner()) = Some(ImportUndo {
            configuration: replaced.then_some(backup),
            plugins: previous,
        });
        Ok(())
    }

    pub async fn undo_import(&self) -> AppResult<()> {
        let _guard = self.configuration.lock().await;
        let _selection = self.selection.lock().unwrap_or_else(|e| e.into_inner());
        let Some(undo) = self
            .import_undo
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
        else {
            return Ok(());
        };
        let config = self.config_root();
        if config.exists() {
            self.remove_owned(&config)?;
        }
        if let Some(backup) = undo.configuration {
            fs::rename(backup, config)?;
        }
        self.edit(|state| {
            for (id, previous) in undo.plugins {
                let preference = state.tools.entry(id).or_default();
                preference.source = previous.source;
                preference.enabled = previous.enabled;
            }
            Ok(())
        })
    }

    /// An import can be undone until the configuration it brought changes.
    pub(super) fn forget_undo(&self) {
        *self.import_undo.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }

    /// Earlier builds let any MPV use any configuration. Keep the one a managed MPV used,
    /// and give the user's own MPV back its own.
    pub(in crate::tools) async fn align_configuration(&self) -> AppResult<()> {
        let state = self.state();
        let expected = MpvConfigSource::of(Self::preference(&state, ToolId::Mpv).source);
        if state.mpv.source == expected {
            return Ok(());
        }
        if expected == MpvConfigSource::Managed {
            let directory = match state.mpv.source {
                MpvConfigSource::Directory => state.mpv.directory.map(PathBuf::from),
                _ => self.own_configuration(&state),
            };
            if let Some(directory) = directory {
                self.import_config(&directory.to_string_lossy()).await?;
                self.forget_undo();
            }
        }
        self.edit(|state| {
            state.mpv.source = expected;
            state.mpv.directory = None;
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::test_support::fake_install;

    fn write(directory: &Path, name: &str, text: &str) {
        let path = directory.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    #[tokio::test]
    async fn an_import_selects_its_plugins_and_can_be_undone_until_the_next_change() {
        let directory = tempfile::tempdir().unwrap();
        let manager = ToolManager::new(directory.path().to_path_buf(), None).unwrap();
        fake_install(&manager, ToolId::Uosc, "uosc");
        manager.activate(ToolId::Uosc, "uosc").await.unwrap();
        write(&manager.config_root(), "mpv.conf", "volume=10\n");
        let source = tempfile::tempdir().unwrap();
        assert!(
            manager
                .import_config(source.path().to_str().unwrap())
                .await
                .is_err()
        );
        write(source.path(), "mpv.conf", "volume=20\n");
        write(source.path(), "scripts/thumbfast.lua", "-- mine\n");
        let selected = |id| {
            let state = manager.state();
            let preference = ToolManager::preference(&state, id);
            (preference.enabled, preference.source)
        };
        let import = || manager.import_config(source.path().to_str().unwrap());

        import().await.unwrap();
        assert_eq!(
            manager.config_document("mpv.conf").unwrap().text,
            "volume=20\n"
        );
        assert!(!selected(ToolId::Uosc).0);
        assert_eq!(selected(ToolId::Thumbfast), (true, ToolSource::Custom));
        assert!(manager.snapshot().unwrap().can_undo_import);

        manager.undo_import().await.unwrap();
        assert_eq!(
            manager.config_document("mpv.conf").unwrap().text,
            "volume=10\n"
        );
        assert_eq!(selected(ToolId::Uosc), (true, ToolSource::Managed));
        assert!(!manager.snapshot().unwrap().can_undo_import);

        import().await.unwrap();
        let input = manager.config_document("input.conf").unwrap();
        manager
            .save_config_document("input.conf", "q quit\n", &input.revision)
            .await
            .unwrap();
        manager.undo_import().await.unwrap();
        assert_eq!(
            manager.config_document("mpv.conf").unwrap().text,
            "volume=20\n"
        );
    }

    #[tokio::test]
    async fn earlier_mixed_choices_settle_on_the_selected_mpv() {
        let source = tempfile::tempdir().unwrap();
        write(source.path(), "mpv.conf", "volume=20\n");
        for managed in [true, false] {
            let directory = tempfile::tempdir().unwrap();
            let manager = ToolManager::new(directory.path().to_path_buf(), None).unwrap();
            write(&manager.config_root(), "mpv.conf", "volume=10\n");
            fake_install(&manager, ToolId::Mpv, "mpv");
            if managed {
                manager.activate(ToolId::Mpv, "mpv").await.unwrap();
            }
            manager
                .edit(|state| {
                    state.mpv.source = MpvConfigSource::Directory;
                    state.mpv.directory = Some(source.path().display().to_string());
                    Ok(())
                })
                .unwrap();
            manager.align_configuration().await.unwrap();
            let state = manager.state();
            assert_eq!(
                state.mpv.source,
                if managed {
                    MpvConfigSource::Managed
                } else {
                    MpvConfigSource::Native
                }
            );
            assert_eq!(
                manager.config_document("mpv.conf").unwrap().text,
                if managed {
                    "volume=20\n"
                } else {
                    "volume=10\n"
                }
            );
        }
    }
}

use super::*;
use crate::tools::models::MpvScript;

/// MPV ignores scripts and script folders with this extension.
const DISABLED: &str = ".disable";

fn script_name(name: &str) -> AppResult<&str> {
    if archive::safe_relative(name)?.components().count() != 1 {
        return Err(AppError::validation(
            "Choose a script of this configuration.",
        ));
    }
    Ok(name)
}

fn plugin_script(name: &str) -> bool {
    ToolId::ALL.into_iter().filter(|id| id.plugin()).any(|id| {
        ToolManager::plugin_script_names(id)
            .iter()
            .any(|n| n == name)
    })
}

impl ToolManager {
    fn scripts_root(&self) -> PathBuf {
        self.config_root().join("scripts")
    }

    /// The scripts of the managed configuration that no known plugin owns.
    pub(in crate::tools) fn scripts(&self) -> AppResult<Vec<MpvScript>> {
        let root = self.scripts_root();
        let mut scripts = Vec::new();
        if !root.is_dir() {
            return Ok(scripts);
        }
        for entry in fs::read_dir(root)? {
            let path = entry?.path();
            let Some(file) = path.file_name().and_then(|name| name.to_str()) else {
                continue;
            };
            let name = file.strip_suffix(DISABLED).unwrap_or(file);
            let loadable = path.is_dir()
                || Path::new(name)
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| ["lua", "js", "so", "dll", "run"].contains(&e));
            if loadable && !name.starts_with('.') && !plugin_script(name) {
                scripts.push(MpvScript {
                    name: name.into(),
                    enabled: name == file,
                });
            }
        }
        scripts.sort_by(|a, b| a.name.cmp(&b.name).then(b.enabled.cmp(&a.enabled)));
        scripts.dedup_by(|a, b| a.name == b.name);
        Ok(scripts)
    }

    pub async fn enable_script(&self, name: &str, enabled: bool) -> AppResult<()> {
        let _guard = self.configuration.lock().await;
        let on = self.scripts_root().join(script_name(name)?);
        let off = self.scripts_root().join(format!("{name}{DISABLED}"));
        let (from, to) = if enabled { (off, on) } else { (on, off) };
        if to.exists() {
            return Err(AppError::validation(format!(
                "Both {name} and {name}{DISABLED} exist. Remove one from the scripts folder."
            )));
        }
        fs::rename(from, to)?;
        self.forget_undo();
        Ok(())
    }

    pub async fn delete_script(&self, name: &str) -> AppResult<()> {
        let _guard = self.configuration.lock().await;
        for name in [script_name(name)?.into(), format!("{name}{DISABLED}")] {
            self.delete_script_file(&self.scripts_root().join(name))?;
        }
        self.forget_undo();
        Ok(())
    }

    /// Deletes the user's copy of a known plugin and returns to the managed one, if any.
    pub async fn delete_plugin_copy(&self, id: ToolId) -> AppResult<()> {
        let _guard = self.configuration.lock().await;
        for path in self.imported_plugin_paths(id) {
            self.delete_script_file(Path::new(&path))?;
        }
        self.forget_undo();
        self.edit(|state| {
            let mut preference = Self::preference(state, id);
            if preference.active.is_some() {
                preference.source = ToolSource::Managed;
            } else {
                preference.enabled = false;
            }
            state.tools.insert(id, preference);
            Ok(())
        })
    }

    fn delete_script_file(&self, path: &Path) -> AppResult<()> {
        match fs::symlink_metadata(path) {
            Ok(metadata) if metadata.is_dir() => self.remove_owned(path),
            Ok(_) => Ok(fs::remove_file(path)?),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error.into()),
        }
    }

    pub async fn add_script(&self, source: &str) -> AppResult<()> {
        let _guard = self.configuration.lock().await;
        let source = Path::new(source);
        let name = source
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| AppError::validation("Select a Lua or JavaScript script."))?;
        if !matches!(
            source.extension().and_then(|e| e.to_str()),
            Some("lua" | "js")
        ) {
            return Err(AppError::validation(
                "Select a .lua or .js file. Put scripts with several files in the scripts folder.",
            ));
        }
        archive::safe_relative(name)?;
        if fs::symlink_metadata(source)?.file_type().is_symlink()
            || fs::metadata(source)?.len() > 16 * 1024 * 1024
        {
            return Err(AppError::validation(
                "The selected script is too large or is a link.",
            ));
        }
        let target = self.scripts_root().join(name);
        if target.exists() || target.with_file_name(format!("{name}{DISABLED}")).exists() {
            return Err(AppError::validation(format!(
                "This configuration already has {name}."
            )));
        }
        fs::create_dir_all(self.scripts_root())?;
        fs::copy(source, target)?;
        self.forget_undo();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn scripts_are_listed_switched_and_deleted_in_their_folder() {
        let directory = tempfile::tempdir().unwrap();
        let manager = ToolManager::new(directory.path().to_path_buf(), None).unwrap();
        let root = manager.scripts_root();
        fs::create_dir_all(root.join("folder.disable")).unwrap();
        for name in ["a.lua", "thumbfast.lua", "a.lua.bak", ".hidden.lua"] {
            fs::write(root.join(name), "-- script\n").unwrap();
        }
        let listed = || {
            manager
                .scripts()
                .unwrap()
                .into_iter()
                .map(|script| (script.name, script.enabled))
                .collect::<Vec<_>>()
        };
        assert_eq!(listed(), [("a.lua".into(), true), ("folder".into(), false)]);
        manager.enable_script("a.lua", false).await.unwrap();
        manager.enable_script("folder", true).await.unwrap();
        assert!(root.join("a.lua.disable").is_file());
        assert_eq!(listed(), [("a.lua".into(), false), ("folder".into(), true)]);

        let source = tempfile::tempdir().unwrap();
        let script = source.path().join("a.lua");
        fs::write(&script, "-- other\n").unwrap();
        assert!(manager.add_script(script.to_str().unwrap()).await.is_err());
        manager.delete_script("a.lua").await.unwrap();
        manager.delete_script("folder").await.unwrap();
        assert!(listed().is_empty());
        manager.add_script(script.to_str().unwrap()).await.unwrap();
        assert_eq!(listed(), [("a.lua".into(), true)]);

        for name in ["../mpv.conf", "folder/main.lua", ".."] {
            assert!(manager.delete_script(name).await.is_err(), "{name}");
        }
        manager.delete_plugin_copy(ToolId::Thumbfast).await.unwrap();
        assert!(!root.join("thumbfast.lua").exists());
        assert!(!manager.state().tools[&ToolId::Thumbfast].enabled);
    }
}

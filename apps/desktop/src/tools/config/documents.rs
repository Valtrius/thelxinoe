use super::*;

impl ToolManager {
    pub fn config_document(&self, name: &str) -> AppResult<ConfigDocument> {
        let path = self.config_root().join(document_path(name)?);
        let text = read_text(&path)?;
        Ok(ConfigDocument {
            name: name.into(),
            revision: revision(&text),
            text,
        })
    }

    pub fn config_files(&self) -> AppResult<Vec<String>> {
        let mut files = vec!["mpv.conf".into(), "input.conf".into()];
        let dir = self.config_root().join("script-opts");
        if dir.exists() {
            for entry in fs::read_dir(dir)? {
                let entry = entry?;
                let name = format!("script-opts/{}", entry.file_name().to_string_lossy());
                if document_path(&name).is_ok() {
                    files.push(name);
                }
            }
        }
        files[2..].sort();
        Ok(files)
    }

    pub async fn save_config_document(
        &self,
        name: &str,
        text: &str,
        expected: &str,
    ) -> AppResult<ConfigDocument> {
        let _guard = self.configuration.lock().await;
        self.save_document_locked(name, text, expected).await
    }

    pub(in crate::tools) async fn save_document_locked(
        &self,
        name: &str,
        text: &str,
        expected: &str,
    ) -> AppResult<ConfigDocument> {
        if text.len() > MAX_TEXT as usize || text.contains('\0') {
            return Err(AppError::validation(
                "Configuration must be UTF-8 text under 1 MiB without NUL characters.",
            ));
        }
        let path = self.config_root().join(document_path(name)?);
        let old = read_text(&path)?;
        if revision(&old) != expected {
            return Err(AppError::validation(
                "This file changed outside the editor. Reload it before saving.",
            ));
        }
        if name.ends_with(".json") {
            serde_json::from_str::<Value>(text)
                .map_err(|e| AppError::validation(format!("Invalid JSON: {e}")))?;
        }
        if name == "mpv.conf" {
            let mut rejected = self.rejected_options(text).await?;
            // An option MPV already refused, as in an import, must not block other changes.
            if !rejected.is_empty() && !old.is_empty() {
                let known = self.rejected_options(&old).await?;
                rejected.retain(|(_, reason)| !known.iter().any(|(_, old)| old == reason));
            }
            if !rejected.is_empty() {
                return Err(AppError::validation(
                    rejected
                        .iter()
                        .map(|(line, reason)| format!("Line {line}: {reason}"))
                        .collect::<Vec<_>>()
                        .join("\n"),
                ));
            }
        }
        // Both checks matter: validation yields while another program may edit the file.
        if revision(&read_text(&path)?) != expected {
            return Err(AppError::validation(
                "The configuration changed during validation. Reload it before saving.",
            ));
        }
        fs::create_dir_all(
            path.parent()
                .ok_or_else(|| AppError::internal("Missing config parent"))?,
        )?;
        atomic_write(&path, text.as_bytes())?;
        self.forget_undo();
        self.config_document(name)
    }

    async fn rejected_options(&self, text: &str) -> AppResult<Vec<(String, String)>> {
        let staging = self
            .root
            .join("staging")
            .join(uuid::Uuid::new_v4().to_string());
        fs::create_dir_all(&staging)?;
        let log = async {
            copy_tree(&self.config_root(), &staging)?;
            fs::write(staging.join("mpv.conf"), text)?;
            let (mpv_path, _lease) = self.resolve_launch(&[ToolId::Mpv], false).await?;
            let check = self.probe("mpv", mpv_path.as_deref()).await;
            let mpv = check.path.filter(|_| check.detected).ok_or_else(|| {
                AppError::validation("MPV could not be started to check this configuration.")
            })?;
            let mut probe =
                Probe::start(&mpv, &[format!("--config-dir={}", staging.display())]).await?;
            probe
                .request(json!(["get_property", "mpv-version"]))
                .await?;
            probe.finish().await
        }
        .await;
        let _ = self.remove_owned(&staging);
        Ok(rejections(&log?))
    }
}

pub(super) fn document_path(name: &str) -> AppResult<PathBuf> {
    let p = archive::safe_relative(name)?;
    let parts = name.split('/').collect::<Vec<_>>();
    if !(matches!(parts.as_slice(), ["mpv.conf"] | ["input.conf"])
        || (parts.len() == 2
            && parts[0] == "script-opts"
            && (parts[1].ends_with(".conf") || parts[1] == "sub-select.json")))
    {
        return Err(AppError::validation(
            "Only MPV configuration files and plugin settings can be edited.",
        ));
    }
    Ok(p)
}

/// The lines of mpv.conf that MPV refused, which it logs after the reason.
fn rejections(log: &str) -> Vec<(String, String)> {
    let mut reason = None;
    let mut rejected = Vec::new();
    for line in log.lines() {
        if let Some(error) = line.trim().strip_prefix("Error parsing option ") {
            reason = Some(error);
        } else if let Some((number, detail)) = line
            .split_once("mpv.conf:")
            .and_then(|(_, rest)| rest.split_once(": "))
        {
            rejected.push((number.into(), reason.take().unwrap_or(detail).into()));
        }
    }
    rejected
}

pub(super) fn revision(text: &str) -> String {
    Sha256::digest(text.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

pub(super) fn read_text(path: &Path) -> AppResult<String> {
    if !path.exists() {
        return Ok(String::new());
    }
    let metadata = fs::symlink_metadata(path)?;
    if metadata.file_type().is_symlink() || metadata.len() > MAX_TEXT {
        return Err(AppError::validation(
            "The configuration file is a link or exceeds 1 MiB.",
        ));
    }
    Ok(fs::read_to_string(path)?)
}

pub(super) fn atomic_write(path: &Path, bytes: &[u8]) -> AppResult<()> {
    let temp = path.with_extension(format!("{}.tmp", uuid::Uuid::new_v4()));
    let result = (|| {
        let mut f = fs::File::options()
            .write(true)
            .create_new(true)
            .open(&temp)?;
        std::io::Write::write_all(&mut f, bytes)?;
        f.sync_all()?;
        drop(f);
        fs::rename(&temp, path)?;
        Ok(())
    })();
    if temp.exists() {
        let _ = fs::remove_file(temp);
    }
    result
}

pub(super) fn copy_tree(source: &Path, target: &Path) -> AppResult<()> {
    if !source.exists() {
        return Ok(());
    }
    let mut queue = vec![(source.to_path_buf(), target.to_path_buf())];
    let mut total = 0u64;
    let mut count = 0;
    while let Some((source, target)) = queue.pop() {
        let meta = fs::symlink_metadata(&source)?;
        #[cfg(windows)]
        let linked = {
            use std::os::windows::fs::MetadataExt;
            meta.file_attributes() & 0x400 != 0
        };
        #[cfg(unix)]
        let linked = meta.is_symlink();
        if linked {
            return Err(AppError::validation(
                "Configuration imports cannot contain symbolic links or junctions.",
            ));
        }
        if meta.is_dir() {
            fs::create_dir_all(&target)?;
            for e in fs::read_dir(source)? {
                let e = e?;
                archive::safe_relative(&e.file_name().to_string_lossy())?;
                queue.push((e.path(), target.join(e.file_name())));
            }
        } else {
            count += 1;
            total = total.saturating_add(meta.len());
            if count > 5000 || total > 256 * 1024 * 1024 {
                return Err(AppError::validation(
                    "Configuration imports are limited to 5,000 files and 256 MiB.",
                ));
            }
            fs::copy(source, target)?;
        }
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejected_options_name_their_line() {
        let log = "Error parsing option foo (option not found)\n\
             /tmp/x/mpv.conf:2: setting option foo='1' failed.\n\
             The volume option must be a floating point number: abc\n\
             Error parsing option volume (option parameter could not be parsed)\n\
             C:\\x\\mpv.conf:4: setting option volume='abc' failed.\n";
        assert_eq!(
            rejections(log),
            [
                ("2".into(), "foo (option not found)".into()),
                (
                    "4".into(),
                    "volume (option parameter could not be parsed)".into()
                )
            ]
        );
        assert!(rejections("[lua] a harmless warning\n").is_empty());
    }

    #[test]
    fn editor_paths_are_confined() {
        for name in ["mpv.conf", "input.conf", "script-opts/uosc.conf"] {
            assert!(document_path(name).is_ok());
        }
        for name in [
            "../mpv.conf",
            "scripts/run.lua",
            "script-opts/../mpv.conf",
            "C:/mpv.conf",
            "script-opts/x.conf/extra",
        ] {
            assert!(document_path(name).is_err());
        }
    }
}

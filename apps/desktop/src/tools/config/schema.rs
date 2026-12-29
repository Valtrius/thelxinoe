use super::*;

impl ToolManager {
    pub async fn mpv_schema(&self) -> AppResult<MpvSchema> {
        let (mpv_path, _lease) = self.resolve_launch(&[ToolId::Mpv], false).await?;
        let check = self.probe("mpv", mpv_path.as_deref()).await;
        let path = check
            .path
            .filter(|_| check.detected)
            .ok_or_else(|| AppError::validation("MPV could not be started to list its options."))?;
        let mut probe = Probe::start(&path, &["--no-config".into()]).await?;
        let result = tokio::time::timeout(Duration::from_secs(30), async {
            let names = probe.request(json!(["get_property", "options"])).await?;
            let names = names.as_array().ok_or_else(|| {
                AppError::validation("This MPV version did not expose an option list.")
            })?;
            let mut options = Vec::new();
            let fixed = |name: &str| {
                ["force-window", "input-ipc-server"].contains(&name)
                    || crate::mpv::FIXED_OPTIONS
                        .iter()
                        .any(|(key, _)| *key == name)
            };
            for name in names
                .iter()
                .filter_map(Value::as_str)
                .filter(|name| !fixed(name))
                .take(3000)
            {
                if let Ok(mut info) = probe
                    .request(json!(["get_property", format!("option-info/{name}")]))
                    .await
                    && info.is_object()
                {
                    info["name"] = json!(name);
                    options.push(info);
                }
            }
            Ok::<_, AppError>(MpvSchema {
                executable: path,
                version: check.version.unwrap_or_default(),
                options,
            })
        })
        .await
        .map_err(|_| AppError::validation("MPV did not list its options in time."))?;
        let _ = probe.finish().await;
        result
    }

    #[cfg(test)]
    pub async fn test_mpv_configuration(&self, clean: bool) -> AppResult<String> {
        let (mpv_path, runtime) = self.resolve_launch(&[ToolId::Mpv], !clean).await?;
        let check = self.probe("mpv", mpv_path.as_deref()).await;
        let path = check
            .path
            .filter(|_| check.detected)
            .ok_or_else(|| AppError::validation("Select a working MPV executable first."))?;
        let args = if clean {
            vec!["--no-config".into()]
        } else {
            runtime.mpv_args.clone()
        };
        let mut probe = Probe::start_mode(&path, &args, !clean).await?;
        probe
            .request(json!(["get_property", "mpv-version"]))
            .await?;
        tokio::time::sleep(Duration::from_millis(500)).await;
        let log = probe.finish().await?;
        if log.lines().any(|line| {
            let line = line.to_ascii_lowercase();
            line.contains("error")
                || line.contains("failed")
                || line.contains("stack traceback")
                || line.contains("invalid value")
        }) {
            return Err(AppError::validation(format!(
                "MPV configuration check: {}",
                log.chars().take(3000).collect::<String>()
            )));
        }
        Ok(if clean {
            "MPV started successfully with a clean configuration."
        } else {
            "MPV started successfully with the selected configuration and scripts."
        }
        .into())
    }
}

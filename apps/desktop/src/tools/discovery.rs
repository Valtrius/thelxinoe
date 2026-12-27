use std::{
    collections::HashSet,
    ffi::OsString,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use tokio::process::Command;

use crate::error::AppError;
use crate::models::ExecutableDiagnostic;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

pub async fn detect_named_executable(kind: &str, configured: Option<&str>) -> ExecutableDiagnostic {
    detect_candidates(kind, configured, &executable_candidates(kind, configured)).await
}

pub(crate) fn executable_candidates(
    kind: &str,
    configured: Option<&str>,
) -> Vec<(PathBuf, String)> {
    let mut candidates = Vec::<(PathBuf, String)>::new();
    if let Some(configured) = configured.filter(|value| !value.trim().is_empty()) {
        candidates.push((PathBuf::from(configured), "configured".to_string()));
    }
    if candidates.is_empty() {
        for executable in executable_names(kind) {
            if let Ok(path) = which::which(executable) {
                candidates.push((path, "PATH".to_string()));
            }
        }
        candidates.extend(
            common_paths(kind)
                .into_iter()
                .map(|path| (path, "common Windows path".to_string())),
        );
    }

    candidates
}

pub(crate) async fn detect_candidates(
    kind: &str,
    configured: Option<&str>,
    candidates: &[(PathBuf, String)],
) -> ExecutableDiagnostic {
    let mut seen = HashSet::<OsString>::new();
    let mut last_error = None;
    for (path, source) in candidates {
        let key = path.as_os_str().to_os_string();
        if !seen.insert(key) || !path.is_file() {
            continue;
        }
        match executable_version(path).await {
            Ok(version) => {
                return ExecutableDiagnostic {
                    kind: kind.to_string(),
                    detected: true,
                    path: Some(path.display().to_string()),
                    warning: (kind == "mpv" && outdated_mpv(&version))
                        .then(|| "MPV 0.38 or later is required.".to_string()),
                    version: Some(version),
                    source: Some(source.clone()),
                    update_available: false,
                    error: None,
                };
            }
            Err(error) => last_error = Some(error),
        }
    }
    let message = match kind {
        "mpv" => "MPV was not found or could not be started.",
        _ => "The playback executable was not found or could not be started.",
    };
    let action = match kind {
        "mpv" => "Install MPV or select its executable in MPV settings.",
        _ => "Install or select the executable in MPV settings.",
    };
    ExecutableDiagnostic {
        kind: kind.to_string(),
        detected: false,
        path: configured.map(str::to_string),
        version: None,
        source: None,
        warning: None,
        update_available: false,
        error: Some(
            last_error
                .unwrap_or_else(|| AppError::playback(format!("{kind}_missing"), message, action)),
        ),
    }
}

async fn executable_version(path: &Path) -> Result<String, AppError> {
    let mut command = Command::new(path);
    #[cfg(windows)]
    command.creation_flags(CREATE_NO_WINDOW);
    command
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let output = tokio::time::timeout(Duration::from_secs(5), command.output())
        .await
        .map_err(|_| {
            AppError::playback(
                "executable_timeout",
                "The executable did not answer its version check.",
                "Check the selected executable and retry.",
            )
        })?
        .map_err(|error| {
            AppError::playback(
                "executable_failed",
                "The selected executable could not be started.",
                format!("Check the file and retry. {error}"),
            )
        })?;
    if !output.status.success() {
        return Err(AppError::playback(
            "executable_rejected",
            "The selected executable rejected its version check.",
            format!(
                "Select the correct executable. Exit code: {}",
                output.status
            ),
        ));
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    stdout
        .lines()
        .chain(stderr.lines())
        .find(|line| !line.trim().is_empty())
        .map(|line| line.trim().chars().take(160).collect())
        .ok_or_else(|| {
            AppError::playback(
                "executable_version_missing",
                "The selected executable returned no version text.",
                "Select the correct executable.",
            )
        })
}

/// Older versions reject `loadfile` with a playlist index. Development builds
/// without a release number pass.
fn outdated_mpv(version: &str) -> bool {
    let mut numbers = version
        .strip_prefix("mpv ")
        .unwrap_or_default()
        .trim_start_matches('v')
        .split(|c: char| !c.is_ascii_digit())
        .map_while(|part| part.parse::<u32>().ok());
    matches!((numbers.next(), numbers.next()), (Some(0), Some(minor)) if minor < 38)
}

fn executable_names(kind: &str) -> &'static [&'static str] {
    match kind {
        "mpv" => &["mpv.exe", "mpv"],
        _ => &[],
    }
}

fn common_paths(kind: &str) -> Vec<PathBuf> {
    let executable = match kind {
        "mpv" => "mpv.exe",
        _ => return Vec::new(),
    };
    let mut paths = Vec::new();
    if let Some(program_files) = std::env::var_os("ProgramFiles") {
        paths.push(PathBuf::from(program_files).join(kind).join(executable));
    }
    if let Some(local_app_data) = std::env::var_os("LOCALAPPDATA") {
        paths.push(
            PathBuf::from(local_app_data)
                .join("Programs")
                .join(kind)
                .join(executable),
        );
    }
    if let Some(user_profile) = std::env::var_os("USERPROFILE") {
        paths.push(
            PathBuf::from(user_profile)
                .join("scoop")
                .join("apps")
                .join(kind)
                .join("current")
                .join(executable),
        );
    }
    if let Some(chocolatey) = std::env::var_os("ChocolateyInstall") {
        paths.push(PathBuf::from(chocolatey).join("bin").join(executable));
    }
    paths
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_mpv_releases_before_0_38_are_outdated() {
        for version in ["mpv 0.37.0 Copyright", "mpv v0.35.1", "mpv v0.37.0-12-gabc"] {
            assert!(outdated_mpv(version), "{version}");
        }
        for version in [
            "mpv v0.38.0 Copyright",
            "mpv v0.41.0-dev-g12ab",
            "mpv v1.0.0",
            "mpv git-2026-01-01-abc",
        ] {
            assert!(!outdated_mpv(version), "{version}");
        }
    }
}

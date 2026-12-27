//! Downloads, verifies and starts the signed Windows installer.
use super::{CA, change};
use serde_json::json;
use sha2::{Digest, Sha256};
use tauri::Manager;
use tauri_plugin_updater::{Update, UpdaterExt};
use thelxinoe_releases::Manifest;

pub struct Artifact {
    update: Update,
    bytes: Vec<u8>,
}

pub fn supported(_: &tauri::AppHandle) -> bool {
    true
}

pub async fn download(app: &tauri::AppHandle, release: &Manifest) -> Result<Artifact, String> {
    let endpoint = thelxinoe_releases::https(&release.windows_x64.url)
        .and_then(|url| Ok(url.join("windows-x64.json")?))
        .map_err(|_| "Invalid desktop release endpoint")?;
    // The installer must verify against the updater key built into this desktop app. The
    // manifest names its key only so a release for a different key is refused up front.
    let trusted = app
        .config()
        .plugins
        .0
        .get("updater")
        .and_then(|updater| updater["pubkey"].as_str())
        .map(str::trim)
        .unwrap_or_default();
    if trusted.is_empty() || trusted != release.windows_x64.updater_public_key.trim() {
        return Err("This release is signed for a different desktop updater key".into());
    }
    let mut builder = app
        .updater_builder()
        .endpoints(vec![endpoint])
        .map_err(|_| "Invalid desktop release endpoint")?
        .timeout(std::time::Duration::from_secs(1800));
    let certificate = CA
        .map(|pem| reqwest::Certificate::from_pem(pem.as_bytes()))
        .transpose()
        .map_err(|_| "Invalid publisher TLS certificate")?;
    builder = builder.configure_client(move |client| {
        let client = client
            .https_only(true)
            .redirect(reqwest::redirect::Policy::limited(5));
        if let Some(certificate) = &certificate {
            client.add_root_certificate(certificate.clone())
        } else {
            client
        }
    });
    let update = builder
        .build()
        .map_err(|_| "Could not initialize desktop updates")?
        .check()
        .await
        .map_err(|_| "Desktop release metadata is unavailable")?
        .ok_or("Desktop artifact is unavailable")?;
    if update.version != release.version
        || update.download_url.as_str() != release.windows_x64.url
        || update.signature != release.windows_x64.signature
    {
        return Err("Desktop app metadata does not match the signed release".into());
    }
    let limit = release.windows_x64.bytes;
    let overflow = std::sync::Arc::new(tokio::sync::Notify::new());
    let signal = overflow.clone();
    let mut received = 0u64;
    let handle = app.clone();
    change(app, json!({"total":limit}));
    let bytes = tokio::select! {
        result=update.download(move|chunk,total| {
            received=received.saturating_add(chunk as u64);
            if received>limit || total.is_some_and(|n|n!=limit) { signal.notify_one(); }
            change(&handle,json!({"received":received}));
        },||{}) => result.map_err(|_|"Desktop download or signature verification failed")?,
        _=overflow.notified() => return Err("Desktop artifact exceeds its signed size".into()),
    };
    let hash = Sha256::digest(&bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    if bytes.len() as u64 != limit || hash != release.windows_x64.sha256 {
        return Err("Desktop artifact hash does not match the signed release".into());
    }
    Ok(Artifact { update, bytes })
}

pub async fn install(app: &tauri::AppHandle, artifact: &Artifact) -> Result<(), String> {
    // The updater hides every window before starting the installer. Keep the
    // verified download and show them again if Windows refuses to start it.
    let visible = app
        .webview_windows()
        .into_values()
        .filter(|window| window.is_visible().unwrap_or(false))
        .collect::<Vec<_>>();
    artifact.update.install(&artifact.bytes).map_err(|_| {
        for window in &visible {
            let _ = window.show();
        }
        "Windows could not start the signed desktop installer".to_string()
    })
}

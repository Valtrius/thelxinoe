//! Updates the installed package from its signed dnf repository. PackageKit does it with
//! no password, and refuses a package or an index the repository's key did not sign.
use super::change;
use futures_util::StreamExt;
use serde_json::json;
use std::{path::Path, time::Duration};
use thelxinoe_releases::Manifest;
use zbus::zvariant::OwnedObjectPath;

const PACKAGE: &str = "thelxinoe";
const EXECUTABLE: &str = "/usr/bin/thelxinoe-desktop";
const FILTER_INSTALLED: u64 = 1 << 2;
const FILTER_NOT_INSTALLED: u64 = 1 << 3;
const ONLY_TRUSTED: u64 = 1 << 1;
const ONLY_DOWNLOAD: u64 = 1 << 3;
const EXIT_SUCCESS: u32 = 1;

/// The package to install, or none when that version already replaced the running one, for
/// example through `dnf upgrade`.
pub struct Artifact(Option<String>);

#[zbus::proxy(
    interface = "org.freedesktop.PackageKit",
    default_service = "org.freedesktop.PackageKit",
    default_path = "/org/freedesktop/PackageKit",
    gen_blocking = false
)]
trait PackageKit {
    fn create_transaction(&self) -> zbus::Result<OwnedObjectPath>;
}

#[zbus::proxy(
    interface = "org.freedesktop.PackageKit.Transaction",
    default_service = "org.freedesktop.PackageKit",
    gen_blocking = false
)]
trait Transaction {
    fn refresh_cache(&self, force: bool) -> zbus::Result<()>;
    fn resolve(&self, filter: u64, packages: &[&str]) -> zbus::Result<()>;
    fn update_packages(&self, flags: u64, packages: &[&str]) -> zbus::Result<()>;
    #[zbus(property)]
    fn percentage(&self) -> zbus::Result<u32>;
}

enum Action<'a> {
    Refresh,
    Resolve(u64),
    Update(u64, &'a str),
}

/// Runs one transaction and returns the identifiers of the packages it reports.
async fn run(action: Action<'_>, progress: impl Fn(u32)) -> Result<Vec<String>, String> {
    let transaction = async {
        let unavailable = |_| "PackageKit is unavailable".to_string();
        let connection = zbus::Connection::system().await.map_err(unavailable)?;
        let path = PackageKitProxy::new(&connection)
            .await
            .map_err(unavailable)?
            .create_transaction()
            .await
            .map_err(unavailable)?;
        let transaction = TransactionProxy::new(&connection, path)
            .await
            .map_err(unavailable)?;
        let mut signals = transaction
            .inner()
            .receive_all_signals()
            .await
            .map_err(unavailable)?;
        let mut percentage = transaction.receive_percentage_changed().await;
        match action {
            Action::Refresh => transaction.refresh_cache(false).await,
            Action::Resolve(filter) => transaction.resolve(filter, &[PACKAGE]).await,
            Action::Update(flags, package) => transaction.update_packages(flags, &[package]).await,
        }
        .map_err(|error| format!("PackageKit refused the request: {error}"))?;
        let mut packages = Vec::new();
        let mut failure = None;
        loop {
            let signal = tokio::select! {
                signal = signals.next() => signal.ok_or("PackageKit stopped")?,
                Some(change) = percentage.next() => {
                    if let Ok(percent @ 0..=100) = change.get().await {
                        progress(percent);
                    }
                    continue;
                }
            };
            let body = signal.body();
            match signal.header().member().map(|member| member.as_str()) {
                Some("Package") => {
                    if let Ok((_, id, _)) = body.deserialize::<(u32, String, String)>() {
                        packages.push(id);
                    }
                }
                Some("ErrorCode") => {
                    if let Ok((_, details)) = body.deserialize::<(u32, String)>() {
                        failure = Some(details);
                    }
                }
                Some("Finished") => {
                    let (exit, _) = body
                        .deserialize::<(u32, u32)>()
                        .map_err(|error| error.to_string())?;
                    return match failure {
                        None if exit == EXIT_SUCCESS => Ok(packages),
                        failure => Err(format!(
                            "PackageKit could not update the package: {}",
                            failure.unwrap_or_default().trim()
                        )),
                    };
                }
                Some("Destroy") => return Err("PackageKit stopped".into()),
                _ => {}
            }
        }
    };
    tokio::time::timeout(Duration::from_secs(1800), transaction)
        .await
        .map_err(|_| "PackageKit did not finish")?
}

/// Package identifiers read `name;version-release;architecture;repository`.
fn package_version(id: &str) -> Option<semver::Version> {
    let mut parts = id.split(';');
    if parts.next() != Some(PACKAGE) {
        return None;
    }
    let (version, _) = parts.next()?.rsplit_once('-')?;
    semver::Version::parse(version).ok()
}

async fn find(version: &str, progress: impl Fn(u32)) -> Result<Artifact, String> {
    let wanted = semver::Version::parse(version).map_err(|_| "Invalid release version")?;
    let installed = run(Action::Resolve(FILTER_INSTALLED), |_| {}).await?;
    if installed
        .iter()
        .filter_map(|id| package_version(id))
        .any(|installed| installed >= wanted)
    {
        return Ok(Artifact(None));
    }
    run(Action::Refresh, |_| {}).await?;
    let id = run(Action::Resolve(FILTER_NOT_INSTALLED), |_| {})
        .await?
        .into_iter()
        .find(|id| package_version(id).as_ref() == Some(&wanted))
        .ok_or_else(|| format!("The package repository does not offer {version} yet"))?;
    run(Action::Update(ONLY_TRUSTED | ONLY_DOWNLOAD, &id), progress).await?;
    Ok(Artifact(Some(id)))
}

async fn apply(artifact: &Artifact) -> Result<(), String> {
    if let Some(id) = &artifact.0 {
        run(Action::Update(ONLY_TRUSTED, id), |_| {}).await?;
    }
    Ok(())
}

/// Other builds, such as one run from a source tree, have no package to update.
pub fn supported(app: &tauri::AppHandle) -> bool {
    tauri::process::current_binary(&tauri::Manager::env(app))
        .is_ok_and(|path| path == Path::new(EXECUTABLE))
}

pub async fn download(app: &tauri::AppHandle, release: &Manifest) -> Result<Artifact, String> {
    change(app, json!({"total":100}));
    find(&release.version, |percent| {
        change(app, json!({"received":percent}));
    })
    .await
}

pub async fn install(app: &tauri::AppHandle, artifact: &Artifact) -> Result<(), String> {
    apply(artifact).await?;
    app.restart()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_version_of_this_package_only() {
        let version = |id| package_version(id).map(|version| version.to_string());
        assert_eq!(
            version("thelxinoe;1.2.3-1;x86_64;installed:thelxinoe").as_deref(),
            Some("1.2.3")
        );
        assert_eq!(version("thelxinoe-extras;1.2.3-1;x86_64;thelxinoe"), None);
        assert_eq!(version("thelxinoe"), None);
    }

    /// Run by scripts/updates/test-linux.mjs, which installs a package and its repository.
    #[tokio::test]
    #[ignore = "replaces the installed package"]
    async fn updates_the_installed_package() {
        let version = std::env::var("THELXINOE_TEST_UPDATE").expect("version to install");
        let artifact = find(&version, |_| {}).await.expect("download");
        apply(&artifact).await.expect("install");
        assert!(find(&version, |_| {}).await.expect("installed").0.is_none());
    }
}

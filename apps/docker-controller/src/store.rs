//! Durable controller-owned state; no server database is needed to inspect ownership.
use serde::{Serialize, de::DeserializeOwned};
use std::{
    fs::{File, OpenOptions},
    io::Write,
    os::unix::fs::{PermissionsExt, symlink},
    path::{Path, PathBuf},
};
pub fn root() -> PathBuf {
    #[cfg(test)]
    if let Ok(root) = crate::test_support::DOCKER.try_with(|context| context.root.clone()) {
        return root;
    }
    PathBuf::from(
        std::env::var("THELXINOE_DEPLOYMENT").unwrap_or("/var/lib/thelxinoe/deployment".into()),
    )
}
pub fn write_json<T: Serialize>(path: &Path, value: &T) -> anyhow::Result<()> {
    let bytes = serde_json::to_vec_pretty(value)?;
    write(path, &bytes)
}
pub fn write(path: &Path, bytes: &[u8]) -> anyhow::Result<()> {
    #[cfg(test)]
    if crate::test_support::DOCKER
        .try_with(|context| context.fail_write(bytes))
        .unwrap_or(false)
    {
        anyhow::bail!("Injected journal persistence failure");
    }
    let parent = path
        .parent()
        .ok_or_else(|| anyhow::anyhow!("Missing parent"))?;
    std::fs::create_dir_all(parent)?;
    let temporary = parent.join(format!(".write-{}", thelxinoe_core::id()));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temporary)?;
    file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    file.write_all(bytes)?;
    file.sync_all()?;
    std::fs::rename(&temporary, path)?;
    File::open(parent)?.sync_all()?;
    #[cfg(test)]
    if crate::test_support::DOCKER
        .try_with(|context| context.fail_after_write(bytes))
        .unwrap_or(false)
    {
        anyhow::bail!("Injected lost journal acknowledgement");
    }
    Ok(())
}
pub fn read<T: DeserializeOwned>(path: &Path) -> anyhow::Result<T> {
    Ok(serde_json::from_slice(&std::fs::read(path)?)?)
}

fn secret_store() -> anyhow::Result<thelxinoe_auth::SecretStore> {
    static KEY: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _guard = KEY
        .lock()
        .map_err(|_| anyhow::anyhow!("Registry key lock failed"))?;
    let directory = root().join("registry-key");
    let store = thelxinoe_auth::SecretStore::open(&directory)?;
    File::open(&directory)?.sync_all()?;
    Ok(store)
}
pub fn write_secret<T: Serialize>(path: &Path, scope: &str, value: &T) -> anyhow::Result<()> {
    let store = secret_store()?;
    let plain = serde_json::to_vec(value)?;
    // Encrypted journals get the same injected faults, matched on their plaintext.
    #[cfg(test)]
    if crate::test_support::DOCKER
        .try_with(|context| context.fail_write(&plain))
        .unwrap_or(false)
    {
        anyhow::bail!("Injected journal persistence failure");
    }
    write(path, &store.encrypt(scope, &plain)?)?;
    #[cfg(test)]
    if crate::test_support::DOCKER
        .try_with(|context| context.fail_after_write(&plain))
        .unwrap_or(false)
    {
        anyhow::bail!("Injected lost journal acknowledgement");
    }
    Ok(())
}

pub fn read_secret<T: DeserializeOwned>(path: &Path, scope: &str) -> anyhow::Result<T> {
    open_secret(&std::fs::read(path)?, scope)
}
pub fn open_secret<T: DeserializeOwned>(sealed: &[u8], scope: &str) -> anyhow::Result<T> {
    Ok(serde_json::from_slice(
        &secret_store()?.decrypt(scope, sealed)?,
    )?)
}
/// One atomic pointer commits the descriptor.
pub fn commit_generation(
    root: &Path,
    generation: u64,
    descriptor: &serde_json::Value,
) -> anyhow::Result<()> {
    let name = format!("generations/{generation}");
    let directory = root.join(&name);
    anyhow::ensure!(!directory.exists(), "Generation already exists");
    std::fs::create_dir_all(&directory)?;
    write_json(&directory.join("desired-state.json"), descriptor)?;
    // Nothing reads it any more, but a release restore can bring back a 0.0.3 or
    // older controller, whose backups fail without it.
    write_json(
        &directory.join("compose.override.yaml"),
        &serde_json::json!({}),
    )?;
    for (name, target) in [
        ("desired-state.json", "current/desired-state.json"),
        ("compose.override.yaml", "current/compose.override.yaml"),
    ] {
        let path = root.join(name);
        if std::fs::symlink_metadata(&path).is_ok() {
            anyhow::ensure!(
                std::fs::read_link(&path)? == Path::new(target),
                "Unexpected deployment pointer"
            );
        } else {
            symlink(target, path)?;
        }
    }
    let pointer = root.join(format!(".current-{}", thelxinoe_core::id()));
    symlink(&name, &pointer)?;
    std::fs::rename(pointer, root.join("current"))?;
    File::open(root)?.sync_all()?;
    Ok(())
}

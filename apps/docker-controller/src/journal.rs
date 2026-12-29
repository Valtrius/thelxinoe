//! The durable record of each operation: one file in a directory named after the operation,
//! which can hold its copies too. Journals outlive the release that wrote them, so their
//! paths, encryption and field names never change.
use super::*;
use std::path::PathBuf;

pub(super) trait Journal: Serialize + serde::de::DeserializeOwned {
    /// What an operator calls the operation.
    const NAME: &'static str;
    const DIRECTORY: &'static str;
    const FILE: &'static str;
    /// Journals holding credentials or private Docker evidence are encrypted under this scope.
    const SECRET: Option<&'static str> = None;
    fn id(&self) -> &str;
    /// Refuses a record whose fields contradict each other, both read and written.
    fn check(&self) -> Result<()> {
        Ok(())
    }
}

pub(super) fn root<J: Journal>() -> PathBuf {
    store::root().join(J::DIRECTORY)
}
pub(super) fn directory<J: Journal>(key: &str) -> PathBuf {
    root::<J>().join(key)
}
fn file<J: Journal>(key: &str) -> PathBuf {
    directory::<J>(key).join(J::FILE)
}
pub(super) fn exists<J: Journal>(key: &str) -> bool {
    file::<J>(key).is_file()
}
pub(super) fn modified<J: Journal>(key: &str) -> Result<std::time::SystemTime> {
    std::fs::metadata(file::<J>(key))
        .and_then(|metadata| metadata.modified())
        .map_err(|_| unavailable())
}

/// The operation's journal, or `None` when it has none.
pub(super) fn find<J: Journal>(key: &str) -> Result<Option<J>> {
    id(key)?;
    let bytes = match std::fs::read(file::<J>(key)) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return persisted(Err(error.into())),
    };
    let journal: J = persisted(match J::SECRET {
        Some(scope) => store::open_secret(&bytes, &format!("{scope}:{key}")),
        None => serde_json::from_slice(&bytes).map_err(Into::into),
    })?;
    journal.check()?;
    Ok(Some(journal))
}
pub(super) fn read<J: Journal>(key: &str) -> Result<J> {
    find(key)?.ok_or_else(|| {
        (
            StatusCode::NOT_FOUND,
            format!("{} not found", J::NAME).into(),
        )
    })
}
pub(super) fn write<J: Journal>(journal: &J) -> Result<()> {
    journal.check()?;
    let path = file::<J>(journal.id());
    persisted(match J::SECRET {
        Some(scope) => store::write_secret(&path, &format!("{scope}:{}", journal.id()), journal),
        None => store::write_json(&path, journal),
    })
}

/// Every operation with a journal, whether it can be read or not.
pub(super) fn keys<J: Journal>() -> Result<Vec<String>> {
    let entries = match std::fs::read_dir(root::<J>()) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
        Err(_) => return Err(unavailable()),
    };
    let mut keys = vec![];
    for entry in entries {
        let key = entry
            .map_err(|_| unavailable())?
            .file_name()
            .to_string_lossy()
            .into_owned();
        if exists::<J>(&key) {
            keys.push(key);
        }
    }
    Ok(keys)
}
/// Every journal. One that can't be read fails the list, so that nothing is decided without it;
/// one removed meanwhile is left out.
pub(super) fn all<J: Journal>() -> Result<Vec<J>> {
    keys::<J>()?
        .iter()
        .filter_map(|key| find(key).transpose())
        .collect()
}

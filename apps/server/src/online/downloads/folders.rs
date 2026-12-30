use crate::config::Config;
use std::path::{Path, PathBuf};

/// Where downloaded files are kept.
#[derive(Clone)]
pub(crate) struct Folders {
    pub(crate) current: PathBuf,
    /// Up to 0.0.43 downloads were kept in the cache; `relocate` moves them out.
    pub(super) previous: PathBuf,
}
impl Folders {
    pub(crate) fn of(config: &Config) -> Self {
        Self {
            current: config.media.join(thelxinoe_catalog::DOWNLOADS),
            previous: config.cache.join("youtube"),
        }
    }

    pub(super) fn is_previous(&self, file: &Path) -> bool {
        self.previous
            .canonicalize()
            .is_ok_and(|previous| file.starts_with(previous))
    }

    /// The folder that holds a recorded `file`.
    pub(crate) fn holding(&self, file: &Path) -> &Path {
        if self.is_previous(file) {
            &self.previous
        } else {
            &self.current
        }
    }
}

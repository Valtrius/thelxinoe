mod documents;
use documents::*;
mod probe;
mod runtime;
mod schema;
mod scripts;
mod setup;
use super::{
    ToolManager, archive,
    models::{MpvConfigSource, Registry, ToolId, ToolSource},
    pipe,
    process::ProcessJob,
};
use crate::error::{AppError, AppResult};
use probe::Probe;
use serde::Serialize;
use serde_json::{Value, json};
pub(super) use setup::{ImportUndo, holds_configuration};
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::{Child, Command},
};

const MAX_TEXT: u64 = 1024 * 1024;
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfigDocument {
    pub name: String,
    pub text: String,
    pub revision: String,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MpvSchema {
    pub executable: String,
    pub version: String,
    pub options: Vec<Value>,
}

impl ToolManager {
    pub(super) fn config_root(&self) -> PathBuf {
        self.root.join("config").join("mpv")
    }

    pub(super) fn plugin_script_names(id: ToolId) -> [String; 3] {
        [
            id.key().into(),
            format!("{}.lua", id.key()),
            format!("{}.js", id.key()),
        ]
    }

    pub(super) fn imported_plugin_paths(&self, id: ToolId) -> Vec<String> {
        Self::plugin_script_names(id)
            .into_iter()
            .map(|name| self.config_root().join("scripts").join(name))
            .filter(|path| path.exists())
            .map(|path| path.display().to_string())
            .collect()
    }

    /// Creates and returns the managed folder, or the one its scripts are in.
    pub fn configuration_directory(&self, scripts: bool) -> AppResult<PathBuf> {
        let mut path = self.config_root();
        if scripts {
            path.push("scripts");
        }
        fs::create_dir_all(&path)?;
        Ok(path)
    }
}

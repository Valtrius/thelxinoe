//! Moves the downloads of earlier versions from the cache to the media folder.
use super::{Folders, START_SPACE, storage};
use crate::{AppState, work_queue::Rank};
use anyhow::{Context, ensure};
use sha2::{Digest, Sha256};
use std::{
    path::Path,
    time::{Duration, UNIX_EPOCH},
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

pub(super) use storage::File;

/// How long a move that couldn't finish waits, such as for space or for playback to end.
const RETRY: Duration = Duration::from_secs(600);
const BLOCK: usize = 1024 * 1024;
/// How many blocks are copied between two checks that nothing is playing.
const BLOCKS: usize = 64;

pub async fn run(state: AppState) -> anyhow::Result<()> {
    let folders = Folders::of(&state.config);
    while tokio::fs::try_exists(&folders.previous).await? && !pass(&state, &folders).await? {
        tokio::time::sleep(RETRY).await;
    }
    std::future::pending().await
}

/// Moves what it can and returns whether nothing is left to move.
pub(super) async fn pass(state: &AppState, folders: &Folders) -> anyhow::Result<bool> {
    for file in storage::previous_files(&state.db, folders.clone()).await? {
        if let Err(error) = relocate(state, folders, &file).await {
            tracing::warn!(video = file.video, "Download stays in the cache: {error:#}");
        }
    }
    // Playback that started before a move still reads the old file.
    if storage::uses_previous(&state.db, folders.clone()).await? {
        return Ok(false);
    }
    if let Err(error) = tokio::fs::remove_dir_all(&folders.previous).await {
        tracing::warn!("The former download folder could not be removed: {error}");
    }
    Ok(true)
}

async fn relocate(state: &AppState, folders: &Folders, file: &File) -> anyhow::Result<()> {
    let metadata = tokio::fs::symlink_metadata(&file.path).await?;
    ensure!(
        metadata.is_file()
            && metadata.len() == file.size
            && nanoseconds(&metadata)? == file.modified,
        "The file changed"
    );
    let parent = folders.current.join(&file.video);
    let directory = parent.join(&file.generation);
    tokio::fs::create_dir_all(&directory)
        .await
        .context("The media folder is not writable")?;
    let directory = directory.canonicalize()?;
    let moved = async {
        ensure!(
            fs2::available_space(&directory)? > file.size + START_SPACE,
            "The media disk doesn't have the free space"
        );
        let part = directory.join("media.mp4.part");
        copy(state, &file.path, &part, metadata.modified()?).await?;
        let target = directory.join("media.mp4");
        tokio::fs::rename(&part, &target).await?;
        let modified = nanoseconds(&tokio::fs::metadata(&target).await?)?;
        ensure!(
            storage::relocated(&state.db, file.clone(), target, modified).await?,
            "The download was removed or replaced meanwhile"
        );
        anyhow::Ok(())
    }
    .await;
    if moved.is_err() {
        let _ = tokio::fs::remove_dir_all(&directory).await;
        let _ = tokio::fs::remove_dir(&parent).await;
        return moved;
    }
    finish(state, file).await
}

/// Removes the former file of a moved download, unless playback may still read it.
pub(super) async fn finish(state: &AppState, file: &File) -> anyhow::Result<()> {
    if !storage::playing(&state.db, file.video.clone()).await? {
        tokio::fs::remove_file(&file.path).await?;
    }
    Ok(())
}

/// Copies a file and reads the copy back to compare it, giving way to playback and to work
/// someone waits for.
async fn copy(
    state: &AppState,
    from: &Path,
    to: &Path,
    modified: std::time::SystemTime,
) -> anyhow::Result<()> {
    let turn = state.work.join(Rank::Library);
    let pass = async |from: &Path, mut to: Option<&mut tokio::fs::File>| {
        let mut from = tokio::fs::File::open(from).await?;
        let mut hash = Sha256::new();
        let mut block = vec![0; BLOCK];
        for index in 0.. {
            turn.first().await;
            while index % BLOCKS == 0 && !crate::playback::idle(state).await? {
                tokio::time::sleep(Duration::from_secs(5)).await;
            }
            let count = from.read(&mut block).await?;
            if count == 0 {
                break;
            }
            hash.update(&block[..count]);
            if let Some(to) = &mut to {
                to.write_all(&block[..count]).await?;
            }
        }
        anyhow::Ok(hash.finalize())
    };
    let mut copied = tokio::fs::File::create(to).await?;
    let original = pass(from, Some(&mut copied)).await?;
    copied.flush().await?;
    let copied = copied.into_std().await;
    tokio::task::spawn_blocking(move || {
        copied.set_modified(modified)?;
        copied.sync_all()
    })
    .await??;
    ensure!(
        pass(to, None).await? == original,
        "The copy differs from the original"
    );
    Ok(())
}

fn nanoseconds(metadata: &std::fs::Metadata) -> anyhow::Result<String> {
    Ok(metadata
        .modified()?
        .duration_since(UNIX_EPOCH)?
        .as_nanos()
        .to_string())
}

//! Embedded text subtitles, extracted once per file version into the cache. FFmpeg reads the
//! whole file to reach a subtitle track, minutes for a large file on a slow disk, so one pass
//! writes every text track of the file, and a background worker extracts the library ahead
//! of playback. The fonts that styled subtitles use are cached on demand, for a day after
//! their last use: a file keeps them in its header, so copying them again reads little.

#[path = "storage/subtitles.rs"]
mod storage;
#[cfg(test)]
#[path = "subtitles_tests.rs"]
mod tests;

use crate::{
    AppState,
    work_queue::{Rank, Turn},
};
use anyhow::Context;
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    process::Stdio,
    sync::{LazyLock, Mutex},
    time::Duration,
};
use thelxinoe_core::resource_locks::ResourceLocks;
use thelxinoe_playback::{Source, Track, background::Disk};

/// One extraction per file version.
static LOCKS: LazyLock<ResourceLocks> = LazyLock::new(ResourceLocks::default);
/// The extractions requests wait for, by directory.
static WANTED: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());
struct Wanted(PathBuf);
impl Wanted {
    fn new(dir: PathBuf) -> Self {
        WANTED.lock().unwrap().push(dir.clone());
        Self(dir)
    }
}
impl Drop for Wanted {
    fn drop(&mut self) {
        let mut wanted = WANTED.lock().unwrap();
        if let Some(at) = wanted.iter().position(|dir| *dir == self.0) {
            wanted.swap_remove(at);
        }
    }
}
fn wanted(dir: &Path) -> bool {
    WANTED.lock().unwrap().iter().any(|wanted| wanted == dir)
}
const COMPLETE: &str = "complete";
const FAILED: &str = "failed";
const PARTIAL: &str = ".partial-";
/// A failed extraction is attempted again after this long. Unused extractions and those a
/// crash left half written are removed after it too.
const DAY: Duration = Duration::from_secs(86400);
const SPACE: u64 = 512 * 1024 * 1024;

fn root(state: &AppState) -> PathBuf {
    state.config.cache.join("subtitles")
}
fn fonts(state: &AppState) -> PathBuf {
    state.config.cache.join("fonts")
}
fn name(source: &str, generation: &str) -> String {
    thelxinoe_auth::digest(&format!("{source}:{generation}"))
}
fn entry(state: &AppState, source: &Source) -> PathBuf {
    root(state).join(name(&source.id, &source.generation))
}
fn embedded(track: &Track) -> bool {
    track.kind == "subtitle" && track.supported && track.path.is_none() && track.index.is_some()
}
/// The cached file of a track and the encoder that writes it. Styled and WebVTT tracks keep
/// their format; the others become SRT.
fn output(track: &Track) -> (String, &'static str) {
    let index = track.index.unwrap_or_default();
    match track.codec.as_str() {
        "ass" | "ssa" => (format!("{index}.ass"), "ass"),
        "webvtt" => (format!("{index}.vtt"), "webvtt"),
        _ => (format!("{index}.srt"), "srt"),
    }
}
/// A file read at no less than 4 MiB/s, or 1 MiB/s when other processes go first, plus a minute.
fn limit(size: u64, background: bool) -> Duration {
    let rate = if background { 1 } else { 4 };
    Duration::from_secs(60 + size / (rate * 1024 * 1024))
}

/// The cached copy of an embedded text track of `source`. The first request for a file version
/// extracts all of its text tracks, and that extraction completes even if the client stops
/// waiting.
pub(crate) async fn track(
    state: &AppState,
    source: &Source,
    track: &Track,
) -> anyhow::Result<PathBuf> {
    anyhow::ensure!(embedded(track), "Not an embedded text subtitle");
    let task = {
        let state = state.clone();
        let source = source.clone();
        tokio::spawn(async move {
            let _wanted = Wanted::new(entry(&state, &source));
            ensure(&state, &source, None).await
        })
    };
    let dir = task
        .await??
        .context("Subtitle extraction was interrupted")?;
    let path = dir.join(output(track).0);
    anyhow::ensure!(
        tokio::fs::try_exists(&path).await?,
        "The extraction has no copy of this track"
    );
    Ok(path)
}

/// The cached copy of font attachment `index` of `source`. The first request for a file version
/// copies all of its fonts.
pub(crate) async fn font(state: &AppState, source: &Source, index: i64) -> anyhow::Result<PathBuf> {
    let attachments = thelxinoe_playback::font_attachments(&source.probe);
    anyhow::ensure!(attachments.contains(&index), "Not a font attachment");
    let dir = fonts(state).join(name(&source.id, &source.generation));
    let key = dir.to_string_lossy().into_owned();
    let _lock = LOCKS.write(&[&key]).await;
    if !tokio::fs::try_exists(dir.join(COMPLETE)).await? {
        let tools = state.tools.runtime.media()?;
        let root = fonts(state);
        tokio::fs::create_dir_all(&root).await?;
        anyhow::ensure!(
            fs2::available_space(&root)? >= SPACE,
            "Insufficient font cache space"
        );
        let partial = tempfile::Builder::new().prefix(PARTIAL).tempdir_in(&root)?;
        source.validate().await?;
        tools.ffmpeg.verify_unchanged().await?;
        let mut command = tokio::process::Command::new(&tools.ffmpeg.path);
        #[cfg(windows)]
        command.creation_flags(0x08000000);
        command.args(["-nostdin", "-hide_banner", "-loglevel", "error", "-y"]);
        // Each font goes to a path of ours; an attachment's own file name is untrusted.
        for attachment in &attachments {
            command
                .arg(format!("-dump_attachment:{attachment}"))
                .arg(partial.path().join(attachment.to_string()));
        }
        command
            .arg("-i")
            .arg(&source.path)
            .args(["-t", "0", "-f", "null", "-"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        let status = tokio::time::timeout(Duration::from_secs(60), command.status())
            .await
            .context("Font extraction timed out")??;
        anyhow::ensure!(status.success(), "FFmpeg could not extract the fonts");
        tokio::fs::write(partial.path().join(COMPLETE), []).await?;
        if tokio::fs::try_exists(&dir).await? {
            tokio::fs::remove_dir_all(&dir).await?;
        }
        tokio::fs::rename(partial.keep(), &dir).await?;
    }
    let path = dir.join(index.to_string());
    anyhow::ensure!(
        tokio::fs::try_exists(&path).await?,
        "The extraction has no copy of this font"
    );
    // The marker's time is the fonts' last use.
    tokio::fs::OpenOptions::new()
        .write(true)
        .open(dir.join(COMPLETE))
        .await?
        .into_std()
        .await
        .set_modified(std::time::SystemTime::now())?;
    Ok(path)
}

/// Removes the fonts of file versions unused for `age`, and those a crash left half written.
async fn expire_fonts(root: &Path, age: Duration) -> anyhow::Result<()> {
    let mut entries = match tokio::fs::read_dir(root).await {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    let unused = async |dir: &Path| -> anyhow::Result<bool> {
        let used = match tokio::fs::metadata(dir.join(COMPLETE)).await {
            Ok(marker) => marker,
            Err(_) => tokio::fs::metadata(dir).await?,
        };
        Ok(used.modified()?.elapsed().unwrap_or_default() >= age)
    };
    while let Some(item) = entries.next_entry().await? {
        let dir = item.path();
        if !unused(&dir).await? {
            continue;
        }
        let key = dir.to_string_lossy().into_owned();
        let _lock = LOCKS.write(&[&key]).await;
        // A request may have used them while this waited.
        if unused(&dir).await? {
            if item.metadata().await?.is_dir() {
                tokio::fs::remove_dir_all(&dir).await?;
            } else {
                tokio::fs::remove_file(&dir).await?;
            }
        }
    }
    Ok(())
}

/// Whether the extraction in `dir` is complete, or failed within a day.
async fn settled(dir: &Path) -> Option<bool> {
    if tokio::fs::try_exists(dir.join(COMPLETE)).await.ok()? {
        return Some(true);
    }
    let failed = tokio::fs::metadata(dir.join(FAILED)).await.ok()?;
    let age = failed.modified().ok()?.elapsed().unwrap_or_default();
    (age < DAY).then_some(false)
}

/// The directory of this file version's extracted tracks, extracting them first when needed.
/// The worker brings its `turn`: its extraction pauses for playback and work that goes first,
/// and returns `None`, keeping nothing, when a request wants the same tracks.
async fn ensure(
    state: &AppState,
    source: &Source,
    turn: Option<&Turn>,
) -> anyhow::Result<Option<PathBuf>> {
    let dir = entry(state, source);
    let key = dir.to_string_lossy().into_owned();
    let _lock = LOCKS.write(&[&key]).await;
    match settled(&dir).await {
        Some(true) => return Ok(Some(dir)),
        Some(false) => anyhow::bail!("The last extraction of this file failed less than a day ago"),
        None => {}
    }
    let background = turn.is_some();
    let joined;
    let turn = if let Some(turn) = turn {
        turn
    } else {
        joined = state.work.join(Rank::Viewer);
        joined.first().await;
        &joined
    };
    let tools = state.tools.runtime.media()?;
    let root = root(state);
    tokio::fs::create_dir_all(&root).await?;
    anyhow::ensure!(
        fs2::available_space(&root)? >= SPACE,
        "Insufficient subtitle cache space"
    );
    let partial = tempfile::Builder::new().prefix(PARTIAL).tempdir_in(&root)?;
    match extract(
        state,
        source,
        &tools,
        partial.path(),
        &dir,
        turn,
        background,
    )
    .await
    {
        Ok(true) => {}
        Ok(false) => return Ok(None),
        Err(error) => {
            // A failure is recorded so the file isn't read again before it is retried.
            let marker = async {
                if tokio::fs::try_exists(&dir).await? {
                    tokio::fs::remove_dir_all(&dir).await?;
                }
                tokio::fs::create_dir_all(&dir).await?;
                tokio::fs::write(dir.join(FAILED), error.to_string()).await
            };
            if let Err(marker) = marker.await {
                tracing::warn!("Failed subtitle extraction could not be recorded: {marker:#}");
            }
            return Err(error);
        }
    }
    tokio::fs::write(partial.path().join(COMPLETE), []).await?;
    if tokio::fs::try_exists(&dir).await? {
        tokio::fs::remove_dir_all(&dir).await?;
    }
    tokio::fs::rename(partial.keep(), &dir).await?;
    Ok(Some(dir))
}

/// Reads the file once and writes each of its text tracks to `partial`. Returns false when it
/// stopped for a request of the same tracks.
async fn extract(
    state: &AppState,
    source: &Source,
    tools: &thelxinoe_tools::MediaTools,
    partial: &Path,
    dir: &Path,
    turn: &Turn,
    background: bool,
) -> anyhow::Result<bool> {
    let tracks = source
        .tracks()
        .await?
        .into_iter()
        .filter(embedded)
        .collect::<Vec<_>>();
    anyhow::ensure!(
        !tracks.is_empty(),
        "The file has no embedded text subtitles"
    );
    source.validate().await?;
    tools.ffmpeg.verify_unchanged().await?;
    let disk = if background { Disk::Idle } else { Disk::Low };
    let mut command = thelxinoe_playback::background::command(&tools.ffmpeg.path, disk);
    command
        .args(["-nostdin", "-hide_banner", "-loglevel", "error", "-i"])
        .arg(&source.path);
    for track in &tracks {
        let (file, encoder) = output(track);
        command
            .args(["-map", &format!("0:{}", track.index.unwrap_or_default())])
            .args(["-c:s", encoder, "-f", encoder])
            .arg(partial.join(file));
    }
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    let mut child = command.spawn()?;
    let deadline = tokio::time::sleep(limit(source.size, background));
    tokio::pin!(deadline);
    let mut check = tokio::time::interval(Duration::from_secs(1));
    let mut paused = None;
    loop {
        tokio::select! {
            status = child.wait() => {
                anyhow::ensure!(status?.success(), "FFmpeg could not extract the subtitles");
                break;
            }
            _ = &mut deadline, if paused.is_none() => anyhow::bail!("Subtitle extraction timed out"),
            _ = check.tick() => {
                if background && wanted(dir) {
                    return Ok(false);
                }
                let go = turn.is_first() && (!background || crate::playback::idle(state).await?);
                match paused {
                    None if !go => paused = Some(tokio::time::Instant::now()),
                    Some(since) if go => {
                        let end = deadline.deadline() + since.elapsed();
                        deadline.as_mut().reset(end);
                        paused = None;
                    }
                    _ => continue,
                }
                thelxinoe_playback::background::pause(&child, !go);
            }
        }
    }
    // A file replaced while it was read gives a new version; this one is never used.
    source.validate().await?;
    Ok(true)
}

/// Extracts the subtitles of library files, the most recently added or changed first, one
/// file at a time while nothing plays.
pub async fn run(state: AppState) -> anyhow::Result<()> {
    state.tools.wait_ready().await;
    loop {
        let more = next(&state).await?;
        tokio::time::sleep(Duration::from_secs(if more { 5 } else { 60 })).await;
    }
}

/// Extracts the first library file that has none yet. Returns false when no file is left,
/// or none can be extracted for now.
async fn next(state: &AppState) -> anyhow::Result<bool> {
    if !crate::playback::idle(state).await? {
        return Ok(true);
    }
    let root = root(state);
    for (media, file, generation) in storage::candidates(&state.db).await? {
        let dir = root.join(name(&file, &generation));
        if settled(&dir).await.is_some() {
            continue;
        }
        let source = match crate::playback::source(state, &media, Some(&file)).await {
            Ok(source) if source.generation == generation => source,
            // Changed since it was listed; the next turn lists it again.
            _ => return Ok(true),
        };
        let turn = state.work.join(Rank::Library);
        turn.first().await;
        // Something may have started while it waited.
        if !crate::playback::idle(state).await? {
            return Ok(true);
        }
        return match ensure(state, &source, Some(&turn)).await {
            Ok(_) => Ok(true),
            Err(error) => {
                tracing::warn!(%file, "Subtitle extraction failed: {error:#}");
                // A failure that wasn't recorded, such as missing space or tools, would stop
                // at the same file again; wait before the next attempt.
                Ok(settled(&dir).await.is_some())
            }
        };
    }
    Ok(false)
}

/// Removes, after a day, the extractions of file versions that are gone, the fonts unused for
/// that long, and those a crash left half written.
pub async fn prune(state: &AppState) -> anyhow::Result<()> {
    let keep = storage::current(&state.db)
        .await?
        .into_iter()
        .map(|(source, generation)| name(&source, &generation))
        .collect();
    sweep(&root(state), &keep, DAY).await?;
    expire_fonts(&fonts(state), DAY).await
}
pub(crate) async fn sweep(
    root: &Path,
    keep: &HashSet<String>,
    age: Duration,
) -> anyhow::Result<()> {
    let mut entries = match tokio::fs::read_dir(root).await {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    while let Some(item) = entries.next_entry().await? {
        let meta = item.metadata().await?;
        let old = meta.modified()?.elapsed().unwrap_or_default() >= age;
        if old && !keep.contains(&*item.file_name().to_string_lossy()) {
            if meta.is_dir() {
                tokio::fs::remove_dir_all(item.path()).await?;
            } else {
                tokio::fs::remove_file(item.path()).await?;
            }
        }
    }
    Ok(())
}

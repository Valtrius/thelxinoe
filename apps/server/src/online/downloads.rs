mod folders;
pub(crate) mod relocate;
#[path = "../storage/online/downloads.rs"]
mod storage;

use super::{
    extract,
    network::{self, Refused, Verdict},
    process, sync, tools,
};
use crate::{
    AppState,
    error::{ApiError, Result},
    security,
    work_queue::{Rank, Turn},
};
use anyhow::ensure;
use axum::{
    Json,
    extract::{Path, State},
    http::HeaderMap,
};
pub(crate) use folders::Folders;
use rusqlite::{OptionalExtension, params};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    path::PathBuf,
    time::{Duration, Instant, UNIX_EPOCH},
};
use thelxinoe_core::{Capability, Principal, now};
use thelxinoe_playback::Source;
#[cfg(test)]
mod tests;

pub(crate) async fn authorize(state: &AppState, p: &Principal, video: &str) -> Result<()> {
    super::availability::require_enabled(state, "youtube").await?;
    if !sync::identifier(video, 11) {
        return Err(ApiError::not_found());
    }
    let user = p.user.id.clone();
    let video = video.to_owned();
    let allowed = storage::authorize(user, video, &state.db).await?;
    if !allowed {
        return Err(ApiError::not_found());
    }
    Ok(())
}
pub async fn settings(State(state): State<AppState>, headers: HeaderMap) -> Result<Json<Value>> {
    security::require(&state, &headers, Capability::ManageServer).await?;
    Ok(Json(json!({"enabled":enabled(&state).await?})))
}
pub(super) async fn enabled(state: &AppState) -> anyhow::Result<bool> {
    Ok(
        super::availability::enabled(state, "youtube").await?
            && storage::enabled(&state.db).await?,
    )
}

/// A downloaded file's picture size and frame rate, read from its stored probe.
#[derive(Default)]
pub(super) struct Format {
    pub width: Option<i64>,
    pub height: Option<i64>,
    pub frame_rate: Option<f64>,
}
pub(super) fn format(probe: Option<&str>) -> Format {
    let Some(probe) = probe.and_then(|probe| serde_json::from_str::<Value>(probe).ok()) else {
        return Format::default();
    };
    // Cover art is a still picture, not the video.
    let Some(stream) = probe["streams"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|s| s["codec_type"] == "video" && s["disposition"]["attached_pic"] != 1)
    else {
        return Format::default();
    };
    let rate = |key: &str| {
        stream[key]
            .as_str()
            .and_then(|v| v.split_once('/'))
            .and_then(|(a, b)| Some(a.parse::<f64>().ok()? / b.parse::<f64>().ok()?))
            .filter(|rate| rate.is_finite() && *rate > 0.0)
    };
    Format {
        width: stream["width"].as_i64(),
        height: stream["height"].as_i64(),
        frame_rate: rate("avg_frame_rate").or_else(|| rate("r_frame_rate")),
    }
}

/// The progress kind of a download whose streams yt-dlp is putting together.
const PROCESSING: &str = "processing";

/// A download's state as clients see it: one yt-dlp is putting together is processing.
pub(super) fn client_state<'a>(state: &'a str, media_kind: Option<&str>) -> &'a str {
    if state == "downloading" && media_kind == Some(PROCESSING) {
        PROCESSING
    } else {
        state
    }
}

pub async fn remove(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(video): Path<String>,
) -> Result<Json<Value>> {
    let p = security::principal(&state, &headers).await?;
    authorize(&state, &p, &video).await?;
    let folders = Folders::of(&state.config);
    let user = p.user.id.clone();
    let removed = storage::remove(&state.db, video, folders, user).await?;
    if !removed {
        return Err(ApiError::conflict(
            "This shared download is retained by another user or is playing. Remove it after those uses finish.",
        ));
    }
    state
        .emit(None, "online.download.changed", json!({}))
        .await?;
    Ok(Json(json!({"deleted":true})))
}

pub(super) async fn run_watchlists(state: AppState) -> anyhow::Result<()> {
    loop {
        if maintain_watchlists(&state).await.is_err() {
            tracing::warn!("Watchlist maintenance will retry");
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
}

async fn maintain_watchlists(state: &AppState) -> anyhow::Result<()> {
    if !super::availability::enabled(state, "youtube").await? {
        return Ok(());
    }
    let users = storage::maintain_watchlists_write_youtube_watchlist_items(&state.db).await?;
    for user in users {
        state.emit(Some(user), "youtube.changed", json!({})).await?;
    }
    if !enabled(state).await? {
        return Ok(());
    }
    let candidate = storage::maintain_watchlists_read_youtube_watchlist_items(&state.db).await?;
    if let Some(video) = candidate {
        let Ok(bundle) = tools::ready(state).await else {
            return Ok(());
        };
        storage::maintain_watchlists_write_youtube_media(bundle, video, &state.db).await?;
    }
    Ok(())
}
#[derive(serde::Deserialize)]
pub struct Configuration {
    enabled: bool,
}
pub async fn configure(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(input): Json<Configuration>,
) -> Result<Json<Value>> {
    let p = security::require(&state, &headers, Capability::ManageServer).await?;
    storage::configure(&state.db, input.enabled, p).await?;
    Ok(Json(json!({"enabled":input.enabled})))
}
pub async fn status(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(video): Path<String>,
) -> Result<Json<Value>> {
    let p = security::principal(&state, &headers).await?;
    authorize(&state, &p, &video).await?;
    let enabled = enabled(&state).await?;
    let download = storage::status(&state.db, video).await?;
    Ok(Json(json!({"enabled":enabled,"download":download})))
}
pub async fn request(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(video): Path<String>,
) -> Result<Json<Value>> {
    let p = security::principal(&state, &headers).await?;
    request_for(&state, &p, video).await
}
pub(crate) async fn request_for(
    state: &AppState,
    p: &Principal,
    video: String,
) -> Result<Json<Value>> {
    authorize(state, p, &video).await?;
    if !enabled(state).await? {
        return Err(ApiError::conflict(
            "YouTube downloads are disabled by the administrator",
        ));
    }
    let bundle = tools::ready(state).await?;
    let p = p.clone();
    storage::request_for(bundle, p, &state.db, video).await?;
    Ok(Json(json!({"queued":true})))
}

pub(crate) async fn source(state: &AppState, video: &str) -> Result<Source> {
    let source = storage::source(video.to_owned(), Folders::of(&state.config), &state.db)
        .await?
        .ok_or_else(|| ApiError::conflict("The public download is not ready"))?;
    // An unmounted media disk says nothing about the file, which is back with the disk.
    if !tokio::fs::try_exists(&source.root).await.unwrap_or(false) {
        return Err(ApiError::conflict("Download storage is unavailable"));
    }
    // A copy that is missing or changed on disk can't play; the video streams instead and
    // can be downloaded again.
    if let Err(error) = source.validate().await {
        tracing::warn!(video, %error, "Downloaded copy is unusable");
        storage::invalidate(video.to_owned(), source.generation.clone(), &state.db).await?;
        state
            .emit(None, "online.download.changed", json!({"video_id":video}))
            .await?;
        return Err(ApiError::conflict("The public download is not ready"));
    }
    Ok(source)
}

pub(crate) use storage::{record_state, record_state_at};

pub async fn run(state: AppState) -> anyhow::Result<()> {
    // The exclusive server state lock means a prior downloading owner is gone.
    storage::recover_downloads(&state.db).await?;
    state.tools.wait_ready().await;
    let mut parked = Parked::new();
    loop {
        if enabled(&state).await? {
            next(&state, &mut parked).await?;
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
}

/// Free disk space a download needs to start.
const START_SPACE: u64 = 3 * 1024 * 1024 * 1024;
/// A download is bounded by its progress, not its length, so slow links still finish:
/// yt-dlp reports progress every second while bytes arrive, and reports its retries. While
/// FFmpeg puts the streams together yt-dlp says nothing, and the files it writes show the
/// progress instead; a long video's can take minutes.
const STALLED: Duration = Duration::from_secs(300);
/// A download waiting for space is tried again after this long even when its capacity looks
/// unchanged, for changes `capacity` can't see.
const RECHECK: Duration = Duration::from_secs(300);
/// A failed download is attempted again after each of these delays in turn, in seconds.
/// YouTube's rate limit lasts up to an hour; its bot check can last longer.
const RETRIES: [i64; 5] = [600, 1800, 3600, 3 * 3600, 6 * 3600];
/// Downloads waiting for space, by video: the capacity they last waited at, and when to try
/// them again regardless.
type Parked = HashMap<String, (Capacity, Instant)>;
type Capacity = ([i64; 4], bool);

async fn capacity(state: &AppState) -> anyhow::Result<Capacity> {
    Ok((
        crate::auto_delete::capacity(&state.db).await?,
        fs2::available_space(Folders::of(&state.config).current)
            .is_ok_and(|free| free > START_SPACE),
    ))
}

/// Attempts the next download. One waiting for space is only tried again once the capacity
/// it waits on changes, and a retry that still waits announces nothing.
async fn next(state: &AppState, parked: &mut Parked) -> anyhow::Result<()> {
    if !parked.is_empty() {
        let current = capacity(state).await?;
        parked.retain(|_, (seen, until)| *seen == current && Instant::now() < *until);
    }
    let latest = tools::ready(state).await.ok();
    let job = storage::claim_download(&state.db, parked.keys().cloned().collect(), latest).await?;
    let Some((video, generation, bundle, waiting, retries)) = job else {
        return Ok(());
    };
    let admitted = crate::auto_delete::admit(state, &video, &generation).await;
    let outcome = match &admitted {
        Ok(true) => download(state, &video, &generation, &bundle).await,
        Ok(false) => Ok(("waiting_for_space", None)),
        Err(error) => Err(anyhow::anyhow!("Could not make room: {error:#}")),
    };
    let (status, reason) = match outcome {
        Ok((status, reason)) => {
            if let Some(reason) = &reason {
                tracing::warn!(video, status, "YouTube download failed: {reason}");
            }
            (status, reason)
        }
        Err(error) => {
            tracing::warn!(video, "YouTube download failed: {error:#}");
            ("failed", Some(UNFINISHED.into()))
        }
    };
    if status != "ready" {
        // No playback can reference a generation until it is ready.
        let folder = Folders::of(&state.config).current;
        let path = folder.join(&video).join(&generation);
        if let Ok(root) = folder.canonicalize() {
            let expected = root.join(&video).join(&generation);
            if path.canonicalize().ok().as_ref() == Some(&expected) {
                let _ = tokio::fs::remove_dir_all(&expected).await;
            }
        }
    }
    storage::finish_download(
        status,
        reason,
        video.clone(),
        generation,
        retry(status, retries),
        &state.db,
    )
    .await?;
    if status == "waiting_for_space" {
        parked.insert(
            video.clone(),
            (capacity(state).await?, Instant::now() + RECHECK),
        );
        // A retry that still can't start changed nothing clients see.
        if waiting && matches!(admitted, Ok(false)) {
            return Ok(());
        }
    }
    publish_progress(state, &video).await?;
    state
        .emit(None, "online.download.changed", json!({}))
        .await?;
    Ok(())
}

/// What users are told about a download that ended with `status`. yt-dlp's own words stay
/// private, as they can carry URLs and tokens.
fn reason(status: &str) -> Option<&'static str> {
    match status {
        "failed" => Some("yt-dlp could not download this video"),
        "extractor_authentication_required" => {
            Some("This video cannot be downloaded with public access")
        }
        "unavailable" => Some("This video is unavailable with public access"),
        _ => None,
    }
}
/// What users are told about a download the server itself could not finish.
const UNFINISHED: &str = "The download could not be finished; the server log has the details";

const UNWRITABLE: &str = "The server can't write to its media folder";

/// The delay before a download that ended with `status`, after `retries` retries, is attempted
/// again. A video that is unavailable or needs an account would fail the same way.
fn retry(status: &str, retries: u32) -> Option<i64> {
    match status {
        "failed" | "network_blocked" => RETRIES.get(retries as usize).copied(),
        _ => None,
    }
}

/// Download qualities: the best picture, or the best within a resolution.
pub(super) const QUALITIES: [&str; 5] = ["best", "2160p", "1440p", "1080p", "720p"];

/// yt-dlp's preference among a video's formats: the largest picture within the quality,
/// measured by its short side so portrait videos match, at its highest frame rate. SDR wins
/// only over HDR of the same picture, as some videos reach 8K only in HDR.
fn format_sort(quality: &str) -> String {
    match quality.strip_suffix('p') {
        Some(height) => format!("res:{height},fps,hdr:sdr"),
        None => "res,fps,hdr:sdr".into(),
    }
}

/// yt-dlp's format selection: the best video and audio, in a codec the administrator
/// allows when the video offers one.
fn format_selection(excluded: &[&str]) -> String {
    if excluded.is_empty() {
        return "bv*+ba/b".into();
    }
    let codecs = excluded
        .iter()
        .map(|codec| match *codec {
            "av1" => "av01",
            "vp9" => "vp0?9",
            _ => "avc1|h264",
        })
        .collect::<Vec<_>>()
        .join("|");
    let allowed = format!("[vcodec!~='^({codecs})']");
    format!("bv*{allowed}+ba/b{allowed}/bv*+ba/b")
}

/// What a yt-dlp progress line reports.
#[derive(Debug, PartialEq)]
enum Progress {
    /// The bytes of a stream so far, its size, the seconds left and whether it is the video
    /// or the audio.
    Download((i64, Option<i64>, Option<i64>, &'static str)),
    /// Every stream is downloaded and yt-dlp is putting them together.
    Processing,
}

fn parse_progress(line: &str) -> Option<Progress> {
    let report = line.strip_prefix("THELXINOE_PROGRESS:")?.trim();
    if report == PROCESSING {
        return Some(Progress::Processing);
    }
    let parts = report.split('\t').collect::<Vec<_>>();
    let number = |index: usize| {
        parts
            .get(index)?
            .parse::<f64>()
            .ok()
            .filter(|n| n.is_finite() && *n >= 0.0 && *n < i64::MAX as f64)
            .map(|n| n as i64)
    };
    Some(Progress::Download((
        number(0)?,
        number(1).or_else(|| number(2)),
        number(3),
        if parts.get(4) == Some(&"none") {
            "audio"
        } else {
            "video"
        },
    )))
}

async fn publish_progress(state: &AppState, video: &str) -> anyhow::Result<()> {
    let id = video.to_owned();
    let (progress, users) = storage::publish_progress(id, &state.db).await?;
    if let Some(progress) = progress {
        for user in users {
            state
                .emit(Some(user), "online.download.progress", progress.clone())
                .await?;
        }
    }
    Ok(())
}

/// How an attempt over one address family ended without a video.
enum Failure {
    Space,
    /// yt-dlp gave up, with its failure code and the cause to log.
    Refused {
        code: &'static str,
        cause: &'static str,
    },
    /// yt-dlp stopped without an answer.
    Tool(anyhow::Error),
    Server(anyhow::Error),
}
impl Failure {
    fn verdict(&self) -> Verdict {
        match self {
            Self::Refused { code, .. } => Verdict::of(code),
            Self::Tool(_) => Verdict::Inconclusive,
            Self::Space | Self::Server(_) => Verdict::Final,
        }
    }
}
impl<E: Into<anyhow::Error>> From<E> for Failure {
    fn from(error: E) -> Self {
        Self::Server(error.into())
    }
}

/// The chapters yt-dlp listed, as FFprobe reports those of a file.
fn chapters(listed: &[u8]) -> Value {
    // A video without chapters is listed as `NA`.
    let listed: Vec<Value> = serde_json::from_slice(listed).unwrap_or_default();
    listed
        .iter()
        .filter_map(|chapter| {
            Some(json!({
                "start_time": chapter["start_time"].as_f64()?.to_string(),
                "end_time": chapter["end_time"].as_f64()?.to_string(),
                "tags": {"title": chapter["title"]},
            }))
        })
        .collect()
}

/// Drops a download's files from the page cache, where they would push out other services'
/// memory. Written pages are dropped and the rest start being written, for the next call.
#[cfg(target_os = "linux")]
fn release_cache(files: &[PathBuf]) {
    for file in files {
        // yt-dlp renames and removes its files as it goes.
        if let Ok(file) = std::fs::File::open(file) {
            let _ = rustix::fs::fadvise(&file, 0, None, rustix::fs::Advice::DontNeed);
        }
    }
}
#[cfg(not(target_os = "linux"))]
fn release_cache(_: &[PathBuf]) {}

/// Runs yt-dlp once, publishing its progress.
async fn fetch(
    state: &AppState,
    video: &str,
    generation: &str,
    yt_dlp: &std::path::Path,
    args: &[std::ffi::OsString],
    directory: &std::path::Path,
) -> std::result::Result<(), Failure> {
    let (progress_tx, mut progress_rx) = tokio::sync::mpsc::channel(16);
    let activity = process::Activity::new(STALLED);
    #[cfg(unix)]
    let (program, args) = {
        let mut nice = vec!["-n".into(), "15".into(), yt_dlp.into()];
        nice.extend_from_slice(args);
        (std::path::Path::new("nice"), nice)
    };
    #[cfg(not(unix))]
    let (program, args) = (yt_dlp, args);
    let execution = process::run_progress(
        state.tools.temporary()?,
        program,
        &args,
        &activity,
        Duration::MAX,
        1024 * 1024,
        Some(progress_tx),
    );
    tokio::pin!(execution);
    let mut interval = tokio::time::interval(Duration::from_secs(2));
    // Taken once yt-dlp starts putting the streams together.
    let mut turn: Option<Turn> = None;
    // The download's files, with their sizes and change times, as last seen.
    let mut files = Vec::new();
    // A busy disk can hold a release up, and the next waits for it.
    let mut release: Option<tokio::task::JoinHandle<()>> = None;
    let output = loop {
        tokio::select! {
            result=&mut execution => break result.map_err(Failure::Tool)?,
            Some(line)=progress_rx.recv()=> {
                let id=video.to_owned(); let version=generation.to_owned();
                let changed=match parse_progress(&line) {
                    Some(Progress::Download(progress))=>storage::save_progress(&state.db, id, version, progress).await?,
                    Some(Progress::Processing)=>{
                        let turn=turn.get_or_insert_with(||state.work.join(Rank::YouTube));
                        activity.pause(!turn.is_first());
                        storage::save_processing(&state.db, id, version).await?
                    }
                    None=>0,
                };
                if changed==1 {publish_progress(state, video).await?;}
            }
            _=interval.tick()=> {
                if let Some(turn)=&turn {activity.pause(!turn.is_first());}
                let video=video.to_owned();
                let generation=generation.to_owned();
                let interested=storage::has_interest(&state.db, video, generation).await?;
                if !interested||!enabled(state).await? {return Err(anyhow::anyhow!("Download cancelled after its interest or permission changed").into());}
                if fs2::available_space(directory)?<=1024*1024*1024 {return Err(Failure::Space);}
                let mut seen=Vec::new();
                let mut entries=tokio::fs::read_dir(directory).await?;
                while let Some(entry)=entries.next_entry().await? {
                    // yt-dlp renames and removes its files as it goes.
                    let metadata=match tokio::fs::symlink_metadata(entry.path()).await {
                        Err(error) if error.kind()==std::io::ErrorKind::NotFound=>continue,
                        metadata=>metadata?,
                    };
                    // A NAS keeps its own folders beside media, such as Synology's @eaDir.
                    if metadata.is_dir() {continue;}
                    if !metadata.is_file() {return Err(anyhow::anyhow!("Unexpected download output").into());}
                    seen.push((entry.file_name(),metadata.len(),metadata.modified().ok()));
                }
                if release.as_ref().is_none_or(|release| release.is_finished()) {
                    let paths=seen.iter().map(|(name,..)|directory.join(name)).collect::<Vec<_>>();
                    release=Some(tokio::task::spawn_blocking(move||release_cache(&paths)));
                }
                seen.sort();
                if seen!=files {files=seen;activity.record();}
            }
        }
    };
    if output.success {
        return Ok(());
    }
    Err(Failure::Refused {
        code: extract::failure(&output.stderr),
        cause: extract::cause(&output.stderr),
    })
}

async fn download(
    state: &AppState,
    video: &str,
    generation: &str,
    bundle: &str,
) -> anyhow::Result<(&'static str, Option<String>)> {
    state
        .emit(None, "online.download.changed", json!({}))
        .await?;
    let budget = crate::auto_delete::budget(&state.db, video.to_owned()).await?;
    let quality = super::storage::configuration(&state.db).await?.3;
    let selection = format_selection(&super::excluded_codecs(state).await?);
    let mut bundle: tools::OnlineSnapshot = serde_json::from_str(bundle)?;
    state.tools.runtime.restore_online(&mut bundle)?;
    tools::verify(&bundle.ffmpeg).await?;
    tools::verify(&bundle.ffprobe).await?;
    tools::verify(&bundle.yt_dlp).await?;
    tools::verify(&bundle.deno).await?;
    let folders = Folders::of(&state.config);
    let directory = folders.current.join(video).join(generation);
    if let Err(error) = tokio::fs::create_dir_all(&directory).await {
        tracing::warn!(directory = %directory.display(), %error, "The download folder can't be created");
        return Ok(("failed", Some(UNWRITABLE.into())));
    }
    let directory = directory.canonicalize()?;
    if fs2::available_space(&directory)? <= START_SPACE {
        return Ok(("waiting_for_space", None));
    }
    let target = directory.join("media.mp4");
    let listed = directory.join("chapters.json");
    let families = network::families(state).await?;
    let attempt = network::attempt(state, families, Failure::verdict, |family| {
        let mut args = extract::arguments(&bundle, video, family);
        args.truncate(args.len() - 4); // replace metadata output flags and canonical URL
        args.extend(
            [
                "--progress",
                "--newline",
                "--progress-delta",
                "1",
                "--progress-template",
                "download:THELXINOE_PROGRESS:%(progress.downloaded_bytes)s\t%(progress.total_bytes)s\t%(progress.total_bytes_estimate)s\t%(progress.eta)s\t%(info.vcodec)s\t%(info.acodec)s",
                "--no-warnings",
                "--no-simulate",
                "--match-filter",
                "!is_live",
                "--merge-output-format",
                "mp4",
                // yt-dlp asks FFmpeg to move the index to the front, which writes the whole
                // file a second time; clients read it from the end as well.
                "--postprocessor-args",
                "Merger+ffmpeg_o:-movflags -faststart",
                // Embedding the chapters would rewrite the file too, so the probe keeps them.
                "--print-to-file",
                "after_move:%(chapters)j",
            ]
            .map(Into::into),
        );
        args.push(listed.clone().into_os_string());
        args.push("--ffmpeg-location".into());
        args.push(bundle.ffmpeg.path.clone().into_os_string());
        args.extend([
            "--progress-template".into(),
            format!("postprocess:THELXINOE_PROGRESS:{PROCESSING}").into(),
        ]);
        args.extend(["-f".into(), selection.clone().into()]);
        args.extend(["--format-sort".into(), format_sort(&quality).into()]);
        if let Some(budget) = budget {
            args.extend(["--max-filesize".into(), budget.to_string().into()]);
        }
        args.push("-o".into());
        args.push(target.clone().into_os_string());
        args.extend([
            "--".into(),
            format!("https://www.youtube.com/watch?v={video}").into(),
        ]);
        let (yt_dlp, directory) = (&bundle.yt_dlp.path, &directory);
        async move {
            let result = fetch(state, video, generation, yt_dlp, &args, directory).await;
            let cause = match &result {
                Ok(()) | Err(Failure::Space) => return result,
                Err(Failure::Refused { cause, .. }) => (*cause).into(),
                Err(Failure::Tool(error) | Failure::Server(error)) => format!("{error:#}"),
            };
            tracing::warn!(
                video,
                family = family.as_str(),
                cause,
                "YouTube download attempt failed"
            );
            result
        }
    });
    match attempt.await {
        Ok(_) => {}
        // Other downloads would meet the same network, so the queue waits with this one.
        Err(Refused::Network(barrier)) => {
            return Ok(("network_blocked", Some(barrier.to_string())));
        }
        Err(Refused::Attempt(Failure::Space)) => return Ok(("waiting_for_space", None)),
        Err(Refused::Attempt(Failure::Refused { code, .. })) => {
            let status = match code {
                "extraction_failed" => "failed",
                status => status,
            };
            return Ok((status, reason(status).map(Into::into)));
        }
        Err(Refused::Attempt(Failure::Tool(error) | Failure::Server(error))) => return Err(error),
    }
    let metadata = tokio::fs::metadata(&target).await?;
    let probe = process::run(
        state.tools.temporary()?,
        &bundle.ffprobe.path,
        &[
            "-v".into(),
            "error".into(),
            "-show_format".into(),
            "-show_streams".into(),
            "-of".into(),
            "json".into(),
            target.clone().into_os_string(),
        ],
        Duration::from_secs(30),
        1024 * 1024,
    )
    .await?;
    ensure!(probe.success, "Downloaded media probe failed");
    let mut value: Value = serde_json::from_slice(&probe.stdout)?;
    value["chapters"] = chapters(&tokio::fs::read(&listed).await?);
    tokio::fs::remove_file(&listed).await?;
    let duration = value["format"]["duration"]
        .as_str()
        .and_then(|s| s.parse::<f64>().ok())
        .unwrap_or(0.0);
    ensure!(
        duration.is_finite() && duration > 0.0,
        "Download has no playable duration"
    );
    let video = video.to_owned();
    let generation = generation.to_owned();
    Ok(
        if storage::publish_download(
            target, metadata, value, video, generation, folders, &state.db,
        )
        .await?
        {
            ("ready", None)
        } else {
            ("waiting_for_space", None)
        },
    )
}

use crate::{
    Options, RemoteSource, Source,
    hardware::{PROGRESS, Watch},
};
use anyhow::{Context, Result, bail};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    process::Stdio,
    sync::Arc,
    time::Duration,
};
use thelxinoe_tools::{MediaTools, Runtime};
use tokio::{
    process::{Child, Command},
    sync::{Mutex, OwnedSemaphorePermit, Semaphore},
};

struct Running {
    encoding: crate::Encoding,
    _tools: MediaTools,
    _slot: OwnedSemaphorePermit,
    child: Child,
    watch: Watch,
    hardware: bool,
    /// A live stream, whose session ends with its conversion.
    live: bool,
    directory: PathBuf,
    revision: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunHandle {
    pub session: String,
    pub revision: String,
}
#[derive(Clone, Copy, Debug)]
pub enum CleanupReason {
    Inactive,
    ProcessFailed,
    /// The GPU failed; the playback session transcodes in software from its next start.
    HardwareFailed,
    CacheUnreadable,
    CacheLimit,
}
pub struct StoppedRun {
    pub handle: RunHandle,
    pub reason: CleanupReason,
}
enum Input<'a> {
    Local(&'a Source),
    Remote {
        source: &'a RemoteSource,
        probe: &'a serde_json::Value,
        audio_codec: Option<&'a str>,
    },
}
pub struct Pipelines {
    pub(crate) scanner: Arc<crate::cache::Scanner>,
    pub(crate) tools: Runtime,
    root: PathBuf,
    running: Mutex<HashMap<String, Running>>,
    pub(crate) slots: Arc<Semaphore>,
    vod: crate::vod::VodCache,
    pub(crate) hardware: Arc<crate::hardware::Hardware>,
}
impl Pipelines {
    pub async fn open(cache: &Path, tools: Runtime) -> Result<Self> {
        let root = cache.join("playback");
        // Only our dedicated cache subtree is disposable. No media/state paths enter it.
        if root.exists() {
            tokio::fs::remove_dir_all(&root).await?;
        }
        tokio::fs::create_dir_all(&root).await?;
        let slots = Arc::new(Semaphore::new(4));
        let scanner = Arc::new(crate::cache::Scanner::default());
        let hardware = Arc::new(crate::hardware::Hardware::default());
        let vod = crate::vod::VodCache::open(
            &root,
            &cache.join("keyframes"),
            slots.clone(),
            tools.clone(),
            scanner.clone(),
            hardware.clone(),
        )
        .await?;
        Ok(Self {
            scanner,
            tools,
            root,
            running: Mutex::new(HashMap::new()),
            slots,
            vod,
            hardware,
        })
    }
    /// Whether new video transcodes may use the probed GPU.
    pub fn use_hardware(&self, enabled: bool) {
        self.hardware.enable(enabled);
    }
    pub fn hardware(&self) -> crate::HardwareStatus {
        self.hardware.status()
    }
    /// Finds the GPU transcodes use, replacing the previous finding.
    pub async fn probe_hardware(&self) -> crate::HardwareStatus {
        self.hardware
            .probe(self.tools.media(), &self.root.join("hardware-probe"))
            .await
    }
    pub async fn start(
        &self,
        id: &str,
        source: &Source,
        options: &Options,
        mode: &str,
        start: f64,
    ) -> Result<(String, f64)> {
        source.validate().await?;
        let tools = self.tools.media()?;
        let encoding = crate::Encoding::for_mode(source, options, mode)?;
        let timeline_start = if !encoding.video && start > 0.0 && source.video_codec().is_some() {
            keyframe_start(source, start, &tools).await?
        } else {
            start
        };
        self.start_input(
            id,
            Input::Local(source),
            options,
            encoding,
            timeline_start,
            tools,
            true,
        )
        .await
    }
    /// A rolling HLS window of a live stream, from its current position.
    pub async fn start_remote(
        &self,
        id: &str,
        source: &RemoteSource,
        probe: &serde_json::Value,
        options: &Options,
        decision: &crate::Decision,
    ) -> Result<(String, f64)> {
        source.validate()?;
        if !source.live {
            bail!("Recorded online media plays from its original files");
        }
        let tools = self.tools.media()?;
        self.start_input(
            id,
            Input::Remote {
                source,
                probe,
                audio_codec: decision.audio_codec.as_deref(),
            },
            options,
            decision.encoding,
            0.0,
            tools,
            true,
        )
        .await
    }
    #[allow(clippy::too_many_arguments)]
    async fn start_input(
        &self,
        id: &str,
        input: Input<'_>,
        options: &Options,
        encoding: crate::Encoding,
        timeline_start: f64,
        tools: MediaTools,
        gpu: bool,
    ) -> Result<(String, f64)> {
        let mut running = self.running.lock().await;
        if let Some(mut old) = running.remove(id) {
            // A seek can come before maintenance notices the failed GPU.
            let failed = old
                .child
                .try_wait()
                .ok()
                .flatten()
                .is_some_and(|s| !s.success());
            if old.hardware && failed && old.watch.gpu_failed(true).await {
                self.hardware.failed(id, &old.watch.cause().await);
            }
            let _ = old.child.kill().await;
            let _ = tokio::fs::remove_dir_all(old.directory).await;
        }
        let hardware = gpu
            .then(|| self.hardware.accelerator(id))
            .flatten()
            .filter(|_| encoding.video && encoding.subtitle.is_none());
        if running.len() >= 4 {
            bail!(
                "All four remux and transcode slots are busy; try direct play or wait for a playback session to finish"
            );
        }
        let slot = self
            .slots
            .clone()
            .try_acquire_owned()
            .context("All four remux and transcode slots are busy")?;
        if fs2::available_space(&self.root)? < 1024 * 1024 * 1024 {
            bail!("Remuxing and transcoding require at least 1 GB of free cache space");
        }
        let revision = uuid::Uuid::new_v4().to_string();
        let directory = self.root.join(&revision);
        tokio::fs::create_dir(&directory).await?;
        // Publish online streams sooner, retaining the two-minute live window.
        let online = matches!(input, Input::Remote { .. });
        let segment_seconds = if online { "2" } else { "6" };
        tools.ffmpeg.verify_unchanged().await?;
        let probe = match &input {
            Input::Local(source) => &source.probe,
            Input::Remote { probe, .. } => *probe,
        };
        let mut args = encoding.args(options, probe, hardware.as_ref())?;
        if let (Input::Local(_), Some(subtitle)) = (&input, encoding.subtitle) {
            let filter = args
                .output
                .iter()
                .position(|arg| arg == "-vf")
                .context("Burning a subtitle requires a video transcode")?;
            args.output[filter] = "-filter_complex".into();
            args.output[filter + 1] = crate::burn_graph(
                &args.output[filter + 1],
                subtitle,
                burn_preroll(timeline_start),
            );
        }
        let mut command = Command::new(&tools.ffmpeg.path);
        if let Input::Remote { source, .. } = &input {
            // FFREPORT may otherwise write signed upstream addresses to disk.
            command.env_remove("FFREPORT");
            command.args([
                "-hide_banner",
                "-loglevel",
                "level+warning",
                "-nostdin",
                "-y",
            ]);
            command.args(PROGRESS);
            command.args(&args.input);
            for address in std::iter::once(&source.video).chain(source.audio.iter()) {
                command.args(source.network_args()).args([
                    "-rw_timeout",
                    "15000000",
                    "-i",
                    address,
                ]);
            }
            command.args([
                "-map",
                "0:v:0",
                "-map",
                if source.audio.is_some() {
                    "1:a:0"
                } else {
                    "0:a:0?"
                },
            ]);
        } else if let Input::Local(source) = &input {
            command.args([
                "-hide_banner",
                "-loglevel",
                "level+warning",
                "-nostdin",
                "-y",
            ]);
            command.args(PROGRESS);
            let audio = if encoding.subtitle.is_some() {
                // The burn graph paces itself. Its input starts earlier to read a subtitle that
                // already shows at the start; the audio comes from an exact seek, which copied
                // audio keeps only from the seek on, not from the keyframe before it.
                command
                    .args(["-ss"])
                    .arg((timeline_start - burn_preroll(timeline_start)).to_string())
                    .args(["-seek_timestamp", "1"])
                    .args(&args.input)
                    .arg("-i")
                    .arg(&source.path)
                    .args(["-readrate", "1", "-ss", &timeline_start.to_string()])
                    .args(["-seek_timestamp", "1", "-i"])
                    .arg(&source.path)
                    .args(["-map", "[video]", "-copypriorss", "0"]);
                1
            } else {
                command
                    .args([
                        "-readrate",
                        "1",
                        "-ss",
                        &timeline_start.to_string(),
                        "-seek_timestamp",
                        "1",
                    ])
                    .args(&args.input)
                    .arg("-i")
                    .arg(&source.path);
                if source.video_codec().is_some() {
                    command.args(["-map", "0:v:0"]);
                }
                0
            };
            command.args(["-map"]).arg(
                options
                    .audio
                    .map(|n| format!("{audio}:{n}"))
                    .unwrap_or_else(|| format!("{audio}:a:0?")),
            );
        }
        command.args(["-sn", "-dn", "-map_metadata", "-1"]);
        command.args(&args.output);
        if encoding.video {
            command.args([
                "-force_key_frames",
                &format!("expr:gte(t,n_forced*{segment_seconds})"),
            ]);
        }
        let fragmented = options
            .capabilities
            .hls_container
            .as_deref()
            .map(|c| c == "mp4")
            .unwrap_or(
                (online && !encoding.video && !encoding.audio)
                    || options.capabilities.supported_media.is_some(),
            );
        if fragmented {
            let copied_aac = !encoding.audio
                && match &input {
                    Input::Remote { audio_codec, .. } => *audio_codec == Some("aac"),
                    Input::Local(source) => source.probe["streams"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .find(|s| {
                            s["codec_type"] == "audio"
                                && options.audio.is_none_or(|n| s["index"].as_i64() == Some(n))
                        })
                        .is_some_and(|s| s["codec_name"] == "aac"),
                };
            if copied_aac {
                command.args(["-bsf:a", "aac_adtstoasc"]);
            }
            command.args([
                "-hls_segment_type",
                "fmp4",
                "-hls_fmp4_init_filename",
                "init.mp4",
                // Browsers ignore edit lists in fragmented MP4, so a track that
                // starts later must carry its start in its fragment decode times.
                "-hls_segment_options",
                "movflags=+frag_discont",
            ]);
        }
        command
            .args([
                "-avoid_negative_ts",
                "make_zero",
                "-f",
                "hls",
                "-hls_time",
                segment_seconds,
                "-hls_list_size",
                if online { "60" } else { "20" },
                "-hls_delete_threshold",
                "2",
                "-hls_flags",
                "delete_segments+independent_segments+temp_file",
                "-hls_segment_filename",
            ])
            .arg(directory.join(if fragmented {
                "segment-%06d.m4s"
            } else {
                "segment-%06d.ts"
            }))
            .arg(directory.join("index.m3u8"))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        #[cfg(windows)]
        command.creation_flags(0x08000000);
        let mut child = command.spawn().context("Start FFmpeg remux or transcode")?;
        let watch = Watch::new(&mut child);
        running.insert(
            id.to_owned(),
            Running {
                encoding,
                _tools: tools.clone(),
                _slot: slot,
                child,
                watch: watch.clone(),
                hardware: hardware.is_some(),
                live: online,
                directory: directory.clone(),
                revision: revision.clone(),
            },
        );
        drop(running);
        let mut exited = None;
        for _ in 0..200 {
            if tokio::fs::try_exists(directory.join("index.m3u8")).await? {
                return Ok((revision, timeline_start));
            }
            {
                let mut runs = self.running.lock().await;
                let Some(run) = runs.get_mut(id) else {
                    bail!("Playback was stopped");
                };
                if run.revision != revision {
                    bail!("Playback was superseded");
                }
                exited = run.child.try_wait()?;
                if exited.is_some() {
                    break;
                }
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        self.stop_revision(&RunHandle {
            session: id.to_owned(),
            revision,
        })
        .await;
        if hardware.is_some() && watch.gpu_failed(exited.is_some()).await {
            self.hardware.failed(
                id,
                &if exited.is_some() {
                    watch.cause().await
                } else {
                    "No frame within 20 seconds".into()
                },
            );
            return Box::pin(self.start_input(
                id,
                input,
                options,
                encoding,
                timeline_start,
                tools,
                false,
            ))
            .await;
        }
        bail!("FFmpeg could not prepare playback within 20 seconds")
    }
    pub async fn start_vod(
        &self,
        id: &str,
        source: &Source,
        options: &Options,
        mode: &str,
    ) -> Result<(String, f64)> {
        Ok((self.vod.start(id, source, options, mode).await?, 0.0))
    }
    pub async fn start_remote_vod(
        &self,
        id: &str,
        source: &RemoteSource,
        probe: &Source,
        options: &Options,
        decision: &crate::Decision,
    ) -> Result<(String, f64)> {
        Ok((
            self.vod
                .start_remote(id, source, probe, options, decision)
                .await?,
            0.0,
        ))
    }
    pub async fn file(&self, id: &str, revision: &str, name: &str) -> Result<Option<PathBuf>> {
        let valid = name == "index.m3u8"
            || name == "init.mp4"
            || (name.starts_with("segment-")
                && ((name.ends_with(".ts") && name.len() == 17)
                    || (name.ends_with(".m4s") && name.len() == 18))
                && name[8..14].bytes().all(|v| v.is_ascii_digit()));
        let valid = valid
            || (name.starts_with("init-")
                && name.ends_with(".mp4")
                && name.len() == 15
                && name[5..11].bytes().all(|v| v.is_ascii_digit()));
        if !valid {
            return Ok(None);
        }
        if let Some(path) = self.vod.file(id, revision, name).await? {
            return Ok(Some(path));
        }
        Ok(self
            .running
            .lock()
            .await
            .get(id)
            .filter(|run| run.revision == revision)
            .map(|run| run.directory.join(name)))
    }
    pub async fn stop(&self, id: &str) {
        self.hardware.forget(id);
        self.vod.stop(id).await;
        if let Some(mut run) = self.running.lock().await.remove(id) {
            let _ = run.child.kill().await;
            let _ = tokio::fs::remove_dir_all(run.directory).await;
        }
    }
    pub async fn runs(&self) -> Vec<RunHandle> {
        let mut runs = self
            .running
            .lock()
            .await
            .iter()
            .map(|(id, run)| RunHandle {
                session: id.clone(),
                revision: run.revision.clone(),
            })
            .collect::<Vec<_>>();
        runs.extend(self.vod.runs().await);
        runs
    }
    pub async fn encoding(&self, handle: &RunHandle) -> Option<crate::Encoding> {
        if let Some(encoding) = self
            .running
            .lock()
            .await
            .get(&handle.session)
            .filter(|run| run.revision == handle.revision)
            .map(|run| run.encoding)
        {
            return Some(encoding);
        }
        self.vod.encoding(handle).await
    }
    pub async fn has_newer_run(&self, handle: &RunHandle) -> bool {
        self.runs()
            .await
            .iter()
            .any(|run| run.session == handle.session && run.revision != handle.revision)
    }
    pub async fn stop_revision(&self, handle: &RunHandle) -> bool {
        let vod = self.vod.stop_revision(handle).await;
        let run = {
            let mut runs = self.running.lock().await;
            if runs
                .get(&handle.session)
                .is_some_and(|run| run.revision == handle.revision)
            {
                runs.remove(&handle.session)
            } else {
                None
            }
        };
        if let Some(mut run) = run {
            let _ = run.child.kill().await;
            let _ = tokio::fs::remove_dir_all(run.directory).await;
            true
        } else {
            vod
        }
    }
    pub async fn maintain(
        &self,
        candidates: &[RunHandle],
        active: &[String],
    ) -> Result<Vec<StoppedRun>> {
        let mut runs = self.running.lock().await;
        let mut stop = Vec::new();
        let mut total = 0u64;
        let low = fs2::available_space(&self.root)? < 512 * 1024 * 1024;
        for (id, run) in runs.iter_mut() {
            let handle = RunHandle {
                session: id.clone(),
                revision: run.revision.clone(),
            };
            if !candidates.contains(&handle) {
                continue;
            }
            let size = match self.scanner.usage(&run.directory).await {
                Ok(size) => size,
                Err(error) => {
                    tracing::warn!(session = %id, revision = %run.revision, %error, "Stopping playback with unreadable disposable cache");
                    stop.push(StoppedRun {
                        handle,
                        reason: CleanupReason::CacheUnreadable,
                    });
                    continue;
                }
            };
            total += size;
            let failed = run
                .child
                .try_wait()?
                .is_some_and(|status| !status.success());
            if !active.contains(id)
                || failed
                || low
                || size > 768 * 1024 * 1024
                || total > 2 * 1024 * 1024 * 1024
            {
                // A live stream can't restart where it stopped, so its session ends either way.
                let reason = if !active.contains(id) {
                    self.hardware.forget(id);
                    CleanupReason::Inactive
                } else if failed && run.hardware && !run.live && run.watch.gpu_failed(true).await {
                    self.hardware.failed(id, &run.watch.cause().await);
                    CleanupReason::HardwareFailed
                } else if failed {
                    CleanupReason::ProcessFailed
                } else {
                    CleanupReason::CacheLimit
                };
                stop.push(StoppedRun { handle, reason });
            }
        }
        for stopped in &stop {
            if let Some(mut run) = runs.remove(&stopped.handle.session) {
                let _ = run.child.kill().await;
                let _ = tokio::fs::remove_dir_all(run.directory).await;
            }
        }
        drop(runs);
        stop.extend(
            self.vod
                .maintain(
                    candidates,
                    active,
                    (2u64 * 1024 * 1024 * 1024).saturating_sub(total),
                )
                .await?,
        );
        Ok(stop)
    }
}

/// The seconds a transcode that burns in a subtitle reads before `start`. A seek starts the
/// demuxer at the keyframe before its position, so a subtitle whose packet comes earlier, though
/// still showing, is never read.
fn burn_preroll(start: f64) -> f64 {
    start.min(10.0)
}

#[cfg(test)]
impl Pipelines {
    /// Ends a playback session's transcode as if the GPU ran it and FFmpeg logged `error` first.
    pub(crate) async fn end_gpu_run(&self, id: &str, error: &str) {
        let mut runs = self.running.lock().await;
        let run = runs.get_mut(id).unwrap();
        run.hardware = true;
        run.watch.feed(error);
        run.child.kill().await.unwrap();
    }
    pub(crate) async fn uses_gpu(&self, id: &str) -> Option<bool> {
        self.running.lock().await.get(id).map(|run| run.hardware)
    }
}

async fn keyframe_start(source: &Source, position: f64, tools: &MediaTools) -> Result<f64> {
    tools.ffprobe.verify_unchanged().await?;
    let mut command = Command::new(&tools.ffprobe.path);
    command
        .args([
            "-skip_frame",
            "nokey",
            "-read_intervals",
            &format!("{}%+60", (position - 30.0).max(0.0)),
            "-show_frames",
            "-show_entries",
            "frame=best_effort_timestamp_time",
            "-v",
            "error",
            "-select_streams",
            "v:0",
            "-of",
            "json",
        ])
        .arg(&source.path)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    #[cfg(windows)]
    command.creation_flags(0x08000000);
    let output = tokio::time::timeout(Duration::from_secs(10), command.output()).await??;
    if !output.status.success() || output.stdout.len() > 1024 * 1024 {
        bail!("Unable to locate a safe keyframe for seeking");
    }
    let frames: serde_json::Value = serde_json::from_slice(&output.stdout)?;
    frames["frames"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|f| {
            f["best_effort_timestamp_time"]
                .as_str()?
                .parse::<f64>()
                .ok()
        })
        .filter(|t| t.is_finite() && *t >= 0.0 && *t <= position + 0.001)
        .max_by(f64::total_cmp)
        .context("No keyframe was found before the requested position")
}

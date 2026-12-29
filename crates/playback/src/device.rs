//! Files a device keeps: a whole remux or transcode, written as one MP4.
use crate::{
    Accelerator, Encoding, Options, Pipelines, Source,
    background::{self, Disk},
    hardware::{PROGRESS, Watch},
};
use anyhow::{Context, Result, anyhow, bail};
use std::{
    path::Path,
    process::Stdio,
    time::{Duration, Instant},
};

/// Free space a conversion leaves on the server beyond what it writes.
const SPARE: u64 = 1024 * 1024 * 1024;
/// How long FFmpeg may go without writing media before it is taken as stuck.
const STALLED: Duration = Duration::from_secs(5 * 60);

impl Pipelines {
    /// Writes `source`, as `mode` converts it for `options`, to the MP4 file `output`: its video
    /// and the chosen audio track. `progress` hears the media seconds written so
    /// far, and the conversion pauses while it answers false. A transcode runs on the GPU when
    /// it can, and again in software if the GPU fails it. It takes one of the conversion slots playback shares, waiting for one to free up.
    pub async fn convert_for_device(
        &self,
        key: &str,
        source: &Source,
        options: &Options,
        mode: &str,
        output: &Path,
        progress: &(dyn Fn(f64) -> bool + Send + Sync),
    ) -> Result<()> {
        source.validate().await?;
        let encoding = Encoding::for_mode(source, options, mode)?;
        let _slot = self.slots.clone().acquire_owned().await?;
        let root = output.parent().context("A device copy needs a directory")?;
        // A transcode writes at its own rate, whatever the source's.
        let expected = if encoding.video {
            let rate = u64::from(crate::conversion_rate(options, &source.probe)?) + 192_000;
            (source.duration() * rate as f64 / 8.0) as u64
        } else {
            source.size
        };
        if fs2::available_space(root)? < expected + SPARE {
            bail!("The server doesn't have the free space to prepare this copy");
        }
        let hardware = self
            .hardware
            .accelerator(key)
            .filter(|_| encoding.video && encoding.subtitle.is_none());
        let result = match self
            .convert(
                source,
                options,
                encoding,
                hardware.as_ref(),
                output,
                progress,
            )
            .await
        {
            Err((cause, true)) if hardware.is_some() => {
                self.hardware.failed(key, &cause.to_string());
                self.convert(source, options, encoding, None, output, progress)
                    .await
                    .map_err(|(cause, _)| cause)
            }
            result => result.map_err(|(cause, _)| cause),
        };
        self.hardware.forget(key);
        result
    }

    /// One FFmpeg run of `convert_for_device`; a failure says whether the GPU caused it.
    async fn convert(
        &self,
        source: &Source,
        options: &Options,
        encoding: Encoding,
        hardware: Option<&Accelerator>,
        output: &Path,
        progress: &(dyn Fn(f64) -> bool + Send + Sync),
    ) -> std::result::Result<(), (anyhow::Error, bool)> {
        let failed = |error: anyhow::Error| (error, false);
        let tools = self.tools.media().map_err(failed)?;
        tools.ffmpeg.verify_unchanged().await.map_err(failed)?;
        let args = encoding
            .args(options, &source.probe, hardware)
            .map_err(failed)?;
        let mut command = background::command(&tools.ffmpeg.path, Disk::Low);
        command
            .args([
                "-hide_banner",
                "-loglevel",
                "level+warning",
                "-nostdin",
                "-y",
            ])
            .args(PROGRESS)
            .args(&args.input)
            .arg("-i")
            .arg(&source.path);
        if source.video_codec().is_some() {
            command.args(["-map", "0:v:0"]);
        }
        command.arg("-map").arg(
            options
                .audio
                .map_or_else(|| "0:a:0?".to_owned(), |n| format!("0:{n}")),
        );
        command
            .args(["-sn", "-dn", "-map_metadata", "-1"])
            .args(&args.output);
        // Apple's players only take HEVC in MP4 under this tag.
        if !encoding.video && source.video_codec() == Some("hevc") {
            command.args(["-tag:v", "hvc1"]);
        }
        // Devices play a copy once it is whole, so the index stays at the end: moving it would
        // rewrite the file without any media progress.
        command
            .args(["-avoid_negative_ts", "make_zero", "-f", "mp4"])
            .arg(output)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let mut child = command
            .spawn()
            .context("Start FFmpeg for a device copy")
            .map_err(failed)?;
        let watch = Watch::new(&mut child);
        let root = output.parent().unwrap_or(output);
        let (mut written, mut moved) = (0.0, Instant::now());
        let mut paused = false;
        let status = loop {
            tokio::select! {
                status = child.wait() => break status.map_err(|e| failed(e.into()))?,
                () = tokio::time::sleep(Duration::from_secs(1)) => {
                    let seconds = watch.seconds();
                    if progress(seconds) == paused {
                        paused = !paused;
                        background::pause(&child, paused);
                    }
                    if paused {
                        moved = Instant::now();
                        continue;
                    }
                    if seconds > written {
                        (written, moved) = (seconds, Instant::now());
                    }
                    // Other conversions share the disk; this one stops before filling it.
                    let full = fs2::available_space(root).is_ok_and(|free| free < SPARE / 2);
                    if full || moved.elapsed() > STALLED {
                        let _ = child.kill().await;
                        return Err((
                            anyhow!(if full {
                                "The server ran out of free space preparing this copy"
                            } else {
                                "FFmpeg stopped writing this copy"
                            }),
                            !full && hardware.is_some(),
                        ));
                    }
                }
            }
        };
        if status.success() {
            return Ok(());
        }
        let gpu = hardware.is_some() && watch.gpu_failed(true).await;
        Err((anyhow!(watch.cause().await), gpu))
    }
}

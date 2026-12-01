//! Files a device keeps: a whole remux or transcode, written as one MP4.
use crate::{
    Accelerator, Encoding, Options, Pipelines, Source,
    hardware::{PROGRESS, Watch},
};
use anyhow::{Context, Result, anyhow};
use std::{path::Path, process::Stdio, time::Duration};
use tokio::process::Command;

impl Pipelines {
    /// Writes `source`, as `mode` converts it for `options`, to the MP4 file `output`: its video
    /// and the chosen audio track. `progress` hears the media seconds written so far. A
    /// transcode runs on the GPU when it can, and again in software if the GPU fails it.
    pub async fn convert_for_device(
        &self,
        key: &str,
        source: &Source,
        options: &Options,
        mode: &str,
        output: &Path,
        progress: &(dyn Fn(f64) + Send + Sync),
    ) -> Result<()> {
        source.validate().await?;
        let encoding = Encoding::for_mode(source, options, mode)?;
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
        progress: &(dyn Fn(f64) + Send + Sync),
    ) -> std::result::Result<(), (anyhow::Error, bool)> {
        let failed = |error: anyhow::Error| (error, false);
        let tools = self.tools.media().map_err(failed)?;
        tools.ffmpeg.verify_unchanged().await.map_err(failed)?;
        let args = encoding
            .args(options, &source.probe, hardware)
            .map_err(failed)?;
        let mut command = Command::new(&tools.ffmpeg.path);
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
        command
            .args([
                "-avoid_negative_ts",
                "make_zero",
                "-movflags",
                "+faststart",
                "-f",
                "mp4",
            ])
            .arg(output)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        #[cfg(windows)]
        command.creation_flags(0x08000000);
        let mut child = command
            .spawn()
            .context("Start FFmpeg for a device copy")
            .map_err(failed)?;
        let watch = Watch::new(&mut child);
        let status = loop {
            tokio::select! {
                status = child.wait() => break status.map_err(|e| failed(e.into()))?,
                () = tokio::time::sleep(Duration::from_secs(1)) => progress(watch.seconds()),
            }
        };
        if status.success() {
            return Ok(());
        }
        let gpu = hardware.is_some() && watch.gpu_failed(true).await;
        Err((anyhow!(watch.cause().await), gpu))
    }
}

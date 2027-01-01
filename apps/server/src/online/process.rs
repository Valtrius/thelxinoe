//! Bounded child execution with a fresh configuration environment and tree cleanup.
use anyhow::{Context, ensure};
use process_wrap::tokio::*;
use std::{ffi::OsString, path::Path, process::Stdio, sync::Mutex, time::Duration};
use tokio::{
    io::{AsyncRead, AsyncReadExt},
    sync::watch,
    time::Instant,
};

/// A managed tool's process tree, ended when its owner drops it. process-wrap's
/// kill-on-drop only signals the leader, so on Unix a still-running tool's whole process
/// group is killed here, Deno and FFmpeg descendants included; on Windows the job object
/// does the same when its handle closes.
pub(super) struct Tree(Box<dyn ChildWrapper>);
impl std::ops::Deref for Tree {
    type Target = Box<dyn ChildWrapper>;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}
impl std::ops::DerefMut for Tree {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}
impl Drop for Tree {
    fn drop(&mut self) {
        // A tool that exited was reaped; its group may already belong to someone else.
        if !matches!(self.0.try_wait(), Ok(Some(_))) {
            let _ = self.0.start_kill();
        }
    }
}

/// Starts a managed tool isolated in `home`: a cleared environment pointing every
/// configuration and cache directory at it, no console window, and its whole process
/// tree owned by the returned handle. `configure` adds arguments and pipes.
pub(super) fn spawn_isolated(
    executable: &Path,
    home: &Path,
    configure: impl FnOnce(&mut tokio::process::Command),
) -> anyhow::Result<Tree> {
    let mut command = CommandWrap::with_new(executable, |cmd| {
        cmd.env_clear().current_dir(home);
        for key in [
            "HOME",
            "USERPROFILE",
            "APPDATA",
            "LOCALAPPDATA",
            "XDG_CONFIG_HOME",
            "XDG_CACHE_HOME",
            "TMP",
            "TEMP",
            "TMPDIR",
            "DENO_DIR",
        ] {
            cmd.env(key, home);
        }
        #[cfg(windows)]
        for key in ["SystemRoot", "WINDIR"] {
            if let Some(value) = std::env::var_os(key) {
                cmd.env(key, value);
            }
        }
        cmd.env("LANG", "C.UTF-8");
        // Deno solves YouTube's challenges in about 24 MB of heap, and without a limit V8
        // lets it grow past 200 MB before collecting.
        cmd.env(
            "DENO_V8_FLAGS",
            "--max-old-space-size=64,--max-semi-space-size=2",
        );
        configure(cmd);
    });
    command.wrap(KillOnDrop);
    #[cfg(unix)]
    command.wrap(ProcessGroup::leader());
    #[cfg(windows)]
    {
        command.wrap(CreationFlags(
            windows::Win32::System::Threading::CREATE_NO_WINDOW,
        ));
        command.wrap(JobObject);
    }
    Ok(Tree(command.spawn()?))
}

pub(super) struct Output {
    pub success: bool,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

async fn collect(mut pipe: impl AsyncRead + Unpin, limit: usize) -> anyhow::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    let mut buffer = [0; 8192];
    loop {
        let count = pipe.read(&mut buffer).await?;
        if count == 0 {
            return Ok(bytes);
        }
        ensure!(
            bytes.len() + count <= limit,
            "Online tool output exceeded its limit"
        );
        bytes.extend_from_slice(&buffer[..count]);
    }
}

pub(super) async fn run(
    home: tempfile::TempDir,
    executable: &Path,
    args: &[OsString],
    timeout: Duration,
    output_limit: usize,
) -> anyhow::Result<Output> {
    // A short run is bounded by its length alone.
    let activity = Activity::new(timeout);
    run_progress(
        home,
        executable,
        args,
        &activity,
        timeout,
        output_limit,
        None,
    )
    .await
}

async fn collect_progress(
    mut pipe: impl AsyncRead + Unpin,
    limit: usize,
    progress: Option<tokio::sync::mpsc::Sender<String>>,
) -> anyhow::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    let mut line = Vec::new();
    let mut buffer = [0; 8192];
    loop {
        let count = pipe.read(&mut buffer).await?;
        if count == 0 {
            return Ok(bytes);
        }
        ensure!(
            bytes.len() + count <= limit,
            "Online tool output exceeded its limit"
        );
        bytes.extend_from_slice(&buffer[..count]);
        if let Some(progress) = &progress {
            for byte in &buffer[..count] {
                if *byte == b'\n' {
                    if line.starts_with(b"THELXINOE_PROGRESS:")
                        && let Ok(value) = String::from_utf8(line.clone())
                    {
                        let _ = progress.try_send(value);
                    }
                    line.clear();
                } else if line.len() < 2048 {
                    line.push(*byte);
                }
            }
        }
    }
}

/// When a tool last showed activity, and how long it may go without. Its output counts, and
/// its caller may record more, like a file the tool writes without reporting it.
pub(super) struct Activity {
    last: Mutex<Instant>,
    idle: Duration,
    paused: watch::Sender<bool>,
}

impl Activity {
    pub(super) fn new(idle: Duration) -> Self {
        Self {
            last: Mutex::new(Instant::now()),
            idle,
            paused: watch::Sender::new(false),
        }
    }

    pub(super) fn record(&self) {
        *self.last.lock().unwrap() = Instant::now();
    }

    /// Pauses the tool and what it started, or lets them continue. A paused tool isn't stalled.
    pub(super) fn pause(&self, paused: bool) {
        self.paused.send_if_modified(|current| {
            let changed = *current != paused;
            if changed {
                self.record();
                *current = paused;
            }
            changed
        });
    }

    /// Pauses the process group of `leader` as asked, for as long as it is polled.
    async fn follow(&self, leader: Option<u32>) {
        let mut asked = self.paused.subscribe();
        let mut paused = false;
        while asked.wait_for(|asked| *asked != paused).await.is_ok() {
            paused = !paused;
            if let Some(leader) = leader {
                thelxinoe_playback::background::pause_group(leader, paused);
            }
        }
    }

    /// Resolves once nothing was recorded for `idle`.
    async fn stalled(&self) {
        let mut paused = self.paused.subscribe();
        loop {
            let _ = paused.wait_for(|paused| !paused).await;
            let deadline = *self.last.lock().unwrap() + self.idle;
            if !*self.paused.borrow() && Instant::now() >= deadline {
                return;
            }
            tokio::time::sleep_until(deadline).await;
        }
    }
}

/// A tool's output pipe, recording activity whenever it delivers anything.
struct Active<'a, R>(R, &'a Activity);
impl<R: AsyncRead + Unpin> AsyncRead for Active<'_, R> {
    fn poll_read(
        mut self: std::pin::Pin<&mut Self>,
        context: &mut std::task::Context<'_>,
        buffer: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        let before = buffer.filled().len();
        let result = std::pin::Pin::new(&mut self.0).poll_read(context, buffer);
        if buffer.filled().len() > before {
            self.1.record();
        }
        result
    }
}

/// Runs a tool that ends once `activity` stalls, and at the latest after `timeout`. A tool
/// that keeps reporting progress may run up to that bound.
pub(super) async fn run_progress(
    home: tempfile::TempDir,
    executable: &Path,
    args: &[OsString],
    activity: &Activity,
    timeout: Duration,
    output_limit: usize,
    progress: Option<tokio::sync::mpsc::Sender<String>>,
) -> anyhow::Result<Output> {
    let mut child = spawn_isolated(executable, home.path(), |cmd| {
        cmd.args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
    })
    .context("Could not start managed online tool")?;
    let stdout = child.stdout().take().context("Missing tool stdout")?;
    let stderr = child.stderr().take().context("Missing tool stderr")?;
    activity.record();
    let leader = child.id();
    let result = tokio::time::timeout(timeout, async {
        tokio::select! {
            result = async {
                tokio::try_join!(
                    async { Ok::<_, anyhow::Error>(child.wait().await?) },
                    collect_progress(Active(stdout, activity), output_limit, progress),
                    collect(Active(stderr, activity), 256 * 1024),
                )
            } => result,
            () = activity.follow(leader) => unreachable!("The activity outlives its tool"),
            () = activity.stalled() => Err(anyhow::anyhow!("Online tool stopped making progress")),
        }
    })
    .await;
    match result {
        Ok(Ok((status, stdout, stderr))) => Ok(Output {
            success: status.success(),
            stdout,
            stderr,
        }),
        failure => {
            let _ = child.start_kill();
            let _ = tokio::time::timeout(Duration::from_secs(5), child.wait()).await;
            match failure {
                Ok(Err(error)) => Err(error),
                _ => anyhow::bail!("Online tool timed out"),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Dropping a running tool, as a cancelled request does, ends what it started too.
    #[cfg(unix)]
    #[tokio::test]
    async fn dropping_a_tool_ends_its_descendants() {
        use tokio::io::AsyncBufReadExt;
        let home = tempfile::tempdir().unwrap();
        let mut child = spawn_isolated(Path::new("/bin/sh"), home.path(), |cmd| {
            cmd.args(["-c", "/bin/sleep 30 & echo $!; wait"])
                .stdout(Stdio::piped());
        })
        .unwrap();
        let mut line = String::new();
        tokio::io::BufReader::new(child.stdout().take().unwrap())
            .read_line(&mut line)
            .await
            .unwrap();
        let descendant: u32 = line.trim().parse().unwrap();
        // A killed process may linger as a zombie where nothing reaps orphans.
        let running = |pid: u32| {
            std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|stat| {
                stat.rsplit(") ")
                    .next()
                    .is_some_and(|s| !s.starts_with('Z'))
            })
        };
        assert!(running(descendant));
        drop(child);
        for _ in 0..50 {
            if !running(descendant) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert!(!running(descendant));
    }
    #[tokio::test]
    async fn reports_progress_before_process_output_completes() {
        use tokio::io::AsyncWriteExt;
        let (mut writer, reader) = tokio::io::duplex(256);
        let (send, mut receive) = tokio::sync::mpsc::channel(2);
        let task = tokio::spawn(collect_progress(reader, 1024, Some(send)));
        writer
            .write_all(b"ordinary output\nTHELXINOE_PROG")
            .await
            .unwrap();
        writer
            .write_all(b"RESS:25\t100\tNA\t3\th264\tnone\n")
            .await
            .unwrap();
        let progress = tokio::time::timeout(Duration::from_secs(10), receive.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(progress, "THELXINOE_PROGRESS:25\t100\tNA\t3\th264\tnone");
        assert!(
            !task.is_finished(),
            "Progress must be delivered while the tool is still running"
        );
        drop(writer);
        assert!(task.await.unwrap().is_ok());
    }
    #[tokio::test]
    async fn bounded_output_rejects_overflow() {
        assert_eq!(collect(&b"abc"[..], 3).await.unwrap(), b"abc");
        assert!(collect(&b"abcd"[..], 3).await.is_err());
    }
    #[cfg(windows)]
    #[tokio::test]
    async fn windows_environment_isolated_and_tree_killed() {
        use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
        use windows::Win32::{
            Foundation::{HANDLE, WAIT_OBJECT_0},
            System::Threading::{
                OpenProcess, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE, TerminateProcess,
                WaitForSingleObject,
            },
        };

        // A native fixture exercises the runner without PowerShell/.NET startup
        // and module initialization inside the deliberately empty environment.
        let fixture = tempfile::tempdir().unwrap();
        let executable = fixture.path().join("online-process.exe");
        let build =
            std::process::Command::new(std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into()))
                .arg("--edition=2024")
                .arg(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../tests/helpers/online-process.rs"
                ))
                .arg("-o")
                .arg(&executable)
                .output()
                .unwrap();
        assert!(
            build.status.success(),
            "{}",
            String::from_utf8_lossy(&build.stderr)
        );
        let output = run(
            tempfile::tempdir().unwrap(),
            &executable,
            &[],
            Duration::from_secs(60),
            1024,
        )
        .await
        .unwrap();
        assert!(
            output.success,
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(String::from_utf8(output.stdout).unwrap().trim(), "isolated");

        let marker = tempfile::tempdir().unwrap();
        let ready = marker.path().join("child.pid");
        let directory = marker.path().as_os_str().to_owned();
        let task = tokio::spawn(async move {
            run(
                tempfile::tempdir().unwrap(),
                &executable,
                &["tree".into(), directory],
                Duration::from_secs(60),
                1024,
            )
            .await
        });
        tokio::time::timeout(Duration::from_secs(60), async {
            while !ready.exists() {
                assert!(
                    !task.is_finished(),
                    "Native fixture exited before its child was ready"
                );
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("Native child did not start");
        let pid = std::fs::read_to_string(ready).unwrap().parse().unwrap();
        // Capture the live process handle before allowing the parent to overflow.
        // Waiting on that handle proves this descendant exited, without PID reuse.
        let handle =
            unsafe { OpenProcess(PROCESS_SYNCHRONIZE | PROCESS_TERMINATE, false, pid) }.unwrap();
        let process = unsafe { OwnedHandle::from_raw_handle(handle.0) };
        std::fs::write(marker.path().join("release"), b"").unwrap();
        let result = task.await.unwrap();
        let exited = unsafe { WaitForSingleObject(HANDLE(process.as_raw_handle()), 5000) };
        if exited != WAIT_OBJECT_0 {
            unsafe { TerminateProcess(HANDLE(process.as_raw_handle()), 1) }.unwrap();
        }
        assert_eq!(exited, WAIT_OBJECT_0, "Descendant escaped the Windows job");
        let failure = result.err().expect("Output overflow must stop the tool");
        assert!(failure.to_string().contains("output exceeded"), "{failure}");
    }
    // A download is bounded by its progress, not its length: a tool that keeps writing
    // outlives the idle limit, and a silent one ends once it passes, long before the total.
    #[cfg(unix)]
    #[tokio::test]
    async fn output_extends_a_run_and_silence_ends_it() {
        async fn shell(script: &str) -> anyhow::Result<Output> {
            run_progress(
                tempfile::tempdir().unwrap(),
                Path::new("/bin/sh"),
                &["-c".into(), script.into()],
                &Activity::new(Duration::from_secs(2)),
                Duration::from_secs(60),
                1024,
                None,
            )
            .await
        }
        // Four seconds of output every quarter second.
        let output =
            shell("for i in 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16; do echo $i; sleep 0.25; done")
                .await
                .unwrap();
        assert!(output.success);
        let started = std::time::Instant::now();
        let Err(silent) = shell("echo started; sleep 30").await else {
            panic!("A silent tool must be stopped");
        };
        assert!(silent.to_string().contains("progress"), "{silent}");
        assert!(started.elapsed() < Duration::from_secs(20));
    }
    // A tool that works without a word, as FFmpeg does under yt-dlp, keeps running while its
    // caller records the activity it sees.
    #[cfg(unix)]
    #[tokio::test]
    async fn activity_the_caller_records_extends_a_silent_run() {
        let activity = Activity::new(Duration::from_secs(1));
        let args = ["-c".into(), "sleep 3".into()];
        let run = run_progress(
            tempfile::tempdir().unwrap(),
            Path::new("/bin/sh"),
            &args,
            &activity,
            Duration::from_secs(60),
            1024,
            None,
        );
        tokio::pin!(run);
        let mut interval = tokio::time::interval(Duration::from_millis(250));
        let output = loop {
            tokio::select! {
                output = &mut run => break output,
                _ = interval.tick() => activity.record(),
            }
        };
        assert!(output.unwrap().success);
    }
    // yt-dlp starts FFmpeg itself, so a pause covers descendants too, and may outlast the
    // time a tool can go without activity.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_paused_tool_and_its_descendants_continue_later() {
        let written = tempfile::NamedTempFile::new().unwrap();
        let script = format!(
            "(for i in 1 2 3 4 5 6 7 8; do /bin/sleep 0.25; echo >> '{}'; done) & wait",
            written.path().display()
        );
        let length = || written.path().metadata().unwrap().len();
        let activity = Activity::new(Duration::from_secs(4));
        let args = ["-c".into(), script.into()];
        let run = run_progress(
            tempfile::tempdir().unwrap(),
            Path::new("/bin/sh"),
            &args,
            &activity,
            Duration::from_secs(60),
            1024,
            None,
        );
        let steer = async {
            while length() == 0 {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            activity.pause(true);
            tokio::time::sleep(Duration::from_millis(200)).await;
            let paused = length();
            tokio::time::sleep(Duration::from_secs(5)).await;
            assert_eq!(length(), paused);
            assert!(paused < 8);
            activity.pause(false);
        };
        let (output, ()) = tokio::join!(run, steer);
        assert!(output.unwrap().success);
        assert_eq!(length(), 8);
    }
    #[cfg(unix)]
    #[tokio::test]
    async fn isolated_environment_and_timeout() {
        let output = run(
            tempfile::tempdir().unwrap(),
            Path::new("/bin/sh"),
            &[
                "-c".into(),
                "printf '%s' \"${PATH-unset}:${GOOGLE_ACCESS_TOKEN-unset}\"; test -d \"$HOME\""
                    .into(),
            ],
            Duration::from_secs(2),
            1024,
        )
        .await
        .unwrap();
        assert!(output.success);
        assert!(
            String::from_utf8(output.stdout)
                .unwrap()
                .ends_with(":unset")
        );
        assert!(
            run(
                tempfile::tempdir().unwrap(),
                Path::new("/bin/sh"),
                &["-c".into(), "sleep 30 & wait".into()],
                Duration::from_millis(100),
                1024
            )
            .await
            .is_err()
        );
    }
}

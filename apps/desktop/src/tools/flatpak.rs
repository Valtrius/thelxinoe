//! MPV from Flathub on Linux. Each version is a Flatpak installation of its own inside the
//! managed packages, so nothing else updates it, a rollback works offline and an update is
//! checked before players use it. A runtime the system already has is shared, not downloaded.
use super::*;
use crate::tools::process::ProcessJob;
use regex::Regex;
use std::{
    io::Read,
    os::{
        fd::{FromRawFd, OwnedFd},
        unix::fs::PermissionsExt,
    },
    process::{Output, Stdio},
    sync::LazyLock,
    time::Instant,
};
use tokio::process::Command;

const REFERENCE: &str = "app/io.mpv.Mpv/x86_64/stable";
/// Names Flathub's repository and the key that signs it. The key is not kept in the app,
/// which would refuse Flathub once that copy expires.
const REMOTE: &str = "https://dl.flathub.org/repo/flathub.flatpakrepo";
const DIRECTORY: &str = "flatpak";
/// Lets the sandbox use the files a system MPV could. `xdg-run/thelxinoe` holds the control
/// socket. The window takes the desktop app's icon: this installation exports none. On the
/// Wayland socket Flatpak provides, KWin ignores that identity and uses Flathub's, so MPV gets
/// a link to the desktop's own socket.
const LAUNCHER: &str = r#"#!/bin/sh
FLATPAK_USER_DIR=$(dirname "$(readlink -f "$0")")/flatpak
export FLATPAK_USER_DIR
display=${WAYLAND_DISPLAY:-wayland-0}
case $display in /*) ;; *) display=$XDG_RUNTIME_DIR/$display ;; esac
link=$XDG_RUNTIME_DIR/thelxinoe/${display##*/}
set -- mpv-wrapper --wayland-app-id=thelxinoe-desktop "$@"
ln -fL "$display" "$link" 2>/dev/null && set -- "WAYLAND_DISPLAY=$link" "$@"
exec flatpak run --user --die-with-parent --filesystem=host --filesystem=xdg-run/thelxinoe \
  --command=env io.mpv.Mpv "XDG_CONFIG_HOME=${XDG_CONFIG_HOME:-$HOME/.config}" "$@"
"#;
const STALLED: Duration = Duration::from_secs(600);

fn failed(error: std::io::Error) -> AppError {
    if error.kind() == std::io::ErrorKind::NotFound {
        AppError::validation("Flatpak is not installed. Install it from your distribution.")
    } else {
        error.into()
    }
}

/// One version's Flatpak installation.
struct Installation(PathBuf);

impl Installation {
    fn command(&self, arguments: &[&str]) -> Command {
        let mut command = Command::new("flatpak");
        command
            .args(arguments)
            .env("FLATPAK_USER_DIR", &self.0)
            .env("LC_ALL", "C.UTF-8")
            .stdin(Stdio::null())
            .kill_on_drop(true);
        command
    }

    async fn output(&self, arguments: &[&str]) -> AppResult<Output> {
        self.command(arguments).output().await.map_err(failed)
    }

    async fn query(&self, arguments: &[&str]) -> AppResult<String> {
        let output = self.output(arguments).await?;
        if !output.status.success() {
            return Err(failure(&String::from_utf8_lossy(&output.stderr)));
        }
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
    }

    /// Whether this installation or the system has `reference`.
    async fn has(&self, reference: &str) -> AppResult<bool> {
        Ok(self.output(&["info", reference]).await?.status.success())
    }

    /// Flatpak reports its progress only to a terminal.
    async fn transaction(
        &self,
        arguments: &[&str],
        closing: &AtomicBool,
        progress: impl Fn(u64, u64),
    ) -> AppResult<()> {
        let (mut screen, terminal) = terminal()?;
        let mut command = self.command(arguments);
        command
            .env("TERM", "dumb")
            .stdout(terminal.try_clone()?)
            .stderr(terminal);
        let (mut child, _job) = ProcessJob::spawn(&mut command).map_err(|error| {
            if which::which("flatpak").is_err() {
                failed(std::io::ErrorKind::NotFound.into())
            } else {
                error
            }
        })?;
        // The command holds the terminal's other end, and reading stops once all are closed.
        drop(command);
        let (sender, mut chunks) = tokio::sync::mpsc::unbounded_channel();
        std::thread::spawn(move || {
            let mut buffer = [0; 4096];
            while let Ok(count @ 1..) = screen.read(&mut buffer) {
                if sender.send(buffer[..count].to_vec()).is_err() {
                    break;
                }
            }
        });
        let mut parser = Progress::default();
        let mut text = Vec::new();
        let mut last = Instant::now();
        let mut interval = tokio::time::interval(Duration::from_secs(1));
        loop {
            tokio::select! {
                chunk = chunks.recv() => {
                    let Some(chunk) = chunk else { break };
                    last = Instant::now();
                    text.extend(chunk);
                    // A redraw can end inside a character.
                    let end = text.iter().rposition(|b| matches!(b, b'\r' | b'\n')).map_or(0, |i| i + 1);
                    let complete: Vec<_> = text.drain(..end).collect();
                    if let Some((done, total)) = parser.read(&String::from_utf8_lossy(&complete)) {
                        progress(done, total);
                    }
                }
                _ = interval.tick() => {
                    if closing.load(Ordering::SeqCst) {
                        return Err(AppError::validation(
                            "Tool download stopped because Thelxinoe is closing.",
                        ));
                    }
                    if last.elapsed() > STALLED {
                        return Err(AppError::validation("Flatpak stopped responding. Retry later."));
                    }
                    // A helper that outlives Flatpak would keep the terminal open.
                    if child.try_wait()?.is_some() && chunks.is_empty() {
                        break;
                    }
                }
            }
        }
        if child.wait().await?.success() {
            Ok(())
        } else {
            parser.read(&String::from_utf8_lossy(&text));
            Err(failure(&parser.errors))
        }
    }

    async fn commit(&self) -> AppResult<String> {
        self.query(&["--user", "info", "--show-commit", REFERENCE])
            .await
    }

    /// Hardware decoding on NVIDIA needs an extension of the running driver's exact version.
    /// Flatpak only adds it beside a runtime of this installation, not beside the system's.
    async fn match_driver(
        &self,
        closing: &AtomicBool,
        progress: impl Fn(u64, u64),
    ) -> AppResult<bool> {
        let drivers = self.query(&["--gl-drivers"]).await?;
        let Some(driver) = drivers.lines().find(|line| line.starts_with("nvidia-")) else {
            return Ok(false);
        };
        let wanted = format!("org.freedesktop.Platform.GL.{driver}/x86_64/1.4");
        if self.has(&wanted).await? {
            return Ok(false);
        }
        self.transaction(
            &[
                "--user",
                "install",
                "-y",
                "flathub",
                &format!("runtime/{wanted}"),
            ],
            closing,
            progress,
        )
        .await?;
        let installed = self
            .query(&["--user", "list", "--runtime", "--all", "--columns=ref"])
            .await?;
        for outdated in installed.lines().filter(|line| {
            line.starts_with("org.freedesktop.Platform.GL.nvidia-") && *line != wanted
        }) {
            self.query(&["--user", "uninstall", "-y", "--noninteractive", outdated])
                .await?;
        }
        Ok(true)
    }
}

/// Flatpak writes `error: …`, `Error: …` or `Error updating: …`.
fn reason(line: &str) -> Option<&str> {
    let (label, reason) = line.trim().split_once(": ")?;
    (label.starts_with("error") || label.starts_with("Error")).then_some(reason)
}

fn failure(text: &str) -> AppError {
    let reason = text
        .lines()
        .rev()
        .filter_map(reason)
        .find(|reason| *reason != "There were one or more errors")
        .unwrap_or("The operation failed.");
    AppError::validation(format!("Flatpak: {reason}"))
}

/// Leaves the launcher alone when it is current. A player may be starting from it.
fn write_launcher(path: &Path) -> std::io::Result<()> {
    if fs::read(path).is_ok_and(|current| current == LAUNCHER.as_bytes()) {
        return Ok(());
    }
    let new = path.with_extension("new");
    fs::write(&new, LAUNCHER)?;
    fs::set_permissions(&new, fs::Permissions::from_mode(0o755))?;
    fs::rename(new, path)
}

fn terminal() -> std::io::Result<(File, OwnedFd)> {
    let (mut screen, mut terminal) = (-1, -1);
    // SAFETY: both descriptors are valid and unowned when the call succeeds.
    unsafe {
        if libc::openpty(
            &mut screen,
            &mut terminal,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        ) != 0
        {
            return Err(std::io::Error::last_os_error());
        }
        // Without this, the child keeps the reading end open for itself.
        libc::fcntl(screen, libc::F_SETFD, libc::FD_CLOEXEC);
        libc::fcntl(terminal, libc::F_SETFD, libc::FD_CLOEXEC);
        Ok((File::from_raw_fd(screen), OwnedFd::from_raw_fd(terminal)))
    }
}

/// Follows the table of downloads Flatpak prints, then its position in that table.
#[derive(Default)]
struct Progress {
    sizes: Vec<u64>,
    errors: String,
}

impl Progress {
    fn read(&mut self, text: &str) -> Option<(u64, u64)> {
        static CONTROL: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"\x1b\[[0-9;?]*[A-Za-z]|\x1b\][^\x1b\x07]*(\x1b\\|\x07)").unwrap()
        });
        static ROW: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"^\s*(\d+)\.\s.*\s([\d.]+)\s(bytes|kB|MB|GB)\b").unwrap());
        static STEP: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"^\w+\s*(?:(\d+)/(\d+))?….*?(\d+)%").unwrap());
        let mut position = None;
        for line in text.split(['\r', '\n']) {
            let line = CONTROL.replace_all(line, "");
            if reason(&line).is_some() {
                self.errors.push_str(&line);
                self.errors.push('\n');
            } else if let Some(row) = ROW.captures(&line) {
                if &row[1] == "1" {
                    self.sizes.clear();
                }
                let unit = match &row[3] {
                    "kB" => 1e3,
                    "MB" => 1e6,
                    "GB" => 1e9,
                    _ => 1.0,
                };
                self.sizes
                    .push((row[2].parse::<f64>().unwrap_or_default() * unit) as u64);
            } else if let Some(step) = STEP.captures(&line) {
                let number = |index| {
                    step.get(index)
                        .and_then(|n| n.as_str().parse::<usize>().ok())
                };
                let current = number(1).unwrap_or(1);
                if number(2).unwrap_or(1) == self.sizes.len()
                    && let Some(size) = current.checked_sub(1).and_then(|i| self.sizes.get(i))
                {
                    let done = self.sizes[..current - 1].iter().sum::<u64>()
                        + size * number(3).unwrap_or_default().min(100) as u64 / 100;
                    position = Some((done, self.sizes.iter().sum()));
                }
            }
        }
        position
    }
}

/// Copies an installation without the space of its contents, which Flatpak replaces but
/// never writes to. Everything else is copied, as is the lock that marks files in use.
fn clone(from: &Path, to: &Path, contents: bool) -> std::io::Result<()> {
    fs::create_dir(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let (name, source) = (entry.file_name(), entry.path());
        let target = to.join(&name);
        let kind = entry.file_type()?;
        if kind.is_dir() {
            clone(
                &source,
                &target,
                contents || name == "objects" || name == "files",
            )?;
        } else if kind.is_symlink() {
            std::os::unix::fs::symlink(fs::read_link(&source)?, target)?;
        } else if !contents || name == ".ref" || fs::hard_link(&source, &target).is_err() {
            fs::copy(&source, &target)?;
        }
    }
    Ok(())
}

impl ToolManager {
    fn flatpak_progress(&self, package: &Package) -> impl Fn(u64, u64) {
        |downloaded, total| {
            self.emit(ToolOperation {
                tool: Some(package.tool),
                package_id: Some(package.id.clone()),
                phase: "downloading".into(),
                downloaded,
                total,
                error: None,
            })
        }
    }

    /// Gives `installation` the package's version, from a copy of `base` if there is one.
    async fn obtain(
        &self,
        package: &Package,
        base: Option<PathBuf>,
        installation: &Installation,
    ) -> AppResult<()> {
        let progress = self.flatpak_progress(package);
        let run = |arguments| installation.transaction(arguments, &self.closing, &progress);
        if let Some(base) = base {
            let target = installation.0.clone();
            tokio::task::spawn_blocking(move || clone(&base, &target, false))
                .await
                .map_err(|e| AppError::internal(e.to_string()))??;
            run(&["--user", "update", "-y"]).await?;
        } else {
            let remote = installation.0.with_extension("flatpakrepo");
            fs::write(&remote, upstream::fetch(&self.client, REMOTE).await?)?;
            installation
                .query(&[
                    "--user",
                    "remote-add",
                    "flathub",
                    &remote.display().to_string(),
                ])
                .await?;
            fs::remove_file(remote)?;
            run(&["--user", "install", "-y", "flathub", REFERENCE]).await?;
        }
        if installation.commit().await? != package.sha256 {
            let commit = format!("--commit={}", package.sha256);
            run(&["--user", "update", "-y", &commit, REFERENCE]).await?;
            if installation.commit().await? != package.sha256 {
                return Err(AppError::validation(
                    "Flathub no longer offers this version. Check for updates and retry.",
                ));
            }
        }
        Ok(())
    }

    /// Installs `package` in `destination`, from a copy of the selected version unless `fresh`.
    pub(super) async fn install_flatpak(
        &self,
        package: &Package,
        fresh: bool,
        destination: &Path,
    ) -> AppResult<()> {
        fs::create_dir(destination)?;
        let progress = self.flatpak_progress(package);
        progress(0, 0);
        let installation = Installation(destination.join(DIRECTORY));
        let base = Self::active_package(&self.state(), package.tool)
            .map(|active| self.root.join(&active.directory).join(DIRECTORY))
            .filter(|base| !fresh && base.is_dir());
        let copied = base.is_some();
        let mut result = self.obtain(package, base, &installation).await;
        if copied
            && let Err(error) = &result
            && !self.closing.load(Ordering::SeqCst)
        {
            // The copy also has what may block it, such as a key Flathub no longer uses.
            tracing::warn!(message=%error.message, "MPV could not be updated and will be installed again");
            fs::remove_dir_all(&installation.0)?;
            result = self.obtain(package, None, &installation).await;
        }
        result?;
        // Runtimes that only the copied version used.
        installation
            .query(&["--user", "uninstall", "--unused", "-y", "--noninteractive"])
            .await?;
        // Flathub can lag behind a new driver; MPV then decodes in software meanwhile.
        if let Err(error) = installation.match_driver(&self.closing, &progress).await {
            tracing::warn!(message=%error.message, "NVIDIA support for MPV could not be installed");
        }
        write_launcher(&destination.join(&package.entry))?;
        Ok(())
    }

    /// Follows what changes outside the managed version: the launcher of a newer desktop app,
    /// a new NVIDIA driver, or the removal of a runtime it shares with the system.
    pub(super) async fn maintain_flatpak(&self) -> AppResult<()> {
        let _operation = self.operations.lock().await;
        let state = self.state();
        for installed in &state.installed {
            if installed.package.tool == ToolId::Mpv {
                let directory = self.root.join(&installed.directory);
                write_launcher(&directory.join(&installed.package.entry))?;
            }
        }
        if Self::preference(&state, ToolId::Mpv).source != ToolSource::Managed {
            return Ok(());
        }
        let Some(active) = Self::active_package(&state, ToolId::Mpv) else {
            return Ok(());
        };
        let package = active.package.clone();
        let installation = Installation(self.root.join(&active.directory).join(DIRECTORY));
        let runtime = installation
            .query(&["--user", "info", "--show-runtime", REFERENCE])
            .await?;
        let result = if installation.has(&format!("runtime/{runtime}")).await? {
            installation
                .match_driver(&self.closing, self.flatpak_progress(&package))
                .await
        } else {
            self.install_one(package.clone(), true).await.map(|()| true)
        };
        if matches!(result, Ok(false)) {
            return Ok(());
        }
        self.invalidate_tool_diagnostic(ToolId::Mpv);
        self.diagnostic(ToolId::Mpv).await;
        self.emit(ToolOperation {
            tool: Some(package.tool),
            package_id: Some(package.id),
            phase: if result.is_ok() { "complete" } else { "failed" }.into(),
            error: result.as_ref().err().map(|e| e.message.clone()),
            ..Default::default()
        });
        result.map(|_| ())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::MetadataExt;

    #[test]
    fn progress_weighs_each_download_and_ignores_unknown_output() {
        let mut progress = Progress::default();
        assert_eq!(progress.read("Installing 1/2… 50%\n"), None);
        let table = "\x1b[1m        ID        Branch Op Remote  Download\x1b[22m\r\n \
            1.     org.freedesktop.Platform.GL.nvidia-620-85-02 1.4    i flathub < 300.0\u{a0}MB\r\n \
            2.     io.mpv.Mpv.Locale stable i flathub < 200.0\u{a0}kB (partial)\r\n \
            3.     io.mpv.Mpv stable i flathub < 99.8\u{a0}MB\r\n";
        assert_eq!(progress.read(table), None);
        assert_eq!(
            progress.read("\x1b[?25l\x1b[6nInstalling 1/3… \x1b[2m██▏\x1b[22m   50%  8.0\u{a0}MB/s\x1b]9;4;1;50\x1b\\\r"),
            Some((150_000_000, 400_000_000))
        );
        assert_eq!(
            progress.read("Installing 3/3… 100%  8.0\u{a0}MB/s\r"),
            Some((400_000_000, 400_000_000))
        );
        // A following transaction prints its own table and no position for a single download.
        progress.read("1. [ ] io.mpv.Mpv stable u flathub < 10.0\u{a0}MB\n");
        assert_eq!(
            progress.read("Updating… 20%\n"),
            Some((2_000_000, 10_000_000))
        );
        progress.read("Warning: ignored\nerror: No space left\r\n");
        assert_eq!(failure(&progress.errors).message, "Flatpak: No space left");
    }

    #[test]
    fn copies_share_only_contents_that_flatpak_never_writes_to() {
        let directory = tempfile::tempdir().unwrap();
        let (from, to) = (directory.path().join("from"), directory.path().join("to"));
        let deployed = "app/io.mpv.Mpv/x86_64/stable/commit";
        let files = [
            ("repo/config", false),
            ("repo/objects/ab/cd.file", true),
            (&format!("{deployed}/deploy"), false),
            (&format!("{deployed}/files/.ref"), false),
            (&format!("{deployed}/files/bin/mpv"), true),
        ];
        for (name, _) in files {
            let path = from.join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, name).unwrap();
        }
        let link = "app/io.mpv.Mpv/current";
        std::os::unix::fs::symlink("x86_64/stable", from.join(link)).unwrap();
        clone(&from, &to, false).unwrap();
        for (name, shared) in files {
            assert_eq!(fs::read_to_string(to.join(name)).unwrap(), name);
            let inode = |root: &Path| fs::metadata(root.join(name)).unwrap().ino();
            assert_eq!(inode(&from) == inode(&to), shared, "{name}");
        }
        assert_eq!(
            fs::read_link(to.join(link)).unwrap(),
            Path::new("x86_64/stable")
        );
    }

    #[test]
    fn launcher_gives_mpv_the_desktop_socket_and_its_own_identity() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        let launcher = root.join("mpv");
        fs::write(&launcher, "outdated").unwrap();
        write_launcher(&launcher).unwrap();
        let written = fs::metadata(&launcher).unwrap();
        write_launcher(&launcher).unwrap();
        assert_eq!(fs::metadata(&launcher).unwrap().ino(), written.ino());

        let flatpak = root.join("bin/flatpak");
        fs::create_dir_all(root.join("bin")).unwrap();
        fs::write(&flatpak, "#!/bin/sh\nprintf '%s\\n' \"$@\"\n").unwrap();
        fs::set_permissions(&flatpak, fs::Permissions::from_mode(0o755)).unwrap();
        fs::create_dir_all(root.join("run/thelxinoe")).unwrap();
        let _socket = std::os::unix::net::UnixListener::bind(root.join("run/wayland-7")).unwrap();
        let link = root.join("run/thelxinoe/wayland-7");
        let run = |display: &Path| {
            let output = std::process::Command::new(&launcher)
                .arg("a file")
                .env(
                    "PATH",
                    format!("{}:/usr/bin:/bin", root.join("bin").display()),
                )
                .env("XDG_RUNTIME_DIR", root.join("run"))
                .env("WAYLAND_DISPLAY", display)
                .output()
                .unwrap();
            let output = String::from_utf8(output.stdout).unwrap();
            assert!(output.ends_with("mpv-wrapper\n--wayland-app-id=thelxinoe-desktop\na file\n"));
            output
        };
        let linked = format!("\nWAYLAND_DISPLAY={}\n", link.display());
        // Twice: a previous player leaves its link.
        for display in [Path::new("wayland-7"), &root.join("run/wayland-7")] {
            assert!(run(display).contains(&linked));
            std::os::unix::net::UnixStream::connect(&link).unwrap();
        }
        assert!(!run(Path::new("wayland-8")).contains("WAYLAND_DISPLAY"));
    }

    /// FLATPAK_SYSTEM_DIR pointing to an empty directory also covers a system without Flatpaks.
    #[tokio::test]
    #[ignore = "Downloads MPV from Flathub into an isolated temporary directory"]
    async fn updates_rolls_back_and_repairs_mpv_from_flathub() {
        let directory = tempfile::tempdir().unwrap();
        let progress = Arc::new(Mutex::new(Vec::new()));
        let seen = progress.clone();
        let manager = ToolManager::new(
            directory.path().join("tools"),
            Some(Box::new(move |operation| {
                seen.lock().unwrap().push(operation.clone())
            })),
        )
        .unwrap();
        manager.refresh_catalog().await.unwrap();
        let new = manager.state().catalog.unwrap().packages[0].clone();
        let installation = |id: &str| {
            let state = manager.state();
            let installed = state.installed.iter().find(|i| i.package.id == id).unwrap();
            Installation(manager.root.join(&installed.directory).join(DIRECTORY))
        };
        manager.install_locked(&new.id).await.unwrap();
        {
            let operations = progress.lock().unwrap();
            assert!(operations.iter().any(|o| o.downloaded > 0));
            assert!(operations.iter().all(|o| o.downloaded <= o.total));
        }
        let log = installation(&new.id)
            .query(&["--user", "remote-info", "--log", "flathub", REFERENCE])
            .await
            .unwrap();
        let mut old = new.clone();
        old.id = "mpv-old".into();
        old.published_at = "2026-01-01T00:00:00Z".into();
        old.sha256 = log
            .lines()
            .filter_map(|line| line.trim().strip_prefix("Commit: "))
            .find(|commit| *commit != new.sha256)
            .unwrap()
            .into();
        manager
            .edit(|state| {
                state.catalog.as_mut().unwrap().packages.push(old.clone());
                state.installed.clear();
                state.tools.clear();
                Ok(())
            })
            .unwrap();

        manager.install_locked(&old.id).await.unwrap();
        assert_eq!(installation(&old.id).commit().await.unwrap(), old.sha256);
        let checked = manager.state().last_checked;
        manager
            .auto_update_tool(ToolId::Mpv, checked.as_deref())
            .await
            .unwrap();
        let state = manager.state();
        assert_eq!(state.tools[&ToolId::Mpv].active.as_ref(), Some(&new.id));
        assert_eq!(installation(&new.id).commit().await.unwrap(), new.sha256);
        assert_eq!(installation(&old.id).commit().await.unwrap(), old.sha256);
        assert!(manager.diagnostic(ToolId::Mpv).await.detected);
        manager.rollback(ToolId::Mpv).await.unwrap();
        assert!(manager.diagnostic(ToolId::Mpv).await.detected);

        // What a driver update and a removed runtime leave behind.
        let active = installation(&old.id);
        let listed = active
            .query(&["--user", "list", "--runtime", "--all", "--columns=ref"])
            .await
            .unwrap();
        println!("Private runtimes:\n{listed}");
        for lost in [
            "org.freedesktop.Platform.GL.nvidia-",
            "org.freedesktop.Platform/",
        ] {
            let Some(reference) = listed.lines().find(|line| line.starts_with(lost)) else {
                continue;
            };
            active
                .query(&[
                    "--user",
                    "uninstall",
                    "-y",
                    "--noninteractive",
                    "--force-remove",
                    reference,
                ])
                .await
                .unwrap();
            assert!(!active.has(reference).await.unwrap());
            manager.maintain_flatpak().await.unwrap();
            assert!(installation(&old.id).has(reference).await.unwrap());
        }
        assert!(manager.diagnostic(ToolId::Mpv).await.detected);
        assert_eq!(installation(&old.id).commit().await.unwrap(), old.sha256);
    }
}

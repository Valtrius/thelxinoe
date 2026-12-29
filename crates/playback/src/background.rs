//! Media work nobody watches the result of right away: how it gives way to the rest.
use std::path::Path;
use tokio::process::{Child, Command};

/// When background work gets the disk. Not every I/O scheduler honours it.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Disk {
    /// After other processes, but always some of it.
    Low,
    /// Only while no other process uses it.
    Idle,
}

/// A command that runs `program` at low priority, without a console window.
pub fn command(program: &Path, disk: Disk) -> Command {
    #[cfg(unix)]
    {
        let mut command = if cfg!(target_os = "linux") && disk == Disk::Idle {
            let mut command = Command::new("ionice");
            // `-t` runs the program even where the class can't be set.
            command.args(["-t", "-c", "3", "nice"]);
            command
        } else {
            // Without a class of its own, a process's disk priority follows its niceness.
            Command::new("nice")
        };
        command.args(["-n", "15"]).arg(program);
        command
    }
    #[cfg(not(unix))]
    {
        let _ = disk;
        #[cfg_attr(not(windows), allow(unused_mut))]
        let mut command = Command::new(program);
        #[cfg(windows)]
        command.creation_flags(0x08000000);
        command
    }
}

/// Pauses `child`, or lets it continue.
pub fn pause(child: &Child, paused: bool) {
    #[cfg(unix)]
    if let Some(pid) = child.id().and_then(pid) {
        let _ = rustix::process::kill_process(pid, signal(paused));
    }
    #[cfg(not(unix))]
    let _ = (child, paused);
}

/// Pauses the process group that `leader` started, or lets it continue.
pub fn pause_group(leader: u32, paused: bool) {
    #[cfg(unix)]
    if let Some(pid) = pid(leader) {
        let _ = rustix::process::kill_process_group(pid, signal(paused));
    }
    #[cfg(not(unix))]
    let _ = (leader, paused);
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[tokio::test]
    async fn programs_run_at_low_priority() {
        for (disk, class) in [(Disk::Low, "none"), (Disk::Idle, "idle")] {
            let output = command(Path::new("sh"), disk)
                .args(["-c", "nice; ionice"])
                .output()
                .await
                .unwrap();
            let output = String::from_utf8(output.stdout).unwrap();
            assert!(output.starts_with(&format!("15\n{class}")), "{output}");
        }
    }
}

#[cfg(unix)]
fn pid(id: u32) -> Option<rustix::process::Pid> {
    rustix::process::Pid::from_raw(id.try_into().ok()?)
}
#[cfg(unix)]
fn signal(paused: bool) -> rustix::process::Signal {
    if paused {
        rustix::process::Signal::STOP
    } else {
        rustix::process::Signal::CONT
    }
}

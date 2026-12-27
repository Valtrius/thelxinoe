use crate::error::{AppError, AppResult};
use tokio::process::{Child, Command};

/// Owns a process group, ended when this is dropped.
pub struct ProcessJob(i32);
impl ProcessJob {
    pub fn spawn(command: &mut Command) -> AppResult<(Child, Self)> {
        let parent = std::process::id() as i32;
        command.process_group(0).kill_on_drop(true);
        // SAFETY: only async-signal-safe calls run between fork and exec.
        unsafe {
            command.pre_exec(move || {
                // Only the child itself is signaled when the desktop app dies. A request to
                // terminate lets MPV end the processes its scripts started; a kill orphans them.
                if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
                // The desktop app may have died before the request above.
                if libc::getppid() != parent {
                    return Err(std::io::Error::from_raw_os_error(libc::ESRCH));
                }
                Ok(())
            });
        }
        let child = command.spawn()?;
        let pid = child
            .id()
            .ok_or_else(|| AppError::internal("Missing child PID"))?;
        Ok((child, Self(pid as i32)))
    }
    pub fn terminate(&self) {
        // SAFETY: signals only the group created for this child.
        unsafe {
            libc::killpg(self.0, libc::SIGKILL);
        }
    }
}
impl Drop for ProcessJob {
    fn drop(&mut self) {
        self.terminate();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{process::Stdio, time::Duration};
    use tokio::{
        io::{AsyncBufReadExt, AsyncReadExt, BufReader},
        process::ChildStdout,
    };

    async fn ready(child: &mut Child) -> BufReader<ChildStdout> {
        let mut output = BufReader::new(child.stdout.take().unwrap());
        let mut line = String::new();
        while !line.contains("ready") {
            line.clear();
            let read = tokio::time::timeout(Duration::from_secs(10), output.read_line(&mut line));
            assert_ne!(read.await.unwrap().unwrap(), 0, "no process became ready");
        }
        output
    }
    /// Every process holding the output has ended once it closes.
    async fn all_ended(mut output: BufReader<ChildStdout>) -> bool {
        tokio::time::timeout(Duration::from_secs(5), output.read_to_end(&mut Vec::new()))
            .await
            .is_ok()
    }

    #[tokio::test]
    async fn dropping_the_job_ends_the_process_tree() {
        let mut command = Command::new("sh");
        command
            .args(["-c", "sleep 30 & echo ready; wait"])
            .stdout(Stdio::piped());
        let (mut child, job) = ProcessJob::spawn(&mut command).unwrap();
        let output = ready(&mut child).await;
        assert!(child.try_wait().unwrap().is_none());
        drop(job);
        assert!(all_ended(output).await);
    }

    const OWNER: &str = "THELXINOE_TEST_PROCESS_OWNER";

    #[tokio::test]
    async fn killed_owner_ends_its_process() {
        let mut owner = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "tools::process::tests::process_owner",
                "--nocapture",
            ])
            .env(OWNER, "1")
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let output = ready(&mut owner).await;
        owner.kill().await.unwrap();
        assert!(all_ended(output).await);
    }

    /// The process the test above kills; does nothing in a normal run.
    #[tokio::test]
    async fn process_owner() {
        if std::env::var_os(OWNER).is_none() {
            return;
        }
        let mut command = Command::new("sh");
        command.args(["-c", "echo ready; exec sleep 30"]);
        let (mut child, _job) = ProcessJob::spawn(&mut command).unwrap();
        child.wait().await.unwrap();
    }
}

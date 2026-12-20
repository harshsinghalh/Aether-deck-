//! Only invoke the selected executable on the user's local ADB server.
//! Bound both the child lifetime and the amount of untrusted device output.
use std::{
    io::{self, Read},
    path::Path,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

pub(super) const SHORT: Duration = Duration::from_secs(8);
const LIMIT: usize = 4 * 1024 * 1024;

pub(super) fn command(adb: &Path) -> Command {
    let mut cmd = Command::new(adb);
    cmd.env_remove("ADB_SERVER_SOCKET")
        .env_remove("ANDROID_ADB_SERVER_ADDRESS")
        .env_remove("ANDROID_ADB_SERVER_PORT")
        .env_remove("ANDROID_SERIAL")
        .env_remove("ADB_TRACE")
        .args(["-H", "127.0.0.1", "-P", "5037"]);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // CREATE_NO_WINDOW keeps ADB helper calls out of the foreground.
        cmd.creation_flags(0x08000000);
    }
    cmd
}

fn read_output(pipe: impl Read) -> io::Result<String> {
    let mut bytes = Vec::new();
    pipe.take((LIMIT + 1) as u64).read_to_end(&mut bytes)?;
    if bytes.len() > LIMIT {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "ADB output exceeded the limit",
        ));
    }
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

pub(super) struct Response {
    pub ok: bool,
    pub stdout: String,
    pub stderr: String,
}

pub(super) fn run(command: &mut Command, timeout: Duration) -> io::Result<Response> {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let result = (|| {
        let start = Instant::now();
        let out = child
            .stdout
            .take()
            .ok_or_else(|| io::Error::other("Missing ADB output"))?;
        let err = child
            .stderr
            .take()
            .ok_or_else(|| io::Error::other("Missing ADB diagnostics"))?;
        // Drain both streams concurrently, including while ADB waits for the guest.
        let stdout = thread::Builder::new().spawn(move || read_output(out))?;
        let stderr = thread::Builder::new().spawn(move || read_output(err))?;
        loop {
            if start.elapsed() >= timeout {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "ADB timed out. Check the selected emulator before retrying.",
                ));
            }
            if let Some(status) = child.try_wait()?
                && stdout.is_finished()
                && stderr.is_finished()
            {
                let failed = |_| io::Error::other("Failed to read ADB response");
                return Ok(Response {
                    ok: status.success(),
                    stdout: stdout.join().map_err(failed)??,
                    stderr: stderr.join().map_err(failed)??,
                });
            }
            thread::sleep(Duration::from_millis(15));
        }
    })();
    if result.is_err() {
        let _ = child.kill();
        let _ = child.wait();
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_is_bounded() {
        assert!(read_output(io::repeat(1)).is_err());
    }

    #[test]
    fn deadline_stops_a_slow_child() -> io::Result<()> {
        let exe = std::env::current_exe()?;
        let mut process = Command::new(exe);
        // Exercise child supervision with a real subprocess of this test binary.
        process.arg("--list");
        let result = run(&mut process, Duration::ZERO);
        assert!(matches!(result, Err(e) if e.kind() == io::ErrorKind::TimedOut));
        Ok(())
    }
}

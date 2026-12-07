//! Owned agent binary spawn, bounded capture, and the listening server child.
use std::{
    io::{BufRead, BufReader, Read},
    net::SocketAddr,
    path::Path,
    process::{Child, Command, ExitStatus, Output, Stdio},
    sync::mpsc,
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

const MAX_CAPTURE: u64 = 8 * 1024 * 1024;

pub fn binary() -> Command {
    Command::new(env!("CARGO_BIN_EXE_forge-agent"))
}

fn reader(mut pipe: impl Read + Send + 'static) -> JoinHandle<Vec<u8>> {
    thread::spawn(move || {
        let mut bytes = Vec::new();
        pipe.by_ref()
            .take(MAX_CAPTURE + 1)
            .read_to_end(&mut bytes)
            .unwrap();
        bytes
    })
}

struct Guard(Child);
impl Guard {
    fn wait(&mut self, timeout: Duration) -> Option<ExitStatus> {
        let limit = Instant::now() + timeout;
        loop {
            if let Some(status) = self.0.try_wait().expect("poll owned child") {
                return Some(status);
            }
            if Instant::now() >= limit {
                return None;
            }
            thread::sleep(Duration::from_millis(5));
        }
    }
    fn stop(&mut self) {
        if self.0.try_wait().ok().flatten().is_none() {
            let _ = self.0.kill();
        }
        let _ = self.0.wait();
    }
}
impl Drop for Guard {
    fn drop(&mut self) {
        self.stop();
    }
}

pub fn run(mut command: Command, timeout: Duration) -> Output {
    let mut child = Guard(
        command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn real agent executable"),
    );
    let stdout = reader(child.0.stdout.take().unwrap());
    let stderr = reader(child.0.stderr.take().unwrap());
    let status = child.wait(timeout);
    if status.is_none() {
        child.stop();
    }
    let stdout = stdout.join().unwrap();
    let stderr = stderr.join().unwrap();
    assert!(
        stdout.len() <= MAX_CAPTURE as usize && stderr.len() <= MAX_CAPTURE as usize,
        "bounded test capture exceeded"
    );
    let status = status.unwrap_or_else(|| {
        panic!(
            "owned child exceeded test deadline: {}",
            String::from_utf8_lossy(&stderr)
        )
    });
    Output {
        status,
        stdout,
        stderr,
    }
}

pub fn success(output: &Output) -> &str {
    assert!(
        output.status.success(),
        "exit {:?}: {}",
        output.status.code(),
        String::from_utf8_lossy(&output.stderr)
    );
    std::str::from_utf8(&output.stdout).expect("CLI output is UTF-8 YAML/help")
}
pub fn failure(output: &Output) -> &str {
    assert!(
        !output.status.success(),
        "unexpected success: {}",
        String::from_utf8_lossy(&output.stdout)
    );
    assert!(
        output.stdout.is_empty(),
        "failure emitted partial success output"
    );
    let stderr = std::str::from_utf8(&output.stderr).unwrap();
    assert!(!stderr.is_empty(), "failure needs a diagnostic");
    assert!(!stderr.contains("PRIVATE KEY"));
    stderr
}

pub struct Server {
    child: Guard,
    stdout: Option<JoinHandle<Vec<u8>>>,
    stderr: Option<JoinHandle<Vec<u8>>>,
    #[cfg(unix)]
    diagnostics: mpsc::Receiver<Vec<u8>>,
    pub address: SocketAddr,
}
impl Server {
    pub(super) fn start(config: &Path, max_connections: Option<usize>) -> Self {
        let mut command = binary();
        command.arg("serve").arg("--config").arg(config);
        if let Some(max) = max_connections {
            command.arg("--max-connections").arg(max.to_string());
        }
        let mut child = Guard(
            command
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap(),
        );
        let stderr = child.0.stderr.take().unwrap();
        let (notices, diagnostics) = mpsc::channel();
        let stderr = thread::spawn(move || {
            let mut input = BufReader::new(stderr.take(MAX_CAPTURE + 1));
            let mut captured = Vec::new();
            loop {
                let mut line = Vec::new();
                if input.read_until(b'\n', &mut line).unwrap() == 0 {
                    return captured;
                }
                captured.extend_from_slice(&line);
                let _ = notices.send(line);
            }
        });
        #[cfg(not(unix))]
        let _ = diagnostics;
        let stdout = child.0.stdout.take().unwrap();
        let (sender, receiver) = mpsc::sync_channel(1);
        let stdout = thread::spawn(move || {
            let mut input = BufReader::new(stdout);
            let mut first = String::new();
            let result = input.read_line(&mut first).map(|_| first.clone());
            let _ = sender.send(result);
            let mut rest = first.into_bytes();
            input.take(MAX_CAPTURE).read_to_end(&mut rest).unwrap();
            rest
        });
        let ready = receiver.recv_timeout(Duration::from_secs(10));
        let first = match ready {
            Ok(Ok(first)) if first.starts_with("READY ") => first,
            other => {
                child.stop();
                let diagnostic = stderr.join().unwrap();
                let _ = stdout.join();
                panic!(
                    "agent did not publish readiness ({other:?}): {}",
                    String::from_utf8_lossy(&diagnostic)
                );
            }
        };
        let address = first
            .trim()
            .strip_prefix("READY ")
            .unwrap()
            .parse()
            .expect("ready address");
        Self {
            child,
            stdout: Some(stdout),
            stderr: Some(stderr),
            #[cfg(unix)]
            diagnostics,
            address,
        }
    }
    pub fn wait_success(&mut self) {
        let status = self.child.wait(Duration::from_secs(10));
        if status.is_none() {
            self.child.stop();
        }
        let stdout = self.stdout.take().unwrap().join().unwrap();
        let stderr = self.stderr.take().unwrap().join().unwrap();
        assert!(stdout.len() <= MAX_CAPTURE as usize && stderr.len() <= MAX_CAPTURE as usize);
        let status = status.expect("server did not stop within bounded test wait");
        assert!(
            status.success(),
            "server failed: {}",
            String::from_utf8_lossy(&stderr)
        );
    }
    #[cfg(unix)]
    pub fn signal(&self, signal: nix::sys::signal::Signal) {
        let pid = nix::unistd::Pid::from_raw(self.child.0.id().try_into().unwrap());
        nix::sys::signal::kill(pid, signal).expect("signal this test's child only");
    }
    #[cfg(unix)]
    pub fn wait_stop_requested(&self) {
        let end = Instant::now() + Duration::from_secs(5);
        loop {
            let remaining = end.saturating_duration_since(Instant::now());
            let line = self
                .diagnostics
                .recv_timeout(remaining)
                .expect("signal handler must acknowledge its stored stop flag");
            if line == b"STOP REQUESTED\n" {
                return;
            }
        }
    }
}
impl Drop for Server {
    fn drop(&mut self) {
        self.child.stop();
        if let Some(reader) = self.stdout.take() {
            let _ = reader.join();
        }
        if let Some(reader) = self.stderr.take() {
            let _ = reader.join();
        }
    }
}

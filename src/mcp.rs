//! Minimal, size-bounded MCP stdio client for the local Cua Driver.

use serde_json::{json, Value};
use std::{
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

const MAX_MESSAGE_BYTES: usize = 96 * 1024 * 1024;
const STARTUP_TIMEOUT: Duration = Duration::from_secs(60);
const CALL_TIMEOUT: Duration = Duration::from_secs(120);
const PROTOCOL_VERSION: &str = "2025-06-18";

pub struct DriverClient {
    binary: PathBuf,
    app_daemon: bool,
    child: Option<Child>,
    tree: Option<rpi_plugin_sdk::process::ProcessTree>,
    stdin: Option<ChildStdin>,
    rx: Option<mpsc::Receiver<Result<Value, String>>>,
    stderr_tail: std::sync::Arc<std::sync::Mutex<String>>,
    next_id: u64,
}

impl DriverClient {
    pub fn new(binary: PathBuf, app_daemon: bool) -> Self {
        Self {
            binary,
            app_daemon,
            child: None,
            tree: None,
            stdin: None,
            rx: None,
            stderr_tail: std::sync::Arc::new(std::sync::Mutex::new(String::new())),
            next_id: 0,
        }
    }

    fn failure_detail(&self, base: &str) -> String {
        let tail = self
            .stderr_tail
            .lock()
            .ok()
            .map(|s| s.trim().to_owned())
            .unwrap_or_default();
        if tail.is_empty() {
            base.to_owned()
        } else {
            format!("{base}; driver stderr: {tail}")
        }
    }

    pub fn is_alive(&mut self) -> bool {
        match self.child.as_mut().and_then(|c| c.try_wait().ok()) {
            Some(None) => true,
            _ => {
                self.shutdown();
                false
            }
        }
    }

    pub fn ensure_started(&mut self) -> Result<(), String> {
        if self.is_alive() {
            return Ok(());
        }
        if !self.binary.is_file() {
            return Err(format!(
                "cua-driver is not installed at {}; call computer_use_setup first",
                self.binary.display()
            ));
        }
        if self.app_daemon && !cfg!(target_os = "macos") {
            return Err("the CuaDriver.app daemon socket mode is only supported on macOS; use direct mode on this platform".into());
        }
        let mut command = Command::new(&self.binary);
        command.env_clear();
        for (key, value) in crate::policy::scrubbed_environment() {
            command.env(key, value);
        }
        if self.app_daemon {
            command.args(["mcp", "--socket"]);
            command.arg(crate::host_app::daemon_socket_path());
        } else {
            command.args(["mcp", "--direct"]);
        }
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        rpi_plugin_sdk::process::ProcessTree::prepare(&mut command);
        let mut child = command
            .spawn()
            .map_err(|e| format!("failed to spawn cua-driver: {e}"))?;
        let tree = rpi_plugin_sdk::process::ProcessTree::attach(&child).ok();
        let stdin = child.stdin.take().ok_or("missing driver stdin")?;
        let stdout: ChildStdout = child.stdout.take().ok_or("missing driver stdout")?;
        if let Some(mut stderr) = child.stderr.take() {
            let tail = std::sync::Arc::clone(&self.stderr_tail);
            if let Ok(mut buf) = tail.lock() {
                buf.clear();
            }
            thread::Builder::new()
                .name("rpi-cua-stderr".into())
                .spawn(move || {
                    use std::io::Read as _;
                    let mut chunk = [0u8; 1024];
                    while let Ok(n) = stderr.read(&mut chunk) {
                        if n == 0 {
                            break;
                        }
                        if let Ok(mut buf) = tail.lock() {
                            buf.push_str(&String::from_utf8_lossy(&chunk[..n]));
                            let excess = buf.len().saturating_sub(8192);
                            if excess > 0 {
                                let keep = buf.split_off(excess);
                                *buf = keep;
                            }
                        }
                    }
                })
                .ok();
        }
        let (tx, rx) = mpsc::channel();
        thread::Builder::new()
            .name("rpi-cua-mcp-reader".into())
            .spawn(move || {
                let mut reader = BufReader::new(stdout);
                loop {
                    let mut line = Vec::new();
                    let read = match reader.read_until(b'\n', &mut line) {
                        Ok(n) => n,
                        Err(e) => {
                            let _ = tx.send(Err(format!("driver stdout read failed: {e}")));
                            break;
                        }
                    };
                    if read == 0 {
                        let _ = tx.send(Err("cua-driver closed stdout (EOF)".into()));
                        break;
                    }
                    if line.len() > MAX_MESSAGE_BYTES {
                        let _ = tx.send(Err("cua-driver response exceeds 96 MiB limit".into()));
                        break;
                    }
                    let trimmed = match std::str::from_utf8(&line) {
                        Ok(s) => s.trim(),
                        Err(_) => continue,
                    };
                    if trimmed.is_empty() {
                        continue;
                    }
                    let parsed = serde_json::from_str::<Value>(trimmed)
                        .map_err(|e| format!("invalid JSON from cua-driver: {e}"));
                    if tx.send(parsed).is_err() {
                        break;
                    }
                }
            })
            .map_err(|e| format!("failed to spawn driver reader thread: {e}"))?;

        self.child = Some(child);
        self.tree = tree;
        self.stdin = Some(stdin);
        self.rx = Some(rx);
        self.next_id = 0;

        let init = self.request(
            "initialize",
            json!({
                "protocolVersion": PROTOCOL_VERSION,
                "capabilities": {},
                "clientInfo": {"name": "rpi-computer-use", "version": env!("CARGO_PKG_VERSION")}
            }),
            STARTUP_TIMEOUT,
        );
        match init {
            Ok(_) => {
                self.notify("notifications/initialized", json!({}))?;
                Ok(())
            }
            Err(e) => {
                self.shutdown();
                Err(e)
            }
        }
    }

    fn write_message(&mut self, value: &Value) -> Result<(), String> {
        let stdin = self.stdin.as_mut().ok_or("driver stdin unavailable")?;
        let mut bytes = serde_json::to_vec(value).map_err(|e| e.to_string())?;
        bytes.push(b'\n');
        stdin
            .write_all(&bytes)
            .map_err(|e| format!("driver stdin write failed: {e}"))?;
        stdin
            .flush()
            .map_err(|e| format!("driver stdin flush failed: {e}"))
    }

    fn notify(&mut self, method: &str, params: Value) -> Result<(), String> {
        self.write_message(&json!({"jsonrpc":"2.0","method":method,"params":params}))
    }

    pub fn request(
        &mut self,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value, String> {
        self.next_id += 1;
        let id = self.next_id;
        self.write_message(&json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}))?;
        let rx = self.rx.as_ref().ok_or("driver reader unavailable")?;
        let deadline = Instant::now() + timeout;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(format!(
                    "cua-driver {method} timed out after {}s",
                    timeout.as_secs()
                ));
            }
            match rx.recv_timeout(remaining) {
                Ok(Ok(message)) => {
                    if message.get("id").and_then(Value::as_u64) != Some(id) {
                        continue; // notification or unrelated response
                    }
                    if let Some(error) = message.get("error") {
                        return Err(format!("driver {method} error: {error}"));
                    }
                    return Ok(message.get("result").cloned().unwrap_or(Value::Null));
                }
                Ok(Err(e)) => return Err(e),
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    // Kill the child so a timed-out click/type cannot fire later.
                    self.shutdown();
                    return Err(format!("cua-driver {method} timed out"));
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    let detail = self.failure_detail("cua-driver reader disconnected");
                    self.shutdown();
                    return Err(detail);
                }
            }
        }
    }

    pub fn call_tool(&mut self, operation: &str, arguments: Value) -> Result<Value, String> {
        self.ensure_started()?;
        let result = self.request(
            "tools/call",
            json!({"name":operation,"arguments":arguments}),
            CALL_TIMEOUT,
        );
        if result.is_err() && !self.is_alive() {
            self.shutdown();
        }
        result
    }

    pub fn shutdown(&mut self) {
        if let Some(tree) = self.tree.take() {
            tree.kill();
        }
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        self.stdin = None;
        self.rx = None;
    }
}

impl Drop for DriverClient {
    fn drop(&mut self) {
        self.shutdown();
    }
}

pub fn state_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("RPI_COMPUTER_USE_DIR") {
        return PathBuf::from(dir);
    }
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".rpi/computer-use")
}

pub fn binary_in_venv(root: &Path) -> PathBuf {
    if cfg!(windows) {
        root.join("venv/Scripts/cua-driver.exe")
    } else {
        root.join("venv/bin/cua-driver")
    }
}

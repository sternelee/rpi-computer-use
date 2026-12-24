//! Minimal, size-bounded MCP stdio client for the local Cua Driver.

use serde_json::{json, Value};
use std::{
    io::{self, BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
    sync::atomic::AtomicBool,
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

const MAX_MESSAGE_BYTES: usize = 32 * 1024 * 1024;
const STARTUP_TIMEOUT: Duration = Duration::from_secs(60);
const CALL_TIMEOUT: Duration = Duration::from_secs(120);
const POLL_SLICE: Duration = Duration::from_millis(50);
const PROTOCOL_VERSION: &str = "2025-06-18";

enum BoundedLine {
    Eof,
    Line(Vec<u8>),
    TooLarge,
}

fn read_line_bounded<R: BufRead>(reader: &mut R, limit: usize) -> io::Result<BoundedLine> {
    let mut line = Vec::new();
    loop {
        let available = reader.fill_buf()?;
        if available.is_empty() {
            return Ok(if line.is_empty() {
                BoundedLine::Eof
            } else {
                BoundedLine::Line(line)
            });
        }
        let (used, complete) = match available.iter().position(|byte| *byte == b'\n') {
            Some(index) => (index + 1, true),
            None => (available.len(), false),
        };
        if line.len().saturating_add(used) > limit {
            return Ok(BoundedLine::TooLarge);
        }
        line.extend_from_slice(&available[..used]);
        reader.consume(used);
        if complete {
            return Ok(BoundedLine::Line(line));
        }
    }
}

pub struct DriverClient {
    binary: PathBuf,
    app_daemon: bool,
    child: Option<Child>,
    tree: Option<rpi_plugin_sdk::process::ProcessTree>,
    stdin: Option<ChildStdin>,
    rx: Option<mpsc::Receiver<Result<Value, String>>>,
    stderr_tail: std::sync::Arc<std::sync::Mutex<String>>,
    next_id: u64,
    reader_thread: Option<thread::JoinHandle<()>>,
    stderr_thread: Option<thread::JoinHandle<()>>,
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
            reader_thread: None,
            stderr_thread: None,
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

    pub fn ensure_started_with_cancel(
        &mut self,
        cancel: Option<&AtomicBool>,
    ) -> Result<(), String> {
        if crate::is_stop_requested(cancel) {
            return Err("cancelled".into());
        }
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
        let stdin = match child.stdin.take() {
            Some(stdin) => stdin,
            None => {
                if let Some(tree) = &tree {
                    tree.kill();
                }
                let _ = child.kill();
                let _ = child.wait();
                return Err("missing driver stdin".into());
            }
        };
        let stdout: ChildStdout = match child.stdout.take() {
            Some(stdout) => stdout,
            None => {
                if let Some(tree) = &tree {
                    tree.kill();
                }
                let _ = child.kill();
                let _ = child.wait();
                return Err("missing driver stdout".into());
            }
        };
        let stderr_thread = child.stderr.take().and_then(|mut stderr| {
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
                .ok()
        });
        let (tx, rx) = mpsc::channel();
        let reader_thread = match thread::Builder::new()
            .name("rpi-cua-mcp-reader".into())
            .spawn(move || {
                let mut reader = BufReader::new(stdout);
                loop {
                    let line = match read_line_bounded(&mut reader, MAX_MESSAGE_BYTES) {
                        Ok(BoundedLine::Eof) => {
                            let _ = tx.send(Err("cua-driver closed stdout (EOF)".into()));
                            break;
                        }
                        Ok(BoundedLine::TooLarge) => {
                            let _ = tx.send(Err(format!(
                                "cua-driver response exceeds {} MiB limit",
                                MAX_MESSAGE_BYTES / (1024 * 1024)
                            )));
                            break;
                        }
                        Ok(BoundedLine::Line(line)) => line,
                        Err(e) => {
                            let _ = tx.send(Err(format!("driver stdout read failed: {e}")));
                            break;
                        }
                    };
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
            }) {
            Ok(handle) => handle,
            Err(e) => {
                if let Some(tree) = &tree {
                    tree.kill();
                }
                let _ = child.kill();
                let _ = child.wait();
                if let Some(handle) = stderr_thread {
                    let _ = handle.join();
                }
                return Err(format!("failed to spawn driver reader thread: {e}"));
            }
        };

        self.child = Some(child);
        self.tree = tree;
        self.stdin = Some(stdin);
        self.rx = Some(rx);
        self.reader_thread = Some(reader_thread);
        self.stderr_thread = stderr_thread;
        self.next_id = 0;

        let init = self.request_with_cancel(
            "initialize",
            json!({
                "protocolVersion": PROTOCOL_VERSION,
                "capabilities": {},
                "clientInfo": {"name": "rpi-computer-use", "version": env!("CARGO_PKG_VERSION")}
            }),
            STARTUP_TIMEOUT,
            cancel,
        );
        match init {
            Ok(_) => match self.notify("notifications/initialized", json!({})) {
                Ok(()) => Ok(()),
                Err(e) => {
                    self.shutdown();
                    Err(e)
                }
            },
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

    pub fn request_with_cancel(
        &mut self,
        method: &str,
        params: Value,
        timeout: Duration,
        cancel: Option<&AtomicBool>,
    ) -> Result<Value, String> {
        if crate::is_stop_requested(cancel) {
            return Err("cancelled".into());
        }
        self.next_id += 1;
        let id = self.next_id;
        self.write_message(&json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}))?;
        let deadline = Instant::now() + timeout;
        loop {
            if crate::is_stop_requested(cancel) {
                self.shutdown();
                return Err(format!("cua-driver {method} cancelled"));
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                self.shutdown();
                return Err(format!(
                    "cua-driver {method} timed out after {}s",
                    timeout.as_secs()
                ));
            }
            let received = {
                let rx = self.rx.as_ref().ok_or("driver reader unavailable")?;
                rx.recv_timeout(remaining.min(POLL_SLICE))
            };
            match received {
                Ok(Ok(message)) => {
                    if message.get("id").and_then(Value::as_u64) != Some(id) {
                        continue; // notification or unrelated response
                    }
                    if let Some(error) = message.get("error") {
                        return Err(format!("driver {method} error: {error}"));
                    }
                    return Ok(message.get("result").cloned().unwrap_or(Value::Null));
                }
                Ok(Err(e)) => {
                    self.shutdown();
                    return Err(e);
                }
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    let detail = self.failure_detail("cua-driver reader disconnected");
                    self.shutdown();
                    return Err(detail);
                }
            }
        }
    }

    pub fn call_tool_with_cancel(
        &mut self,
        operation: &str,
        arguments: Value,
        cancel: Option<&AtomicBool>,
    ) -> Result<Value, String> {
        if let Err(e) = self.ensure_started_with_cancel(cancel) {
            self.shutdown();
            return Err(e);
        }
        let result = self.request_with_cancel(
            "tools/call",
            json!({"name":operation,"arguments":arguments}),
            CALL_TIMEOUT,
            cancel,
        );
        if result.is_err() && !self.is_alive() {
            self.shutdown();
        }
        result
    }

    pub fn shutdown(&mut self) {
        self.stdin = None;
        if let Some(tree) = self.tree.take() {
            tree.kill();
        }
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        self.rx = None;
        if let Some(handle) = self.reader_thread.take() {
            let _ = handle.join();
        }
        if let Some(handle) = self.stderr_thread.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for DriverClient {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn shutdown_kills_driver_and_joins_threads() {
        let _guard = crate::test_lock();
        let root =
            std::env::temp_dir().join(format!("rpi-computer-use-mcp-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).expect("create test dir");
        let pidfile = root.join("driver.pid");
        let script = root.join("cua-driver");
        let body = r#"#!/bin/sh
printf '%s\n' "$$" > '__PIDFILE__'
while IFS= read -r line; do
  case "$line" in
    *'"method":"initialize"'*)
      printf '{"jsonrpc":"2.0","id":1,"result":{}}\n'
      ;;
    *'"method":"tools/call"'*)
      id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9]*\).*/\1/p')
      printf '{"jsonrpc":"2.0","id":%s,"result":{"content":[]}}\n' "$id"
      ;;
  esac
done
"#
        .replace("__PIDFILE__", &pidfile.display().to_string());
        fs::write(&script, body).expect("write fake driver");
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).expect("chmod fake driver");

        let mut client = DriverClient::new(script, false);
        client
            .ensure_started_with_cancel(None)
            .expect("start fake driver");
        let result = client
            .call_tool_with_cancel("list_apps", json!({}), None)
            .expect("call fake driver");
        assert!(result["content"].is_array());
        let pid = fs::read_to_string(&pidfile)
            .expect("read driver pid")
            .trim()
            .to_owned();
        assert!(!pid.is_empty());

        client.shutdown();
        let alive = std::process::Command::new("kill")
            .args(["-0", &pid])
            .stderr(Stdio::null())
            .status()
            .expect("check driver process")
            .success();
        assert!(!alive, "driver process {pid} remained alive after shutdown");
        let _ = fs::remove_dir_all(&root);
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

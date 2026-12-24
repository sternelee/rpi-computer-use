//! Local provisioning of Cua Driver and bundled cursor themes, plus status.

use serde_json::{json, Value};
use std::{
    ffi::OsStr,
    fs,
    io::Read,
    path::{Path, PathBuf},
    process::{Command, ExitStatus, Output, Stdio},
    sync::atomic::AtomicBool,
    time::{Duration, Instant},
};

use crate::mcp::{binary_in_venv, state_dir};

pub const CUA_DRIVER_SPEC: &str = "cua-driver==0.30.4";
pub const CUA_DRIVER_VERSION: &str = "0.30.4";

mod embedded {
    include!(concat!(env!("OUT_DIR"), "/themes.rs"));
}

pub fn user_theme_dir() -> Option<PathBuf> {
    std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
        .map(|base| base.join("cua-driver/cursor-themes"))
}

fn install_cursor_themes_into(dest: &Path, cancel: Option<&AtomicBool>) -> Result<usize, String> {
    fs::create_dir_all(dest).map_err(|e| format!("create theme dir: {e}"))?;
    let mut installed = 0;
    for (name, bytes) in embedded::THEMES {
        if crate::is_stop_requested(cancel) {
            return Err("cancelled".into());
        }
        fs::write(dest.join(name), bytes).map_err(|e| format!("install theme {name}: {e}"))?;
        installed += 1;
    }
    Ok(installed)
}

/// Install the compiled-in `.cua-theme` assets into the user's Cua theme store.
pub fn install_cursor_themes() -> Result<usize, String> {
    install_cursor_themes_with_cancel(None)
}

pub fn install_cursor_themes_with_cancel(cancel: Option<&AtomicBool>) -> Result<usize, String> {
    let Some(dest) = user_theme_dir() else {
        return Err("cannot resolve HOME/XDG_DATA_HOME for cursor themes".into());
    };
    install_cursor_themes_into(&dest, cancel)
}

fn runtime_mode_path(root: &Path) -> PathBuf {
    root.join("runtime-mode")
}

/// Persisted runtime mode. Defaults to desktop-host on macOS and direct elsewhere.
pub fn configured_runtime_mode(root: &Path) -> String {
    match fs::read_to_string(runtime_mode_path(root)) {
        Ok(mode) if mode.trim() == "direct" => "direct".into(),
        Ok(mode) if mode.trim() == "desktop-host" => "desktop-host".into(),
        _ if cfg!(target_os = "macos") => "desktop-host".into(),
        _ => "direct".into(),
    }
}

pub fn set_runtime_mode(root: &Path, mode: &str) -> Result<(), String> {
    if !["direct", "desktop-host"].contains(&mode) {
        return Err("runtime mode must be 'direct' or 'desktop-host'".into());
    }
    fs::create_dir_all(root).map_err(|e| format!("create state dir: {e}"))?;
    let path = runtime_mode_path(root);
    let temp = root.join(format!(".runtime-mode-{}", std::process::id()));
    fs::write(&temp, format!("{mode}\n")).map_err(|e| format!("write runtime mode: {e}"))?;
    fs::rename(&temp, &path).map_err(|e| {
        let _ = fs::remove_file(&temp);
        format!("save runtime mode: {e}")
    })
}

/// Effective daemon choice for a session. An explicit `direct` value overrides
/// the persisted mode; the signed app is only used when installed on macOS.
pub fn use_app_daemon(root: &Path, direct: Option<bool>) -> bool {
    if !cfg!(target_os = "macos") {
        return false;
    }
    if !crate::host_app::desktop_app_path(root)
        .join("Contents/MacOS/cua-driver")
        .is_file()
    {
        return false;
    }
    match direct {
        Some(true) => false,
        Some(false) => true,
        None => configured_runtime_mode(root) != "direct",
    }
}

fn provision_command_path(program: impl AsRef<OsStr>) -> Command {
    let mut command = Command::new(program);
    command.env_clear();
    for (key, value) in crate::policy::scrubbed_environment() {
        command.env(key, value);
    }
    command
}

fn provision_command(program: &str) -> Command {
    provision_command_path(program)
}

fn run_command_with_cancel(
    mut command: Command,
    label: &str,
    cancel: Option<&AtomicBool>,
) -> Result<ExitStatus, String> {
    if crate::is_stop_requested(cancel) {
        return Err("cancelled".into());
    }
    command.stdin(Stdio::null());
    rpi_plugin_sdk::process::ProcessTree::prepare(&mut command);
    let mut child = command
        .spawn()
        .map_err(|e| format!("{label} failed: {e}"))?;
    let tree = rpi_plugin_sdk::process::ProcessTree::attach(&child).ok();
    loop {
        if crate::is_stop_requested(cancel) {
            if let Some(tree) = &tree {
                tree.kill();
            }
            let _ = child.kill();
            let _ = child.wait();
            return Err("cancelled".into());
        }
        match child.try_wait() {
            Ok(Some(status)) => return Ok(status),
            Ok(None) => std::thread::sleep(Duration::from_millis(50)),
            Err(e) => {
                if let Some(tree) = &tree {
                    tree.kill();
                }
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("{label} wait failed: {e}"));
            }
        }
    }
}

fn capture_command_with_cancel(
    mut command: Command,
    label: &str,
    timeout: Duration,
    cancel: Option<&AtomicBool>,
) -> Result<Output, String> {
    if crate::is_stop_requested(cancel) {
        return Err("cancelled".into());
    }
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    rpi_plugin_sdk::process::ProcessTree::prepare(&mut command);
    let mut child = command
        .spawn()
        .map_err(|e| format!("{label} failed: {e}"))?;
    let tree = rpi_plugin_sdk::process::ProcessTree::attach(&child).ok();
    let deadline = Instant::now() + timeout;
    loop {
        if crate::is_stop_requested(cancel) {
            if let Some(tree) = &tree {
                tree.kill();
            }
            let _ = child.kill();
            let _ = child.wait();
            return Err("cancelled".into());
        }
        if Instant::now() >= deadline {
            if let Some(tree) = &tree {
                tree.kill();
            }
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!("{label} timed out"));
        }
        match child.try_wait() {
            Ok(Some(status)) => {
                let mut stdout = Vec::new();
                let mut stderr = Vec::new();
                if let Some(pipe) = child.stdout.take() {
                    pipe.take(64 * 1024)
                        .read_to_end(&mut stdout)
                        .map_err(|e| format!("read {label} stdout failed: {e}"))?;
                }
                if let Some(pipe) = child.stderr.take() {
                    pipe.take(64 * 1024)
                        .read_to_end(&mut stderr)
                        .map_err(|e| format!("read {label} stderr failed: {e}"))?;
                }
                return Ok(Output {
                    status,
                    stdout,
                    stderr,
                });
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(50)),
            Err(e) => {
                if let Some(tree) = &tree {
                    tree.kill();
                }
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("{label} wait failed: {e}"));
            }
        }
    }
}

fn python_version_ok(output: &Output) -> bool {
    if !output.status.success() {
        return false;
    }
    let combined = format!(
        "{} {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    combined.split_whitespace().any(|token| {
        let token = token.trim_matches(|c: char| !c.is_ascii_digit() && c != '.');
        let mut parts = token.split('.');
        let major = parts.next().and_then(|p| p.parse::<u32>().ok());
        let minor = parts.next().and_then(|p| p.parse::<u32>().ok());
        major.is_some_and(|major| major >= 3) && minor.is_some_and(|minor| minor >= 10)
    })
}

fn find_python(cancel: Option<&AtomicBool>) -> Result<Option<(String, Vec<String>)>, String> {
    let candidates: &[(&str, &[&str])] = if cfg!(windows) {
        &[
            ("python3.13", &[]),
            ("python3.12", &[]),
            ("python3.11", &[]),
            ("python", &[]),
            ("py", &["-3"]),
        ]
    } else {
        &[
            ("python3.13", &[]),
            ("python3.12", &[]),
            ("python3.11", &[]),
            ("python3", &[]),
            ("python", &[]),
        ]
    };
    for (program, prefix) in candidates {
        if crate::is_stop_requested(cancel) {
            return Err("cancelled".into());
        }
        let mut command = provision_command(program);
        command.args(*prefix).arg("--version");
        let output = match capture_command_with_cancel(
            command,
            &format!("{program} --version"),
            Duration::from_secs(5),
            cancel,
        ) {
            Ok(output) => output,
            Err(_) => {
                if crate::is_stop_requested(cancel) {
                    return Err("cancelled".into());
                }
                continue;
            }
        };
        if python_version_ok(&output) {
            return Ok(Some((
                (*program).to_owned(),
                prefix.iter().map(|arg| (*arg).to_owned()).collect(),
            )));
        }
    }
    Ok(None)
}

fn venv_python(venv: &Path) -> PathBuf {
    if cfg!(windows) {
        venv.join("Scripts/python.exe")
    } else {
        venv.join("bin/python")
    }
}

fn venv_pip(venv: &Path) -> PathBuf {
    if cfg!(windows) {
        venv.join("Scripts/pip.exe")
    } else {
        venv.join("bin/pip")
    }
}

pub fn install_driver_with_cancel(cancel: Option<&AtomicBool>) -> Result<String, String> {
    if crate::is_stop_requested(cancel) {
        return Err("cancelled".into());
    }
    let root = state_dir();
    fs::create_dir_all(&root).map_err(|e| format!("create state dir: {e}"))?;
    let venv = root.join("venv");

    // Prefer uv when available: it provisions a managed Python 3.11+ quickly.
    let uv_available = match capture_command_with_cancel(
        {
            let mut command = provision_command("uv");
            command.arg("--version");
            command
        },
        "uv --version",
        Duration::from_secs(5),
        cancel,
    ) {
        Ok(output) => output.status.success(),
        Err(_) => {
            if crate::is_stop_requested(cancel) {
                return Err("cancelled".into());
            }
            false
        }
    };
    if uv_available {
        let mut cmd = provision_command("uv");
        cmd.args(["venv", "--python", "3.11"]).arg(&venv);
        let status = run_command_with_cancel(cmd, "uv venv", cancel)?;
        if status.success() {
            let mut cmd = provision_command("uv");
            cmd.args(["pip", "install", "--python"])
                .arg(venv_python(&venv))
                .arg(CUA_DRIVER_SPEC);
            let pip_status = run_command_with_cancel(cmd, "uv pip install", cancel)?;
            if pip_status.success() {
                return Ok(format!("cua-driver {CUA_DRIVER_VERSION} installed via uv"));
            }
        }
        if crate::is_stop_requested(cancel) {
            return Err("cancelled".into());
        }
    }

    let (python, prefix) = find_python(cancel)?.ok_or(
        "Python 3.10+ is required to install cua-driver. Install it via Homebrew (`brew install python@3.12`) or python.org.",
    )?;
    let mut cmd = provision_command(&python);
    cmd.args(&prefix).args(["-m", "venv", "--clear"]).arg(&venv);
    let status = run_command_with_cancel(cmd, "python -m venv", cancel)?;
    if !status.success() {
        return Err(format!("{python} -m venv exited with {status}"));
    }
    let pip = venv_pip(&venv);
    if !pip.is_file() {
        return Err(format!("venv pip not found at {}", pip.display()));
    }
    let mut cmd = provision_command_path(&pip);
    cmd.args(["install", "--upgrade", "pip", CUA_DRIVER_SPEC]);
    let status = run_command_with_cancel(cmd, "pip install", cancel)?;
    if !status.success() {
        return Err(format!(
            "pip install {CUA_DRIVER_SPEC} exited with {status}"
        ));
    }
    Ok(format!(
        "cua-driver {CUA_DRIVER_VERSION} installed with {python}"
    ))
}

fn driver_version(binary: &Path) -> Option<String> {
    let mut command = provision_command_path(binary);
    command.arg("--version");
    let out = capture_command_with_cancel(
        command,
        "cua-driver --version",
        Duration::from_secs(5),
        None,
    )
    .ok()?;
    if !out.status.success() {
        return None;
    }
    Some(
        String::from_utf8_lossy(&out.stdout)
            .split_whitespace()
            .last()
            .unwrap_or("unknown")
            .to_owned(),
    )
}

/// Best-effort macOS permission guidance based on whether the signed host app
/// is installed. Never triggers a system permission prompt.
pub fn permission_status() -> Value {
    if !cfg!(target_os = "macos") {
        return json!("not_applicable");
    }
    let root = state_dir();
    let host = crate::host_app::desktop_app_path(&root);
    let host_bin = host.join("Contents/MacOS/cua-driver");
    if host_bin.is_file() {
        return json!({
            "desktopHostInstalled": true,
            "note": "Grant Accessibility and Screen Recording to CuaDriver.app in System Settings > Privacy & Security, then restart rpi."
        });
    }
    json!({
        "desktopHostInstalled": false,
        "note": "Direct mode inherits Accessibility and Screen Recording grants from the terminal app running rpi."
    })
}

pub fn status_report(client_running: bool, session_id: Option<&str>) -> Value {
    let daemon_socket_ready = if cfg!(target_os = "macos") {
        json!(crate::host_app::daemon_running())
    } else {
        Value::Null
    };
    let root = state_dir();
    let binary = binary_in_venv(&root);
    let installed = binary.is_file();
    let version = if installed {
        driver_version(&binary)
    } else {
        None
    };
    let theme_count = user_theme_dir()
        .and_then(|d| fs::read_dir(d).ok())
        .map(|it| {
            it.filter(|e| {
                e.as_ref().is_ok_and(|p| {
                    p.path().extension().and_then(|s| s.to_str()) == Some("cua-theme")
                })
            })
            .count()
        })
        .unwrap_or(0);
    json!({
        "stateDir": root,
        "driverInstalled": installed,
        "driverBinary": binary,
        "driverVersion": version,
        "runtimeMode": configured_runtime_mode(&root),
        "effectiveRuntimeMode": if use_app_daemon(&root, None) { "desktop-host" } else { "direct" },
        "sessionRunning": client_running,
        "sessionId": session_id,
        "cursorThemesInstalled": theme_count,
        "platform": std::env::consts::OS,
        "permissions": permission_status(),
        "daemonSocketReady": daemon_socket_ready,
        "ready": installed,
        "nextStep": if installed { "Call computer_use_windows or computer_use_desktop_state to observe before acting." } else { "Call computer_use_setup to install the local Cua Driver." },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_themes_install_without_source_tree() {
        let _guard = crate::test_lock();
        assert!(embedded::THEMES.len() >= 24);
        assert!(embedded::THEMES
            .iter()
            .any(|(name, _)| *name == "unknown.cua-theme"));
        assert!(embedded::THEMES.iter().all(|(_, bytes)| !bytes.is_empty()));

        let dest = std::env::temp_dir().join(format!(
            "rpi-computer-use-themes-test-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dest);
        let installed = install_cursor_themes_into(&dest, None).expect("install embedded themes");
        assert_eq!(installed, embedded::THEMES.len());
        let expected = embedded::THEMES
            .iter()
            .find(|(name, _)| *name == "openai.cua-theme")
            .expect("openai theme");
        assert_eq!(
            fs::read(dest.join(expected.0)).expect("read installed theme"),
            expected.1
        );
        let _ = fs::remove_dir_all(&dest);
    }

    #[test]
    #[cfg(unix)]
    fn capture_command_times_out() {
        let _guard = crate::test_lock();
        let mut command = Command::new("/bin/sh");
        command.args(["-c", "sleep 5"]);
        let started = Instant::now();
        let error =
            capture_command_with_cancel(command, "test timeout", Duration::from_millis(100), None)
                .expect_err("command should time out");
        assert!(error.contains("timed out"), "{error}");
        assert!(started.elapsed() < Duration::from_secs(2));
    }

    #[test]
    #[cfg(unix)]
    fn capture_command_can_be_cancelled() {
        let _guard = crate::test_lock();
        let flag = std::sync::Arc::new(AtomicBool::new(false));
        let setter = std::sync::Arc::clone(&flag);
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            setter.store(true, std::sync::atomic::Ordering::SeqCst);
        });
        let mut command = Command::new("/bin/sh");
        command.args(["-c", "sleep 5"]);
        let started = Instant::now();
        let error = capture_command_with_cancel(
            command,
            "test cancel",
            Duration::from_secs(5),
            Some(&flag),
        )
        .expect_err("command should be cancelled");
        assert_eq!(error, "cancelled");
        assert!(started.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn runtime_mode_is_persisted() {
        let root =
            std::env::temp_dir().join(format!("rpi-computer-use-mode-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).expect("create mode test dir");
        assert!(set_runtime_mode(&root, "invalid").is_err());
        set_runtime_mode(&root, "direct").expect("set direct");
        assert_eq!(configured_runtime_mode(&root), "direct");
        set_runtime_mode(&root, "desktop-host").expect("set desktop host");
        assert_eq!(configured_runtime_mode(&root), "desktop-host");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn python_version_parser_accepts_310_plus() {
        let output = |text: &str| Output {
            status: exit_status(0),
            stdout: text.as_bytes().to_vec(),
            stderr: Vec::new(),
        };
        assert!(python_version_ok(&output("Python 3.12.4\n")));
        assert!(python_version_ok(&output("Python 3.10.0\n")));
        assert!(!python_version_ok(&output("Python 3.9.18\n")));
        assert!(!python_version_ok(&output("Python 2.7.18\n")));
    }

    fn exit_status(code: i32) -> ExitStatus {
        #[cfg(unix)]
        {
            use std::os::unix::process::ExitStatusExt;
            ExitStatus::from_raw(code << 8)
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::ExitStatusExt;
            ExitStatus::from_raw(code as u32)
        }
    }
}

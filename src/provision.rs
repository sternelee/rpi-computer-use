//! Local provisioning of Cua Driver and bundled cursor themes, plus status.

use serde_json::{json, Value};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

use crate::mcp::{binary_in_venv, state_dir};

pub fn themes_source_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("themes")
}

pub fn user_theme_dir() -> Option<PathBuf> {
    std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
        .map(|base| base.join("cua-driver/cursor-themes"))
}

/// Install reviewed `.cua-theme` files into the user's Cua theme store.
pub fn install_cursor_themes() -> Result<usize, String> {
    let Some(dest) = user_theme_dir() else {
        return Err("cannot resolve HOME/XDG_DATA_HOME for cursor themes".into());
    };
    fs::create_dir_all(&dest).map_err(|e| format!("create theme dir: {e}"))?;
    let mut installed = 0;
    for entry in
        fs::read_dir(themes_source_dir()).map_err(|e| format!("read bundled themes: {e}"))?
    {
        let path = entry.map_err(|e| e.to_string())?.path();
        if path.extension().and_then(|e| e.to_str()) == Some("cua-theme") {
            if let Some(name) = path.file_name() {
                fs::copy(&path, dest.join(name)).map_err(|e| format!("install theme: {e}"))?;
                installed += 1;
            }
        }
    }
    Ok(installed)
}

fn find_python() -> Option<String> {
    for candidate in ["python3.13", "python3.12", "python3.11", "python3"] {
        let ok = Command::new(candidate)
            .arg("--version")
            .output()
            .is_ok_and(|out| {
                if !out.status.success() {
                    return false;
                }
                let text = String::from_utf8_lossy(&out.stdout);
                let parts: Vec<u32> = text
                    .split_whitespace()
                    .nth(1)
                    .unwrap_or("")
                    .split('.')
                    .filter_map(|p| p.parse().ok())
                    .collect();
                parts.first().copied() >= Some(3) && parts.get(1).copied().unwrap_or(0) >= 10
            });
        if ok {
            return Some(candidate.to_owned());
        }
    }
    None
}

pub fn install_driver() -> Result<String, String> {
    let root = state_dir();
    fs::create_dir_all(&root).map_err(|e| format!("create state dir: {e}"))?;
    let venv = root.join("venv");
    let spec = "cua-driver>=0.30.2";

    // Prefer uv when available: it provisions a managed Python 3.11+ quickly.
    if Command::new("uv")
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success())
    {
        let status = Command::new("uv")
            .args(["venv", "--python", "3.11"])
            .arg(&venv)
            .status()
            .map_err(|e| format!("uv venv failed: {e}"))?;
        if status.success() {
            let pip_status = Command::new("uv")
                .args(["pip", "install", "--python"])
                .arg(venv.join("bin/python"))
                .arg(spec)
                .status()
                .map_err(|e| format!("uv pip install failed: {e}"))?;
            if pip_status.success() {
                return Ok("cua-driver installed via uv".into());
            }
        }
    }

    let python = find_python().ok_or(
        "Python 3.10+ is required to install cua-driver. Install it via Homebrew (`brew install python@3.12`) or python.org.",
    )?;
    let status = Command::new(&python)
        .args(["-m", "venv"])
        .arg(&venv)
        .status()
        .map_err(|e| format!("python -m venv failed: {e}"))?;
    if !status.success() {
        return Err(format!("{python} -m venv exited with {status}"));
    }
    let pip = Command::new(venv.join("bin/pip"))
        .args(["install", "--upgrade", "pip", spec])
        .status()
        .map_err(|e| format!("pip install failed: {e}"))?;
    if !pip.success() {
        return Err(format!("pip install {spec} exited with {pip}"));
    }
    Ok(format!("cua-driver installed with {python}"))
}

fn driver_version(binary: &Path) -> Option<String> {
    let out = Command::new(binary).arg("--version").output().ok()?;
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

/// Best-effort macOS permission probe via Cua Driver's signed host binary or
/// direct self-check. Never triggers a system permission prompt.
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

pub fn status_report(client_running: bool) -> Value {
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
        "sessionRunning": client_running,
        "cursorThemesInstalled": theme_count,
        "platform": std::env::consts::OS,
        "permissions": permission_status(),
        "daemonSocketReady": daemon_socket_ready,
        "ready": installed,
        "nextStep": if installed { "Call computer_use_windows or computer_use_desktop_state to observe before acting." } else { "Call computer_use_setup to install the local Cua Driver." },
    })
}

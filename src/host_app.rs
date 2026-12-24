//! Download, verify and install Cua's signed macOS desktop host into
//! extension-owned state (~/.rpi/computer-use/desktop). Never touches
//! /Applications and never grants OS permissions.

use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
    process::{Child, Command, ExitStatus, Stdio},
    sync::atomic::{AtomicBool, AtomicU64},
    time::{Duration, Instant},
};

const RELEASE_ROOT: &str = "https://github.com/trycua/cua/releases/download";
const MAX_ARCHIVE_BYTES: u64 = 256 * 1024 * 1024;
const MAX_APP_BYTES: u64 = 256 * 1024 * 1024;
const SIGNING_REQUIREMENT: &str =
    "anchor apple generic and identifier \"com.trycua.driver\" and certificate leaf[subject.OU] = \"YCK386LBJ7\"";

pub fn desktop_app_path(root: &Path) -> PathBuf {
    root.join("desktop/CuaDriver.app")
}

pub fn daemon_socket_path() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
        .join("Library/Caches/cua-driver/cua-driver.sock")
}

pub fn daemon_running() -> bool {
    daemon_socket_path().exists()
}

fn scrubbed_command(program: &str) -> Command {
    let mut command = Command::new(program);
    command.env_clear();
    for (key, value) in crate::policy::scrubbed_environment() {
        command.env(key, value);
    }
    command
}

fn terminate_child(child: &mut Child, tree: &Option<rpi_plugin_sdk::process::ProcessTree>) {
    if let Some(tree) = tree {
        tree.kill();
    }
    let _ = child.kill();
    let _ = child.wait();
}

fn wait_child_with_cancel(
    child: &mut Child,
    tree: &Option<rpi_plugin_sdk::process::ProcessTree>,
    label: &str,
    timeout: Duration,
    cancel: Option<&AtomicBool>,
) -> Result<ExitStatus, String> {
    let deadline = Instant::now() + timeout;
    loop {
        if crate::is_stop_requested(cancel) {
            terminate_child(child, tree);
            return Err("cancelled".into());
        }
        if Instant::now() >= deadline {
            terminate_child(child, tree);
            return Err(format!("{label} timed out"));
        }
        match child.try_wait() {
            Ok(Some(status)) => return Ok(status),
            Ok(None) => std::thread::sleep(Duration::from_millis(50)),
            Err(e) => {
                terminate_child(child, tree);
                return Err(format!("{label} wait failed: {e}"));
            }
        }
    }
}

/// Launch the signed host app in the background so its daemon creates the
/// MCP socket and owns the Accessibility/Screen Recording identity.
pub fn launch_desktop_host(app: &Path, cancel: Option<&AtomicBool>) -> Result<(), String> {
    if crate::is_stop_requested(cancel) {
        return Err("cancelled".into());
    }
    let mut command = scrubbed_command("/usr/bin/open");
    command
        .arg("-g")
        .arg(app)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    rpi_plugin_sdk::process::ProcessTree::prepare(&mut command);
    let mut child = command
        .spawn()
        .map_err(|e| format!("failed to launch CuaDriver.app: {e}"))?;
    let tree = rpi_plugin_sdk::process::ProcessTree::attach(&child).ok();
    let status = wait_child_with_cancel(
        &mut child,
        &tree,
        "open CuaDriver.app",
        Duration::from_secs(15),
        cancel,
    )?;
    if !status.success() {
        return Err(format!("open CuaDriver.app exited with {status}"));
    }
    Ok(())
}

fn http_get(url: &str, max_bytes: u64, cancel: Option<&AtomicBool>) -> Result<Vec<u8>, String> {
    if crate::is_stop_requested(cancel) {
        return Err("cancelled".into());
    }
    let response = ureq::get(url)
        .timeout(std::time::Duration::from_secs(30))
        .call()
        .map_err(|e| format!("GET {url} failed: {e}"))?;
    let mut reader = response.into_reader();
    let mut bytes = Vec::new();
    let mut chunk = [0u8; 64 * 1024];
    loop {
        if crate::is_stop_requested(cancel) {
            return Err("cancelled".into());
        }
        let read = reader
            .read(&mut chunk)
            .map_err(|e| format!("read {url} failed: {e}"))?;
        if read == 0 {
            break;
        }
        if bytes.len() as u64 + read as u64 > max_bytes {
            return Err(format!("download exceeds {max_bytes} byte limit"));
        }
        bytes.extend_from_slice(&chunk[..read]);
    }
    Ok(bytes)
}

fn sha256_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

/// Pure archive-path check: only entries under `<prefix>/CuaDriver.app` are
/// accepted, with no absolute paths, `..` traversal, backslashes or links.
pub fn safe_app_member(name: &str, prefix: &str) -> Option<PathBuf> {
    if name.starts_with('/')
        || name.contains('\\')
        || name.split('/').any(|p| p == ".." || p.is_empty())
    {
        return None;
    }
    let rel = Path::new(name);
    let mut comps = rel.components();
    if comps.next()?.as_os_str() != prefix || comps.next()?.as_os_str() != "CuaDriver.app" {
        return None;
    }
    let mut out = PathBuf::from("CuaDriver.app");
    for c in comps {
        out.push(c.as_os_str());
    }
    Some(out)
}

fn verify_codesign(app: &Path, cancel: Option<&AtomicBool>) -> Result<(), String> {
    if crate::is_stop_requested(cancel) {
        return Err("cancelled".into());
    }
    let mut command = scrubbed_command("/usr/bin/codesign");
    command
        .args([
            "--verify",
            "--deep",
            "--strict",
            &format!("-R={SIGNING_REQUIREMENT}"),
        ])
        .arg(app)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    rpi_plugin_sdk::process::ProcessTree::prepare(&mut command);
    let mut child = command
        .spawn()
        .map_err(|e| format!("codesign failed to run: {e}"))?;
    let tree = rpi_plugin_sdk::process::ProcessTree::attach(&child).ok();
    let status = wait_child_with_cancel(
        &mut child,
        &tree,
        "codesign verification",
        Duration::from_secs(30),
        cancel,
    )?;
    if status.success() {
        return Ok(());
    }
    let mut stderr = Vec::new();
    if let Some(pipe) = child.stderr.take() {
        let _ = pipe.take(64 * 1024).read_to_end(&mut stderr);
    }
    Err(format!(
        "CuaDriver.app failed Developer ID verification: {}",
        String::from_utf8_lossy(&stderr).trim()
    ))
}

pub fn install_desktop_host(
    root: &Path,
    version: &str,
    cancel: Option<&AtomicBool>,
) -> Result<PathBuf, String> {
    if !cfg!(target_os = "macos") {
        return Err("the signed CuaDriver.app is only used on macOS".into());
    }
    if crate::is_stop_requested(cancel) {
        return Err("cancelled".into());
    }
    let directory = root.join("desktop");
    fs::create_dir_all(&directory).map_err(|e| format!("create desktop dir: {e}"))?;
    let release = format!("{RELEASE_ROOT}/cua-driver-rs-v{version}");
    let archive_name = format!("cua-driver-rs-{version}-darwin-universal.tar.gz");

    let manifest_bytes = http_get(
        &format!("{release}/release-manifest.json"),
        1024 * 1024,
        cancel,
    )?;
    let manifest: Value = serde_json::from_slice(&manifest_bytes)
        .map_err(|e| format!("invalid release manifest: {e}"))?;
    let asset = manifest["assets"]
        .as_array()
        .and_then(|list| list.iter().find(|a| a["name"] == archive_name))
        .ok_or("release manifest does not contain the macOS desktop archive")?;
    let expected_sha = asset["sha256"]
        .as_str()
        .filter(|s| s.len() == 64 && s.chars().all(|c| c.is_ascii_hexdigit()))
        .ok_or("invalid sha256 in release manifest")?;
    let expected_size = asset["bytes"]
        .as_u64()
        .filter(|s| *s > 0 && *s <= MAX_ARCHIVE_BYTES)
        .ok_or("invalid archive size in release manifest")?;

    let archive_bytes = http_get(&format!("{release}/{archive_name}"), expected_size, cancel)?;
    if archive_bytes.len() as u64 != expected_size || sha256_hex(&archive_bytes) != expected_sha {
        return Err("signed Cua app archive checksum mismatch".into());
    }

    static STAGING_SEQUENCE: AtomicU64 = AtomicU64::new(1);
    let staging = root.join(format!(
        ".host-setup-{}-{}",
        std::process::id(),
        STAGING_SEQUENCE.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    let _ = fs::remove_dir_all(&staging);
    if let Ok(meta) = fs::symlink_metadata(&staging) {
        if meta.file_type().is_symlink() {
            return Err("staging directory must not be a symlink".into());
        }
    }
    fs::create_dir_all(&staging).map_err(|e| format!("create staging dir: {e}"))?;
    let result = (|| {
        let gz = flate2::read::GzDecoder::new(&archive_bytes[..]);
        let mut archive = tar::Archive::new(gz);
        let prefix = format!("cua-driver-rs-{version}-darwin-universal");
        let mut count = 0usize;
        let mut expanded = 0u64;
        let entries = archive.entries().map_err(|e| format!("read tar: {e}"))?;
        for entry in entries {
            if crate::is_stop_requested(cancel) {
                return Err("cancelled".into());
            }
            let mut entry = entry.map_err(|e| format!("tar entry: {e}"))?;
            count += 1;
            if count > 4096 {
                return Err("desktop archive has too many entries".into());
            }
            let name = entry.path().map_err(|e| format!("tar path: {e}"))?;
            let name_str = name.to_string_lossy().replace('\\', "/");
            let Some(rel) = safe_app_member(&name_str, &prefix) else {
                continue;
            };
            if entry.header().entry_type().is_symlink()
                || entry.header().entry_type().is_hard_link()
            {
                return Err("desktop archive must not contain links".into());
            }
            let target = staging.join(&rel);
            if entry.header().entry_type().is_dir() {
                fs::create_dir_all(&target).map_err(|e| format!("mkdir: {e}"))?;
            } else if entry.header().entry_type().is_file() {
                expanded += entry.size();
                if expanded > MAX_APP_BYTES {
                    return Err("expanded desktop app exceeds size limit".into());
                }
                if let Some(parent) = target.parent() {
                    fs::create_dir_all(parent).map_err(|e| format!("mkdir: {e}"))?;
                }
                let mut out =
                    fs::File::create(&target).map_err(|e| format!("create app file: {e}"))?;
                io::copy(&mut entry.by_ref().take(MAX_APP_BYTES + 1), &mut out)
                    .map_err(|e| format!("extract: {e}"))?;
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    let mode = entry.header().mode().unwrap_or(0o644);
                    let perms = if mode & 0o111 != 0 { 0o755 } else { 0o644 };
                    let _ = fs::set_permissions(&target, fs::Permissions::from_mode(perms));
                }
            } else {
                return Err(format!(
                    "unsupported special file in desktop archive: {name_str}"
                ));
            }
        }
        let app = staging.join("CuaDriver.app");
        if !app.join("Contents/MacOS/cua-driver").is_file() {
            return Err("archive did not contain CuaDriver.app".into());
        }
        if crate::is_stop_requested(cancel) {
            return Err("cancelled".into());
        }
        verify_codesign(&app, cancel)?;
        let destination = directory.join("CuaDriver.app");
        let _ = fs::remove_dir_all(&destination);
        fs::rename(&app, &destination).map_err(|e| format!("install app: {e}"))?;
        Ok(destination)
    })();
    let _ = fs::remove_dir_all(&staging);
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn external_commands_use_scrubbed_environment() {
        let _guard = crate::test_lock();
        std::env::set_var("OPENAI_API_KEY", "sk-test");
        let command = scrubbed_command("/usr/bin/codesign");
        assert!(command.get_envs().all(|(key, _)| key != "OPENAI_API_KEY"));
        std::env::remove_var("OPENAI_API_KEY");
    }

    #[test]
    fn archive_member_rejects_traversal_and_foreign_paths() {
        let prefix = "cua-driver-rs-0.30.4-darwin-universal";
        assert_eq!(
            safe_app_member(
                "cua-driver-rs-0.30.4-darwin-universal/CuaDriver.app/Contents/Info.plist",
                prefix
            ),
            Some(PathBuf::from("CuaDriver.app/Contents/Info.plist"))
        );
        assert!(safe_app_member(
            "cua-driver-rs-0.30.4-darwin-universal/CuaDriver.app/../../evil",
            prefix
        )
        .is_none());
        assert!(safe_app_member("/etc/passwd", prefix).is_none());
        assert!(safe_app_member("other/CuaDriver.app/Contents/Info.plist", prefix).is_none());
        assert!(safe_app_member(
            "cua-driver-rs-0.30.4-darwin-universal/CuaDriver.app\\evil",
            prefix
        )
        .is_none());
    }
}

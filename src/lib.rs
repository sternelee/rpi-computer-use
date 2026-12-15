//! rpi-computer-use: native desktop control via a locally provisioned Cua Driver.
//! lib.rs is only the plugin ABI adapter; policy, MCP transport, provisioning
//! and signed-host verification live in their own testable modules.

#![forbid(unsafe_code)]
#![allow(clippy::not_unsafe_ptr_arg_deref)]

mod host_app;
mod mcp;
mod policy;
mod provision;

use rpi_plugin_sdk::handles::ToolHandles;
use rpi_plugin_sdk::{
    export_plugin, FreeStringFn, StableToolSchema, StbString, StbStringRef, StepHandle, StepResult,
    ToolPartialCb,
};
use serde_json::{json, Value};
use std::ffi::c_void;
use std::sync::{Mutex, OnceLock};

struct Completed {
    result: Option<StepResult>,
}

static COMPLETED: ToolHandles<Completed> = ToolHandles::new();

fn client_slot() -> &'static Mutex<Option<mcp::DriverClient>> {
    static SLOT: OnceLock<Mutex<Option<mcp::DriverClient>>> = OnceLock::new();
    SLOT.get_or_init(|| Mutex::new(None))
}

fn dispatch(tool: &str, input: &Value) -> Result<Value, String> {
    match tool {
        "computer_use_status" => {
            let running = client_slot()
                .lock()
                .ok()
                .and_then(|mut g| g.as_mut().map(|c| c.is_alive()))
                .unwrap_or(false);
            Ok(provision::status_report(running))
        }
        "computer_use_setup" => {
            let message = provision::install_driver()?;
            let themes = provision::install_cursor_themes().unwrap_or(0);
            let version = provision::status_report(false)["driverVersion"]
                .as_str()
                .map(str::to_owned);
            let mut host_app = Value::Null;
            if cfg!(target_os = "macos") {
                let want_host = input.get("mode").and_then(Value::as_str) != Some("direct");
                if want_host {
                    if let Some(version) = version.as_deref() {
                        match host_app::install_desktop_host(&mcp::state_dir(), version) {
                            Ok(path) => {
                                let launched = host_app::launch_desktop_host(&path);
                                host_app = json!({
                                    "path": path,
                                    "launched": launched.is_ok(),
                                    "daemonSocketReady": host_app::daemon_running(),
                                    "warning": launched.err(),
                                });
                            }
                            Err(e) => host_app = json!({"warning": e}),
                        }
                    } else {
                        host_app = json!({"warning": "could not determine installed cua-driver version; skipped signed host download"});
                    }
                }
            }
            if let Ok(mut guard) = client_slot().lock() {
                *guard = None;
            }
            Ok(json!({
                "installed": true,
                "message": message,
                "cursorThemesInstalled": themes,
                "desktopHost": host_app,
                "status": provision::status_report(false),
            }))
        }
        "computer_use_start_session" => {
            let session_id = input
                .get("session_id")
                .and_then(Value::as_str)
                .unwrap_or("default");
            let mut guard = client_slot().lock().map_err(|_| "session lock poisoned")?;
            if let Some(client) = guard.as_mut() {
                client.shutdown();
            }
            let binary = mcp::binary_in_venv(&mcp::state_dir());
            let app_daemon = cfg!(target_os = "macos")
                && host_app::desktop_app_path(&mcp::state_dir())
                    .join("Contents/MacOS/cua-driver")
                    .is_file()
                && input.get("direct").and_then(Value::as_bool) != Some(true);
            let mut client = mcp::DriverClient::new(binary, app_daemon);
            client.ensure_started()?;
            *guard = Some(client);
            Ok(json!({"sessionId": session_id, "started": true, "appDaemon": app_daemon}))
        }
        "computer_use_end_session" => {
            if let Ok(mut guard) = client_slot().lock() {
                if let Some(mut client) = guard.take() {
                    client.shutdown();
                }
            }
            Ok(json!({"ended": true}))
        }
        _ => {
            let operation =
                policy::driver_operation(tool).ok_or_else(|| format!("unknown tool: {tool}"))?;
            policy::validate_local(tool, input)?;
            let filtered = policy::filter_arguments(operation, input);
            let mut guard = client_slot().lock().map_err(|_| "session lock poisoned")?;
            if guard.is_none() {
                let binary = mcp::binary_in_venv(&mcp::state_dir());
                let app_daemon = cfg!(target_os = "macos")
                    && host_app::desktop_app_path(&mcp::state_dir())
                        .join("Contents/MacOS/cua-driver")
                        .is_file();
                *guard = Some(mcp::DriverClient::new(binary, app_daemon));
            }
            guard
                .as_mut()
                .expect("just initialized")
                .call_tool(operation, filtered)
        }
    }
}

macro_rules! tool_trampoline {
    ($exec:ident, $tool:literal) => {
        extern "C" fn $exec(
            _: StbStringRef,
            params: StbString,
            free: Option<FreeStringFn>,
        ) -> StepHandle {
            let raw = rpi_plugin_sdk::stb_take!(params, free);
            let parsed: Value = serde_json::from_str(&raw).unwrap_or(Value::Null);
            let input = parsed.get("arguments").cloned().unwrap_or(parsed);
            let result = if policy::LOCAL_TOOLS.contains(&$tool)
                || policy::driver_operation($tool).is_some()
            {
                if $tool == "computer_use_type_text" || $tool == "computer_use_launch_app" {
                    policy::validate_local($tool, &input).and_then(|_| dispatch($tool, &input))
                } else {
                    dispatch($tool, &input)
                }
            } else {
                Err(format!("unsupported tool {}", $tool))
            };
            let step = match result {
                Ok(value) => {
                    StepResult::done(StbString::from_string(tool_envelope(value).to_string()))
                }
                Err(error) => StepResult::err(StbString::from_string(error)),
            };
            COMPLETED.insert(Completed { result: Some(step) })
        }
    };
}

tool_trampoline!(exec_status, "computer_use_status");
tool_trampoline!(exec_setup, "computer_use_setup");
tool_trampoline!(exec_apps, "computer_use_installed_apps");
tool_trampoline!(exec_windows, "computer_use_windows");
tool_trampoline!(exec_window_state, "computer_use_window_state");
tool_trampoline!(exec_desktop, "computer_use_desktop_state");
tool_trampoline!(exec_click, "computer_use_click");
tool_trampoline!(exec_type, "computer_use_type_text");
tool_trampoline!(exec_key, "computer_use_press_key");
tool_trampoline!(exec_hotkey, "computer_use_hotkey");
tool_trampoline!(exec_menu, "computer_use_invoke_menu");
tool_trampoline!(exec_move, "computer_use_move_cursor");
tool_trampoline!(exec_scroll, "computer_use_scroll");
tool_trampoline!(exec_launch, "computer_use_launch_app");
tool_trampoline!(exec_start, "computer_use_start_session");
tool_trampoline!(exec_end, "computer_use_end_session");

extern "C" fn poll(handle: StepHandle, _: Option<ToolPartialCb>, _: *mut c_void) -> StepResult {
    // Never call COMPLETED.remove() here: ToolHandles::remove marks the entry
    // cancelled before handing it back, which would cancel a finished result.
    COMPLETED
        .get(handle)
        .and_then(|state| state.lock().result.take())
        .unwrap_or_else(|| {
            StepResult::err(StbString::from_string(
                "unknown or already-completed tool handle".to_string(),
            ))
        })
}

extern "C" fn cancel(handle: StepHandle) {
    COMPLETED.cancel(handle);
}
extern "C" fn destroy(handle: StepHandle) {
    COMPLETED.remove(handle);
}

fn tool_envelope(value: Value) -> Value {
    if value.get("content").and_then(Value::as_array).is_some() {
        value
    } else {
        json!({
            "content":[{"type":"text","text":serde_json::to_string_pretty(&value).unwrap_or_default()}],
            "details":value,
        })
    }
}

rpi_plugin_sdk::string_handler! {
fn command(args_json, out, _user_data) {
    if !out.is_available() { return 1; }
    let args: Value = serde_json::from_str(args_json).unwrap_or(Value::Null);
    let action = args.get("args").and_then(Value::as_str).unwrap_or("status").trim();
    let result = match action {
        "setup" => dispatch("computer_use_setup", &json!({})),
        "themes" => provision::install_cursor_themes().map(|n| json!({"cursorThemesInstalled": n})),
        "stop" | "end" => dispatch("computer_use_end_session", &json!({})),
        _ => dispatch("computer_use_status", &json!({})),
    };
    let text = match result {
        Ok(v) => serde_json::to_string_pretty(&v).unwrap_or_default(),
        Err(e) => format!("error: {e}"),
    };
    out.write(text);
    0
}
}

fn register(api: &rpi_plugin_sdk::PluginApi) -> i32 {
    let Some(register_tool) = api.register_tool else {
        return 1;
    };
    let trampolines = [
        exec_status as rpi_plugin_sdk::ToolExecuteFn,
        exec_setup,
        exec_apps,
        exec_windows,
        exec_window_state,
        exec_desktop,
        exec_click,
        exec_type,
        exec_key,
        exec_hotkey,
        exec_menu,
        exec_move,
        exec_scroll,
        exec_launch,
        exec_start,
        exec_end,
    ];
    for (index, name) in policy::ALL_TOOLS.iter().enumerate() {
        let schema = StableToolSchema {
            name: StbString::from_string((*name).to_string()),
            description: StbString::from_string(policy::tool_description(name).to_string()),
            parameters: StbString::from_string(policy::tool_parameters(name).to_string()),
        };
        let rc = register_tool(
            &schema,
            rpi_plugin_sdk::ToolExecuteFn::from(trampolines[index]),
            rpi_plugin_sdk::ToolPollFn::from(poll),
            rpi_plugin_sdk::ToolCancelFn::from(cancel),
            rpi_plugin_sdk::ToolDestroyFn::from(destroy),
            api.free_string,
        );
        if rc != 0 {
            return rc;
        }
    }
    if let Some(register_command) = api.register_command {
        register_command(
            StbStringRef::from_str("computer-use"),
            StbStringRef::from_str(
                "Check or provision Cua Driver: /computer-use [status|setup|themes|stop]",
            ),
            command,
        );
    }
    0
}

export_plugin!(register);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn polling_a_done_handle_does_not_mark_it_cancelled() {
        let handle = COMPLETED.insert(Completed {
            result: Some(StepResult::done(StbString::from_string("{}".into()))),
        });
        let state = COMPLETED.get(handle).expect("handle exists");
        let _first = poll(handle, None, std::ptr::null_mut());
        assert!(!state.cancelled.load(std::sync::atomic::Ordering::SeqCst));
        COMPLETED.remove(handle);
        assert!(state.cancelled.load(std::sync::atomic::Ordering::SeqCst));
    }

    #[test]
    fn envelope_preserves_mcp_content_blocks() {
        let mcp = json!({"content":[{"type":"image","data":"AAAA","mimeType":"image/png"}]});
        assert_eq!(tool_envelope(mcp.clone()), mcp);
        let plain = tool_envelope(json!({"version":"1.0"}));
        assert!(plain["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("version"));
    }
}

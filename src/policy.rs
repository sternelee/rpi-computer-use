//! Tool catalog, argument allowlists, environment scrubbing and secret refusal.
//! Pure functions only: every rule here is unit-tested without a desktop.

use serde_json::{json, Value};

/// Local-only operations handled inside the extension.
pub const LOCAL_TOOLS: &[&str] = &[
    "computer_use_status",
    "computer_use_setup",
    "computer_use_start_session",
    "computer_use_end_session",
];

/// Reviewed driver operations republished to the model. Keeping this list
/// explicit prevents upstream driver releases from silently expanding the
/// model's tool surface.
pub const DRIVER_TOOLS: &[(&str, &str)] = &[
    ("computer_use_installed_apps", "list_apps"),
    ("computer_use_windows", "list_windows"),
    ("computer_use_window_state", "get_window_state"),
    ("computer_use_desktop_state", "get_desktop_state"),
    ("computer_use_click", "click"),
    ("computer_use_type_text", "type_text"),
    ("computer_use_press_key", "press_key"),
    ("computer_use_hotkey", "hotkey"),
    ("computer_use_invoke_menu", "invoke_menu"),
    ("computer_use_move_cursor", "move_cursor"),
    ("computer_use_scroll", "scroll"),
    ("computer_use_launch_app", "launch_app"),
];

pub const ALL_TOOLS: &[&str] = &[
    "computer_use_status",
    "computer_use_setup",
    "computer_use_installed_apps",
    "computer_use_windows",
    "computer_use_window_state",
    "computer_use_desktop_state",
    "computer_use_click",
    "computer_use_type_text",
    "computer_use_press_key",
    "computer_use_hotkey",
    "computer_use_invoke_menu",
    "computer_use_move_cursor",
    "computer_use_scroll",
    "computer_use_launch_app",
    "computer_use_start_session",
    "computer_use_end_session",
];

pub fn driver_operation(tool: &str) -> Option<&'static str> {
    DRIVER_TOOLS
        .iter()
        .find(|(name, _)| *name == tool)
        .map(|(_, op)| *op)
}

/// Non-secret desktop-session variables only. API keys, tokens and arbitrary
/// ambient environment are never forwarded to the driver child process.
const SESSION_ENV: &[&str] = &[
    "DISPLAY",
    "WAYLAND_DISPLAY",
    "XDG_RUNTIME_DIR",
    "XDG_SESSION_TYPE",
    "XDG_DATA_HOME",
    "XDG_DATA_DIRS",
    "XDG_CONFIG_HOME",
    "DBUS_SESSION_BUS_ADDRESS",
    "XAUTHORITY",
    "XDG_CURRENT_DESKTOP",
    "XDG_SESSION_DESKTOP",
    "DESKTOP_SESSION",
    "XDG_STATE_HOME",
    "KDE_FULL_SESSION",
    "HYPRLAND_INSTANCE_SIGNATURE",
    "SWAYSOCK",
    "APPDATA",
    "LOCALAPPDATA",
    "USERPROFILE",
    "SYSTEMROOT",
    "WINDIR",
    "TEMP",
    "TMP",
    "HOMEDRIVE",
    "HOMEPATH",
    "COMSPEC",
    "PATH",
    "HOME",
    "USER",
    "LOGNAME",
    "SHELL",
    "LANG",
    "LC_ALL",
    "LC_CTYPE",
    "TMPDIR",
];

pub fn scrubbed_environment() -> Vec<(String, String)> {
    let mut env: Vec<(String, String)> = SESSION_ENV
        .iter()
        .filter_map(|key| std::env::var(key).ok().map(|v| ((*key).to_owned(), v)))
        .collect();
    // GUI-launched macOS processes often lack TMPDIR; Python's tempfile and
    // the driver expect a writable temp directory.
    if !env.iter().any(|(k, _)| k == "TMPDIR") {
        let tmp = std::env::temp_dir();
        if !tmp.as_os_str().is_empty() {
            env.push(("TMPDIR".into(), tmp.to_string_lossy().into_owned()));
        }
    }
    if std::env::var("XDG_SESSION_TYPE").as_deref() == Ok("wayland")
        || std::env::var("WAYLAND_DISPLAY").is_ok()
    {
        env.push(("CUA_DRIVER_RS_ENABLE_WAYLAND".into(), "1".into()));
    }
    env
}

/// Allowed argument keys per driver operation. Unknown keys are dropped rather
/// than forwarded, matching the reference composition contract.
pub fn allowed_keys(operation: &str) -> &'static [&'static str] {
    match operation {
        "list_apps" | "get_desktop_state" => &[],
        "list_windows" => &["on_screen_only"],
        "get_window_state" => &["window_id", "app_name", "include_screenshot", "observation"],
        "click" => &[
            "button",
            "coordinates",
            "duration_ms",
            "window_id",
            "observation",
        ],
        "type_text" => &["text", "window_id", "observation", "replace"],
        "press_key" => &["key", "window_id", "observation"],
        "hotkey" => &["keys", "window_id", "observation"],
        "invoke_menu" => &["menu_path", "app_name", "window_id", "observation"],
        "move_cursor" => &["coordinates", "window_id", "duration_ms", "observation"],
        "scroll" => &[
            "delta_x",
            "delta_y",
            "coordinates",
            "window_id",
            "observation",
        ],
        "launch_app" => &["app_name", "path", "arguments"],
        _ => &[],
    }
}

pub fn filter_arguments(operation: &str, input: &Value) -> Value {
    let mut out = serde_json::Map::new();
    if let Some(obj) = input.as_object() {
        for key in allowed_keys(operation) {
            if let Some(value) = obj.get(*key) {
                out.insert((*key).to_owned(), value.clone());
            }
        }
    }
    Value::Object(out)
}

/// Normalize full-width ASCII/digits (U+FF01..U+FF5E) so full-width card
/// numbers or obfuscated labels cannot bypass the secret check.
fn normalize_width(text: &str) -> String {
    text.chars()
        .map(|c| match c {
            '\u{3000}' => ' ',
            '\u{FF01}'..='\u{FF5E}' => char::from_u32(c as u32 - 0xFEE0).unwrap_or(c),
            _ => c,
        })
        .collect()
}

/// Refuse credentials, payment data and one-time codes in typed text. Matching
/// is deliberately conservative on common labels so secrets stay manual.
pub fn contains_sensitive_text(text: &str) -> Option<&'static str> {
    let normalized = normalize_width(text);
    let lower = normalized.to_lowercase();
    for marker in [
        "password",
        "passwd",
        "passcode",
        "verification code",
        "one-time code",
        "otp",
        "cvv",
        "cvc",
        "credit card",
        "银行卡密码",
        "验证码",
        "密码",
    ] {
        if lower.contains(marker) {
            return Some("typed text appears to contain a password, payment credential, or one-time code; enter secrets manually");
        }
    }
    // 12-19 digit sequences resembling payment card numbers.
    let digits: String = normalized
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '-')
        .collect();
    if digits.len() >= 12 && digits.len() <= 19 && digits.chars().all(|c| c.is_ascii_digit()) {
        return Some("typed text looks like a payment card number; enter payment details manually");
    }
    None
}

pub fn validate_local(tool: &str, input: &Value) -> Result<(), String> {
    if !input.is_object() {
        return Err(format!("{tool}: arguments must be an object"));
    }
    match tool {
        "computer_use_setup" => {
            if let Some(mode) = input.get("mode").and_then(Value::as_str) {
                if !["direct", "desktop-host"].contains(&mode) {
                    return Err(
                        "computer_use_setup: mode must be 'direct' or 'desktop-host'".into(),
                    );
                }
            }
            Ok(())
        }
        "computer_use_type_text" => {
            let text = input.get("text").and_then(Value::as_str).unwrap_or("");
            if text.is_empty() {
                return Err("computer_use_type_text: text must be a non-empty string".into());
            }
            if text.len() > 4096 {
                return Err("computer_use_type_text: text exceeds 4096 bytes".into());
            }
            if let Some(reason) = contains_sensitive_text(text) {
                return Err(reason.into());
            }
            Ok(())
        }
        "computer_use_launch_app" => {
            let has_target = input
                .get("app_name")
                .and_then(Value::as_str)
                .is_some_and(|s| !s.is_empty())
                || input
                    .get("path")
                    .and_then(Value::as_str)
                    .is_some_and(|s| !s.is_empty());
            if !has_target {
                return Err("computer_use_launch_app: either app_name or path is required".into());
            }
            Ok(())
        }
        "computer_use_hotkey" => match input.get("keys").and_then(Value::as_array) {
            Some(list) if (1..=6).contains(&list.len()) && list.iter().all(Value::is_string) => {
                Ok(())
            }
            _ => Err("computer_use_hotkey: keys must be an array of 1-6 key names".into()),
        },
        _ => Ok(()),
    }
}

pub fn tool_description(name: &str) -> &'static str {
    match name {
        "computer_use_status" => "Check Cua Driver installation, runtime mode, version, self-check and OS accessibility/screen-recording permissions. Never prompts.",
        "computer_use_setup" => "Provision the local Cua Driver (Python venv + cua-driver>=0.30.2), install bundled cursor themes, and optionally install the signed CuaDriver.app on macOS. Never grants OS permissions.",
        "computer_use_installed_apps" => "List installed desktop applications (read-only).",
        "computer_use_windows" => "List desktop windows (read-only). Set on_screen_only=true for visible windows.",
        "computer_use_window_state" => "Read a window's accessibility tree; set include_screenshot=true to capture it (read-only).",
        "computer_use_desktop_state" => "Capture a full-desktop screenshot (read-only).",
        "computer_use_click" => "Click at window coordinates (effectful).",
        "computer_use_type_text" => "Type plain text into a window (effectful). Refuses passwords, payment card numbers and one-time codes.",
        "computer_use_press_key" => "Press a single named key in a window (effectful).",
        "computer_use_hotkey" => "Press a bounded key chord such as [\"cmd\",\"l\"] in a named window (effectful).",
        "computer_use_invoke_menu" => "Invoke an exact accessible menu path; ambiguous menu items fail closed (effectful).",
        "computer_use_move_cursor" => "Move the visible agent cursor overlay inside a named window.",
        "computer_use_scroll" => "Scroll within a window by delta_x / delta_y (effectful).",
        "computer_use_launch_app" => "Launch an installed desktop application by app_name or path (effectful).",
        "computer_use_start_session" => "Start or switch the active computer-use session attached to subsequent driver actions.",
        "computer_use_end_session" => "End the active computer-use session.",
        _ => "Computer-use operation.",
    }
}

pub fn tool_parameters(name: &str) -> Value {
    let coord = json!({"type":"array","items":{"type":"number"},"minItems":2,"maxItems":2,"description":"[x, y] in window coordinates"});
    let props = match name {
        "computer_use_setup" => {
            json!({"mode":{"type":"string","enum":["direct","desktop-host"],"description":"Default: desktop-host on macOS, direct elsewhere."}})
        }
        "computer_use_windows" => json!({"on_screen_only":{"type":"boolean"}}),
        "computer_use_window_state" => json!({
            "window_id":{"type":"string"},"app_name":{"type":"string"},
            "include_screenshot":{"type":"boolean"},"observation":{"type":"string"}
        }),
        "computer_use_click" => json!({
            "button":{"type":"string","enum":["left","right","middle"]},"coordinates":coord,
            "duration_ms":{"type":"integer"},"window_id":{"type":"string"},"observation":{"type":"string"}
        }),
        "computer_use_type_text" => json!({
            "text":{"type":"string"},"window_id":{"type":"string"},
            "observation":{"type":"string"},"replace":{"type":"boolean"}
        }),
        "computer_use_press_key" => json!({
            "key":{"type":"string"},"window_id":{"type":"string"},"observation":{"type":"string"}
        }),
        "computer_use_hotkey" => json!({
            "keys":{"type":"array","items":{"type":"string"},"minItems":1,"maxItems":6},
            "window_id":{"type":"string"},"observation":{"type":"string"}
        }),
        "computer_use_invoke_menu" => json!({
            "menu_path":{"type":"array","items":{"type":"string"}},"app_name":{"type":"string"},
            "window_id":{"type":"string"},"observation":{"type":"string"}
        }),
        "computer_use_move_cursor" => json!({
            "coordinates":coord,"window_id":{"type":"string"},
            "duration_ms":{"type":"integer"},"observation":{"type":"string"}
        }),
        "computer_use_scroll" => json!({
            "delta_x":{"type":"number"},"delta_y":{"type":"number"},
            "coordinates":coord,"window_id":{"type":"string"},"observation":{"type":"string"}
        }),
        "computer_use_launch_app" => json!({
            "app_name":{"type":"string"},"path":{"type":"string"},
            "arguments":{"type":"array","items":{"type":"string"}}
        }),
        "computer_use_start_session" => json!({"session_id":{"type":"string"}}),
        _ => json!({}),
    };
    json!({"type":"object","properties":props,"additionalProperties":false})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_arguments_are_dropped() {
        let input = json!({"coordinates":[10,20],"apiKey":"secret","evil":true,"button":"left"});
        let filtered = filter_arguments("click", &input);
        assert_eq!(filtered, json!({"coordinates":[10,20],"button":"left"}));
    }

    #[test]
    fn secrets_and_card_numbers_are_refused() {
        assert!(contains_sensitive_text("my password is hunter2").is_some());
        assert!(contains_sensitive_text("请输入验证码").is_some());
        assert!(contains_sensitive_text("4111-1111-1111-1111").is_some());
        assert!(contains_sensitive_text("４１１１１１１１１１１１１１１１").is_some());
        assert!(validate_local(
            "computer_use_hotkey",
            &json!({"keys":["a","b","c","d","e","f","g"]})
        )
        .is_err());
        assert!(contains_sensitive_text("请把按钮改成蓝色").is_none());
        assert!(validate_local(
            "computer_use_type_text",
            &json!({"text":"4111111111111111"})
        )
        .is_err());
    }

    #[test]
    fn scrubbed_env_excludes_credentials() {
        std::env::set_var("OPENAI_API_KEY", "sk-test");
        std::env::set_var("HOME", "/tmp/example-home");
        let env = scrubbed_environment();
        assert!(env
            .iter()
            .any(|(k, v)| k == "HOME" && v == "/tmp/example-home"));
        assert!(!env.iter().any(|(k, _)| k == "OPENAI_API_KEY"));
        std::env::remove_var("OPENAI_API_KEY");
    }

    #[test]
    fn catalog_has_unique_names_and_driver_mappings() {
        let mut names: Vec<_> = ALL_TOOLS.to_vec();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), ALL_TOOLS.len());
        assert_eq!(ALL_TOOLS.len(), 16);
        for (tool, op) in DRIVER_TOOLS {
            assert!(ALL_TOOLS.contains(tool));
            assert!(!op.is_empty());
        }
    }
}

//! Tool catalog, argument allowlists, environment scrubbing and secret refusal.
//! Pure functions only: every rule here is unit-tested without a desktop.

use serde_json::{json, Value};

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
    "PATHEXT",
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

/// Allowed argument keys per driver operation, aligned with cua-driver 0.30.4.
/// Unknown keys are dropped rather than forwarded.
pub fn allowed_keys(operation: &str) -> &'static [&'static str] {
    match operation {
        "list_apps" => &[],
        "get_desktop_state" => &["max_image_dimension", "screenshot_out_file"],
        "list_windows" => &["on_screen_only", "pid"],
        "get_window_state" => &[
            "pid",
            "window_id",
            "include_screenshot",
            "include_accessibility_tree",
            "query",
            "max_depth",
            "max_elements",
            "max_dimension",
            "max_image_dimension",
            "timeout_ms",
            "screenshot_out_file",
        ],
        "click" => &[
            "pid",
            "window_id",
            "x",
            "y",
            "element_index",
            "element_token",
            "snapshot_id",
            "button",
            "action",
            "count",
            "delivery_mode",
            "modifier",
            "scope",
            "capture_id",
            "from_zoom",
        ],
        "type_text" => &[
            "text",
            "pid",
            "window_id",
            "x",
            "y",
            "element_index",
            "element_token",
            "snapshot_id",
            "delay_ms",
            "delivery_mode",
            "scope",
        ],
        "press_key" => &[
            "key",
            "pid",
            "window_id",
            "x",
            "y",
            "element_index",
            "element_token",
            "snapshot_id",
            "modifiers",
            "delivery_mode",
            "scope",
        ],
        "hotkey" => &[
            "keys",
            "pid",
            "window_id",
            "x",
            "y",
            "element_index",
            "element_token",
            "snapshot_id",
            "delivery_mode",
            "scope",
        ],
        "invoke_menu" => &["pid", "window_id", "path"],
        "move_cursor" => &["x", "y", "cursor_id", "scope"],
        "scroll" => &[
            "direction",
            "amount",
            "by",
            "delivery_mode",
            "pid",
            "window_id",
            "x",
            "y",
            "element_index",
            "element_token",
            "snapshot_id",
            "scope",
        ],
        "launch_app" => &[
            "name",
            "bundle_id",
            "urls",
            "additional_arguments",
            "creates_new_application_instance",
            "webkit_inspector_port",
        ],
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
    if (12..=19).contains(&digits.len()) && digits.chars().all(|c| c.is_ascii_digit()) {
        return Some("typed text looks like a payment card number; enter payment details manually");
    }
    None
}

fn validate_optional_string(obj: &serde_json::Map<String, Value>, key: &str) -> Result<(), String> {
    if let Some(value) = obj.get(key) {
        if !value.is_string() {
            return Err(format!("{key} must be a string"));
        }
    }
    Ok(())
}

fn validate_optional_nonempty_string(
    obj: &serde_json::Map<String, Value>,
    key: &str,
    max_bytes: usize,
) -> Result<(), String> {
    if let Some(value) = obj.get(key) {
        let Some(text) = value.as_str() else {
            return Err(format!("{key} must be a string"));
        };
        if text.trim().is_empty() || text.len() > max_bytes {
            return Err(format!(
                "{key} must be a non-empty string of at most {max_bytes} bytes"
            ));
        }
    }
    Ok(())
}

fn validate_optional_bool(obj: &serde_json::Map<String, Value>, key: &str) -> Result<(), String> {
    if let Some(value) = obj.get(key) {
        if !value.is_boolean() {
            return Err(format!("{key} must be a boolean"));
        }
    }
    Ok(())
}

fn validate_integer_value(key: &str, value: &Value, min: i64, max: i64) -> Result<(), String> {
    let Some(number) = value.as_i64() else {
        return Err(format!("{key} must be an integer"));
    };
    if number < min || number > max {
        return Err(format!("{key} must be between {min} and {max}"));
    }
    Ok(())
}

fn validate_optional_integer(
    obj: &serde_json::Map<String, Value>,
    key: &str,
    min: i64,
    max: i64,
) -> Result<(), String> {
    if let Some(value) = obj.get(key) {
        validate_integer_value(key, value, min, max)?;
    }
    Ok(())
}

fn validate_required_integer(
    obj: &serde_json::Map<String, Value>,
    key: &str,
    min: i64,
    max: i64,
) -> Result<(), String> {
    let Some(value) = obj.get(key) else {
        return Err(format!("{key} is required"));
    };
    validate_integer_value(key, value, min, max)
}

fn validate_optional_number(obj: &serde_json::Map<String, Value>, key: &str) -> Result<(), String> {
    if let Some(value) = obj.get(key) {
        if !value.as_f64().is_some_and(f64::is_finite) {
            return Err(format!("{key} must be a finite number"));
        }
    }
    Ok(())
}

fn validate_xy_pair(obj: &serde_json::Map<String, Value>, required: bool) -> Result<(), String> {
    let has_x = obj.contains_key("x");
    let has_y = obj.contains_key("y");
    if has_x != has_y {
        return Err("x and y must be supplied together".into());
    }
    if required && !has_x {
        return Err("x and y are required".into());
    }
    validate_optional_number(obj, "x")?;
    validate_optional_number(obj, "y")
}

fn validate_optional_enum(
    obj: &serde_json::Map<String, Value>,
    key: &str,
    allowed: &[&str],
) -> Result<(), String> {
    if let Some(value) = obj.get(key) {
        match value.as_str() {
            Some(text) if allowed.contains(&text) => {}
            _ => return Err(format!("{key} must be one of {}", allowed.join(", "))),
        }
    }
    Ok(())
}

fn validate_optional_string_array(
    obj: &serde_json::Map<String, Value>,
    key: &str,
    min_items: usize,
    max_items: usize,
    max_item_bytes: usize,
) -> Result<(), String> {
    if let Some(value) = obj.get(key) {
        let Some(items) = value.as_array() else {
            return Err(format!("{key} must be an array of strings"));
        };
        if items.len() < min_items || items.len() > max_items {
            return Err(format!(
                "{key} must contain {min_items}-{max_items} strings"
            ));
        }
        if items.iter().any(|item| {
            !item
                .as_str()
                .is_some_and(|text| !text.trim().is_empty() && text.len() <= max_item_bytes)
        }) {
            return Err(format!(
                "every {key} item must be a non-empty string of at most {max_item_bytes} bytes"
            ));
        }
    }
    Ok(())
}

fn validate_element_target(obj: &serde_json::Map<String, Value>) -> Result<(), String> {
    if let Some(value) = obj.get("element_index") {
        validate_integer_value("element_index", value, 0, i64::MAX)?;
        if !obj.get("snapshot_id").is_some_and(Value::is_string) {
            return Err("snapshot_id is required with element_index".into());
        }
    }
    for key in ["element_token", "snapshot_id", "capture_id"] {
        validate_optional_nonempty_string(obj, key, 512)?;
    }
    Ok(())
}

fn validate_driver_target(
    obj: &serde_json::Map<String, Value>,
    xy_required: bool,
) -> Result<(), String> {
    validate_optional_integer(obj, "pid", 0, i64::MAX)?;
    validate_optional_integer(obj, "window_id", 0, i64::MAX)?;
    validate_xy_pair(obj, xy_required)?;
    validate_optional_enum(obj, "delivery_mode", &["background", "foreground"])?;
    validate_optional_enum(obj, "scope", &["window", "desktop"])?;
    validate_element_target(obj)
}

pub fn validate_local(tool: &str, input: &Value) -> Result<(), String> {
    let Some(obj) = input.as_object() else {
        return Err(format!("{tool}: arguments must be an object"));
    };
    match tool {
        "computer_use_setup" => match obj.get("mode") {
            Some(Value::String(mode)) if ["direct", "desktop-host"].contains(&mode.as_str()) => {
                Ok(())
            }
            Some(Value::String(_)) => {
                Err("computer_use_setup: mode must be 'direct' or 'desktop-host'".into())
            }
            Some(_) => Err("computer_use_setup: mode must be a string".into()),
            None => Ok(()),
        },
        "computer_use_start_session" => {
            validate_optional_nonempty_string(obj, "session_id", 128)?;
            validate_optional_bool(obj, "direct")
        }
        "computer_use_windows" => {
            validate_optional_bool(obj, "on_screen_only")?;
            validate_optional_integer(obj, "pid", 1, i64::MAX)
        }
        "computer_use_window_state" => {
            validate_required_integer(obj, "pid", 1, i64::MAX)?;
            validate_required_integer(obj, "window_id", 1, i64::MAX)?;
            validate_optional_bool(obj, "include_screenshot")?;
            validate_optional_bool(obj, "include_accessibility_tree")?;
            validate_optional_string(obj, "query")?;
            validate_optional_nonempty_string(obj, "screenshot_out_file", 4096)?;
            validate_optional_integer(obj, "max_depth", 1, i64::MAX)?;
            validate_optional_integer(obj, "max_elements", 1, i64::MAX)?;
            validate_optional_integer(obj, "max_dimension", 1, i64::MAX)?;
            validate_optional_integer(obj, "max_image_dimension", 0, i64::MAX)?;
            validate_optional_integer(obj, "timeout_ms", 100, 120_000)
        }
        "computer_use_desktop_state" => {
            validate_optional_integer(obj, "max_image_dimension", 0, i64::MAX)?;
            validate_optional_nonempty_string(obj, "screenshot_out_file", 4096)
        }
        "computer_use_click" => {
            validate_driver_target(obj, false)?;
            validate_optional_enum(obj, "button", &["left", "right", "middle"])?;
            validate_optional_nonempty_string(obj, "action", 128)?;
            validate_optional_integer(obj, "count", 1, i64::MAX)?;
            validate_optional_bool(obj, "from_zoom")?;
            validate_optional_string_array(obj, "modifier", 0, 8, 32)
        }
        "computer_use_type_text" => {
            let text = match obj.get("text") {
                Some(Value::String(text)) => text,
                Some(_) => return Err("computer_use_type_text: text must be a string".into()),
                None => return Err("computer_use_type_text: text is required".into()),
            };
            if text.is_empty() {
                return Err("computer_use_type_text: text must be a non-empty string".into());
            }
            if text.len() > 4096 {
                return Err("computer_use_type_text: text exceeds 4096 bytes".into());
            }
            if let Some(reason) = contains_sensitive_text(text) {
                return Err(reason.into());
            }
            validate_driver_target(obj, false)?;
            validate_optional_integer(obj, "delay_ms", 0, 200)
        }
        "computer_use_press_key" => {
            let key = obj.get("key");
            validate_optional_nonempty_string(obj, "key", 128)?;
            if key.is_none() {
                return Err("key is required".into());
            }
            validate_driver_target(obj, false)?;
            validate_optional_string_array(obj, "modifiers", 0, 8, 32)
        }
        "computer_use_hotkey" => {
            let keys = match obj.get("keys").and_then(Value::as_array) {
                Some(list) if list.len() >= 2 => list,
                _ => {
                    return Err(
                        "computer_use_hotkey: keys must be an array of at least 2 key names".into(),
                    )
                }
            };
            if keys.iter().any(|key| {
                !key.as_str()
                    .is_some_and(|name| !name.trim().is_empty() && name.len() <= 64)
            }) {
                return Err(
                    "computer_use_hotkey: every key must be a non-empty string of at most 64 bytes"
                        .into(),
                );
            }
            validate_driver_target(obj, false)
        }
        "computer_use_invoke_menu" => {
            validate_required_integer(obj, "pid", 1, i64::MAX)?;
            validate_required_integer(obj, "window_id", 1, i64::MAX)?;
            let path = match obj.get("path").and_then(Value::as_array) {
                Some(list) if (1..=16).contains(&list.len()) => list,
                _ => {
                    return Err(
                        "computer_use_invoke_menu: path must be an array of 1-16 menu items".into(),
                    )
                }
            };
            if path.iter().any(|item| {
                !item
                    .as_str()
                    .is_some_and(|part| !part.trim().is_empty() && part.len() <= 200)
            }) {
                return Err("computer_use_invoke_menu: every menu item must be a non-empty string of at most 200 bytes".into());
            }
            Ok(())
        }
        "computer_use_move_cursor" => {
            validate_xy_pair(obj, true)?;
            validate_optional_nonempty_string(obj, "cursor_id", 128)?;
            validate_optional_enum(obj, "scope", &["window", "desktop"])
        }
        "computer_use_scroll" => {
            let Some(direction) = obj.get("direction") else {
                return Err("computer_use_scroll: direction is required".into());
            };
            if !direction
                .as_str()
                .is_some_and(|value| ["up", "down", "left", "right"].contains(&value))
            {
                return Err("direction must be one of up, down, left, right".into());
            }
            validate_optional_integer(obj, "amount", 1, 50)?;
            validate_optional_enum(obj, "by", &["line", "page"])?;
            validate_driver_target(obj, false)
        }
        "computer_use_launch_app" => {
            validate_optional_string(obj, "name")?;
            validate_optional_string(obj, "bundle_id")?;
            validate_optional_string_array(obj, "urls", 0, 64, 4096)?;
            validate_optional_string_array(obj, "additional_arguments", 0, 64, 4096)?;
            validate_optional_bool(obj, "creates_new_application_instance")?;
            validate_optional_integer(obj, "webkit_inspector_port", 0, 65_535)
        }
        _ => Ok(()),
    }
}

pub fn tool_description(name: &str) -> &'static str {
    match name {
        "computer_use_status" => "Check Cua Driver installation, effective runtime mode known to the extension, version, active session, cursor themes, and macOS permission guidance. Never prompts.",
        "computer_use_setup" => "Provision Cua Driver 0.30.4 (pinned Python venv package), install compiled-in cursor themes, and optionally install the signed CuaDriver.app on macOS. Runs in the background; cancel stops active provisioning. Never grants OS permissions.",
        "computer_use_installed_apps" => "List installed desktop applications (read-only).",
        "computer_use_windows" => "List desktop windows (read-only). Set on_screen_only=true for visible windows; optional pid filters one app.",
        "computer_use_window_state" => "Read a window's accessibility tree and optional screenshot by pid + window_id (read-only).",
        "computer_use_desktop_state" => "Capture a full-desktop screenshot (read-only).",
        "computer_use_click" => "Click a window target by x/y screenshot coordinates, element_index+snapshot_id, or element_token (effectful).",
        "computer_use_type_text" => "Type plain text into a target window or field (effectful). Refuses passwords, payment card numbers and one-time codes.",
        "computer_use_press_key" => "Press a single named key in a target window or desktop (effectful).",
        "computer_use_hotkey" => "Press a modifier chord such as [\"cmd\",\"c\"] in a target window or desktop (effectful).",
        "computer_use_invoke_menu" => "Invoke an exact accessible menu path by pid + window_id (effectful).",
        "computer_use_move_cursor" => "Move the agent cursor overlay or desktop pointer to x/y.",
        "computer_use_scroll" => "Scroll in a direction inside a window or desktop (effectful).",
        "computer_use_launch_app" => "Launch an installed desktop application by name or bundle_id (effectful).",
        "computer_use_start_session" => "Start or switch the active computer-use session attached to subsequent driver actions.",
        "computer_use_end_session" => "End the active computer-use session.",
        _ => "Computer-use operation.",
    }
}

pub fn tool_parameters(name: &str) -> Value {
    let pid = json!({"type":"integer","minimum":0});
    let window_id = json!({"type":"integer","minimum":0});
    let delivery_mode = json!({"type":"string","enum":["background","foreground"]});
    let scope = json!({"type":"string","enum":["window","desktop"]});
    let mut schema = match name {
        "computer_use_setup" => json!({
            "type":"object",
            "properties":{"mode":{"type":"string","enum":["direct","desktop-host"],"description":"Persisted runtime mode. Default: desktop-host on macOS, direct elsewhere."}},
            "additionalProperties":false
        }),
        "computer_use_installed_apps" => {
            json!({"type":"object","properties":{},"additionalProperties":false})
        }
        "computer_use_windows" => json!({
            "type":"object",
            "properties":{"on_screen_only":{"type":"boolean"},"pid":{"type":"integer","minimum":1}},
            "additionalProperties":false
        }),
        "computer_use_window_state" => json!({
            "type":"object",
            "properties":{
                "pid":{"type":"integer","minimum":1},"window_id":{"type":"integer","minimum":1},
                "include_screenshot":{"type":"boolean"},"include_accessibility_tree":{"type":"boolean"},
                "query":{"type":"string"},
                "max_depth":{"type":"integer","minimum":1},"max_elements":{"type":"integer","minimum":1},
                "max_dimension":{"type":"integer","minimum":1},"max_image_dimension":{"type":"integer","minimum":0},
                "timeout_ms":{"type":"integer","minimum":100,"maximum":120000},
                "screenshot_out_file":{"type":"string"}
            },
            "required":["pid","window_id"],
            "additionalProperties":false
        }),
        "computer_use_desktop_state" => json!({
            "type":"object",
            "properties":{"max_image_dimension":{"type":"integer","minimum":0},"screenshot_out_file":{"type":"string"}},
            "additionalProperties":false
        }),
        "computer_use_click" => json!({
            "type":"object",
            "properties":{
                "pid":pid,"window_id":window_id,"x":{"type":"number"},"y":{"type":"number"},
                "element_index":{"type":"integer","minimum":0},"element_token":{"type":"string"},"snapshot_id":{"type":"string"},
                "button":{"type":"string","enum":["left","right","middle"]},
                "action":{"type":"string"},"count":{"type":"integer","minimum":1},
                "delivery_mode":delivery_mode,"modifier":{"type":"array","items":{"type":"string"},"maxItems":8},
                "scope":scope,"capture_id":{"type":"string"},"from_zoom":{"type":"boolean"}
            },
            "additionalProperties":false
        }),
        "computer_use_type_text" => json!({
            "type":"object",
            "properties":{
                "text":{"type":"string","minLength":1,"description":"Plain text to insert (maximum 4096 UTF-8 bytes)."},
                "pid":pid,"window_id":window_id,"x":{"type":"number"},"y":{"type":"number"},
                "element_index":{"type":"integer","minimum":0},"element_token":{"type":"string"},"snapshot_id":{"type":"string"},
                "delay_ms":{"type":"integer","minimum":0,"maximum":200},
                "delivery_mode":delivery_mode,"scope":scope
            },
            "required":["text"],
            "additionalProperties":false
        }),
        "computer_use_press_key" => json!({
            "type":"object",
            "properties":{
                "key":{"type":"string","minLength":1,"maxLength":128},
                "pid":pid,"window_id":window_id,"x":{"type":"number"},"y":{"type":"number"},
                "element_index":{"type":"integer","minimum":0},"element_token":{"type":"string"},"snapshot_id":{"type":"string"},
                "modifiers":{"type":"array","items":{"type":"string"},"maxItems":8},
                "delivery_mode":delivery_mode,"scope":scope
            },
            "required":["key"],
            "additionalProperties":false
        }),
        "computer_use_hotkey" => json!({
            "type":"object",
            "properties":{
                "keys":{"type":"array","items":{"type":"string","minLength":1,"maxLength":64},"minItems":2},
                "pid":pid,"window_id":window_id,"x":{"type":"number"},"y":{"type":"number"},
                "element_index":{"type":"integer","minimum":0},"element_token":{"type":"string"},"snapshot_id":{"type":"string"},
                "delivery_mode":delivery_mode,"scope":scope
            },
            "required":["keys"],
            "additionalProperties":false
        }),
        "computer_use_invoke_menu" => json!({
            "type":"object",
            "properties":{
                "pid":{"type":"integer","minimum":1},
                "window_id":{"type":"integer","minimum":1},
                "path":{"type":"array","items":{"type":"string","minLength":1,"maxLength":200},"minItems":1,"maxItems":16}
            },
            "required":["pid","window_id","path"],
            "additionalProperties":false
        }),
        "computer_use_move_cursor" => json!({
            "type":"object",
            "properties":{"x":{"type":"number"},"y":{"type":"number"},"cursor_id":{"type":"string"},"scope":scope},
            "required":["x","y"],
            "additionalProperties":false
        }),
        "computer_use_scroll" => json!({
            "type":"object",
            "properties":{
                "direction":{"type":"string","enum":["up","down","left","right"]},
                "amount":{"type":"integer","minimum":1,"maximum":50},"by":{"type":"string","enum":["line","page"]},
                "pid":pid,"window_id":window_id,"x":{"type":"number"},"y":{"type":"number"},
                "element_index":{"type":"integer","minimum":0},"element_token":{"type":"string"},"snapshot_id":{"type":"string"},
                "delivery_mode":delivery_mode,"scope":scope
            },
            "required":["direction"],
            "additionalProperties":false
        }),
        "computer_use_launch_app" => json!({
            "type":"object",
            "properties":{
                "name":{"type":"string"},"bundle_id":{"type":"string"},
                "urls":{"type":"array","items":{"type":"string"},"maxItems":64},
                "additional_arguments":{"type":"array","items":{"type":"string"},"maxItems":64},
                "creates_new_application_instance":{"type":"boolean"},
                "webkit_inspector_port":{"type":"integer","minimum":0,"maximum":65535}
            },
            "additionalProperties":false
        }),
        "computer_use_start_session" => json!({
            "type":"object",
            "properties":{"session_id":{"type":"string","minLength":1,"maxLength":128},"direct":{"type":"boolean","description":"Override the persisted runtime mode for this session."}},
            "additionalProperties":false
        }),
        "computer_use_end_session" => {
            json!({"type":"object","properties":{},"additionalProperties":false})
        }
        _ => json!({"type":"object","properties":{},"additionalProperties":false}),
    };
    if let Some(object) = schema.as_object_mut() {
        object.entry("type").or_insert_with(|| json!("object"));
    }
    schema
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_arguments_are_dropped() {
        let input = json!({"x":10,"y":20,"apiKey":"secret","evil":true,"button":"left"});
        let filtered = filter_arguments("click", &input);
        assert_eq!(filtered, json!({"x":10,"y":20,"button":"left"}));
    }

    #[test]
    fn secrets_and_card_numbers_are_refused() {
        assert!(contains_sensitive_text("my password is hunter2").is_some());
        assert!(contains_sensitive_text("请输入验证码").is_some());
        assert!(contains_sensitive_text("4111-1111-1111-1111").is_some());
        assert!(contains_sensitive_text("４１１１１１１１１１１１１１１１").is_some());
        assert!(validate_local(
            "computer_use_hotkey",
            &json!({"keys":["cmd","a"], "x": 1.0, "y": 2.0})
        )
        .is_ok());
        assert!(validate_local("computer_use_hotkey", &json!({"keys":["cmd"]})).is_err());
        assert!(contains_sensitive_text("请把按钮改成蓝色").is_none());
        assert!(validate_local(
            "computer_use_type_text",
            &json!({"text":"4111111111111111"})
        )
        .is_err());
    }

    #[test]
    fn scrubbed_env_excludes_credentials() {
        let _guard = crate::test_lock();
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
    fn input_validation_covers_all_tool_families() {
        assert!(validate_local("computer_use_setup", &json!({"mode": "bogus"})).is_err());
        assert!(validate_local("computer_use_setup", &json!({"mode": "direct"})).is_ok());
        assert!(validate_local(
            "computer_use_window_state",
            &json!({"pid": 1, "window_id": 2})
        )
        .is_ok());
        assert!(validate_local("computer_use_window_state", &json!({"window_id": 2})).is_err());
        assert!(validate_local("computer_use_click", &json!({"x": 10, "y": 20})).is_ok());
        assert!(validate_local("computer_use_click", &json!({})).is_ok());
        assert!(validate_local(
            "computer_use_click",
            &json!({"element_index": -1, "snapshot_id": "s"})
        )
        .is_err());
        assert!(validate_local("computer_use_click", &json!({"x": "bad", "y": 2})).is_err());
        assert!(validate_local(
            "computer_use_scroll",
            &json!({"direction": "down", "amount": 3})
        )
        .is_ok());
        assert!(validate_local("computer_use_scroll", &json!({})).is_err());
        assert!(validate_local(
            "computer_use_invoke_menu",
            &json!({"pid": 1, "window_id": 2, "path": ["File", "Save"]})
        )
        .is_ok());
        assert!(validate_local(
            "computer_use_invoke_menu",
            &json!({"pid": 1, "window_id": 2, "path": []})
        )
        .is_err());
        assert!(validate_local("computer_use_launch_app", &json!({"name": "Finder"})).is_ok());
        assert!(validate_local("computer_use_launch_app", &json!({})).is_ok());
        assert!(validate_local("computer_use_move_cursor", &json!({"x": 1, "y": 2})).is_ok());
        assert!(validate_local(
            "computer_use_start_session",
            &json!({"session_id": "work", "direct": true})
        )
        .is_ok());
        assert!(validate_local("computer_use_start_session", &json!({"session_id": ""})).is_err());
        for tool in ALL_TOOLS {
            let schema = tool_parameters(tool);
            assert_eq!(schema["type"], "object", "{tool}");
            assert_eq!(schema["additionalProperties"], false, "{tool}");
        }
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

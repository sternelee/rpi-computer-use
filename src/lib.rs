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
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, TryRecvError};
use std::sync::{Arc, Condvar, Mutex, OnceLock, Weak};
use std::thread::{self, JoinHandle};

const UI_NOTIFY_ACTION: u32 = 34;

#[derive(Clone, Copy)]
struct RuntimeFns {
    action: rpi_plugin_sdk::RuntimeActionFn,
    free: FreeStringFn,
    owner: usize,
}

static HOST: Mutex<Option<RuntimeFns>> = Mutex::new(None);
static SHUTTING_DOWN: AtomicBool = AtomicBool::new(false);
static SETUP_ACTIVE: AtomicBool = AtomicBool::new(false);
static ACTIVE_DRIVER_CALLS: Mutex<Vec<Weak<AtomicBool>>> = Mutex::new(Vec::new());

struct SetupGuard;

impl SetupGuard {
    fn acquire() -> Result<Self, String> {
        SETUP_ACTIVE
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map(|_| Self)
            .map_err(|_| "computer_use_setup is already running".to_string())
    }
}

impl Drop for SetupGuard {
    fn drop(&mut self) {
        SETUP_ACTIVE.store(false, Ordering::Release);
    }
}

fn register_active_call(cancel: &Arc<AtomicBool>) {
    let mut calls = ACTIVE_DRIVER_CALLS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    calls.retain(|weak| weak.strong_count() > 0);
    calls.push(Arc::downgrade(cancel));
}

fn cancel_active_driver_calls() {
    let mut calls = ACTIVE_DRIVER_CALLS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    calls.retain(|weak| {
        if let Some(flag) = weak.upgrade() {
            flag.store(true, Ordering::SeqCst);
            true
        } else {
            false
        }
    });
}

fn install_host(api: &rpi_plugin_sdk::PluginApi) -> bool {
    let candidate = RuntimeFns {
        action: api.runtime_action,
        free: api.free_string,
        owner: api.user_data as usize,
    };
    let mut guard = HOST.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    match guard.as_mut() {
        Some(existing) => {
            let compatible = existing.action as usize == candidate.action as usize
                && existing.free as usize == candidate.free as usize;
            if compatible {
                *existing = candidate;
            }
            compatible
        }
        None => {
            *guard = Some(candidate);
            true
        }
    }
}

fn host_action(action: u32, args: Value) -> Result<Value, String> {
    let host = {
        let guard = HOST.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        *guard
    };
    let Some(host) = host else {
        return Err("host runtime bridge is unavailable".into());
    };
    if host.owner == 0 {
        return Err("host runtime context is unavailable".into());
    }
    let encoded = args.to_string();
    let mut out = StbString::empty();
    let rc = (host.action)(
        action,
        StbStringRef::from_str(&encoded),
        &mut out,
        host.owner as *mut c_void,
    );
    let text = rpi_plugin_sdk::stb_take!(out, Some(host.free));
    let value: Value =
        serde_json::from_str(&text).map_err(|e| format!("invalid runtime action response: {e}"))?;
    if rc != 0 {
        return Err(value
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or("runtime action failed")
            .to_owned());
    }
    Ok(value)
}

fn notify_ui(message: &str, notify_type: &str) {
    if host_action(
        UI_NOTIFY_ACTION,
        json!({"message": message, "notifyType": notify_type}),
    )
    .is_ok()
    {
        return;
    }
    let _ = host_action(
        18, // RuntimeActionId::SetStatus fallback for hosts without UiNotify.
        json!({
            "key": "computer-use",
            "value": format!("{notify_type}: {}", truncate_message(message, 500))
        }),
    );
}

struct ActiveSession {
    id: String,
    app_daemon: bool,
    client: mcp::DriverClient,
}

fn client_slot() -> &'static Mutex<Option<ActiveSession>> {
    static SLOT: OnceLock<Mutex<Option<ActiveSession>>> = OnceLock::new();
    SLOT.get_or_init(|| Mutex::new(None))
}

pub(crate) fn is_stop_requested(cancel: Option<&AtomicBool>) -> bool {
    SHUTTING_DOWN.load(Ordering::SeqCst) || cancel.is_some_and(|flag| flag.load(Ordering::SeqCst))
}

fn lock_client(
    cancel: Option<&AtomicBool>,
) -> Result<std::sync::MutexGuard<'static, Option<ActiveSession>>, String> {
    loop {
        if is_stop_requested(cancel) {
            return Err("rpi-computer-use is shutting down or cancelled".into());
        }
        match client_slot().try_lock() {
            Ok(guard) => return Ok(guard),
            Err(std::sync::TryLockError::Poisoned(poisoned)) => return Ok(poisoned.into_inner()),
            Err(std::sync::TryLockError::WouldBlock) => {
                thread::sleep(std::time::Duration::from_millis(25))
            }
        }
    }
}

fn stop_client() -> Option<String> {
    let mut guard = client_slot()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    guard.take().map(|mut active| {
        active.client.shutdown();
        active.id
    })
}

fn stop_client_with_cancel(cancel: Option<&AtomicBool>) -> Result<Option<String>, String> {
    let mut guard = lock_client(cancel)?;
    Ok(guard.take().map(|mut active| {
        active.client.shutdown();
        active.id
    }))
}

struct WorkerState {
    handle: Option<JoinHandle<()>>,
    done: bool,
}

struct Worker {
    state: Mutex<WorkerState>,
    wake: Condvar,
}

impl Worker {
    fn new() -> Self {
        Self {
            state: Mutex::new(WorkerState {
                handle: None,
                done: false,
            }),
            wake: Condvar::new(),
        }
    }

    fn set_handle(&self, handle: JoinHandle<()>) {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.handle = Some(handle);
    }

    fn join(&self) {
        let handle = {
            let mut state = self
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if state.done {
                return;
            }
            match state.handle.take() {
                Some(handle) => handle,
                None => {
                    while !state.done {
                        state = self
                            .wake
                            .wait(state)
                            .unwrap_or_else(|poisoned| poisoned.into_inner());
                    }
                    return;
                }
            }
        };
        let _ = handle.join();
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.done = true;
        self.wake.notify_all();
    }

    fn is_finished(&self) -> bool {
        let state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.done
            || state
                .handle
                .as_ref()
                .is_some_and(|handle| handle.is_finished())
    }
}

fn workers() -> &'static Mutex<Vec<Arc<Worker>>> {
    static WORKERS: OnceLock<Mutex<Vec<Arc<Worker>>>> = OnceLock::new();
    WORKERS.get_or_init(|| Mutex::new(Vec::new()))
}

fn prune_workers() {
    let finished: Vec<Arc<Worker>> = {
        let mut list = workers()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut finished = Vec::new();
        list.retain(|worker| {
            if worker.is_finished() {
                finished.push(Arc::clone(worker));
                false
            } else {
                true
            }
        });
        finished
    };
    for worker in finished {
        worker.join();
    }
}

fn spawn_worker<F>(name: &str, work: F) -> Result<Arc<Worker>, String>
where
    F: FnOnce() + Send + 'static,
{
    prune_workers();
    let worker = Arc::new(Worker::new());
    let handle = thread::Builder::new()
        .name(name.to_owned())
        .spawn(work)
        .map_err(|e| format!("failed to spawn {name} worker: {e}"))?;
    worker.set_handle(handle);
    workers()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .push(Arc::clone(&worker));
    Ok(worker)
}

fn join_all_workers() {
    let list = {
        let mut list = workers()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        std::mem::take(&mut *list)
    };
    for worker in list {
        worker.join();
    }
}

struct Job {
    receiver: mpsc::Receiver<Result<Value, String>>,
    worker: Option<Arc<Worker>>,
    finished: bool,
}

static COMPLETED: ToolHandles<Job> = ToolHandles::new();

#[cfg(test)]
static TEST_LOCK: Mutex<()> = Mutex::new(());

#[cfg(test)]
pub(crate) fn test_lock() -> std::sync::MutexGuard<'static, ()> {
    TEST_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn client_status(guard: &mut Option<ActiveSession>) -> (bool, Option<String>) {
    let mut stale = false;
    let result = match guard.as_mut() {
        Some(active) => {
            if active.client.is_alive() {
                (true, Some(active.id.clone()))
            } else {
                stale = true;
                (false, None)
            }
        }
        None => (false, None),
    };
    if stale {
        if let Some(mut dead) = guard.take() {
            dead.client.shutdown();
        }
    }
    result
}

fn perform_setup(input: &Value, cancel: Option<&AtomicBool>) -> Result<Value, String> {
    let requested_mode = input.get("mode").and_then(Value::as_str).map(str::to_owned);
    let root = mcp::state_dir();
    let desired_mode = requested_mode
        .clone()
        .unwrap_or_else(|| provision::configured_runtime_mode(&root));
    let message = provision::install_driver_with_cancel(cancel)?;
    let themes = provision::install_cursor_themes_with_cancel(cancel)?;
    let version = provision::status_report(false, None)["driverVersion"]
        .as_str()
        .map(str::to_owned);
    let mut host_app = Value::Null;
    if cfg!(target_os = "macos") && desired_mode != "direct" {
        if let Some(version) = version.as_deref() {
            match host_app::install_desktop_host(&root, version, cancel) {
                Ok(path) => {
                    let launched = host_app::launch_desktop_host(&path, cancel);
                    if is_stop_requested(cancel)
                        || matches!(&launched, Err(error) if error == "cancelled")
                    {
                        return Err("cancelled".into());
                    }
                    host_app = json!({
                        "path": path,
                        "launched": launched.is_ok(),
                        "daemonSocketReady": host_app::daemon_running(),
                        "warning": launched.err(),
                    });
                }
                Err(e) => {
                    if is_stop_requested(cancel) || e == "cancelled" {
                        return Err("cancelled".into());
                    }
                    host_app = json!({"warning": e});
                }
            }
        } else {
            host_app = json!({"warning": "could not determine installed cua-driver version; skipped signed host download"});
        }
    }
    if is_stop_requested(cancel) {
        return Err("cancelled".into());
    }
    if let Some(mode) = requested_mode.as_deref() {
        provision::set_runtime_mode(&root, mode)?;
    }
    let configured_mode = provision::configured_runtime_mode(&root);
    cancel_active_driver_calls();
    stop_client_with_cancel(cancel)?;
    Ok(json!({
        "installed": true,
        "message": message,
        "cursorThemesInstalled": themes,
        "runtimeMode": configured_mode,
        "desktopHost": host_app,
        "status": provision::status_report(false, None),
    }))
}

fn dispatch(tool: &str, input: &Value) -> Result<Value, String> {
    dispatch_with_cancel(tool, input, None)
}

fn dispatch_with_cancel(
    tool: &str,
    input: &Value,
    cancel: Option<&AtomicBool>,
) -> Result<Value, String> {
    if is_stop_requested(cancel) {
        return Err("rpi-computer-use is shutting down or cancelled".into());
    }
    if !policy::ALL_TOOLS.contains(&tool) {
        return Err(format!("unknown tool: {tool}"));
    }
    policy::validate_local(tool, input)?;
    match tool {
        "computer_use_status" => {
            let mut busy = false;
            let (running, session_id) = match client_slot().try_lock() {
                Ok(mut guard) => client_status(&mut guard),
                Err(std::sync::TryLockError::Poisoned(poisoned)) => {
                    let mut guard = poisoned.into_inner();
                    client_status(&mut guard)
                }
                Err(std::sync::TryLockError::WouldBlock) => {
                    busy = true;
                    (true, None)
                }
            };
            let mut report = provision::status_report(running, session_id.as_deref());
            if busy {
                report["sessionBusy"] = json!(true);
            }
            Ok(report)
        }
        "computer_use_setup" => {
            let _setup_guard = SetupGuard::acquire()?;
            perform_setup(input, cancel)
        }
        "computer_use_start_session" => {
            let session_id = input
                .get("session_id")
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or("default")
                .to_owned();
            let direct = input.get("direct").and_then(Value::as_bool);
            let root = mcp::state_dir();
            let mut guard = lock_client(cancel)?;
            if let Some(active) = guard.as_mut() {
                if active.id == session_id && active.client.is_alive() {
                    return Ok(json!({
                        "sessionId": session_id,
                        "started": true,
                        "appDaemon": active.app_daemon,
                    }));
                }
                if let Some(mut old) = guard.take() {
                    old.client.shutdown();
                }
            }
            let app_daemon = provision::use_app_daemon(&root, direct);
            let mut client = mcp::DriverClient::new(mcp::binary_in_venv(&root), app_daemon);
            client.ensure_started_with_cancel(cancel)?;
            *guard = Some(ActiveSession {
                id: session_id.clone(),
                app_daemon,
                client,
            });
            Ok(json!({
                "sessionId": session_id,
                "started": true,
                "appDaemon": app_daemon,
            }))
        }
        "computer_use_end_session" => {
            cancel_active_driver_calls();
            let ended = stop_client_with_cancel(cancel)?;
            Ok(json!({"ended": true, "sessionId": ended}))
        }
        _ => {
            let operation =
                policy::driver_operation(tool).ok_or_else(|| format!("unknown tool: {tool}"))?;
            let filtered = policy::filter_arguments(operation, input);
            let mut guard = lock_client(cancel)?;
            if guard.is_none() {
                let root = mcp::state_dir();
                let app_daemon = provision::use_app_daemon(&root, None);
                *guard = Some(ActiveSession {
                    id: "default".into(),
                    app_daemon,
                    client: mcp::DriverClient::new(mcp::binary_in_venv(&root), app_daemon),
                });
            }
            let active = guard.as_mut().expect("just initialized");
            active
                .client
                .call_tool_with_cancel(operation, filtered, cancel)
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
            let cancel = Arc::new(AtomicBool::new(false));
            let (tx, rx) = mpsc::channel();
            let immediate_error = if !policy::ALL_TOOLS.contains(&$tool) {
                Some(format!("unsupported tool {}", $tool))
            } else if is_stop_requested(None) {
                Some("rpi-computer-use is shutting down".into())
            } else {
                policy::validate_local($tool, &input).err()
            };
            if let Some(error) = immediate_error {
                let _ = tx.send(Err(error));
                return COMPLETED.insert_with_cancel(
                    Job {
                        receiver: rx,
                        worker: None,
                        finished: false,
                    },
                    cancel,
                );
            }
            if policy::driver_operation($tool).is_some() || $tool == "computer_use_start_session" {
                register_active_call(&cancel);
            }
            let tool_name: &'static str = $tool;
            let worker_cancel = Arc::clone(&cancel);
            let sender_for_error = tx.clone();
            let worker = spawn_worker("rpi-cua-tool", move || {
                let result = dispatch_with_cancel(tool_name, &input, Some(&worker_cancel));
                let _ = tx.send(result);
            });
            let worker = match worker {
                Ok(handle) => Some(handle),
                Err(error) => {
                    let _ = sender_for_error.send(Err(error));
                    None
                }
            };
            COMPLETED.insert_with_cancel(
                Job {
                    receiver: rx,
                    worker,
                    finished: false,
                },
                cancel,
            )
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
    let Some(state) = COMPLETED.get(handle) else {
        return StepResult::err(StbString::from_string(
            "unknown or already-completed tool handle".to_string(),
        ));
    };
    if state.cancelled.load(Ordering::Acquire) {
        return StepResult::err(StbString::from_string("cancelled".to_string()));
    }
    let mut job = state.lock();
    if job.finished {
        return StepResult::err(StbString::from_string(
            "unknown or already-completed tool handle".to_string(),
        ));
    }
    match job.receiver.try_recv() {
        Ok(Ok(value)) => {
            job.finished = true;
            StepResult::done(StbString::from_string(tool_envelope(value).to_string()))
        }
        Ok(Err(error)) => {
            job.finished = true;
            StepResult::err(StbString::from_string(error))
        }
        Err(TryRecvError::Empty) => StepResult::pending(StbString::empty()),
        Err(TryRecvError::Disconnected) => {
            job.finished = true;
            StepResult::err(StbString::from_string(
                "computer-use worker stopped without a result".to_string(),
            ))
        }
    }
}

extern "C" fn cancel(handle: StepHandle) {
    COMPLETED.cancel(handle);
}

extern "C" fn destroy(handle: StepHandle) {
    if let Some(state) = COMPLETED.remove(handle) {
        let worker = {
            let mut job = state.lock();
            job.worker.take()
        };
        if let Some(worker) = worker {
            worker.join();
        }
    }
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

fn truncate_message(text: &str, max_chars: usize) -> String {
    let mut out: String = text.chars().take(max_chars).collect();
    if text.chars().count() > max_chars {
        out.push_str("...");
    }
    out
}

fn spawn_background_setup() -> Result<(), String> {
    if is_stop_requested(None) {
        return Err("rpi-computer-use is shutting down".into());
    }
    let guard = SetupGuard::acquire()?;
    let worker = spawn_worker("rpi-cua-setup", move || {
        let result = perform_setup(&json!({}), None);
        drop(guard);
        if is_stop_requested(None) {
            return;
        }
        match result {
            Ok(value) => notify_ui(
                &format!(
                    "computer-use setup completed: {}",
                    truncate_message(&value.to_string(), 1800)
                ),
                "info",
            ),
            Err(error) => notify_ui(&format!("computer-use setup failed: {error}"), "error"),
        }
    })?;
    drop(worker);
    Ok(())
}

rpi_plugin_sdk::string_handler! {
fn command(args_json, out, _user_data) {
    if !out.is_available() { return 1; }
    let args: Value = serde_json::from_str(args_json).unwrap_or(Value::Null);
    let action = args.get("args").and_then(Value::as_str).unwrap_or("status").trim();
    let result = match action {
        "setup" => spawn_background_setup()
            .map(|_| json!({
                "started": true,
                "message": "computer-use setup started in the background; completion or failure will be reported through a UI notification."
            })),
        "themes" => provision::install_cursor_themes().map(|n| json!({"cursorThemesInstalled": n})),
        "stop" | "end" => {
            cancel_active_driver_calls();
            dispatch("computer_use_end_session", &json!({}))
        }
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

fn install_lifecycle(api: &rpi_plugin_sdk::PluginApi) -> Result<(), i32> {
    let Some(register_lifecycle) = api.register_plugin_lifecycle else {
        // Older hosts have no lifecycle slot; explicit session cleanup still works.
        return Ok(());
    };
    SHUTTING_DOWN.store(false, Ordering::SeqCst);
    let rc = register_lifecycle(begin_shutdown, finish_shutdown, api.user_data);
    if rc != 0 {
        return Err(rc);
    }
    Ok(())
}

extern "C" fn begin_shutdown(_: *mut c_void) {
    SHUTTING_DOWN.store(true, Ordering::SeqCst);
}

extern "C" fn finish_shutdown(_: *mut c_void) -> i32 {
    SHUTTING_DOWN.store(true, Ordering::SeqCst);
    join_all_workers();
    stop_client();
    0
}

fn register(api: &rpi_plugin_sdk::PluginApi) -> i32 {
    let Some(register_tool) = api.register_tool else {
        return 1;
    };
    if !install_host(api) {
        return 1;
    }
    if let Err(rc) = install_lifecycle(api) {
        return rc;
    }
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
        let (tx, rx) = mpsc::channel();
        tx.send(Ok(json!({"version": "1.0"})))
            .expect("queue result");
        let handle = COMPLETED.insert_with_cancel(
            Job {
                receiver: rx,
                worker: None,
                finished: false,
            },
            Arc::new(AtomicBool::new(false)),
        );
        let state = COMPLETED.get(handle).expect("handle exists");
        let first = poll(handle, None, std::ptr::null_mut());
        assert_eq!(first.tag, rpi_plugin_sdk::StepResultTag::Done);
        assert!(!state.cancelled.load(Ordering::SeqCst));
        let second = poll(handle, None, std::ptr::null_mut());
        assert_eq!(second.tag, rpi_plugin_sdk::StepResultTag::Err);
        COMPLETED.remove(handle);
        assert!(state.cancelled.load(Ordering::SeqCst));
    }

    #[test]
    fn cancelled_handle_polls_as_error() {
        let (_tx, rx) = mpsc::channel();
        let cancel_flag = Arc::new(AtomicBool::new(false));
        let handle = COMPLETED.insert_with_cancel(
            Job {
                receiver: rx,
                worker: None,
                finished: false,
            },
            Arc::clone(&cancel_flag),
        );
        cancel(handle);
        let result = poll(handle, None, std::ptr::null_mut());
        assert_eq!(result.tag, rpi_plugin_sdk::StepResultTag::Err);
        COMPLETED.remove(handle);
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

    #[test]
    fn shutdown_blocks_new_work_and_is_idempotent() {
        let _guard = test_lock();
        let previous = SHUTTING_DOWN.swap(true, Ordering::SeqCst);
        assert!(dispatch("computer_use_status", &json!({})).is_err());
        assert_eq!(finish_shutdown(std::ptr::null_mut()), 0);
        assert_eq!(finish_shutdown(std::ptr::null_mut()), 0);
        SHUTTING_DOWN.store(previous, Ordering::SeqCst);
    }

    #[test]
    fn setup_guard_is_exclusive_and_releases() {
        let _guard = test_lock();
        let first = SetupGuard::acquire().expect("first setup");
        assert!(SetupGuard::acquire().is_err());
        drop(first);
        let second = SetupGuard::acquire().expect("setup released");
        drop(second);
    }

    #[test]
    fn active_call_cancellation_sets_registered_flags() {
        let _guard = test_lock();
        let flag = Arc::new(AtomicBool::new(false));
        register_active_call(&flag);
        cancel_active_driver_calls();
        assert!(flag.load(Ordering::SeqCst));
        drop(flag);
    }

    #[test]
    fn worker_registry_joins_running_worker() {
        let _guard = test_lock();
        let finished = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&finished);
        let worker = spawn_worker("test-worker", move || {
            std::thread::sleep(std::time::Duration::from_millis(20));
            flag.store(true, Ordering::SeqCst);
        })
        .expect("spawn worker");
        worker.join();
        assert!(finished.load(Ordering::SeqCst));
    }

    #[test]
    fn execute_returns_quickly_and_destroy_joins_worker() {
        let _guard = test_lock();
        let started = std::time::Instant::now();
        let params = StbString::from_string(json!({"arguments": {}}).to_string());
        let handle = exec_status(StbStringRef::from_str("call"), params, None);
        assert!(!handle.is_null());
        assert!(started.elapsed() < std::time::Duration::from_millis(500));
        destroy(handle);
    }
}

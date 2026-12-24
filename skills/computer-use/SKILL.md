---
name: computer-use
description: Operate native desktop applications on macOS (and X11/Wayland Linux) through a locally provisioned Cua Driver over bounded stdio MCP. Observe windows or screenshots before acting, keep credentials manual, and clean up sessions.
tags:
  - computer-use
  - desktop
  - macos
  - accessibility
---

# Native Desktop Control with rpi-computer-use

Use the `computer_use_*` tools when the user asks you to inspect or operate a
native desktop application (not a web page — prefer browser/DOM tools when a
web app is sufficient).

## Setup and readiness

1. Call `computer_use_status` first. If `driverInstalled` is `false`, call
   `computer_use_setup` once. Setup runs in a background worker and provisions
   an isolated Python venv under `~/.rpi/computer-use/venv` with pinned
   `cua-driver==0.30.4`, installs the embedded cursor themes, and (by default
   on macOS) downloads and verifies Cua's signed `CuaDriver.app` into
   `~/.rpi/computer-use/desktop/`. You can cancel the in-flight tool call to
   stop provisioning; `/computer-use setup` reports completion via a UI
   notification.
2. The extension never grants macOS Accessibility or Screen Recording
   permissions. If calls fail with permission errors, tell the user which app
   needs the grant (System Settings > Privacy & Security) and to restart `rpi`.

## Observe before acting

- Call `computer_use_windows` (`on_screen_only: true`) to find the target
  `pid` and `window_id`, then `computer_use_window_state` (`pid`, `window_id`,
  `include_screenshot: true`) or `computer_use_desktop_state` to read the
  current UI.
- Never guess coordinates from memory. Re-observe after navigation, scrolling,
  modal dialogs, or failed actions. Target actions with `x`/`y` screenshot
  coordinates, `element_token`, or `element_index` + `snapshot_id`.
- Use `computer_use_invoke_menu` with `pid`, `window_id`, and `path` for exact
  accessible menu paths when possible; ambiguous menu items fail closed.

## Safety boundaries

- `computer_use_type_text` refuses passwords, verification/one-time codes and
  payment card numbers. Ask the user to enter secrets manually.
- Do not automate destructive or irreversible actions (deleting files, sending
  payments, publishing posts, confirming security prompts) without an explicit
  user request for that exact action.
- Call `computer_use_end_session` (or `/computer-use stop`) when the desktop
  task is finished so the local MCP child process is retired.

# rpi-computer-use

[简体中文](README.zh-CN.md) · [Contract](CONTRACT.md)

Native desktop control for the `rpi` Rust agent, inspired by
[`octet-computer-use`](https://github.com/skaft-software/octet/tree/main/extensions/octet-computer-use).
It provisions the MIT-licensed [Cua Driver](https://github.com/trycua/cua) on
request, talks to it over a bounded local stdio MCP connection, and exposes a
reviewed set of 16 `computer_use_*` tools plus a `/computer-use` command.

## What it does

- **Observe before acting**: list installed apps and windows, read a window's
  accessibility tree, or capture window/desktop screenshots.
- **Act on native apps**: click, type plain text, press keys, send hotkeys,
  invoke accessible menus, move the agent cursor overlay, scroll, and launch
  apps.
- **Self-contained provisioning**: installs `cua-driver>=0.30.2` into an
  isolated `~/.rpi/computer-use/venv` (via `uv` or Python 3.10+ `venv`), copies
  bundled Cua cursor themes, and on macOS downloads Cua's signed `CuaDriver.app`
  with SHA-256 + Apple Developer ID verification into
  `~/.rpi/computer-use/desktop/`.
- **Safety by default**: child environment is scrubbed of credentials, unknown
  arguments are dropped, typed text refuses passwords/OTP/card numbers, and the
  driver child is killed on session end.

## Requirements

- `rpi` 1.0.1+ (`rpi-plugin-sdk =0.31.0`), Rust 1.88+.
- `uv` or Python 3.10+ (for `computer_use_setup`).
- macOS: grant **Accessibility** and **Screen Recording** to `CuaDriver.app`
  (desktop-host mode) or to your terminal app (direct mode). The extension
  never grants these permissions automatically.

## Install and use

```sh
git clone https://github.com/sternelee/rpi-computer-use
cd rpi-computer-use
cargo test
RUSTFLAGS="-C strip=none" rpi install --path . --force
```

Then in `rpi`:

```text
/computer-use setup
```

Or ask the model to call `computer_use_setup`, then
`computer_use_windows` -> `computer_use_window_state` -> act.

## Tools

| Tool | Mode |
| --- | --- |
| `computer_use_status` | Local: installation, version, permissions, themes. Never prompts. |
| `computer_use_setup` | Local: install driver, cursor themes, and signed macOS host. |
| `computer_use_installed_apps` | Read-only: installed applications. |
| `computer_use_windows` | Read-only: windows (`on_screen_only`). |
| `computer_use_window_state` | Read-only: accessibility tree + optional screenshot. |
| `computer_use_desktop_state` | Read-only: full-screen capture. |
| `computer_use_click` / `computer_use_type_text` / `computer_use_press_key` / `computer_use_hotkey` | Effectful input. |
| `computer_use_invoke_menu` / `computer_use_move_cursor` / `computer_use_scroll` / `computer_use_launch_app` | Menus, overlay cursor, scrolling, app launch. |
| `computer_use_start_session` / `computer_use_end_session` | Session lifecycle. |

`/computer-use [status|setup|themes|stop]` runs the same checks from the TUI.

## License

MIT — see [LICENSE](LICENSE). Bundled cursor themes are from Cua (MIT), see
[themes/CUA-LICENSE.md](themes/CUA-LICENSE.md).

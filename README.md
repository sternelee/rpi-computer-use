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
- **Self-contained provisioning**: installs pinned `cua-driver==0.30.4` into an
  isolated `~/.rpi/computer-use/venv` (via `uv` or Python 3.10+ `venv`), embeds
  24 Cua cursor themes in the extension binary, and on macOS downloads Cua's
  signed `CuaDriver.app` with SHA-256 + Apple Developer ID verification into
  `~/.rpi/computer-use/desktop/`.
- **Non-blocking and cancellable**: tool work and `/computer-use setup` run in
  background workers; cancel stops the Cua driver process tree or active
  provisioning commands. Plugin shutdown waits for workers and retires the
  driver before unload.
- **Safety by default**: child and provisioning environments are scrubbed of
  credentials, unknown arguments are dropped, typed text refuses passwords,
  OTPs and card numbers, and provisioning uses a minimal environment.

## Requirements

- `rpi` 1.0.1+ (`rpi-plugin-sdk =0.31.0`), Rust 1.88+.
- `uv` or Python 3.10+ (for `computer_use_setup`; Windows `python` and `py -3`
  are supported).
- macOS: grant **Accessibility** and **Screen Recording** to `CuaDriver.app`
  (desktop-host mode) or to your terminal app (direct mode). The extension
  never grants these permissions automatically.

## Install and use

Prebuilt release:

```sh
rpi install rpi-computer-use --github sternelee/rpi-computer-use
```

Local development:

```sh
git clone https://github.com/sternelee/rpi-computer-use
cd rpi-computer-use
cargo test
RUSTFLAGS="-C strip=none" rpi install --path . --force
```

The extension archive installs the native library; the bundled agent skill is
optional and shipped as a separate release asset:

```sh
# from the release asset rpi-computer-use-skill.tar.gz
mkdir -p /tmp/rpi-computer-use-skill
tar -xzf rpi-computer-use-skill.tar.gz -C /tmp/rpi-computer-use-skill
rpi import skill computer-use --path /tmp/rpi-computer-use-skill/computer-use --scope global

# or from a local clone
rpi import skill computer-use --path skills/computer-use --scope global
```

Then in `rpi`:

```text
/computer-use setup
```

`/computer-use setup` validates inputs and starts provisioning in the
background; completion or failure is reported through a UI notification. Or
ask the model to call `computer_use_setup`, then
`computer_use_windows` -> `computer_use_window_state` -> act.

## Tools

| Tool | Mode |
| --- | --- |
| `computer_use_status` | Local: installation, runtime mode, version, active session, themes, and macOS permission guidance. Never prompts. |
| `computer_use_setup` | Local: background install of pinned `cua-driver==0.30.4`, embedded cursor themes, and signed macOS host. |
| `computer_use_installed_apps` | Read-only: installed applications. |
| `computer_use_windows` | Read-only: windows (`on_screen_only`). |
| `computer_use_window_state` | Read-only: accessibility tree + optional screenshot. |
| `computer_use_desktop_state` | Read-only: full-screen capture. |
| `computer_use_click` / `computer_use_type_text` / `computer_use_press_key` / `computer_use_hotkey` | Effectful input. |
| `computer_use_invoke_menu` / `computer_use_move_cursor` / `computer_use_scroll` / `computer_use_launch_app` | Menus, overlay cursor, scrolling, app launch. |
| `computer_use_start_session` / `computer_use_end_session` | Session lifecycle (persisted runtime mode, session id, optional per-session `direct` override). |

Tool schemas and argument allowlists are aligned with Cua Driver 0.30.4 (for
example `pid`/`window_id` are integers, `click` accepts `x`/`y` or element
targets, `invoke_menu` uses `path`, and `scroll` uses `direction`).

`/computer-use [status|setup|themes|stop]` runs the same checks from the TUI.
`setup` is non-blocking; `status`, `themes`, and `stop` are quick local actions.

## Runtime state and uninstall

- Provisioned state: `~/.rpi/computer-use/` (`venv/`, `desktop/CuaDriver.app`,
  persisted `runtime-mode`).
- Cursor themes: `~/.local/share/cua-driver/cursor-themes/`.
- Remove the extension: `rpi uninstall rpi-computer-use`.
- To remove provisioned files, delete `~/.rpi/computer-use/` and the installed
  `*.cua-theme` files under the Cua theme directory.

## License

MIT — see [LICENSE](LICENSE). Bundled cursor themes are derived from Cua and
Octet (MIT), see [themes/CUA-LICENSE.md](themes/CUA-LICENSE.md) and
[themes/README.md](themes/README.md).

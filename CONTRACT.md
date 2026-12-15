# Computer-use composition contract

`rpi-computer-use` provisions and drives a locally installed MIT-licensed
[Cua Driver](https://github.com/trycua/cua) over local stdio MCP. The design
follows `octet-computer-use` while keeping `lib.rs` a thin plugin-ABI adapter.

## Boundary and authority

- The driver is third-party software installed into `~/.rpi/computer-use/venv`
  only when the user calls `computer_use_setup` (or `/computer-use setup`).
  The extension never runs a piped remote shell installer.
- On macOS, `desktop-host` mode downloads `CuaDriver.app` from Cua's tagged
  GitHub release, verifies the SHA-256 from `release-manifest.json`, checks
  Apple's Developer ID signature (`com.trycua.driver`, team `YCK386LBJ7`), and
  installs it under `~/.rpi/computer-use/desktop/CuaDriver.app`. It never
  replaces `/Applications/CuaDriver.app`. If the signed host is absent, direct
  mode (`cua-driver mcp --direct`) inherits the terminal's permissions.
- The extension never grants OS Accessibility or Screen Recording permission.
- The driver child receives only reviewed, non-secret session variables
  (`SESSION_ENV` in `src/policy.rs`). Provider tokens and ambient credentials
  are cleared via `env_clear()`.
- Unknown driver tools are not exposed. Unknown arguments are dropped by an
  allowlist before `tools/call`.
- Typed text is bounded (4 KiB) and refuses passwords, verification codes and
  payment-card-like digit sequences. Secrets remain manual.

## Protocol and lifetime

- One lazily started `DriverClient` per plugin process, protected by a mutex.
- MCP protocol `2025-06-18`: `initialize` -> `notifications/initialized` ->
  `tools/call`. Startup timeout 60s, call timeout 120s, message ceiling 96 MiB.
- The child is placed in a process group via the SDK's `ProcessTree` and killed
  on session end or client drop, so no orphaned desktop controllers remain.
- The published surface is fixed at 16 reviewed tools (4 local + 12 driver
  operations) plus `/computer-use [status|setup|themes|stop]`.

## Cursor themes

Bundled `.cua-theme` files and `cua.default.lottie` originate from Cua (MIT,
see `themes/CUA-LICENSE.md`). `computer_use_setup` and `/computer-use themes`
copy them into `~/.local/share/cua-driver/cursor-themes`.

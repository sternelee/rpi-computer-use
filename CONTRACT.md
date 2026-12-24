# Computer-use composition contract

`rpi-computer-use` provisions and drives a locally installed MIT-licensed
[Cua Driver](https://github.com/trycua/cua) over local stdio MCP. The design
follows `octet-computer-use` while keeping `lib.rs` a thin plugin-ABI adapter.

## Boundary and authority

- The driver is third-party software installed into `~/.rpi/computer-use/venv`
  only when the user calls `computer_use_setup` (or `/computer-use setup`).
  The extension pins `cua-driver==0.30.4` and never runs a piped remote shell
  installer.
- Provisioning commands (`uv`, Python, pip) run with a minimal scrubbed
  environment, not the host's ambient provider credentials.
- On macOS, `desktop-host` mode downloads `CuaDriver.app` from Cua's tagged
  GitHub release, verifies the SHA-256 from `release-manifest.json`, checks
  Apple's Developer ID signature (`com.trycua.driver`, team `YCK386LBJ7`), and
  installs it under `~/.rpi/computer-use/desktop/CuaDriver.app`. It never
  replaces `/Applications/CuaDriver.app`. If the signed host is absent, direct
  mode (`cua-driver mcp --direct`) inherits the terminal's permissions.
- The requested runtime mode is persisted in
  `~/.rpi/computer-use/runtime-mode` after host provisioning succeeds;
  `computer_use_start_session` can override it for one session with `direct`.
  Status reports both configured `runtimeMode` and `effectiveRuntimeMode`.
- The extension never grants OS Accessibility or Screen Recording permission.
- The driver child receives only reviewed, non-secret session variables
  (`SESSION_ENV` in `src/policy.rs`). Provider tokens and ambient credentials
  are cleared via `env_clear()`.
- Unknown driver tools are not exposed. Unknown arguments are dropped by an
  allowlist aligned with cua-driver 0.30.4 before `tools/call`; local types and
  required fields are validated before any argument reaches the driver.
- Typed text is bounded (4 KiB) and refuses passwords, verification codes and
  payment-card-like digit sequences. Secrets remain manual.

## Protocol and lifetime

- One lazily started `DriverClient` per plugin process, protected by a
  cancellation-aware mutex. `session_id` identifies the active session in
  status results.
- Tool execution is non-blocking: `execute` validates input and starts a
  worker; `poll` returns `Pending` until a result is available. `cancel` sets a
  cancellation flag observed by MCP polling slices, the client lock wait,
  provisioning subprocesses, and host download reads. `destroy` joins the
  worker.
- `/computer-use setup` runs in a tracked background worker and reports
  completion or failure through the host UI notification action.
- MCP protocol `2025-06-18`: `initialize` -> `notifications/initialized` ->
  `tools/call`. Startup timeout 60s, call timeout 120s, bounded line ceiling
  32 MiB (the reader stops before buffering an oversized line).
- The child is placed in a process group via the SDK's `ProcessTree` and killed
  on session end, cancellation, timeout, or client drop. Plugin lifecycle
  hooks reject new work on `begin_shutdown`, wait for active workers, terminate
  the driver, and join reader/stderr threads before unload.
- The published surface is fixed at 16 reviewed tools (4 local + 12 driver
  operations) plus `/computer-use [status|setup|themes|stop]`.

## Cursor themes

Bundled `.cua-theme` files and `cua.default.lottie` originate from Cua and
Octet (MIT, see `themes/CUA-LICENSE.md` and `themes/README.md`). `build.rs`
compiles the `.cua-theme` artifacts into the extension; `computer_use_setup`
and `/computer-use themes` copy them into
`~/.local/share/cua-driver/cursor-themes` without reading the source tree at
runtime. The extension does not select a theme or configure motion settings.

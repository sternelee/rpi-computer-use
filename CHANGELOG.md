# Changelog

## [0.1.1] - 2026-12-24

### Fixed

- Embed bundled cursor themes at compile time instead of reading `CARGO_MANIFEST_DIR/themes`, so installed extensions can provision themes without the source tree; setup now surfaces theme installation failures.
- Register plugin lifecycle hooks to reject work after shutdown, terminate the Cua driver process tree, and join all workers and reader threads before unload.
- Run tools and `/computer-use setup` in background workers with real cancellation across MCP requests, client locks, provisioning subprocesses, host downloads, and host app launch/codesign checks.
- Align tool schemas and argument allowlists with cua-driver 0.30.4 (integer pid/window_id, x/y or element targets, invoke_menu path, scroll direction, launch_app name/bundle_id), including persisted runtime mode, effective mode reporting, and per-session `direct` override.
- Support Windows provisioning paths (`Scripts/python.exe`, `Scripts/pip.exe`, `py -3`/`python` discovery).
- Scrub environments for provisioning and host commands, pin available `cua-driver==0.30.4`, and use `python -m venv --clear` on fallback.
- Serialize setup operations, use unique host staging directories, fix initialization error cleanup, and make status/stop cancellation-aware.
- Persist runtime mode after host provisioning, fall back to footer status when UI notifications are unavailable, and refresh host registration owner on re-register.
- Bound MCP line reads before allocation and lower the response ceiling to 32 MiB.
- Align docs with actual theme installation behavior and document the separately installable agent skill.

### Added

- Prebuilt release metadata, CI/release workflows, release manifest generator, and optional bundled agent skill asset.

## [0.1.0] - 2026-12-24

### Added

- Initial release: 16 reviewed `computer_use_*` tools and `/computer-use` command backed by Cua Driver over bounded stdio MCP.
- Self-contained provisioning into `~/.rpi/computer-use` with embedded Cua cursor themes and SHA-256 + Developer ID verified macOS `CuaDriver.app`.
- Argument allowlists, credential-scrubbed environments, secret/card refusal in typed text, and process-group cleanup.

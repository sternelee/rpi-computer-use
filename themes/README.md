# Bundled cursor themes

The bundled `cua.default.lottie` source comes from
[trycua/cua](https://github.com/trycua/cua/blob/11c4647128a99b2879f31a3f4eedc6b08d52c079/libs/cua-driver/rust/crates/cursor-overlay/assets/cua.default.lottie)
(commit `11c4647128a99b2879f31a3f4eedc6b08d52c079`, SHA-256
`322e40a33475599b4403a6cb2ad3286d3312a6f9c71d94abfc92dbca8fa99de8`).
Cua's MIT license is preserved in `CUA-LICENSE.md`.

The 24 compiled, self-contained Cua v2 theme artifacts are derived from
Octet's rounded-arrow cursor design and Cua's semantic action animations. They
retain the upstream theme namespace `com.octet.computeruse.<model>` and author
attribution so the checked-in artifacts remain reproducible. Each theme is
colored with the model-prompt palette in `palette.json`. Cua's bounded vector
profile does not support the pointer icon's gradient, so the fill and glow use
the model color instead.

To regenerate the artifacts with a Cua Driver installation that includes the
matching authoring sidecar (`cua-cursor-theme`):

```sh
python3 themes/build.py /path/to/cua-driver
```

The generated `palette.json` and `.cua-theme` files are checked in and compiled
into the extension by `build.rs`; `rpi-computer-use` never needs the source tree
at runtime. User-initiated `computer_use_setup` and `/computer-use themes` copy
these embedded artifacts into `~/.local/share/cua-driver/cursor-themes`. The
extension does not select a theme or change driver motion settings
automatically.

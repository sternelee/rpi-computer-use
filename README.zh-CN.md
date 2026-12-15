# rpi-computer-use

[English](README.md) · [组合契约](CONTRACT.md)

为 `rpi` Rust 智能体打造的桌面原生应用控制扩展，设计参考了
[`octet-computer-use`](https://github.com/skaft-software/octet/tree/main/extensions/octet-computer-use)。
按需安装 MIT 开源的 [Cua Driver](https://github.com/trycua/cua)，通过有边界的本地 stdio MCP 通信，向模型提供 16 个精选的 `computer_use_*` 工具和 `/computer-use` 命令。

## 功能特性

- **先观察再操作**：列出已安装应用和窗口、读取窗口无障碍树、截取窗口或全屏截图。
- **操控原生应用**：点击、输入纯文本、按键、组合键、调用无障碍菜单、移动智能体光标、滚动、启动应用。
- **自包含安装**：通过 `uv` 或 Python 3.10+ `venv` 将 `cua-driver>=0.30.2` 安装到独立的 `~/.rpi/computer-use/venv`；复制自带光标主题；在 macOS 上自动下载 Cua 签名的 `CuaDriver.app`，完成 SHA-256 与 Apple Developer ID 校验后安装到 `~/.rpi/computer-use/desktop/`。
- **默认安全**：子进程环境变量剔除凭据；未知参数直接丢弃；输入文本自动拒绝密码、验证码和银行卡号；会话结束时清理驱动子进程。

## 环境要求

- `rpi` 1.0.1+（`rpi-plugin-sdk =0.31.0`），Rust 1.88+。
- `uv` 或 Python 3.10+（用于 `computer_use_setup`）。
- macOS：需在“系统设置 > 隐私与安全性”中为 `CuaDriver.app`（desktop-host 模式）或运行 `rpi` 的终端 App（direct 模式）授予**辅助功能**和**屏幕录制**权限。扩展绝不会自动授予系统权限。

## 安装与使用

```sh
git clone https://github.com/sternelee/rpi-computer-use
cd rpi-computer-use
cargo test
RUSTFLAGS="-C strip=none" rpi install --path . --force
```

在 `rpi` 中执行：

```text
/computer-use setup
```

或者直接让模型调用 `computer_use_setup`，随后按 `computer_use_windows` → `computer_use_window_state` → 执行动作 的顺序操作。

## 工具列表

| 工具 | 说明 |
| --- | --- |
| `computer_use_status` | 本地：检查安装、版本、权限和光标主题，不弹窗。 |
| `computer_use_setup` | 本地：安装驱动、光标主题和 macOS 签名宿主。 |
| `computer_use_installed_apps` | 只读：已安装应用。 |
| `computer_use_windows` | 只读：窗口列表（`on_screen_only`）。 |
| `computer_use_window_state` | 只读：无障碍树 + 可选截图。 |
| `computer_use_desktop_state` | 只读：全屏截图。 |
| `computer_use_click` / `computer_use_type_text` / `computer_use_press_key` / `computer_use_hotkey` | 输入类操作。 |
| `computer_use_invoke_menu` / `computer_use_move_cursor` / `computer_use_scroll` / `computer_use_launch_app` | 菜单、光标、滚动、启动应用。 |
| `computer_use_start_session` / `computer_use_end_session` | 会话生命周期。 |

`/computer-use [status|setup|themes|stop]` 可在 TUI 中直接触发相同检查和安装。

## 许可证

MIT，见 [LICENSE](LICENSE)。自带光标主题来自 Cua（MIT），见 [themes/CUA-LICENSE.md](themes/CUA-LICENSE.md)。

# Windows、X11 和 Wayland

先选择运行环境，再构建程序。Windows 和 X11 用默认配置。Wayland 需要给应用的 `bamboo-native-ui` 依赖打开 `wayland` 特性，示例项目已经提供同名开关。

| 能力 | Windows | Linux X11 | Linux Wayland |
|---|---|---|---|
| 绘制 | GDI 或 Direct2D | 软件画布，MIT-SHM 或 PutImage | 软件画布，双缓冲 wl_shm |
| 缩放 | 每台显示器独立 DPI | Xft.dpi 或 BAMBOO_UI_DPI | 输出整数缩放，可用时采用分数缩放 |
| 文本输入 | 原生或自绘编辑器 | 自绘编辑器、IBus | 自绘编辑器、XKB、text-input v3 或 v1 |
| 菜单与提示 | Win32 | 自绘弹窗 | xdg_popup |
| 拖放 | OLE | XDND | wl_data_device，复制文本或文件 |
| 快捷键 | 窗口和全局 | 窗口和全局 | 窗口内 |
| 无障碍 | UI Automation | AT-SPI | AT-SPI，坐标相对窗口 |
| 自定义 GPU 呈现 | 支持 | 未接入 | 未接入 |

Linux 的通知、托盘和无障碍依赖桌面提供的 D-Bus 服务。文件选择器依赖 XDG Desktop Portal。使用 `MenuBar` 控件可以在两个 Linux 后端显示菜单栏。

## 在 Wayland 上运行

Debian 和 Ubuntu 用户可从仓库根目录执行以下命令。

```bash
sudo apt install build-essential pkg-config libxkbcommon-dev xkb-data fonts-dejavu-core
cargo run -p bamboo-native-ui-showcase --features wayland
```

- **窗口无法打开**。检查当前终端是否运行在图形会话中，确认 `XDG_RUNTIME_DIR` 和 `WAYLAND_DISPLAY` 指向同一会话。Wayland 构建不会自动切换到 X11。
- **窗口大小或文字比例异常**。跨屏时默认采用窗口所在输出中最高的整数比例。如果合成器同时提供 `wp_fractional_scale_v1` 和 `wp_viewporter`，框架优先使用窗口的首选比例。应用传入逻辑尺寸即可。
- **输入法没有候选框**。检查桌面输入法服务和合成器的 text-input 协议，并确认应用启用了 `WindowBuilder::ime(true)` 且编辑器已获得焦点。普通键入使用合成器提供的键盘布局。
- **光标不可见**。优先使用 `wp_cursor_shape_manager_v1`。旧合成器需要可用的 Xcursor 主题。
- **复制或快捷键没有效果**。请在用户输入事件后调用 `copy_text`。Wayland 需要有效的输入序列号。应用无法任意读取全局坐标或注册系统级按键抓取，`register_hotkey` 返回 `false`。

## 无头验证

安装测试工具后，用普通用户运行以下测试。Sway 会拒绝以 root 身份启动。

```bash
sudo apt install weston xvfb dbus sway grim wl-clipboard
bash scripts/linux-smoke.sh
bash scripts/linux-smoke.sh 99 -extension MIT-SHM
cargo build -p bamboo-native-ui-showcase --features wayland
dbus-run-session -- bash scripts/wayland-weston-smoke.sh
BAMBOO_TEST_SCALE=2 dbus-run-session -- bash scripts/wayland-weston-smoke.sh
dbus-run-session -- bash scripts/wayland-smoke.sh
```

Xvfb 在全窗口和局部绘制后回读像素。Weston 在 1 倍和 2 倍缩放下检查菜单、对话框和提示框。Sway 使用独立剪贴板和虚拟键鼠，验证键入、复制粘贴、向输入框拖放文本、关闭菜单、显示和隐藏提示框，以及跨屏后的点击。局部截图保存在 `target/wayland-smoke/`，设置过 Cargo 构建目录时保存在该目录下的 `wayland-smoke/`。

在目标系统上继续检查实体触屏、分数缩放和桌面输入法。Windows 验证用正常启动，确认窗口保持打开并能关闭。

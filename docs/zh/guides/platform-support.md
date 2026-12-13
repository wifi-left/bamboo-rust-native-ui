# 平台支持

> 哪些操作系统运行框架的哪些部分、Linux/X11 宿主今天支持什么，以及
> Windows-only API 在 Linux 上调用时的行为。

Windows 是完整目标。Linux（Ubuntu 24.04，X11）是可用的宿主：容器、控件、
绘制器与软件画布都可用，并且不依赖 GTK 就覆盖了桌面外壳能力——自绘菜单、
portal 文件选择器与主题化对话框、IBus 输入法、托盘图标（含菜单）、桌面通知
与 AT-SPI 无障碍树。少数 Windows-only 调用仍是中性的空桩，使跨平台应用无需
到处写 `#[cfg]`（Wayland 宿主可用 `--features wayland` 选择性启用）。

## 一览

| 领域 | Windows | Linux/X11 | 说明 |
|---|---|---|---|
| 窗口宿主 | GDI 宿主（`Win32`） | `x11rb` 宿主 | 同一套 `WindowBuilder`/`WindowHandle`。 |
| 渲染 | GDI（默认）、Direct2D 软件/硬件 | `SoftwareCanvas`（BGRA CPU） | Linux 的 `renderer()` 返回 `Renderer::Software`。 |
| 脏区呈现 | GDI 脏区包围盒；D2D 同理 | MIT-SHM 上传，`PutImage` 回退 | `invalidate`/`invalidate_all`/`flush` 语义不变。 |
| 文本 | GDI/DirectWrite | `cosmic-text` 整形 | 两端都支持回退字体、省略号与 CJK。 |
| DPI | 逐显示器 DPI | `Xft.dpi` 与 `BAMBOO_UI_DPI` | `dpi`/`scale` 契约一致。 |
| 鼠标、滚轮、双击 | 是 | 是 | 同一 `Event` 流。 |
| 键盘 | VK 映射 | X11 keysym 映射 | `KeyCode` 与修饰键不变。 |
| 光标 | 是 | 是 | 控件行为决定光标。 |
| 剪贴板 | 是 | ICCCM `CLIPBOARD`/`UTF8_STRING` | 双向；绘制编辑器可复制/粘贴。 |
| 控件、`Ui<M>`、布局辅助 | 是 | 是 | 平台无关；所有控件两端都能绘制。 |
| `.buixml`/`.buitheme` 文档 | 是 | 是 | 由特性开关控制，不按平台编译。 |
| 绘制文本编辑器 | 可选 | 默认 | 非 Windows 上 `TextEdit`/`TextArea`/`PasswordBox` 默认 `.painted()`。 |
| 原生文本编辑器（`EDIT`） | 是 | 否 | 仅 Windows；Linux 使用绘制编辑器。 |
| 窗口菜单栏 | 是 | 否（保存模型） | Linux 没有非客户区菜单栏；应用使用 `MenuBar` widget，其下拉走弹出菜单路径。 |
| 上下文/弹出菜单 | 是 | 是（自绘） | `open_menu`/`menu_click`/`dismiss_menu` 以及 `MenuBar`/`MenuButton`/`SplitButton` 的下拉打开 override-redirect X11 弹窗，用主题绘制（`MenuEvent` 生命周期与 `Host::menu_command` 重放不变）。高于工作区的菜单可滚动（滚轮、键盘与 ▴/▾ 指示），可打印字符按前缀高亮下一项（`&` 访问键同样匹配）。 |
| 工具提示 | 是 | 是（自绘弹窗） | `Ui` 上报悬停/焦点目标；宿主负责 450 ms 停留、5 s 自动隐藏，以及一个用主题小字号绘制的 override-redirect 窗口。提示不接收输入，指针移上去即消失（相当于 Windows 的可穿透弹窗）。`tooltip_visible()` 为真实实现。 |
| 系统对话框与取色窗口 | 是 | 是（主题化窗口，文件走 XDG portal） | `show_dialog`/`show_color_window` 在工作线程上运行，结果经 `Host::dialog_finished` 回到 UI 线程。文件/文件夹走 `org.freedesktop.portal.FileChooser`（多选、目录模式、过滤器、`x11:<xid>` 父窗口）；没有 portal 时按取消处理。消息/字体/取色是框架自绘的 owned 窗口；模态对话框设置 `WM_TRANSIENT_FOR` + `_NET_WM_STATE_MODAL`，宿主在关闭前丢弃 owner 的输入。 |
| 托盘图标（通知区） | 是 | 是（StatusNotifier） | 图标、工具提示、单击/中键/右键动作，以及通过 DBusMenu 提供的 `TrayIcon` 菜单（条目、分隔线、勾选、子菜单）；选择以 `TrayEvent::Command` 到达。 |
| 通知/气泡 | 是 | 是（freedesktop） | `notify`/`show_tray_balloon` 发送 `org.freedesktop.Notifications` 消息；需要会话总线与通知守护进程。 |
| 全局热键 | 是（`RegisterHotKey`） | 是（`XGrabKey`） | 无对应 keycode 或已被其他客户端占用时 `register_hotkey` 返回 `false`。 |
| 窗口快捷键 | 是 | 是 | 相同的按键匹配与 `menu_bar_command` 路由。 |
| UI Automation | 是 | 否 | Windows 提供者；Linux 通过 AT-SPI 暴露同一棵树。 |
| AT-SPI | 否 | 是（基础） | 在无障碍总线上提供根/节点的 Accessible/Component/Action/Value；文本元素还提供 `Text`（字符偏移、边界导航、光标/选区动作），整棵树通过 cache 接口一次性通告。动作以 `Host::a11y_action` 到达；刷新时发出 `StateChanged`/`PropertyChange`/`TextChanged`/`TextCaretMoved`/`TextSelectionChanged`，`a11y_announce` 发送 `Announcement`。提供可访问属性（`toolkit`、`accessible-id`）、能从树推导的容器成员关系（`member-of`、`node-child-of`）以及进程 locale。 |
| 输入法组合输入 | 是 | 是（IBus 引擎；Wayland 宿主走 text-input v3/v1） | `platform/linux/ibus.rs` 是直接的 `org.freedesktop.IBus` D-Bus 客户端：焦点文本编辑器的按键在后台线程逐窗走 `ProcessKeyEvent`，组合串内联绘制（`UpdatePreeditText` → `Ui::ime_compose`），上屏走 `CommitText` → `Ui::ime_commit`；`SetCursorLocation` 跟随光标，`SetSurroundingText` 携带字段文本。只覆盖 IBus 引擎（Ubuntu 默认）；fcitx5 的 X11 前端不在范围内；没有 IBus 守护进程时保持本地按键处理。Wayland 宿主为同样的编辑会话启用 `zwp_text_input_v3`（WSLg 回退到 v1），由合成器转发给桌面的输入法。 |
| 拖放 | 是（OLE） | 是（XDND） | 双向：`text/uri-list` 文件或纯文本，拖动期间运行模态循环；`set_system_drag_enabled(false)` 保留窗口内会话。 |
| 手柄（XInput） | 是 | 是（evdev） | Linux 读取 `/dev/input/event*`，需要 `input` 组权限。 |
| `CustomBackend`（GPU 呈现） | 是 | 否 | 两端都暴露句柄；只有 Windows 呈现。 |
| `--self-test` | 完整目录（诊断） | 4 帧冒烟 | Linux 冒烟是 Linux 的 CI 门槛；Windows CI 只做正常启动。 |
| `--a11y-dump` / `--bench` | 是（诊断） | 未实现 | 不属于 Windows CI 门槛。 |

## Linux 上的 Windows-only API

两个目标的 `WindowHandle` 公开接口完全一致。在 Linux 上，Windows-only 调用是
安全的空桩而不是编译错误：用到这些调用的应用仍能构建并运行
（只是不产生效果）。返回值被设计为可预测、无副作用：

| 方法 | Linux 返回值 |
|---|---|
| `menu_bar_installed`、`edit_active` | `false` |
| `register_notification_shortcut`、`edit_open_menu` | `false` |
| `set_menu_bar`、`edit_menu_bar` | 保存模型，`menu_bar()` 可读回；不绘制顶层菜单栏 |
| `end_edit`、`a11y_announce*`、`flush`、`resync_overlay` | 无操作 |

菜单接口在 Linux 上也是真实的：`open_menu`、`menu_click`、
`is_menu_open`/`menu_active`、`active_menu_widget`/`active_menu_source` 与
`dismiss_menu` 都作用于自绘弹窗（`edit_open_menu` 返回 `false`：弹窗是模态的，
运行期间独占模型——请在 `MenuEvent::Opening`/`Opened` 钩子里修改菜单）。

在 Linux 上同样是真实实现的：`copy_text`（X11 剪贴板）与 `raise`（置顶）；
完整热键 API（窗口快捷键、`XGrabKey` 全局热键、捕获）；XDND 双向拖放
（`start_drag` 作为源；`drag_enter`/`drag_over`/`drag_drop`/`drag_leave` 与
`files_dropped` 作为目标）；托盘图标（`set_tray_icon*`/`tray_icon_visible`
以 StatusNotifierItem 实现，`Activate`/`SecondaryActivate`/`ContextMenu`
映射为 `TrayAction::Click`/`MiddleClick`/`RightClick`，图标菜单以 DBusMenu
提供、选择以 `TrayEvent::Command` 到达）；桌面通知
（`notify`/`show_tray_balloon*`，同一 `group:tag` 会替换上一条通知）；
AT-SPI（`a11y_refresh`/`a11y_focus` 发布树并发出焦点/状态/属性事件，
`a11y_announce*` 发送播报，`Host::a11y_action` 收到
invoke/toggle/select/focus/set-value）；弹出菜单；对话框
（`show_dialog`/`show_color_window` 在 worker 线程上运行：文件/文件夹选择器走
XDG Desktop Portal，消息/字体/取色是主题化 owned 窗口，模态对话框在返回结果
前丢弃 owner 的输入）；与 Windows 相同的访问键策略（轻点 Alt 显示 `&` 下划线，
下一个按键、点击或焦点变化即隐藏）；`read_gamepad`；以及
`invalidations()`（两端都统计脏区）。
`BAMBOO_UI_MENU_TIMEOUT_MS` 让下一个弹窗在指定毫秒后自行关闭，
`BAMBOO_UI_DIALOG_TIMEOUT_MS` 让下一个消息框自行作答，Linux 冒烟测试用它们
无人值守地走完菜单与对话框生命周期。文本编辑器会报告 `set_ime_active`，
IBus 输入上下文随焦点进出（见输入法一行）。通知与托盘图标需要 D-Bus 会话（托盘
还需要 status-notifier watcher）；AT-SPI 需要来自 `AT_SPI_BUS_ADDRESS` 或
`org.a11y.Bus` 的无障碍总线。缺少时对应调用分别报告 `Failed`/`false`
或无操作。`register_notification_shortcut` 仍是 Windows 的
AppUserModelID 概念。

XDND 只在放下时才提供数据，因此 `drag_enter`/`drag_over` 看到的是对应类型的
空 `DragData`（`text/uri-list` 为 `Files`，否则为 `Text`）；`drag_drop`
收到解码后的文件/文本。由 `start_drag` 发起的拖动在事件循环里运行模态循环
（绝不在回调内），结果通过 `Host::drag_finished` 报告；Esc 或 60 秒取消。

如果应用依赖某个 Windows-only 能力的**结果**，请用 `cfg!(windows)` 之类的
目标判断包住该功能，而不是依赖空桩的中性返回值。

## 选择平台

目标决定宿主：`platform/mod.rs` 编译 `platform/windows` 或 `platform/linux`；
`lib.rs` 从活动平台重导出 `WindowBuilder`、`WindowHandle` 与 `RunResult`。
`RunResult` 在 Windows 是 `windows::core::Result`，在 Linux 是
`std::io::Result`。

只编译目标平台的 crate：`windows`/`windows-core` 位于 `cfg(windows)` 下，
`x11rb`/`cosmic-text`/`libc`/`zbus` 位于 `cfg(target_os = "linux")` 下。可这样确认：

```console
$ cargo tree --target x86_64-unknown-linux-gnu    # 无 windows crate
$ cargo tree | grep -E 'wgpu|ash'                 # 任何模式下都没有
```

`gdi` 是唯一的默认特性，在 Linux 上不生效；Linux 宿主始终存在，因此默认
`cargo build` 就能开窗。`Renderer` 的 `Gdi`/`D2dSoftware`/`D2dHardware`
名称在两端都能解析，但只有 Windows 会切换画板；Linux 用软件画布绘制。

## 构建与测试

Windows（PowerShell）：

```powershell
cargo build                                       # 0 warning
cargo test
cargo run -p bamboo-native-ui-showcase            # 正常启动：开窗、查看、关闭
```

Windows 的门槛是正常启动冒烟：showcase 打开窗口并保持运行。`--self-test`
与 `--a11y-dump` 仍作为诊断工具存在，但不属于每次改动的门槛。

Linux（Ubuntu 24.04；参考环境是 WSL）：

```bash
sudo apt-get install -y build-essential pkg-config xvfb fonts-noto-cjk
cargo build
cargo test
bash scripts/linux-smoke.sh      # 启动 TCP Xvfb 并运行 --self-test
```

冒烟脚本显式指定显示号（默认 `98`），并通过 `DISPLAY=127.0.0.1:98` 连接：
`x11rb` 不会连接某些 `xvfb-run` 版本创建的抽象本地 socket。若要手动查看，
可直接在 WSLg 下运行 showcase（`DISPLAY=:0`）。

Wayland 宿主用 `--features wayland` 构建，CI 只编译、不跑合成器。
`bash scripts/wayland-smoke.sh`（先执行
`cargo build -p bamboo-native-ui-showcase --features wayland`）在私有运行时目录里
以 headless 后端启动 sway，用 `showcase --wayland-inject` 驱动 showcase——一个
常驻虚拟键盘和指针，让点击、输入和按住-移动-释放的拖拽跨命令保留——再用 `grim`
截帧并断言每一步都重绘。WSLg 的 Weston 仍是真实 RDP 输入路径的手动检查。

`.github/workflows/ci.yml` 运行两个任务：`windows-latest` 构建、测试并正常启动
showcase（启动冒烟）；`ubuntu-latest` 构建、测试、编译选择性启用的 Wayland
宿主并运行 TCP-Xvfb 冒烟。M8 不跑 GPU 测试。

## Linux 对等现状（P5）

Linux 对等能力已在 P5 落地，**全程不使用 GTK**：GTK、GLib 与 Cairo 不会进入任何
目标的依赖树，各项功能要么走 D-Bus 协议，要么由框架自己绘制。

- **AT-SPI 的关系、属性与 locale**：已完成——快照提供可访问属性（`toolkit`、
  `accessible-id`）、能从树推导的容器成员关系（行/选项/单元格的 `member-of`、
  树节点的 `node-child-of`）以及进程 locale（`Text` 属性段也带 `lang`）。
  需要快照里没有的数据的关系（如 `labelled-by`）仍不提供，读屏软件缺了它们会
  优雅降级。
- **菜单**：已完成——自绘 X11 弹窗（override-redirect 窗口 + 指针/键盘
  grab，主题字体与配色），上下文菜单、控件下拉、程序化打开和 `MenuBar`
  下拉共用。菜单内容是与“表面”无关的模块，Wayland 宿主用 `xdg_popup`
  复用它；工具提示复用同一套自绘弹窗（不抓取输入）。高于工作区的菜单会截断并
  可滚动（滚轮、键盘、▴/▾ 指示条）；可打印字符在 700 ms 内累积前缀并高亮下一个
  匹配项，单字符时回退到 `&` 访问键。顶层窗口菜单栏仍仅 Windows 绘制
  （`set_menu_bar` 会保存模型；Linux 应用绘制 `MenuBar` widget）。
- **对话框** — 已完成：文件/文件夹走 XDG Desktop Portal
  （`org.freedesktop.portal.FileChooser`，含多选、目录模式、过滤器、
  `x11:<xid>` 父窗口，且在调用前先订阅请求）；消息/字体/取色是框架自己的
  主题化窗口（`ColorWindow` 与 Windows 共用，字体列表来自系统字体库）。
  没有 portal 的系统上选择器按“取消”返回。Windows 取色器的 16 个外壳
  自定义色格在 Linux 上没有对应物。
- **IME** — X11 已完成：直接做 IBus D-Bus 客户端（与 GTK、Qt 的 IBus 模块是同一
  协议；只覆盖 IBus 引擎，即 Ubuntu 默认）。Wayland 宿主用共享的
  `TextInputState` 把 `zwp_text_input_v3` 事件转成同样的 `ime_compose`/
  `ime_commit`/`ime_delete_surrounding` 调用（WSLg 回退到 v1），并在协议的
  UTF-8 字节与 Ui 的字符偏移之间换算。
- **Wayland 宿主**：选择性启用，`--features wayland`——在双缓冲 `wl_shm` 上跑通的
  `xdg_toplevel`、`wl_seat` 键鼠/滚轮输入、整数输出缩放与分数缩放
  （`wp_fractional_scale_v1` + `wp_viewporter`：缓冲按分数比例，destination 用
  逻辑像素），以及客户端装饰（标题栏、
  关闭按钮、拖动；合成器提供 `xdg-decoration` 时改用服务端装饰）。弹窗菜单
  走 `xdg_popup`，复用共享的菜单布局与绘制，支持嵌套子菜单和视口裁剪/滚动。
  文本剪贴板的复制/粘贴与拖放都走 `wl_data_device`——文本与 `text/uri-list`
  文件双向，源侧在 drop 时才供数。与显示协议无关的服务通过
  `platform/linux_common` 与 X11 宿主共用：freedesktop 通知、带 DBusMenu 的
  StatusNotifier 托盘、AT-SPI（窗口相对 extents——Wayland 没有全局坐标，读屏
  几何是近似的）以及 portal + 主题化对话框。模态对话框通过
  `zxdg_exporter_v2`/`zxdg_importer_v2` 导入 owner 导出的 toplevel 并把自己设为
  它的子窗口，portal 也拿到同一个 `wayland:` 父窗口，所以文件选择器同样是
  transient 的；并行对话框没有父窗口（与 X11 宿主一致），模态期间宿主丢弃
  owner 的输入。tooltip 是输入穿透的
  `xdg_popup`，窗口快捷键由宿主匹配。拼音与候选窗口仍需真机桌面输入法验证
  （无头冒烟没有引擎，WSLg 只有 v1）。Ubuntu 24.04 的 GNOME 46 上全局热键
  仍只在 X11 可用；GlobalShortcuts portal 要 GNOME 48（KDE 更早支持）。

## 暂缓

- 更丰富的拖放负载（XDND 的 `DragData` 只有文本或文件）。
- 内置 Vulkan 呈现只在应用明确提出时重新评估；当前的 GPU 方案是
  [`CustomBackend`](custom-backend.md) 接口。

## 参见

- [架构](../overview/architecture.md) —— 平台/后端拆分。
- [特性开关](feature-flags.md) —— 构建组合。
- [自定义 GPU 后端](custom-backend.md) —— 自行呈现像素。
- [测试](testing.md) —— 测试矩阵。

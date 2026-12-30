# Bamboo Native UI

用 Rust 构建 Windows 和 Linux 桌面应用。你可以在 Rust 里设置控件位置，也可以用 XML 描述布局。应用处理消息，框架负责输入、绘制和局部刷新。

## 先打开一个窗口

在仓库根目录运行。需要支持 Rust 2024 的稳定版工具链。Windows 使用 MSVC 工具链和 Windows SDK。Debian 和 Ubuntu 可先安装依赖。

```bash
sudo apt install build-essential pkg-config fonts-dejavu-core libxkbcommon-dev xkb-data
```

| 运行环境 | 命令 | 看到什么 |
|---|---|---|
| Windows | `cargo run -p bamboo-native-ui-showcase` | 控件目录 |
| Linux X11 | `cargo run -p bamboo-native-ui-showcase` | 带输入框、菜单和对话框的示例 |
| Linux Wayland | `cargo run -p bamboo-native-ui-showcase --features wayland` | 同一示例通过 Wayland 运行 |

Linux 默认使用 X11。`wayland` 在编译时选择后端，运行时需要能连接到合成器。

## 试试 XML 布局

Windows 和 X11 用第一条命令，Wayland 用第二条。

```bash
cargo run -p bamboo-native-ui --example responsive --features layout-xml
cargo run -p bamboo-native-ui --example responsive --features layout-xml,wayland
```

点击 **Add one**，观察计数增加。拖动窗口边缘，按钮宽度会随窗口变化，并保持在 120 到 320 个逻辑像素之间。

## 按目标查文档

| 我想做什么 | 从哪里开始 |
|---|---|
| 写第一个窗口 | [快速上手](quickstart/index.md) |
| 用 XML 设置位置和样式 | [布局教程](guides/xml-layout-authoring.md) · [属性与表达式](reference/xml-elements.md) |
| 把布局编译成 Rust | [编译模式](quickstart/06-xml-compiled.md) |
| 查控件、事件和方法 | [控件目录](widgets/index.md) · [API](api/index.md) |
| 选择后端、排查显示问题 | [平台支持](guides/platform-support.md) · [性能](guides/performance.md) |
| 理解框架内部结构 | [架构](overview/architecture.md) · [功能开关](guides/feature-flags.md) |

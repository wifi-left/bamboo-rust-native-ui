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

[窗口代码](crates/native-ui/examples/responsive.rs) 负责点击事件和计数。[布局文件](crates/native-ui/examples/responsive.buixml) 设置位置、尺寸和圆角。修改文件后重新运行上面的命令。

## 接入你的项目

如果本仓库放在应用的 `native-ui/` 目录，在应用的 `Cargo.toml` 中加入以下依赖。Wayland 应用可将特性列表改成 `["layout-xml", "wayland"]`。

```toml
[dependencies]
bamboo-native-ui = { path = "native-ui/crates/native-ui", features = ["layout-xml"] }
```

## 按目标查文档

| 我想做什么 | 从哪里开始 |
|---|---|
| 写第一个窗口 | [快速上手](docs/zh/quickstart/index.md) |
| 用 XML 设置位置和样式 | [布局教程](docs/zh/guides/xml-layout-authoring.md) · [属性与表达式](docs/zh/reference/xml-elements.md) |
| 把布局编译成 Rust | [编译模式](docs/zh/quickstart/06-xml-compiled.md) |
| 查控件、事件和方法 | [控件目录](docs/zh/widgets/index.md) · [API](docs/zh/api/index.md) |
| 选择后端、排查显示问题 | [平台支持](docs/zh/guides/platform-support.md) · [性能](docs/zh/guides/performance.md) |
| 理解框架内部结构 | [架构](docs/zh/overview/architecture.md) · [功能开关](docs/zh/guides/feature-flags.md) |

[中文文档](docs/zh/index.md) · [English](README.md) · [贡献指南](CONTRIBUTING.zh-CN.md)

本项目使用 AI 辅助开发，请在目标桌面上验证应用。代码按 [Apache-2.0](LICENSE) 许可发布，分发时请保留 [NOTICE](NOTICE)。

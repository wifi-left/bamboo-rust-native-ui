# Bamboo Native UI

一个小巧的、声明式的原生 UI 框架，面向 Windows 与 Linux/X11，为 Bamboo
Music Player 构建。Windows 使用 GDI + 脏矩形渲染，Linux 使用便携软件画板；
绘制器后端可抽象，且不依赖 egui、wgpu 或 WebView。

> **AI 辅助项目。** 代码、测试和文档大部分由 AI 编码助手
> 生成或共同编写，可能包含错误。
> 依赖之前请先审查并测试。

## 为什么

立即模式 UI 每帧都会重新布局并重绘整个窗口。本框架
保持相反的契约：

- 应用计算控件矩形；框架只绘制脏矩形
  并分发规范化后的事件。
- 每个窗口一个持久化后备缓冲区；只 blit 脏包围盒。
- 空闲即零绘制。没有显式计时器就不会周期性重绘。
- 禁止绘制路径上的分配；画刷、字体和转换后的图像在
  窗口的整个生命周期内缓存。
- 公共类型是平台中立的。Windows 用 GDI/Direct2D 绘制；Linux/X11 宿主使用
  便携的 BGRA 软件画板与 cosmic-text，可选的 Wayland 宿主复用同一画板。
  Windows 使用 UI Automation；Linux 通过 AT-SPI 暴露同一棵树，并用
  D-Bus/XDG 协议实现菜单、对话框、托盘、通知与输入法，跨平台代码无需写
  `cfg`。见[平台支持](docs/zh/guides/platform-support.md)。

## 特性

- 62 个控件：文本/内容、输入、控件、选择器、数据视图（虚拟化
  列表/表格/树/属性网格）、导航、反馈、播放器组件、
  窗口装饰（菜单栏、功能区、工具栏、状态栏）、浮层和自定义控件。
- 保留式 `Ui<M>` 容器，支持焦点、命中测试、悬停/按下、拖动、
  滚动、逐实例属性和触发器绑定。
- UI Automation、原生菜单、对话框、托盘图标、通知、全局和
  窗口热键、系统拖放、手柄导航。
- `.buixml` 布局文档：运行时动态（`layout-xml`）或编译为
  Rust（`layout-compiled` / `layout_xml!`）。
- `.buitheme` 主题文档，用于声明整个调色板（`theme-xml`）。
- GDI 默认，Direct2D 软件/硬件后端。
- Linux/X11 核心：窗口宿主、BGRA 软件画板 + cosmic-text、MIT-SHM 呈现
  （PutImage 回退）、剪贴板与框架绘制的文本编辑器、自绘弹出菜单与 tooltip、
  XDG portal + 主题化对话框、IBus 输入法、全局（`XGrabKey`）与窗口热键、
  XDND 拖放、D-Bus 通知与带 DBusMenu 的 StatusNotifier 托盘图标、AT-SPI
  无障碍、evdev 手柄。
- 可选的 Wayland 宿主（`--features wayland`）：`xdg-shell` + 客户端装饰、
  `xdg_popup` 菜单、`wl_data_device` 剪贴板与拖放、`zwp_text_input_v3`
  （v1 回退）输入法、`wp_fractional_scale_v1` + `wp_viewporter` 缩放、
  xdg-foreign 对话框父窗口，以及与 X11 相同的 D-Bus 表面。GNOME 46 上全局
  热键仍只在 X11 可用。
- 通过 `custom-backend` 提供应用侧 GPU/Vulkan 呈现器（独立 wgpu 示例位于
  `examples/custom-backend-wgpu`；主 crate 永不依赖 wgpu）。

## 快速上手

```powershell
cargo test
cargo run -p bamboo-native-ui-showcase                  # 打开组件目录
cargo run -p bamboo-native-ui-showcase -- --light
# 诊断工具（不属于每次改动的门槛）：
cargo run -p bamboo-native-ui-showcase -- --self-test   # 绘制一次，退出 0
cargo run -p bamboo-native-ui-showcase -- --a11y-dump   # UIA 客户端检查 + 树
```

从另一个 crate 使用它。先克隆仓库：

```powershell
git clone https://github.com/wifi-left/bamboo-rust-native-ui.git native-ui
```

```toml
[dependencies]
bamboo-native-ui = { path = "native-ui/crates/native-ui" }
# 可选特性：
# features = ["layout-xml", "layout-compiled", "theme-xml", "debug-form", "custom-backend"]
```

也可以让 Cargo 直接拉取整个工作区（用 `rev = "<commit>"` 固定版本以保证可复现）：

```toml
[dependencies]
bamboo-native-ui = { git = "https://github.com/wifi-left/bamboo-rust-native-ui", package = "bamboo-native-ui" }
```

最小程序是一个 `Host` 实现加上 `Ui<M>`：

```rust
use bamboo_native_ui::{Host, PaintCtx, WindowBuilder, WindowHandle};

struct App { /* Ui<Msg> 和应用状态 */ }

impl Host for App {
    fn paint(&mut self, ctx: &mut PaintCtx<'_>) {
        for rect in ctx.dirty {
            ctx.canvas.fill_rect(*rect, ctx.painter.palette().background);
        }
        // self.ui.paint(ctx);
    }
    // resize()：用 self.ui.set_rect(..) 定位控件；window.invalidate_all()
}

fn main() -> windows::core::Result<()> {
    WindowBuilder::new(App { /* .. */ })
        .title("Hello")
        .size(800.0, 600.0)
        .run()
}
```

完整程序参见[第一个窗体教程](docs/zh/quickstart/03-first-window.md)。

## 文档

| 资源 | 内容 |
|---|---|
| [English docs](docs/en/index.md) | 综述、十三个快速上手（六个核心、七个实战）、API 参考、62 个控件页面、指南、查找表。 |
| [中文文档](docs/zh/index.md) | 完整中文文档；英文文档是完整来源，`zh/` 树与之镜像对应。 |
| [llms.txt](docs/llms.txt) | 面向 AI 的索引，遵循 llmstxt.org 约定；中文版见 [llms.zh.txt](docs/llms.zh.txt)。 |
| [AI reference](docs/en/ai/reference.md) | 一个自包含的上下文文件：crate 地图、特性、签名、控件目录、XML/主题语法；中文 AI 索引入口见 [llms.zh.txt](docs/llms.zh.txt)。 |
| [平台支持](docs/zh/guides/platform-support.md) | Windows/Linux 能力矩阵、Linux 空桩行为，以及两个平台的构建/CI 方案。 |
| 本地设计记录 | `docs/archive/`（未跟踪）：`API.md`、`DECISIONS.md`、`M7-XML.md`、`CUSTOM-WIDGETS.md`。 |

使用 [Zensical](https://zensical.org/) 构建 HTML 站点（它读取 MkDocs 兼容的
YAML 配置）：

```powershell
pip install -r requirements-docs.txt
zensical build -f mkdocs.yml     # 英文 -> site/
zensical build -f mkdocs.zh.yml  # 中文 -> site/zh/
```

`.github/workflows/docs.yml` 通过官方 `configure-pages` / `upload-pages-artifact` /
`deploy-pages` 流程将两者部署到 GitHub Pages。

## 仓库布局

```
crates/native-ui/        框架本体（bamboo-native-ui）
crates/layout-core/      .buixml/.buitheme 模型、解析器、写入器
crates/layout-codegen/   .buixml -> Rust 生成器（CLI + 库）
crates/layout-macros/    layout_xml! 过程宏
crates/showcase/         全控件演示（bin: showcase）
docs/                    中英文文档与归档的设计记录
```

## 状态

控件、逐实例属性、触发器、UI Automation、工具提示、上下文
菜单、对话框、托盘、热键、M6.5 组件组、M7 布局皮肤
以及 M7.8 主题文档均已实现。showcase 覆盖了每个
区域。未完成项记录在本地 `TODO.md` 中；`docs/HANDOFF.md` 是
下一次会话的恢复点。两者都刻意不纳入版本控制。

## 作为子模块使用

播放器仓库在 `native-ui/` 跟踪本仓库。全新克隆必须
使用 `git clone --recursive`（或 `git submodule update --init --recursive`），以便
路径依赖能够解析。不要把 `native-ui/` 添加到父仓库
`.gitignore`。

## 贡献

欢迎 Bug 修复、新功能、文档、翻译和跨平台工作。先读
[CONTRIBUTING.zh-CN.md](CONTRIBUTING.zh-CN.md)（English:
[CONTRIBUTING.md](CONTRIBUTING.md)），然后使用 issue 模板提交
[Bug 报告](.github/ISSUE_TEMPLATE/bug_report.yml)、
[功能建议](.github/ISSUE_TEMPLATE/feature_request.yml)、
[翻译](.github/ISSUE_TEMPLATE/translation.yml) 或
[跨平台方案](.github/ISSUE_TEMPLATE/cross_platform.yml)。

贡献指南包含开发环境、设计契约、必须运行的检查、翻译流程、跨平台分层地图，
以及后续会考虑的方向。

## 授权

Apache License 2.0。参见 [`LICENSE`](LICENSE) 和 [`NOTICE`](NOTICE)。允许商业
和闭源使用；在任何分发中保留版权声明和 `NOTICE`，
如果你修改源码，请说明重大更改。

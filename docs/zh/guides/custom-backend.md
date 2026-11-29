# 自定义 GPU 与 Vulkan 后端

> 由应用侧用 wgpu 或 Vulkan 呈现框架产出的像素；框架本身不依赖二者。

本 crate 提供 GDI 与 Direct2D 画板（Windows），并保持脏矩形契约。GPU 或
Vulkan 后端属于**应用**的职责：启用 `custom-backend` 特性，实现
`CustomBackend`，再用 `WindowBuilder::custom_backend` 安装。主仓库只增加
`raw-window-handle`；wgpu、ash 与 Vulkan loader 都留在你自己的 crate 里。

完整可运行的 wgpu 实现在 `examples/custom-backend-wgpu`（源码：
`src/main.rs`）。本页说明它的契约与两种用法。

## 契约

```rust
pub struct SurfaceInfo {
    pub window: raw_window_handle::RawWindowHandle,
    pub display: raw_window_handle::RawDisplayHandle,
    pub size_dip: Size,
    pub size_px: (u32, u32),
    pub dpi: f32,
}

pub struct FrameInfo<'a> {
    pub surface: SurfaceInfo,
    pub pixels: BufferInfo<'a>,   // BGRA8，top-down，每行 `stride` 字节
    pub dirty: &'a [PxRect],      // 物理像素脏矩形
}

pub trait CustomBackend {
    fn create_canvas(&mut self, surface: &SurfaceInfo) -> Option<Box<dyn Canvas>> {
        None
    }
    fn present(&mut self, frame: &FrameInfo<'_>) -> bool;
}
```

`SurfaceInfo` 携带从窗口复制出的原始句柄，因此后端可以创建 wgpu `Surface`
或 Vulkan surface，而不用借用框架。`FrameInfo.pixels` 是可读后台缓冲；框架
已经完成 GDI 的 `GdiFlush` 或 Direct2D 的绘制。

## 两种模式

### 1. 只做呈现（推荐）

`create_canvas` 保持默认 `None`。内置画板照常绘制——文字、抗锯齿、圆角、
图片都不变——`present` 把画好的 BGRA 缓冲上传到 GPU 并呈现。

```rust
use bamboo_native_ui::{CustomBackend, FrameInfo};

struct MyPresenter;

impl CustomBackend for MyPresenter {
    fn present(&mut self, frame: &FrameInfo<'_>) -> bool {
        // frame.surface.window / frame.surface.display -> 创建你的 surface
        // frame.pixels.data（BGRA）、frame.pixels.stride、宽高
        // frame.dirty：只上传这些物理矩形
        true
    }
}
```

### 2. 自定义画板（GPU 直接绘制）

返回 `Some(Box<dyn Canvas>)` 由你绘制这一帧。框架仍提供 `SurfaceInfo`、DPI
与脏矩形；GPU 图元、文字整形与字形图集由你的画板负责。

```rust
use bamboo_native_ui::{Canvas, CustomBackend, FrameInfo, SurfaceInfo};

struct MyGpuBackend { /* device、queue、管线、字形图集 */ }

impl CustomBackend for MyGpuBackend {
    fn create_canvas(&mut self, surface: &SurfaceInfo) -> Option<Box<dyn Canvas>> {
        Some(Box::new(MyGpuCanvas::new(surface, /* ... */)))
    }

    fn present(&mut self, _frame: &FrameInfo<'_>) -> bool {
        true
    }
}
```

## 安装

```toml
[dependencies]
bamboo-native-ui = { path = "../native-ui/crates/native-ui", features = ["custom-backend"] }
```

```rust
use bamboo_native_ui::{Host, WindowBuilder, WindowHandle, RunResult};

fn main() -> RunResult<()> {
    WindowBuilder::new(app())
        .title("wgpu presenter")
        .size(960.0, 640.0)
        .custom_backend(Box::new(MyPresenter))
        .run()?;
    Ok(())
}
```

后端在窗口之前创建，首次 `present` 才拿到原生句柄，所以 surface/device
应当延迟创建。

## 回退

`present` 返回 `bool`：

- `true`：本帧已呈现，跳过内置 GDI blit。
- `false`：框架丢弃该后端，在 `BAMBOO_UI_DEBUG` 下打印日志，并在下一帧改用
  内置呈现器。当前帧仍用可读缓冲 blit（若自定义画板把内容画到了别处，这一帧
  会是旧的，随后会重绘一次）。

瞬时情况（最小化、被遮挡、`Timeout`）应返回 `true` 并跳过本帧；永久失败
（无适配器、设备丢失）返回 `false`。

## 像素、DPI 与脏矩形

- `pixels.format` 是 `PixelFormat::Bgra8`，top-down，每行 `pixels.stride`
  字节。窗口宽度不保证 256 字节对齐；wgpu 30 的 `Queue::write_texture`
  接受紧凑 stride。
- GDI 输出的 alpha 字节没有意义（通常是 `0`）；把整帧当作不透明。使用
  replace/不混合，或在 shader 里把 alpha 强制为 `1.0`，否则 alpha blending
  会把画面变黑。
- `pixels.width/height` 与 `size_px` 是物理像素；`size_dip` 与 `dpi` 用于
  映射回 DIP。
- `dirty` 与 GDI blit 使用同一组物理矩形。只上传这些区域，或在覆盖大部分
  窗口时整帧上传。
- 只做呈现的后端会让框架为后台缓冲分配可读 DIB section。GDI ClearType
  画到 DIB 上在整页文本场景更慢，所以没有自定义后端时仍默认使用快速的
  compatible-bitmap 路径。

## 安全与生命周期

`SurfaceInfo` 持有原始句柄的副本。`Instance::create_surface_unsafe` 是
unsafe，因为句柄必须在 surface 生命周期内有效：把 surface 存在后端里，并让
后端先于窗口销毁。框架会把 `CustomBackend` 作为窗口状态的一部分丢弃。

## 运行 wgpu 示例

示例是独立 crate：有自己的 `Cargo.toml`，**不属于** workspace，也是唯一依赖
wgpu 的地方。

```powershell
# 在仓库根目录
cargo run --manifest-path examples/custom-backend-wgpu/Cargo.toml
# 冒烟：短暂动画后自动退出
cargo run --manifest-path examples/custom-backend-wgpu/Cargo.toml -- --frames=5
```

设置 `BAMBOO_UI_DEBUG=1` 可看到一次性日志：

```text
wgpu custom backend: acquired 1656x1056 Bgra8UnormSrgb
```

如果 surface 或适配器创建失败，框架会打印
`custom backend present failed, falling back to the built-in presenter`，
窗口继续用 GDI 工作。

## 用 `ash` 接 Vulkan

seam 与图形 API 无关。Vulkan 后端用同一个 `SurfaceInfo` 创建 surface
（`VK_KHR_win32_surface` / `VK_KHR_xlib_surface`），把 `pixels` 上传到持久
image，再 `vkQueuePresentKHR`。本里程碑没有内置 Vulkan 呈现器；延迟的设计
记录在本地设计决策 D151 中。

## 平台状态

| 平台 | `custom-backend` |
|---|---|
| Windows | 完整：HWND + Win32 display handle；GDI/D2D 绘制，GPU 呈现。 |
| Linux/X11 | `HasWindowHandle` 返回 Xlib 窗口 id（P3 宿主）；`HasDisplayHandle` 仍为 `Unavailable`，Vulkan/Xlib 呈现器留到 P5。没有 GDI/D2D。 |

## 另见

- [特性开关](feature-flags.md) —— `custom-backend` 一行与构建命令。
- [性能](performance.md) —— 脏区域与空闲零绘制。
- [架构](../overview/architecture.md) —— Canvas、Presenter 与平台三层。
- `examples/custom-backend-wgpu/src/main.rs` —— 完整的呈现器实现。

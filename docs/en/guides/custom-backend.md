# Custom GPU and Vulkan backends

> Present the framework's pixels with wgpu or Vulkan from your application. The
> framework itself never depends on either.

The crate ships GDI and Direct2D canvases (Windows) and keeps the dirty-rectangle
contract. A GPU or Vulkan backend is an **application** concern: enable the
`custom-backend` feature, implement `CustomBackend`, and install it with
`WindowBuilder::custom_backend`. The main tree gains only
`raw-window-handle`; wgpu, ash and a Vulkan loader stay in your crate.

The complete, runnable wgpu implementation lives in
`examples/custom-backend-wgpu` (source: `src/main.rs`). This guide explains its
contract and the two ways to use it.

## The contract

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
    pub pixels: BufferInfo<'a>,   // BGRA8, top-down, `stride` bytes per row
    pub dirty: &'a [PxRect],      // physical dirty rectangles
}

pub trait CustomBackend {
    fn create_canvas(&mut self, surface: &SurfaceInfo) -> Option<Box<dyn Canvas>> {
        None
    }
    fn present(&mut self, frame: &FrameInfo<'_>) -> bool;
}
```

`SurfaceInfo` carries raw handles copied out of the window, so a backend can
create a wgpu `Surface` or a Vulkan surface without borrowing the framework.
`FrameInfo.pixels` is the readable back buffer; the framework has already
flushed GDI (`GdiFlush`) or finished Direct2D drawing.

## Two modes

### 1. Presenter only (recommended)

Leave `create_canvas` at its default `None`. The built-in canvas paints the
frame exactly as before — text, anti-aliasing, rounded corners, images — and
`present` uploads the finished BGRA buffer to your GPU and presents it.

```rust
use bamboo_native_ui::{CustomBackend, FrameInfo};

struct MyPresenter;

impl CustomBackend for MyPresenter {
    fn present(&mut self, frame: &FrameInfo<'_>) -> bool {
        // frame.surface.window / frame.surface.display -> create your surface
        // frame.pixels.data (BGRA), frame.pixels.stride, width, height
        // frame.dirty: upload only these physical rectangles
        true
    }
}
```

### 2. Custom canvas (GPU drawing)

Return `Some(Box<dyn Canvas>)` to draw the frame yourself. The framework still
provides `SurfaceInfo`, DPI and dirty rectangles; your canvas owns GPU geometry,
text shaping and glyph atlases.

```rust
use bamboo_native_ui::{Canvas, CustomBackend, FrameInfo, SurfaceInfo};

struct MyGpuBackend { /* device, queue, pipelines, atlas */ }

impl CustomBackend for MyGpuBackend {
    fn create_canvas(&mut self, surface: &SurfaceInfo) -> Option<Box<dyn Canvas>> {
        Some(Box::new(MyGpuCanvas::new(surface, /* ... */)))
    }

    fn present(&mut self, _frame: &FrameInfo<'_>) -> bool {
        true
    }
}
```

## Install it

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

The backend is created before the window and receives the native handle on the
first `present`, so it should create its surface/device lazily.

## Fallback

`present` returns `bool`:

- `true`: the frame was presented; the built-in GDI blit is skipped.
- `false`: the framework drops the backend, logs under `BAMBOO_UI_DEBUG`, and
  uses the built-in presenter from the next frame. The current frame is blitted
  from the readable buffer (a custom canvas that drew elsewhere leaves that
  frame stale, so one repaint follows).

A transient condition (minimized, occluded, `Timeout`) should return `true` and
skip the frame; a permanent failure (no adapter, lost device) returns `false`.

## Pixels, DPI and dirty rectangles

- `pixels.format` is `PixelFormat::Bgra8`, top-down, with `pixels.stride`
  bytes per row. Window widths are not 256-byte aligned; `Queue::write_texture`
  accepts the packed stride in wgpu 30.
- The alpha byte is not meaningful for GDI output (it is usually `0`); treat
  the frame as opaque. Use replace/no-blend, or force alpha to `1.0` in the
  shader, so an alpha blend does not turn the frame black.
- `pixels.width/height` and `size_px` are physical pixels; `size_dip` and
  `dpi` let you map to DIPs.
- `dirty` is the same physical rectangle set the GDI blit uses. Upload only
  those regions, or the full texture when the set covers most of the window.
- A presenter-only backend makes the framework allocate a readable DIB section
  for the back buffer. GDI ClearType into a DIB is slower on text-heavy pages,
  which is why the fast compatible-bitmap path stays the default when no
  custom backend is installed.

## Safety and lifetime

`SurfaceInfo` owns copies of the raw handles. `Instance::create_surface_unsafe`
is unsafe because the handles must stay valid for the surface's lifetime: store
the surface in the backend, and let the backend drop before the window. The
framework drops `CustomBackend` as part of the window state.

## Run the wgpu example

The example is a standalone crate: it has its own `Cargo.toml`, is **not** a
member of the workspace, and is the only place that depends on wgpu.

```powershell
# from the repository root
cargo run --manifest-path examples/custom-backend-wgpu/Cargo.toml
# smoke test: animate briefly and exit
cargo run --manifest-path examples/custom-backend-wgpu/Cargo.toml -- --frames=5
```

Set `BAMBOO_UI_DEBUG=1` to see the one-time line:

```text
wgpu custom backend: acquired 1656x1056 Bgra8UnormSrgb
```

If the backend cannot create a surface or adapter, the framework logs
`custom backend present failed, falling back to the built-in presenter` and the
window keeps working through GDI.

## Vulkan with `ash`

The seam is API-agnostic. A Vulkan backend creates its surface from the same
`SurfaceInfo` (`VK_KHR_win32_surface` / `VK_KHR_xlib_surface`), uploads
`pixels` to a persistent image, and calls `vkQueuePresentKHR`. There is no
built-in Vulkan presenter in this milestone; the deferred design is recorded in
the local design decisions (D151).

## Platform status

| Platform | `custom-backend` |
|---|---|
| Windows | full: HWND + Win32 display handle; GDI/D2D painting, GPU present. |
| Linux/X11 | `HasWindowHandle` returns the Xlib window id (P3 host); `HasDisplayHandle` is still `Unavailable`, so a Vulkan/Xlib presenter waits for P5. GDI/D2D do not exist there. |

## See also

- [Feature flags](feature-flags.md) — the `custom-backend` row and build commands.
- [Performance](performance.md) — dirty regions and idle paints.
- [Architecture](../overview/architecture.md) — the Canvas, Presenter and platform seams.
- `examples/custom-backend-wgpu/src/main.rs` — the full presenter implementation.

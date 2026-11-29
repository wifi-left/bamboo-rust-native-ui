# custom-backend-wgpu

A standalone example of the `custom-backend` seam: the framework paints every
widget with GDI/D2D, then this crate uploads the finished BGRA back buffer to a
wgpu surface and presents it.

It is **not** a member of the parent workspace. The only wgpu dependency in the
repository lives here; `bamboo-native-ui` itself never depends on wgpu or a
Vulkan loader.

## Run

From the repository root:

```powershell
cargo run --manifest-path examples/custom-backend-wgpu/Cargo.toml
# smoke test: animate briefly and exit
cargo run --manifest-path examples/custom-backend-wgpu/Cargo.toml -- --frames=5
```

Set `BAMBOO_UI_DEBUG=1` to see the one-time surface line:

```text
wgpu custom backend: acquired 1656x1056 Bgra8UnormSrgb
```

If a surface, adapter or device cannot be created, `present` returns `false`;
the window falls back to the built-in GDI presenter and keeps working.

## What it demonstrates

- Creating the wgpu instance/surface/device lazily on the first `FrameInfo`.
- Uploading `FrameInfo.pixels` (BGRA, `stride`) with `Queue::write_texture`.
- A full-screen triangle blitting the frame to the swapchain with `Queue::present`.
- Returning `false` on permanent failure so the framework can fall back.

See [`docs/en/guides/custom-backend.md`](../../docs/en/guides/custom-backend.md)
for the API contract and the two modes (presenter-only vs custom `Canvas`).

// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 wifi-left

//! A complete `CustomBackend` that presents the framework's BGRA back buffer
//! with wgpu. The framework still paints every widget with GDI/D2D; this crate
//! only uploads the finished frame and presents it through a GPU surface.
//!
//! Run from the repository root:
//!
//! ```text
//! cargo run --manifest-path examples/custom-backend-wgpu/Cargo.toml
//! ```
//!
//! If a surface/adapter/device cannot be created, `present` returns `false`
//! and the window falls back to the built-in GDI presenter.

use std::time::Duration;

use bamboo_native_ui::{
    Color, CustomBackend, FrameInfo, Host, PaintCtx, Rect, RunResult, Size, SurfaceInfo, TextAlign,
    WindowBuilder, WindowHandle,
};

fn main() -> RunResult<()> {
    let limit = std::env::args()
        .find_map(|arg| arg.strip_prefix("--frames=").and_then(|value| value.parse().ok()));
    WindowBuilder::new(App { limit, frames: 0 })
        .title("Bamboo Native UI — wgpu CustomBackend")
        .size(960.0, 640.0)
        .custom_backend(Box::new(WgpuBackend::default()))
        .run()?;
    Ok(())
}

struct App {
    /// `--frames=N` closes the window after N animation ticks (smoke test).
    limit: Option<u32>,
    frames: u32,
}

impl Host for App {
    fn paint(&mut self, ctx: &mut PaintCtx<'_>) {
        let background = Color::new(24, 28, 34);
        for rect in ctx.dirty {
            ctx.canvas.fill_rect(*rect, background);
        }
        let card = Rect::new(48.0, 48.0, 560.0, 184.0);
        ctx.canvas
            .fill_round_rect(card, 18.0, Color::new(40, 120, 220));
        ctx.painter.text(
            ctx.canvas,
            Rect::new(72.0, 80.0, 540.0, 152.0),
            "Painted by GDI, presented by wgpu",
            ctx.painter.title(),
            TextAlign::Left,
            Color::new(255, 255, 255),
        );
    }

    fn resize(&mut self, _size: Size, _dpi: f32, window: &mut WindowHandle<'_>) {
        window.invalidate_all();
    }

    fn started(&mut self, window: &mut WindowHandle<'_>) {
        if self.limit.is_some() {
            window.set_animation_timer(Some(Duration::from_millis(16)));
        }
    }

    fn timer(&mut self, window: &mut WindowHandle<'_>) {
        self.frames += 1;
        window.invalidate_all();
        if let Some(limit) = self.limit {
            if self.frames >= limit {
                window.request_close();
            }
        }
    }
}

/// Lazily creates the GPU state on the first frame, when the native window
/// handle is available.
#[derive(Default)]
struct WgpuBackend {
    state: Option<State>,
}

struct State {
    /// The instance must outlive the surface; the field name keeps the
    /// ownership explicit even though no method reads it.
    _instance: wgpu::Instance,
    surface: wgpu::Surface<'static>,
    adapter: wgpu::Adapter,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    pipeline: wgpu::RenderPipeline,
    bind_group_layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    reported: bool,
}

impl CustomBackend for WgpuBackend {
    fn present(&mut self, frame: &FrameInfo<'_>) -> bool {
        if self.state.is_none() {
            self.state = State::new(&frame.surface);
        }
        let Some(state) = self.state.as_mut() else {
            return false;
        };
        state.render(frame)
    }
}

impl State {
    fn new(info: &SurfaceInfo) -> Option<Self> {
        let width = info.size_px.0.max(1);
        let height = info.size_px.1.max(1);
        let instance =
            wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let target = wgpu::SurfaceTargetUnsafe::RawHandle {
            raw_display_handle: Some(info.display),
            raw_window_handle: info.window,
        };
        // SAFETY: the window owns the handles and outlives this backend; the
        // backend is dropped before the HWND is destroyed.
        let surface = unsafe { instance.create_surface_unsafe(target) }.ok()?;
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::LowPower,
            force_fallback_adapter: false,
            compatible_surface: Some(&surface),
            ..Default::default()
        }))
        .ok()?;
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("bamboo-native-ui custom backend"),
            ..Default::default()
        }))
        .ok()?;
        let mut config = surface.get_default_config(&adapter, width, height)?;
        config.present_mode = wgpu::PresentMode::Fifo;
        surface.configure(&device, &config);

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("ui blit shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shader.wgsl").into()),
        });
        let bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("ui blit bind group layout"),
                entries: &[
                    wgpu::BindGroupLayoutEntry {
                        binding: 0,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Texture {
                            sample_type: wgpu::TextureSampleType::Float { filterable: true },
                            view_dimension: wgpu::TextureViewDimension::D2,
                            multisampled: false,
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 1,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                        count: None,
                    },
                ],
            });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("ui blit pipeline layout"),
            bind_group_layouts: &[Some(&bind_group_layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("ui blit pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: config.format,
                    // GDI leaves the DIB alpha byte at 0; the frame is opaque.
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("ui blit sampler"),
            mag_filter: wgpu::FilterMode::Nearest,
            min_filter: wgpu::FilterMode::Nearest,
            ..Default::default()
        });
        Some(Self {
            _instance: instance,
            surface,
            adapter,
            device,
            queue,
            config,
            pipeline,
            bind_group_layout,
            sampler,
            reported: false,
        })
    }

    fn reconfigure(&mut self, width: u32, height: u32) -> bool {
        let Some(mut config) = self.surface.get_default_config(&self.adapter, width, height) else {
            return false;
        };
        config.present_mode = wgpu::PresentMode::Fifo;
        self.surface.configure(&self.device, &config);
        self.config = config;
        true
    }

    fn render(&mut self, frame: &FrameInfo<'_>) -> bool {
        let (width, height) = frame.surface.size_px;
        if width == 0 || height == 0 {
            return true;
        }
        if (width, height) != (self.config.width, self.config.height) && !self.reconfigure(width, height)
        {
            return false;
        }
        let output = match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(texture)
            | wgpu::CurrentSurfaceTexture::Suboptimal(texture) => texture,
            wgpu::CurrentSurfaceTexture::Timeout | wgpu::CurrentSurfaceTexture::Occluded => {
                return true;
            }
            wgpu::CurrentSurfaceTexture::Outdated => {
                self.reconfigure(width, height);
                return true;
            }
            wgpu::CurrentSurfaceTexture::Lost | wgpu::CurrentSurfaceTexture::Validation => {
                return false;
            }
        };
        if !self.reported && std::env::var_os("BAMBOO_UI_DEBUG").is_some() {
            eprintln!(
                "wgpu custom backend: acquired {width}x{height} {:?}",
                self.config.format
            );
            self.reported = true;
        }

        // The framework hands us BGRA pixels; the surface on Win32 is a BGRA
        // format from `get_default_config`. Other formats need a conversion.
        if !matches!(
            self.config.format,
            wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Bgra8UnormSrgb
        ) {
            return false;
        }
        let texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("ui frame"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: self.config.format,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        self.queue.write_texture(
            texture.as_image_copy(),
            frame.pixels.data,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(frame.pixels.stride as u32),
                rows_per_image: Some(height),
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );
        let frame_view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ui blit bind group"),
            layout: &self.bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&frame_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
            ],
        });
        let target = output
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("ui blit encoder"),
            });
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("ui blit pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &target,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &bind_group, &[]);
            pass.draw(0..3, 0..1);
        }
        self.queue.submit(Some(encoder.finish()));
        // `target` borrows `output.texture`; drop it before moving `output`.
        drop(target);
        self.queue.present(output);
        true
    }
}

// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 wifi-left

//! Bamboo Native UI showcase — M0 skeleton.
//!
//! The window is intentionally small: a themed shell, three interactive
//! widgets, and a status line that reports how many dirty rectangles the last
//! frame painted. Hovering a widget invalidates exactly two rectangles (the
//! one left and the one entered), which is the core performance invariant of
//! the framework.
//!
//! Run:
//!   cargo run -p bamboo-native-ui-showcase
//!   cargo run -p bamboo-native-ui-showcase -- --self-test
//!   cargo run -p bamboo-native-ui-showcase -- --light

use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use bamboo_native_ui::{
    Canvas, Cursor, Event, Host, KeyCode, PaintCtx, Palette, Painter, Rect, Size, TextAlign,
    ThemeSettings, WindowBuilder, WindowHandle,
};

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let bench = bench_seconds(&args);
    let self_test = bench.is_none() && args.iter().any(|arg| arg == "--self-test");
    let light = args.iter().any(|arg| arg == "--light");

    let painted = Arc::new(AtomicU64::new(0));
    let paint_micros = Arc::new(AtomicU64::new(0));
    let ticks = Arc::new(AtomicU64::new(0));
    let invalids = Arc::new(AtomicU64::new(0));
    let host = Showcase::new(
        light,
        self_test,
        bench,
        painted.clone(),
        paint_micros.clone(),
        ticks.clone(),
        invalids.clone(),
    );
    let theme = host.theme.clone();
    let dark = host.dark;

    let result = WindowBuilder::new(host)
        .title("Bamboo Native UI — Showcase")
        .size(980.0, 660.0)
        .min_size(640.0, 420.0)
        .theme(theme, dark)
        .run();

    match result {
        Err(error) => {
            eprintln!("showcase: {error}");
            ExitCode::FAILURE
        }
        Ok(code) if bench.is_none() && !self_test => ExitCode::from(code.clamp(0, 255) as u8),
        Ok(0) if painted.load(Ordering::Relaxed) > 0 => {
            let frames = painted.load(Ordering::Relaxed);
            let avg = paint_micros.load(Ordering::Relaxed) / frames.max(1);
            let private = bamboo_native_ui::diagnostics::private_bytes()
                .map(|bytes| format!("{:.1}MB", bytes as f64 / (1024.0 * 1024.0)))
                .unwrap_or_else(|| "n/a".to_string());
            if let Some(seconds) = bench {
                println!(
                    "bench {seconds}s: frames={frames} ticks={} invalids={} avg_paint={avg}us private={private}",
                    ticks.load(Ordering::Relaxed),
                    invalids.load(Ordering::Relaxed)
                );
            } else {
                println!("self-test: painted={frames} avg_paint={avg}us private={private}");
            }
            ExitCode::SUCCESS
        }
        Ok(code) => {
            eprintln!("self-test failed: exit={code} painted=0");
            ExitCode::FAILURE
        }
    }
}

fn bench_seconds(args: &[String]) -> Option<f32> {
    if let Some(index) = args.iter().position(|arg| arg == "--bench") {
        return args
            .get(index + 1)
            .and_then(|value| value.parse().ok())
            .or(Some(3.0));
    }
    args.iter()
        .find_map(|arg| arg.strip_prefix("--bench=").and_then(|value| value.parse().ok()))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Part {
    Primary,
    Toggle,
    ThemeSwitch,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ButtonState {
    Normal,
    Hover,
    Pressed,
    Active,
}

#[derive(Clone, Copy)]
struct Scene {
    sidebar: Rect,
    span: Rect,
    brand: Rect,
    nav: Rect,
    footer: Rect,
    header: Rect,
    subtitle: Rect,
    primary: Rect,
    toggle: Rect,
    theme_switch: Rect,
    counter: Rect,
    status: Rect,
}

impl Scene {
    fn new(size: Size) -> Self {
        let sidebar_width = 220.0_f32.min(size.width * 0.4);
        let left = sidebar_width + 32.0;
        let width = (size.width - left - 32.0).max(0.0);
        Self {
            sidebar: Rect::from_xywh(0.0, 0.0, sidebar_width, size.height),
            span: Rect::from_xywh(sidebar_width, 0.0, 1.0, size.height),
            brand: Rect::from_xywh(18.0, 22.0, sidebar_width - 36.0, 28.0),
            nav: Rect::from_xywh(18.0, 68.0, sidebar_width - 36.0, 132.0),
            footer: Rect::from_xywh(18.0, size.height - 34.0, sidebar_width - 36.0, 18.0),
            header: Rect::from_xywh(left, 34.0, width, 40.0),
            subtitle: Rect::from_xywh(left, 78.0, width, 22.0),
            primary: Rect::from_xywh(left, 132.0, 168.0, 40.0),
            toggle: Rect::from_xywh(left + 180.0, 132.0, 168.0, 40.0),
            theme_switch: Rect::from_xywh(left + 360.0, 132.0, 168.0, 40.0),
            counter: Rect::from_xywh(left, 192.0, width, 22.0),
            status: Rect::from_xywh(left, 220.0, width, 22.0),
        }
    }
}

struct Showcase {
    theme: ThemeSettings,
    dark: bool,
    self_test: bool,
    bench: Option<f32>,
    start: Instant,
    scene: Scene,
    hover: Option<Part>,
    pressed: Option<Part>,
    counter: u64,
    toggle_on: bool,
    painted: Arc<AtomicU64>,
    paint_micros: Arc<AtomicU64>,
    ticks: Arc<AtomicU64>,
    invalids: Arc<AtomicU64>,
    last_dirty: usize,
    last_micros: u64,
    counter_text: String,
    status_text: String,
    pulse: Rect,
}

impl Showcase {
    fn new(
        light: bool,
        self_test: bool,
        bench: Option<f32>,
        painted: Arc<AtomicU64>,
        paint_micros: Arc<AtomicU64>,
        ticks: Arc<AtomicU64>,
        invalids: Arc<AtomicU64>,
    ) -> Self {
        let scene = Scene::new(Size::new(980.0, 660.0));
        Self {
            theme: ThemeSettings::default(),
            dark: !light,
            self_test,
            bench,
            start: Instant::now(),
            scene,
            hover: None,
            pressed: None,
            counter: 0,
            toggle_on: true,
            painted,
            paint_micros,
            ticks,
            invalids,
            last_dirty: 0,
            last_micros: 0,
            counter_text: "点击次数：0".to_string(),
            status_text: String::new(),
            pulse: Rect::from_xywh(scene.primary.left, 300.0, 40.0, 40.0),
        }
    }

    fn hit(&self, pos: bamboo_native_ui::Point) -> Option<Part> {
        if self.scene.primary.contains_point(pos) {
            Some(Part::Primary)
        } else if self.scene.toggle.contains_point(pos) {
            Some(Part::Toggle)
        } else if self.scene.theme_switch.contains_point(pos) {
            Some(Part::ThemeSwitch)
        } else {
            None
        }
    }

    fn rect(&self, part: Part) -> Rect {
        match part {
            Part::Primary => self.scene.primary,
            Part::Toggle => self.scene.toggle,
            Part::ThemeSwitch => self.scene.theme_switch,
        }
    }

    fn state(&self, part: Part) -> ButtonState {
        if self.pressed == Some(part) {
            ButtonState::Pressed
        } else if self.hover == Some(part) {
            ButtonState::Hover
        } else {
            match part {
                Part::Toggle if self.toggle_on => ButtonState::Active,
                _ => ButtonState::Normal,
            }
        }
    }

    fn activate(&mut self, part: Part, window: &mut WindowHandle<'_>) {
        match part {
            Part::Primary => {
                self.counter += 1;
                self.counter_text = format!("点击次数：{}", self.counter);
                window.invalidate(self.scene.counter);
            }
            Part::Toggle => {
                self.toggle_on = !self.toggle_on;
                window.invalidate(self.scene.toggle);
            }
            Part::ThemeSwitch => {
                self.dark = !self.dark;
                window.set_theme(self.theme.clone(), self.dark);
            }
        }
    }
}

impl Host for Showcase {
    fn started(&mut self, window: &mut WindowHandle<'_>) {
        // The launcher (a console) may still cover the new window.
        window.raise();
        if self.self_test {
            window.set_animation_timer(Some(Duration::from_millis(50)));
        } else if self.bench.is_some() {
            window.set_animation_timer(Some(Duration::from_millis(16)));
        }
        if self.bench.is_some() && std::env::var_os("BAMBOO_UI_DEBUG").is_some() {
            eprintln!(
                "started: exposed={} pieces={}",
                window.exposed(),
                window.visible_pieces()
            );
        }
    }

    fn resize(&mut self, size: Size, _dpi: f32, window: &mut WindowHandle<'_>) {
        self.scene = Scene::new(size);
        window.invalidate_all();
    }

    fn timer(&mut self, window: &mut WindowHandle<'_>) {
        self.ticks.fetch_add(1, Ordering::Relaxed);
        self.invalids.store(window.invalidations(), Ordering::Relaxed);
        if self.self_test && self.start.elapsed() >= Duration::from_millis(900) {
            window.quit(0);
            return;
        }
        let Some(seconds) = self.bench else {
            return;
        };
        if self.start.elapsed().as_secs_f32() >= seconds {
            window.quit(0);
            return;
        }
        // Animate a 40x40 pulse: only its old and new rectangles are
        // invalidated, which is the two-rectangle invariant in action.
        const PULSE: f32 = 40.0;
        let old = self.pulse;
        let floor = self.scene.primary.left;
        let ceiling = (self.scene.status.right - PULSE).max(floor);
        self.pulse.left += 6.0;
        if self.pulse.left > ceiling {
            self.pulse.left = floor;
        }
        self.pulse.right = self.pulse.left + PULSE;
        self.pulse.bottom = self.pulse.top + PULSE;
        window.invalidate_force(old);
        window.invalidate_force(self.pulse);
        window.flush();
        if std::env::var_os("BAMBOO_UI_DEBUG").is_some() {
            let tick = self.ticks.load(Ordering::Relaxed);
            if tick % 20 == 0 {
                eprintln!(
                    "tick={tick} elapsed={:?} invalids={} pulse={:?}",
                    self.start.elapsed(),
                    window.invalidations(),
                    self.pulse
                );
            }
        }
    }

    fn paint(&mut self, ctx: &mut PaintCtx<'_>) {
        let started = Instant::now();
        let dirty = ctx.dirty;
        let full = Rect::from_size(ctx.size);
        let hits = |rect: Rect| dirty.iter().any(|dirty| dirty.intersects(rect));
        let painter = ctx.painter;
        let canvas: &mut dyn Canvas = &mut *ctx.canvas;
        let pal = *painter.palette();
        let scene = self.scene;
        let dirty_count = dirty.len();

        if hits(full) {
            canvas.fill_rect(full, pal.background);
        }
        if hits(scene.sidebar) {
            canvas.fill_rect(scene.sidebar, pal.sidebar);
            painter.fill(&mut *canvas, scene.span, pal.divider);
            painter.text(
                &mut *canvas,
                scene.brand,
                "Bamboo Native UI",
                painter.brand(),
                TextAlign::Left,
                pal.accent_text,
            );
            painter.text(
                &mut *canvas,
                scene.nav,
                "M0 · 骨架\n绘制：GDI 双缓冲\n事件：已归一\n无障碍：M3",
                painter.small(),
                TextAlign::Left,
                pal.muted,
            );
            painter.text(
                &mut *canvas,
                scene.footer,
                "v0.1.0 · framework",
                painter.small(),
                TextAlign::Left,
                pal.text_disabled,
            );
        }
        if hits(scene.header) {
            painter.text(
                &mut *canvas,
                scene.header,
                "Declarative native UI",
                painter.title(),
                TextAlign::Left,
                pal.text,
            );
        }
        if hits(scene.subtitle) {
            painter.text(
                &mut *canvas,
                scene.subtitle,
                "GDI · dirty rectangles · backend-abstracted · idle = 0 paints",
                painter.small(),
                TextAlign::Left,
                pal.muted,
            );
        }

        if hits(scene.primary) {
            paint_button(
                painter,
                &mut *canvas,
                &pal,
                scene.primary,
                "主按钮",
                self.state(Part::Primary),
            );
        }
        if hits(scene.toggle) {
            let label = if self.toggle_on { "开关：开" } else { "开关：关" };
            paint_button(
                painter,
                &mut *canvas,
                &pal,
                scene.toggle,
                label,
                self.state(Part::Toggle),
            );
        }
        if hits(scene.theme_switch) {
            let label = if self.dark { "切换：亮色" } else { "切换：暗色" };
            paint_button(
                painter,
                &mut *canvas,
                &pal,
                scene.theme_switch,
                label,
                self.state(Part::ThemeSwitch),
            );
        }
        if hits(scene.counter) {
            painter.text(
                &mut *canvas,
                scene.counter,
                &self.counter_text,
                painter.body(),
                TextAlign::Left,
                pal.text,
            );
        }
        if self.bench.is_some() && hits(self.pulse) {
            canvas.ellipse(self.pulse, pal.accent);
        }

        let micros = started.elapsed().as_micros() as u64;
        self.paint_micros.fetch_add(micros, Ordering::Relaxed);
        if dirty_count != self.last_dirty || micros != self.last_micros {
            self.last_dirty = dirty_count;
            self.last_micros = micros;
            self.status_text = format!("dirty rects: {dirty_count} · last paint: {micros} µs");
        }
        if hits(scene.status) {
            painter.text(
                &mut *canvas,
                scene.status,
                &self.status_text,
                painter.small(),
                TextAlign::Left,
                pal.muted,
            );
        }
        self.painted.fetch_add(1, Ordering::Relaxed);
    }

    fn event(&mut self, event: &Event, window: &mut WindowHandle<'_>) -> bool {
        match *event {
            Event::PointerMove { pos, .. } => {
                let hit = self.hit(pos);
                if hit != self.hover {
                    let old = self.hover;
                    self.hover = hit;
                    if let Some(part) = old {
                        window.invalidate(self.rect(part));
                    }
                    if let Some(part) = hit {
                        window.invalidate(self.rect(part));
                    }
                }
                window.set_cursor(if hit.is_some() {
                    Cursor::Hand
                } else {
                    Cursor::Arrow
                });
                true
            }
            Event::PointerLeave => {
                window.set_cursor(Cursor::Arrow);
                if let Some(part) = self.hover.take() {
                    window.invalidate(self.rect(part));
                    true
                } else {
                    false
                }
            }
            Event::PointerDown { pos, .. } => {
                let hit = self.hit(pos);
                if hit != self.pressed {
                    let old = self.pressed;
                    self.pressed = hit;
                    if let Some(part) = old {
                        window.invalidate(self.rect(part));
                    }
                    if let Some(part) = hit {
                        window.invalidate(self.rect(part));
                    }
                }
                hit.is_some()
            }
            Event::PointerUp { pos, .. } => {
                let pressed = self.pressed.take();
                if let Some(part) = pressed {
                    window.invalidate(self.rect(part));
                    if self.hit(pos) == Some(part) {
                        self.activate(part, window);
                    }
                    true
                } else {
                    false
                }
            }
            Event::Key(key) if key.code == KeyCode::Escape => {
                window.quit(0);
                true
            }
            _ => false,
        }
    }

    fn close(&mut self) -> bool {
        true
    }
}

fn paint_button(
    painter: &Painter,
    canvas: &mut dyn Canvas,
    pal: &Palette,
    rect: Rect,
    label: &str,
    state: ButtonState,
) {
    let (background, text) = match state {
        ButtonState::Normal => (pal.button_bg, pal.muted),
        ButtonState::Hover => (pal.button_hover, pal.text),
        ButtonState::Pressed => (pal.button_pressed, pal.accent_text),
        ButtonState::Active => (pal.button_active, pal.accent_text),
    };
    canvas.fill_rect(rect, background);
    painter.text(canvas, rect, label, painter.small(), TextAlign::Center, text);
}

// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 wifi-left

//! Bamboo Native UI showcase — M2 widget library.
//!
//! Demonstrates the declarative `Ui<M>` container: every standard control is
//! added once, positioned on resize, and talks to the application through
//! messages. Hovering repaints two rectangles; scrolling the list only paints
//! visible rows; the focus ring is Tab/arrow driven.
//!
//! Run:
//!   cargo run -p bamboo-native-ui-showcase
//!   cargo run -p bamboo-native-ui-showcase -- --self-test
//!   cargo run -p bamboo-native-ui-showcase -- --bench 3
//!   cargo run -p bamboo-native-ui-showcase -- --light

use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use bamboo_native_ui::layout::HStack;
use bamboo_native_ui::widgets::{
    Button, ColorSwatch, ListView, Pager, ProgressBar, SectionTitle, Segmented, Slider, StatCard,
    Tabs, Toast, Toggle,
};
use bamboo_native_ui::{
    Canvas, Color, Cursor, Event, Host, PaintCtx, Rect, Row, Size, TextAlign, ThemeSettings, Ui,
    WidgetId, WindowBuilder, WindowHandle,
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
        .size(1080.0, 720.0)
        .min_size(820.0, 560.0)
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

#[derive(Clone, Copy, Debug)]
enum Msg {
    Primary,
    Secondary,
    Toggle(bool),
    Segment(usize),
    Tab(usize),
    Volume(f32),
    PlayRow(usize),
    Page(i32),
    Theme,
}

struct Scene {
    sidebar: Rect,
    divider: Rect,
    brand: Rect,
    footer: Rect,
    toast: Rect,
    list: Rect,
}

struct Showcase {
    theme: ThemeSettings,
    dark: bool,
    self_test: bool,
    bench: Option<f32>,
    start: Instant,
    ui: Ui<Msg>,
    scene: Scene,
    counter: u64,
    toggle_on: bool,
    volume: f32,
    playing_row: Option<usize>,
    page: usize,
    pages: usize,
    rows: Vec<Row>,
    toast_until: Option<Instant>,
    status: String,
    last_status: (u64, u64, usize),
    pulse: Rect,
    painted: Arc<AtomicU64>,
    paint_micros: Arc<AtomicU64>,
    ticks: Arc<AtomicU64>,
    invalids: Arc<AtomicU64>,
}

const ROWS: usize = 600;

impl Showcase {
    #[allow(clippy::too_many_arguments)]
    fn new(
        light: bool,
        self_test: bool,
        bench: Option<f32>,
        painted: Arc<AtomicU64>,
        paint_micros: Arc<AtomicU64>,
        ticks: Arc<AtomicU64>,
        invalids: Arc<AtomicU64>,
    ) -> Self {
        let rows = make_rows(None);
        let mut ui: Ui<Msg> = Ui::new();
        ui.add(Button::new("primary", "主按钮", Msg::Primary).primary());
        ui.add(Button::new("secondary", "次按钮", Msg::Secondary));
        ui.add(Button::new("icon", "", Msg::Primary).glyph('\u{E768}'));
        ui.add(Toggle::new("toggle", "开关", true, Msg::Toggle));
        ui.add(Segmented::new(
            "segmented",
            &["全部", "最近", "收藏"],
            0,
            Msg::Segment,
        ));
        ui.add(Tabs::new("tabs", &["概览", "详情", "设置"], 0, Msg::Tab));
        ui.add(Slider::new("volume", 0.6, 0.0..=1.0, Msg::Volume));
        ui.add(ProgressBar::new("progress", 0.6).label("进度"));
        ui.add(SectionTitle::new("list_title", "播放队列 · 600 行虚拟列表"));
        ui.add(ListView::new("list").row_height(44.0).on_activate(Msg::PlayRow));
        ui.add(Pager::new("pager", 0, 5, Msg::Page));
        ui.add(SectionTitle::new("side_title", "组件状态"));
        ui.add(ColorSwatch::new(
            "swatch",
            Color::rgb([127, 211, 168]),
            "竹绿",
        ));
        ui.add(StatCard::new("stat1", "600", "示例行"));
        ui.add(StatCard::new("stat2", "0", "点击次数"));
        ui.add(Button::new("theme", "切换主题", Msg::Theme));
        ui.add(Toast::new("toast"));
        ui.set_rows(WidgetId::new("list"), rows.clone());

        let scene = layout(&mut ui, Size::new(1080.0, 720.0));
        let pulse = Rect::from_xywh(scene.list.left, scene.list.top, 40.0, 40.0);

        Self {
            theme: ThemeSettings::default(),
            dark: !light,
            self_test,
            bench,
            start: Instant::now(),
            ui,
            scene,
            counter: 0,
            toggle_on: true,
            volume: 0.6,
            playing_row: None,
            page: 0,
            pages: 5,
            rows,
            toast_until: None,
            status: String::new(),
            last_status: (0, 0, 0),
            pulse,
            painted,
            paint_micros,
            ticks,
            invalids,
        }
    }

    fn drain(&mut self, window: &mut WindowHandle<'_>) {
        for message in self.ui.drain_messages() {
            self.apply(message, window);
        }
    }

    fn apply(&mut self, message: Msg, window: &mut WindowHandle<'_>) {
        match message {
            Msg::Primary => {
                self.counter += 1;
                self.ui
                    .set_label(WidgetId::new("primary"), format!("主按钮 {}", self.counter));
                self.ui
                    .set_label(WidgetId::new("stat2"), self.counter.to_string());
                self.show_toast(format!("主按钮被点击 {} 次", self.counter), window);
            }
            Msg::Secondary => self.show_toast("次按钮被点击".to_string(), window),
            Msg::Toggle(on) => {
                self.toggle_on = on;
                self.ui.set_toggle(WidgetId::new("toggle"), on);
                self.show_toast(
                    if on { "开关已打开" } else { "开关已关闭" }.to_string(),
                    window,
                );
            }
            Msg::Segment(index) => {
                self.ui.set_selected(WidgetId::new("segmented"), index);
            }
            Msg::Tab(index) => {
                let labels = ["概览", "详情", "设置"];
                self.ui.set_selected(WidgetId::new("tabs"), index);
                self.show_toast(
                    format!("切换到“{}”", labels.get(index).copied().unwrap_or("?")),
                    window,
                );
            }
            Msg::Volume(value) => {
                self.volume = value;
                self.ui.set_value(WidgetId::new("volume"), value);
                self.ui.set_progress(WidgetId::new("progress"), value);
            }
            Msg::PlayRow(index) => {
                if index >= self.rows.len() {
                    return;
                }
                if let Some(old) = self.playing_row {
                    self.rows[old].current = false;
                }
                self.rows[index].current = true;
                self.playing_row = Some(index);
                self.ui.set_rows(WidgetId::new("list"), self.rows.clone());
                self.ui.set_selected(WidgetId::new("list"), index);
                self.show_toast(format!("播放第 {} 首", index + 1), window);
            }
            Msg::Page(delta) => {
                let next = (self.page as i32 + delta).clamp(0, self.pages as i32 - 1) as usize;
                if next != self.page {
                    self.page = next;
                    self.ui.set_selected(WidgetId::new("pager"), next);
                }
            }
            Msg::Theme => {
                self.dark = !self.dark;
                window.set_theme(self.theme.clone(), self.dark);
            }
        }
    }

    fn show_toast(&mut self, text: String, window: &mut WindowHandle<'_>) {
        self.ui.set_message(WidgetId::new("toast"), text, false);
        self.toast_until = Some(Instant::now() + Duration::from_millis(2200));
        window.invalidate(self.scene.toast);
        window.set_animation_timer(Some(Duration::from_millis(120)));
    }
}

impl Host for Showcase {
    fn started(&mut self, window: &mut WindowHandle<'_>) {
        window.raise();
        self.ui.set_focus(WidgetId::new("primary"), window);
        // The launcher window may still cover us; force one full frame so the
        // self-test and benchmark actually exercise widget painting.
        if self.self_test || self.bench.is_some() {
            window.invalidate_all_force();
        }
        if self.self_test {
            window.set_animation_timer(Some(Duration::from_millis(50)));
        } else if self.bench.is_some() {
            window.set_animation_timer(Some(Duration::from_millis(16)));
        }
    }

    fn resize(&mut self, size: Size, _dpi: f32, window: &mut WindowHandle<'_>) {
        let scene = layout(&mut self.ui, size);
        self.pulse = Rect::from_xywh(scene.list.left, scene.list.top, 40.0, 40.0);
        self.scene = scene;
        window.invalidate_all();
    }

    fn timer(&mut self, window: &mut WindowHandle<'_>) {
        self.ticks.fetch_add(1, Ordering::Relaxed);
        self.invalids.store(window.invalidations(), Ordering::Relaxed);
        if self.self_test && self.start.elapsed() >= Duration::from_millis(900) {
            window.quit(0);
            return;
        }
        if let Some(seconds) = self.bench {
            if self.start.elapsed().as_secs_f32() >= seconds {
                window.quit(0);
                return;
            }
            const PULSE: f32 = 40.0;
            let old = self.pulse;
            let floor = self.scene.list.left;
            let ceiling = (self.scene.list.right - PULSE).max(floor);
            self.pulse.left += 6.0;
            if self.pulse.left > ceiling {
                self.pulse.left = floor;
            }
            self.pulse.right = self.pulse.left + PULSE;
            self.pulse.bottom = self.pulse.top + PULSE;
            window.invalidate_force(old);
            window.invalidate_force(self.pulse);
            window.flush();
            return;
        }
        if let Some(until) = self.toast_until
            && Instant::now() >= until
        {
            self.toast_until = None;
            self.ui.set_visible(WidgetId::new("toast"), false);
            window.invalidate(self.scene.toast);
            window.set_animation_timer(None);
        }
    }

    fn paint(&mut self, ctx: &mut PaintCtx<'_>) {
        let started = Instant::now();
        let dirty = ctx.dirty.len();
        {
            let full = Rect::from_size(ctx.size);
            let hits = |rect: Rect| ctx.dirty.iter().any(|dirty| dirty.intersects(rect));
            let painter = ctx.painter;
            let canvas: &mut dyn Canvas = &mut *ctx.canvas;
            let pal = *painter.palette();
            let scene = &self.scene;
            if hits(full) {
                canvas.fill_rect(full, pal.background);
            }
            if hits(scene.sidebar) {
                canvas.fill_rect(scene.sidebar, pal.sidebar);
                painter.fill(&mut *canvas, scene.divider, pal.divider);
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
                    scene.footer,
                    &self.status,
                    painter.small(),
                    TextAlign::Left,
                    pal.muted,
                );
            }
        }

        self.ui.paint(ctx);

        if self.bench.is_some() {
            let pal = *ctx.painter.palette();
            ctx.canvas.ellipse(self.pulse, pal.accent);
        }

        let micros = started.elapsed().as_micros() as u64;
        self.paint_micros.fetch_add(micros, Ordering::Relaxed);
        if dirty as u64 != self.last_status.0
            || micros != self.last_status.1
            || self.ui.len() != self.last_status.2
        {
            self.last_status = (dirty as u64, micros, self.ui.len());
            self.status = format!(
                "控件 {} · 脏区 {} · 绘制 {}µs",
                self.ui.len(),
                dirty,
                micros
            );
        }
        self.painted.fetch_add(1, Ordering::Relaxed);
    }

    fn event(&mut self, event: &Event, window: &mut WindowHandle<'_>) -> bool {
        match *event {
            Event::PointerMove { pos, .. } => {
                self.ui.pointer_move(pos, window);
                window.set_cursor(if self.ui.hover_id().is_some() {
                    Cursor::Hand
                } else {
                    Cursor::Arrow
                });
                self.drain(window);
                true
            }
            Event::PointerLeave => {
                self.ui.pointer_leave(window);
                window.set_cursor(Cursor::Arrow);
                true
            }
            Event::PointerDown { pos, .. } => {
                self.ui.pointer_down(pos, window);
                self.drain(window);
                true
            }
            Event::PointerUp { pos, .. } => {
                self.ui.pointer_up(pos, window);
                self.drain(window);
                true
            }
            Event::Wheel { pos, delta_y, .. } => {
                let handled = self.ui.wheel(pos, delta_y, window);
                self.drain(window);
                handled
            }
            Event::Key(key) => {
                if self.ui.key(key, window) {
                    self.drain(window);
                    true
                } else {
                    false
                }
            }
            _ => false,
        }
    }

    fn close(&mut self) -> bool {
        true
    }
}

fn make_rows(playing: Option<usize>) -> Vec<Row> {
    (0..ROWS)
        .map(|index| {
            Row::new(format!("曲目 {:03}", index + 1))
                .subtitle(format!("艺人 {} · 专辑 {}", index % 17, index % 9))
                .trailing(format!("{}:{:02}", 3 + index % 2, (index * 7) % 60))
                .current(playing == Some(index))
        })
        .collect()
}

fn layout(ui: &mut Ui<Msg>, size: Size) -> Scene {
    let sidebar = Rect::from_xywh(0.0, 0.0, 220.0, size.height);
    let left = 252.0;
    let right = (size.width - 32.0).max(left + 200.0);
    let top = 20.0;

    let buttons_row = Rect::from_xywh(left, top + 36.0, right - left, 36.0);
    let mut row = HStack::new(buttons_row, 8.0);
    let primary = row.next(140.0);
    let secondary = row.next(140.0);
    let icon = row.next(44.0);
    let toggle = row.next(190.0);

    let segmented_row = Rect::from_xywh(left, top + 84.0, right - left, 32.0);
    let mut row = HStack::new(segmented_row, 12.0);
    let segmented = row.next(300.0);
    let tabs = row.remaining();

    let slider = Rect::from_xywh(left, top + 128.0, right - left, 32.0);
    let progress = Rect::from_xywh(left, top + 168.0, right - left, 24.0);
    let list_title = Rect::from_xywh(left, top + 200.0, right - left, 22.0);
    let pager = Rect::from_xywh(left, size.height - 52.0, right - left, 32.0);
    let list = Rect::from_xywh(
        left,
        top + 228.0,
        right - left,
        (pager.top - 12.0 - (top + 228.0)).max(60.0),
    );

    let side_title = Rect::from_xywh(18.0, 24.0, 184.0, 22.0);
    let swatch = Rect::from_xywh(18.0, 54.0, 184.0, 32.0);
    let stat1 = Rect::from_xywh(18.0, 98.0, 184.0, 72.0);
    let stat2 = Rect::from_xywh(18.0, 180.0, 184.0, 72.0);
    let theme = Rect::from_xywh(18.0, size.height - 56.0, 184.0, 36.0);
    let footer = Rect::from_xywh(18.0, size.height - 96.0, 184.0, 32.0);
    let toast = Rect::from_xywh(
        (size.width - 380.0).max(16.0),
        size.height - 64.0,
        340.0,
        44.0,
    );

    ui.set_rect(WidgetId::new("primary"), primary);
    ui.set_rect(WidgetId::new("secondary"), secondary);
    ui.set_rect(WidgetId::new("icon"), icon);
    ui.set_rect(WidgetId::new("toggle"), toggle);
    ui.set_rect(WidgetId::new("segmented"), segmented);
    ui.set_rect(WidgetId::new("tabs"), tabs);
    ui.set_rect(WidgetId::new("volume"), slider);
    ui.set_rect(WidgetId::new("progress"), progress);
    ui.set_rect(WidgetId::new("list_title"), list_title);
    ui.set_rect(WidgetId::new("list"), list);
    ui.set_rect(WidgetId::new("pager"), pager);
    ui.set_rect(WidgetId::new("side_title"), side_title);
    ui.set_rect(WidgetId::new("swatch"), swatch);
    ui.set_rect(WidgetId::new("stat1"), stat1);
    ui.set_rect(WidgetId::new("stat2"), stat2);
    ui.set_rect(WidgetId::new("theme"), theme);
    ui.set_rect(WidgetId::new("toast"), toast);

    Scene {
        sidebar,
        divider: Rect::from_xywh(220.0, 0.0, 1.0, size.height),
        brand: Rect::from_xywh(18.0, 22.0, 184.0, 28.0),
        footer,
        toast,
        list,
    }
}

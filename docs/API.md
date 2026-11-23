# Public API (M0)

Everything below is stable enough to build on; later milestones add to it.

## Geometry and color

```rust
use bamboo_native_ui::{Color, Rect, Size};

let area = Rect::new(24.0, 24.0, 240.0, 64.0);
assert!(area.contains(30.0, 30.0));
let accent = Color::rgb([127, 211, 168]);
```

All coordinates are DIPs (Dpi / 96). `Rect::to_px(scale)` snaps outward to
device pixels.

## Theme

```rust
let theme = ThemeSettings {
    accent: [127, 211, 168],
    font_family: Some("Microsoft YaHei UI".into()),
    font_size: 13.5,
    ..ThemeSettings::default()
};
let palette = Palette::new(&theme, /* dark */ true);
```

`Palette` mirrors the player's historical palette field-for-field, so the main
window can switch over without touching page painters.

## Window host

```rust
struct App { /* layout, hover, pressed, ... */ }

impl Host for App {
    fn paint(&mut self, ctx: &mut PaintCtx<'_>) {
        let pal = *ctx.painter.palette();
        let hits = |rect: Rect| ctx.dirty.iter().any(|d| d.intersects(rect));
        if hits(self.button) {
            ctx.canvas.fill_rect(self.button, pal.button_bg);
            ctx.painter.text(
                &mut *ctx.canvas, self.button, "Play",
                ctx.painter.small(), TextAlign::Center, pal.text,
            );
        }
    }

    fn event(&mut self, event: &Event, window: &mut WindowHandle<'_>) -> bool {
        if let Event::PointerMove { pos, .. } = *event {
            let hit = self.hit(pos);
            if hit != self.hover {
                let old = std::mem::replace(&mut self.hover, hit);
                if let Some(rect) = old { window.invalidate(rect); }
                if let Some(rect) = hit { window.invalidate(rect); }
            }
        }
        false
    }
}

fn main() -> windows::core::Result<()> {
    WindowBuilder::new(App::new())
        .title("Demo")
        .size(900.0, 600.0)
        .theme(ThemeSettings::default(), true)
        .run()?;
    Ok(())
}
```

### `Host` hooks

| Hook | When |
|---|---|
| `paint(&mut self, ctx)` | `WM_PAINT`; draw only what `ctx.dirty` touches |
| `event(&mut self, event, window)` | pointer/keyboard/focus events |
| `timer(&mut self, window)` | animation timer tick |
| `resize(&mut self, size, dpi, window)` | client size changed; recompute layout |
| `dpi_changed(&mut self, dpi, window)` | DPI changed; font cache already dropped |
| `started(&mut self, window)` | window is visible; install timers |
| `close(&mut self) -> bool` | `WM_CLOSE`; false vetoes (hide to tray) |
| `destroy(&mut self)` | window is being destroyed |

### `WindowHandle`

| Method | Meaning |
|---|---|
| `invalidate(rect)` | redraw one widget rectangle (skipped while covered) |
| `invalidate_all()` | redraw everything once (layout/page/theme change) |
| `invalidate_force(rect)` | redraw even while covered (occluder just vanished) |
| `invalidate_all_force()` | full forced repaint |
| `flush()` | paint pending invalidation after the callback returns |
| `raise()` | raise, re-scan exposure, repaint if newly exposed |
| `set_cursor(Cursor)` | Arrow / Hand / IBeam / SizeWE / SizeNS |
| `exposed()`, `visible_pieces()` | current exposure state |
| `invalidations()` | cumulative rectangle invalidations (diagnostics) |
| `size()`, `dpi()`, `scale()` | current client metrics |
| `set_animation_timer(Option<Duration>)` | install/stop the heartbeat; `None` = idle |
| `set_theme(settings, dark)` | swap theme, drop fonts, repaint once |
| `set_title(&str)` | window title |
| `quit(i32)` | leave the message loop |

## Events

```rust
pub enum Event {
    PointerMove { pos: Point, buttons: u32 },
    PointerDown { pos: Point, button: MouseButton },
    PointerUp { pos: Point, button: MouseButton },
    PointerLeave,
    Wheel { pos: Point, delta_x: f32, delta_y: f32 },
    Key(KeyEvent),
    Char(char),
    Focus(bool),
    Resize(Size),
    DpiChanged(f32),
}
```

`KeyEvent { code: KeyCode, vk: u16, ctrl, shift, alt, repeat }`. No Win32
constants appear in this API.

## Canvas

Backend-abstracted drawing, in DIPs:

```rust
pub trait Canvas {
    fn scale(&self) -> f32;
    fn dpi(&self) -> f32;
    fn fill_rect(&mut self, rect: Rect, color: Color);
    fn frame(&mut self, rect: Rect, border: Color, background: Color);
    fn text(&mut self, rect: Rect, text: &str, style: &TextStyle, align: TextAlign, color: Color);
    fn measure_text(&mut self, text: &str, style: &TextStyle) -> Size;
    fn ellipse(&mut self, rect: Rect, color: Color);
    fn vertical_gradient(&mut self, rect: Rect, top: Color, bottom: Color);
    fn image(&mut self, rect: Rect, crop_square: bool, id: ImageId, data: ImageData<'_>);
    fn push_clip(&mut self, rect: Rect);
    fn pop_clip(&mut self);
}
```

Images are keyed by `ImageId`; the first call converts RGBA to BGRA and caches
the result (16 MB budget). Repeated identical ids never re-convert.

## Widgets

```rust
use bamboo_native_ui::widgets::{Button, ListView, Slider, Toggle};
use bamboo_native_ui::{Row, Ui, WidgetId};

let mut ui: Ui<Msg> = Ui::new();
ui.add(Button::new("play", "播放", Msg::TogglePlay).primary());
ui.add(Toggle::new("mute", "静音", false, Msg::Mute));
ui.add(Slider::new("volume", 0.6, 0.0..=1.0, Msg::Volume));
ui.add(ListView::new("queue").row_height(40.0).on_activate(Msg::Play));
ui.set_rows(WidgetId::new("queue"), rows);

// Layout only when the window resizes or the page rebuilds:
ui.set_rect(WidgetId::new("play"), Rect::from_xywh(16.0, 16.0, 120.0, 36.0));
```

| Widget | Notes |
|---|---|
| `Button` | label, optional MDL2 glyph, `.primary()`, `.disabled()` |
| `Toggle` | emits `F(bool)` |
| `Segmented` / `Tabs` | emits the selected index |
| `Slider` | drag emits on release; keyboard adjust mode emits per step |
| `ListView` | virtualized, wheel + scrollbar, hover/press rows, `set_rows` / `set_selected` |
| `Pager` | emits `F(i32)` (`-1` / `+1`) |
| `ProgressBar` | display only, `set_progress(0..=1)` |
| `ColorSwatch`, `Card`, `StatCard`, `SectionTitle`, `EmptyState`, `Toast` | display only |

Widgets are created once per page; state changes call `Ui::set_*` setters and
never rebuild the tree. Focus navigation (Tab/arrows/Enter/Esc, slider adjust)
is built in. Hover changes invalidate exactly the two affected rectangles.

Layout helpers live in `bamboo_native_ui::layout`: `VStack`, `HStack`,
`split_h`, `split_v`, `grid`, `padded`.

## Not yet available (see TODO.md)

`TextEdit`/`NumberInput` (native EDIT host), `CoverWall`, accessibility sink,
context menus, tooltips, dialogs, tray/hotkeys, layered surfaces, XML layout.

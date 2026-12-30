// SPDX-License-Identifier: Apache-2.0

//! Run with cargo run -p bamboo-native-ui --example responsive --features layout-xml

use bamboo_native_ui::layout_xml::LayoutDocument;
use bamboo_native_ui::widgets::{Button, Label};
use bamboo_native_ui::{
    Event, Host, PaintCtx, RunResult, Size, Ui, WidgetId, WindowBuilder, WindowHandle,
};

struct Counter {
    ui: Ui<()>,
    layout: LayoutDocument,
    count: u32,
}

impl Counter {
    fn new() -> Self {
        let mut ui = Ui::new();
        ui.add(Label::new("status", "Clicks: 0"));
        ui.add(Button::new("count", "Add one", ()));
        let layout =
            LayoutDocument::parse(include_str!("responsive.buixml")).expect("invalid layout");
        Self {
            ui,
            layout,
            count: 0,
        }
    }
}

impl Host for Counter {
    fn resize(&mut self, size: Size, _dpi: f32, window: &mut WindowHandle<'_>) {
        let palette = *window.palette();
        self.ui
            .apply_layout(&self.layout, &palette, size, window)
            .expect("layout failed");
        window.invalidate_all();
    }

    fn paint(&mut self, ctx: &mut PaintCtx<'_>) {
        for rect in ctx.dirty {
            ctx.canvas
                .fill_rect(*rect, ctx.painter.palette().background);
        }
        self.ui.paint(ctx);
    }

    fn event(&mut self, event: &Event, window: &mut WindowHandle<'_>) -> bool {
        let handled = match *event {
            Event::PointerMove { pos, .. } => self.ui.pointer_move(pos, window),
            Event::PointerLeave => {
                self.ui.pointer_leave(window);
                false
            }
            Event::PointerDown {
                pos,
                button,
                modifiers,
            } => self.ui.pointer_down_with(pos, button, modifiers, window),
            Event::PointerUp {
                pos,
                button,
                modifiers,
            } => self.ui.pointer_up_with(pos, button, modifiers, window),
            Event::Key(key) => self.ui.key(key, window),
            Event::KeyUp(key) => self.ui.key_up(key, window),
            _ => false,
        };
        for () in self.ui.drain_messages() {
            self.count += 1;
            self.ui
                .set_label(WidgetId::new("status"), format!("Clicks: {}", self.count));
        }
        window.set_cursor(self.ui.hover_cursor());
        self.ui.flush_damage(window);
        handled
    }
}

fn main() -> RunResult<()> {
    WindowBuilder::new(Counter::new())
        .title("Responsive XML")
        .size(480.0, 180.0)
        .min_size(180.0, 120.0)
        .run()?;
    Ok(())
}

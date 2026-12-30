# Reduce paint work

Start with an idle window. Then measure how much of the window changes after a single action.

## Trace one update

1. Stop animations and polling. A window without timers or a blinking caret should stay idle.
2. Change one label with `Ui::set_label`. Call `Ui::flush_damage` once after processing the batch of messages.
3. In `Host::paint`, clear the damaged background regions and paint the widgets. When moving a widget, invalidate both its old and new bounds.
4. Reserve `invalidate_all` for whole-layout, theme and size changes. Keep XML parsing, image decoding and disk access outside paint callbacks.

```rust
fn paint(&mut self, ctx: &mut PaintCtx<'_>) {
    for rect in ctx.dirty {
        ctx.canvas.fill_rect(*rect, ctx.painter.palette().background);
    }
    self.ui.paint(ctx);
}
```

## Work by backend

| Backend | What happens per frame | Useful checks |
|---|---|---|
| Windows | Reuses damage storage and blits individual rectangles. Direct2D shares UTF-16 scratch space across measurement and drawing | Long lists, text selection, monitor DPI changes |
| X11 | Merges nearby damage. PutImage splits uploads at the server request limit and borrows full rows directly | Local MIT-SHM versus a remote display |
| Wayland | Waits for frame callbacks. Reused buffers synchronize the bounds of changes missed since their last presentation | Small updates, resizing and monitor transitions |
| Runtime XML | Tracks line and column positions incrementally and indexes widget IDs during validation | Measure parsing separately from applying a layout |

## Compare runs

Use `--release`. Keep window size, scale, fonts, widget count and input identical. Warm up once and compare medians over repeated runs. Record `ctx.dirty.len()`, damaged area and paint duration. Set `BAMBOO_UI_PAINT_LOG=1` to locate expensive widgets. Disable it for timing. See [debugging](debugging.md).

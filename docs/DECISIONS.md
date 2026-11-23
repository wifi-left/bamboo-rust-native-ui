# Decisions

Architecture decisions that later milestones must not silently undo.

## D1. The application computes rectangles

The framework never lays out widgets. A `Host` maps state to rectangles and
calls `WindowHandle::invalidate(rect)` for exactly the regions that changed.
`WM_SIZE` / DPI / page switch are the only places allowed to recompute layout,
and they invalidate the whole window once.

Reason: this is what makes "hover repaints two rectangles" possible. An
immediate-mode or widget-tree-with-layout design cannot keep that guarantee.

## D2. One back buffer per window

`GdiDoubleBuffer` lives for the window lifetime and is resized only when the
client size changes. A paint pass draws into it and blits the bounding box of
the merged dirty rectangles. More than 16 rectangles or 55% of the window area
collapse into one full repaint.

## D3. Backend traits, GDI implementation

The public API uses only neutral types (`Rect`, `Color`, `Event`, `KeyCode`,
`TextStyle`). `Canvas` abstracts drawing; the GDI implementation is the only
module that touches Win32. A future software-raster or GPU backend implements
`Canvas` without changing call sites. Dispatch overhead is per draw call, not
per widget.

## D4. Caches belong to the backend

Brushes, fonts, pens and converted image pixels live in `GdiResources` for the
lifetime of the window. They are keyed by color / font spec / image id. A theme
font change calls `clear_fonts()`; DPI changes do the same.

## D5. Accessibility is derived, not filled in

Widget type + props determine the UIA role and value (`toggle` → Toggle + bool,
`slider` → Slider + range, `list` → ListItem). `role()` / `name()` remain
one-line overrides. A11y strings are built only on `WM_GETOBJECT` and focus
events, never during paint.

## D6. Handlers return messages

`Ui<M>` handlers do not take `&mut App`. They return `M`, and the application
drains messages after the event. This avoids retained-tree borrow conflicts and
matches the player's "UI reads snapshots, emits commands" rule.

## D7. XML layout is a skin, not a constructor

The M7 opt-in XML feature assigns rectangles to existing widget ids. It does not
create widgets, so hot reload keeps runtime state (scroll, text, playback) and
cannot introduce types the Rust code does not know about. The schema is
deliberately undecided until M7 starts; see `TODO.md`.

## D8. Opt-in debug features are compiled out by default

`layout-xml` and `debug-form` are Cargo features. Default builds do not parse
XML and do not ship the debug window.

## D9. Repository wiring

The framework is an independent git repository. The player links it as a git
submodule plus a Cargo `path` dependency, so `git clone --recursive` yields a
buildable tree and GitHub shows the sub-repository link. It must not be added to
the parent `.gitignore`.

## D10. License: Apache-2.0

Permissive with attribution: commercial and closed-source use is allowed, but
distributions must keep `LICENSE` and `NOTICE`, and significant modifications
must be stated. This is deliberately not copyleft, so it does not conflict with
the player's own non-commercial license: a combined distribution keeps this
project's `LICENSE`/`NOTICE` alongside the player's terms.

Earlier commits declared MIT in `Cargo.toml` metadata (no LICENSE file existed);
those snapshots remain MIT-licensed. Both are permissive, so the change is
compatible for downstream users.

## D11. Widget-level dynamic dispatch is allowed

`Ui<M>` stores `Box<dyn Widget<M>>`. Dispatch happens once per visible widget
(around 20 calls per frame), never per list row: `ListView` paints its rows from
a plain `Vec<Row>` and later publishes only the visible ones to accessibility.
This keeps the paint path allocation-free while preserving a simple, extensible
widget contract.

## D12. Invalidation goes through `Invalidator`

`Ui` never touches Win32. Every state change calls
`Invalidator::invalidate(rect)`; `WindowHandle` implements it in production and
unit tests use a recording sink. This is what makes "hover invalidates exactly
two rectangles" a testable invariant instead of a claim.

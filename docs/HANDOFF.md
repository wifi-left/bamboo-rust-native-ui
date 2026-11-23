# Handoff

> Last updated: M2 (2026-11-23)
> Current state: framework core + widget library. 36 tests, no warnings,
> `showcase --self-test` exits 0, `showcase --bench 3` reports 400+ frames.

## What exists

| Area | State |
|---|---|
| Workspace / independent repo / submodule | done |
| Geometry, color, theme palette (player-compatible) | done + tests |
| `Canvas` trait + GDI backend | persistent double buffer, brush/font/text-buffer caches, RGBA→BGRA image cache (16 MB), gradient, ellipse, clip stack |
| Window host | class registration, message loop, dirty-bbox blit, DPI, min size, timers, pointer/key/char/focus normalization, mouse-leave tracking |
| Occlusion / visibility | exposure pieces from z-order, layered/transparent windows never occlude, 500 ms re-scan, full repaint on re-exposure, minimized suppression |
| Mouse capture / cursors / forced invalidation / flush / raise | done |
| `Ui<M>` container | retained widget tree, hit-testing, hover/press/focus, message drain, state setters, dirty-rect invalidation via `Invalidator` |
| Layout helpers | `VStack`, `HStack`, `split_h/v`, `grid`, `padded`; run only on resize/rebuild |
| Widgets | Button (label/glyph/primary/disabled), Toggle, Segmented, Tabs, Slider (drag + keyboard adjust), ProgressBar, ListView (virtualized, wheel, hover/press, integrated scrollbar), Pager, SectionTitle, Card, StatCard, ColorSwatch, EmptyState, Toast |
| Focus ring | Tab/Shift+Tab, arrows, Enter/Space activation, slider adjust mode, Esc, invalidation of old/new rects |
| Showcase | 17 widgets, 600-row virtual list, toast lifecycle, theme toggle, `--self-test`, `--bench N`, `--light` |
| Docs | `README.md`, `docs/API.md`, `docs/DECISIONS.md`, `TODO.md`, Apache-2.0 |

## Verified commands

```powershell
cd native-ui
cargo build                       # 0 warnings
cargo test -p bamboo-native-ui    # 36 passed
cargo run -p bamboo-native-ui-showcase -- --self-test
cargo run -p bamboo-native-ui-showcase -- --bench 3
```

Latest debug-build numbers:

```
self-test: painted=1 avg_paint=8.2ms private=1.8MB   (first frame: font setup)
bench 3s:  frames=406 ticks=116 invalids=539 avg_paint=1.38ms private=2.0MB
```

`invalids ≈ 2 × ticks` still holds for the animated pulse; the rest is startup.
The list only paints visible rows (~10 of 600).

## Behaviour notes

1. **Widget-level `dyn` is fine, row-level is not.** `Ui` stores
   `Box<dyn Widget<M>>` (17 widgets); painting dispatch per widget is
   negligible. Lists never create a widget per row — `ListView` paints rows
   from its data vector and publishes only visible rows to accessibility later.
2. **Widgets are built once per page.** Data changes call `Ui::set_*` setters;
   they never rebuild the tree or re-run layout.
3. **Paint-path allocation** is limited to state strings that change
   (`Pager` label, toast text, showcase status); steady-state frames allocate
   nothing.
4. **`Invalidator` is the invalidation seam.** `WindowHandle` implements it, so
   tests use a recording sink; the hover-move test asserts exactly two rects.

## Known limitations (deferred, tracked in TODO.md)

1. **`TextEdit` / `NumberInput` are not implemented yet.** They need the native
   `EDIT` host (transparent, borderless, cue banner, commit on kill-focus),
   which is the next widget task.
2. **`CoverWall` is not implemented yet.** It needs the image pipeline exposed
   through `Ui` (the backend already supports `ImageId`/`ImageData`).
3. **No accessibility yet.** M3 adds `A11ySink` and the UIA provider; widget
   `role`/`name`/`value` hooks do not exist yet.
4. **No context menus, tooltips, dialogs, tray or hotkeys** — M4.
5. **No gamepad module in the framework.** The app synthesizes arrow/Tab/Enter
   key events; focus navigation already consumes them.
6. **No drag-and-drop, no scroll containers other than `ListView`.**
7. **Host panics abort** (callbacks run inside `extern "system"`).

## Next milestone: M3 (accessibility)

- [ ] `A11ySink` contract: role, name, value/range, focusable, focused, bounds
- [ ] Derive role/value from widget type + props (button/toggle/slider/list)
- [ ] Port the player's UIA provider layer (app-independent subset)
- [ ] Patterns: Invoke, Toggle, RangeValue, Selection/SelectionItem
- [ ] Focus events + stable runtime ids from `WidgetId`
- [ ] Showcase: Narrator reads every control; focus dwell triggers tooltip (M4)

## How to continue

Read `docs/DECISIONS.md` first. Keep this file and `TODO.md` updated at the end
of every milestone so a fresh session can resume from here.

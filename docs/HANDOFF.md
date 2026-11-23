# Handoff

> Last updated: M1 (2026-11-23)
> Current state: framework skeleton + hardened host. 21 tests pass, no warnings,
> `showcase --self-test` exits 0, `showcase --bench 3` reports frames/paint time.

## What exists

| Area | State |
|---|---|
| Workspace / independent repo | done (`crates/native-ui`, `crates/showcase`) |
| Geometry (`Rect`/`Point`/`Size`/`Insets`, px snapping) | done + tests |
| Color + palette mirroring the player theme | done + tests |
| `Canvas` trait + GDI backend | done: double buffer, brush/font/text-buffer caches, RGBA→BGRA image cache (16 MB), gradient, ellipse, clip stack |
| Window host | done: class registration, message loop, WM_PAINT dirty-bbox blit, DPI, min size, timers, pointer/key/char/focus normalization, mouse-leave tracking |
| Occlusion / visibility | done: exposure pieces from z-order, layered/transparent windows are never occluders, 500 ms re-scan, full repaint on re-exposure |
| Minimized / hidden | done: `IsIconic`/`IsWindowVisible` suppress invalidations |
| Mouse capture | done: capture on button down, release on up, `WM_CAPTURECHANGED` clears it |
| Cursor shapes | done: Arrow / Hand / IBeam / SizeWE / SizeNS, `WM_SETCURSOR` |
| Forced invalidation | done: `invalidate_force` / `invalidate_all_force` for uncovered child areas and benchmarks |
| Synchronous flush | done: `flush()` runs the pending `WM_PAINT` after the callback returns |
| Showcase | themed shell, 3 widgets, hover/press/active, theme toggle, dirty-rect status, `--self-test`, `--bench N`, `--light` |
| Docs | `README.md`, `docs/API.md`, `docs/DECISIONS.md`, `TODO.md` |

## Verified commands

```powershell
cd native-ui
cargo build                       # 0 warnings
cargo test -p bamboo-native-ui    # 21 passed
cargo run -p bamboo-native-ui-showcase -- --self-test
cargo run -p bamboo-native-ui-showcase -- --bench 3
```

Latest debug-build numbers (window covered by another app during the run, so the
bench used `invalidate_force`):

```
bench 3s: frames=125 ticks=120 invalids=248 avg_paint=903us private=1.6MB
```

`invalids ≈ 2 × ticks` is the two-rectangle invariant: each animation tick
invalidates only the old and new pulse rectangles. Release builds paint
substantially faster; measure before optimizing anything.

## Behaviour notes

1. **Occlusion is conservative on purpose.** If exposure fragments into more
   than 64 pieces, the host repaints the whole client instead of risking gaps.
   Layered / click-through windows are never treated as occluders.
2. **The 500 ms occlusion timer wakes the app twice a second but never paints.**
   Idle windows stay at zero paints; a newly exposed window gets one full
   repaint.
3. **`raise()` is explicit.** The framework does not steal z-order; the
   showcase calls it once at startup because a launcher console may cover the
   new window.
4. **`invalidate_force` bypasses occlusion filtering.** Use it only when an
   occluder disappears (child window hidden) or for benchmarks.
5. **`flush()` defers to after the callback**, so `Host` is never re-entered.

## Known limitations (by design or deferred)

1. **Native `EDIT` host deferred to M2**, where the `TextEdit` widget lives.
2. **Host panics abort.** Callbacks run inside `extern "system"`; do not panic.
3. **`WM_CLOSE` state lifetime.** Accepting a close returns to `DefWindowProc`,
   which destroys the window and frees the state in `WM_NCDESTROY`. The handler
   returns immediately and must not touch `state` afterwards.
4. **Min size only constrains resizing**, not the initial size.
5. **No dark title bar** (`DwmSetWindowAttribute` not wired yet).
6. **Text is GDI `DrawTextW` only.** DirectWrite shaping is needed for the
   layered overlay surfaces in M4.
7. **No accessibility yet.** M3 ports the UIA provider.
8. **Timer cadence** in the debug showcase is ~40 Hz for a 16 ms timer because
   each tick paints synchronously; this is a benchmark harness detail, not a
   framework limit.

## Next milestone: M2 (widgets)

- [ ] `Ui<M>` container, message drain, static dispatch
- [ ] Layout containers: row / column / stack / grid / padding / scroll
- [ ] Button, IconButton, Toggle, Segmented, Tabs, Slider, ProgressBar,
      ScrollBar, ListView (virtualized), Pager, TextEdit (native EDIT host),
      NumberInput, ColorSwatch, Card, SectionTitle, EmptyState, Toast, CoverWall,
      StatCard
- [ ] Focus ring + Tab/arrow/gamepad navigation + adjust mode + scroll-into-view
- [ ] Showcase: every widget, <= 5 lines per standard control

## How to continue

Read `docs/DECISIONS.md` first; it lists the contracts later milestones must not
break. Keep this file and `TODO.md` updated at the end of every milestone so a
fresh session can resume from here.

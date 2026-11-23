# Handoff

> Last updated: M0 (2026-11-23)
> Current state: framework skeleton builds, 16 unit tests pass,
> `showcase --self-test` paints and exits 0.

## What exists

| Area | State |
|---|---|
| Workspace / independent repo | done (`crates/native-ui`, `crates/showcase`) |
| Geometry (`Rect`/`Point`/`Size`/`Insets`, px snapping) | done + tests |
| Color + palette mirroring the player theme | done + tests |
| `Canvas` trait + GDI backend | done: double buffer, brush/font/text-buffer caches, RGBA→BGRA image cache (16 MB), gradient, ellipse, clip stack |
| Window host | done: class registration, message loop, WM_PAINT dirty-bbox blit, DPI, min size, timer, pointer/key/char/focus normalization, mouse-leave tracking |
| Showcase | done for M0: themed shell, 3 widgets, hover/press/active, theme toggle, dirty-rect status line, `--self-test`, `--light` |
| Docs | `README.md`, `docs/API.md`, `docs/DECISIONS.md`, `TODO.md` |

## Verified commands

```powershell
cd native-ui
cargo build                       # 0 warnings
cargo test -p bamboo-native-ui    # 16 passed
cargo run -p bamboo-native-ui-showcase -- --self-test
# -> self-test: painted=1 last_paint=...us ; exit=0
```

`painted=1` is expected: the self-test installs a 50 ms timer but nothing
invalidates, so the window proves "idle = zero repaints". The first paint
includes font/back-buffer creation; steady-state numbers come in M1.

## Known limitations (by design at M0)

1. **No occlusion/visibility filtering.** `invalidate` always calls
   `InvalidateRect`; a covered or minimized window still paints. M1 adds the
   player's `visible` pieces and `IsIconic` suppression.
2. **No native `EDIT` host.** Text input widgets arrive in M2; the host hook is
   not written yet.
3. **No mouse capture.** `SetCapture`/`ReleaseCapture` and drag thresholds are
   M1.
4. **Host panics abort.** Callbacks run inside `extern "system"`; Rust aborts on
   unwind there. Do not panic in `Host` code.
5. **`WM_CLOSE` state lifetime.** Accepting a close returns to `DefWindowProc`,
   which destroys the window and frees the state in `WM_NCDESTROY`. The handler
   returns immediately and must not touch `state` afterwards. Veto (tray-style
   hide) is supported and tested manually only.
6. **Min size only constrains resizing**, not the initial size.
7. **No dark title bar.** `DwmSetWindowAttribute` is not wired; the title bar
   follows the system theme.
8. **Text is GDI `DrawTextW` only.** No DirectWrite shaping; fine for CJK with
   Microsoft YaHei UI, needed for the overlay surfaces in M4.
9. **No a11y at all yet.** M3 ports the UIA provider from the player.

## Next milestone: M1 (host hardening)

- [ ] Occlusion/visibility: compute exposed pieces from windows above; never
      treat `WS_EX_LAYERED` / `WS_EX_TRANSPARENT` windows as opaque occluders;
      stop invalidation when fully covered; full repaint when visible again.
- [ ] Suppress painting while minimized/hidden; repaint on restore.
- [ ] Mouse capture and drag threshold; pointer release outside the window.
- [ ] Cursor shapes (`WM_SETCURSOR`).
- [ ] `WM_ACTIVATEAPP` / focus loss does **not** stop animation (per project
      rules); visibility does.
- [ ] Native `EDIT` host skeleton (transparent, borderless, cue banner, commit
      on kill-focus) — full widget in M2.
- [ ] `--bench` mode in showcase: frames, invalidations, average paint time,
      private working set.
- [ ] Automated invariant: a hover change produces exactly two invalidated
      rectangles (expose an invalidation counter in debug builds).

## How to continue

Read `docs/DECISIONS.md` first; it lists the contracts later milestones must not
break. Keep the repository's `TODO.md` and this file updated at the end of every
milestone so a fresh session can resume from here.

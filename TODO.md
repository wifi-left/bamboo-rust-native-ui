# TODO

Milestones are ordered. Do not start M(n+1) before M(n) acceptance passes.

## M0 — skeleton (done)

- [x] Independent workspace + repo layout
- [x] Geometry / color / theme + tests
- [x] `Canvas` trait + GDI backend (double buffer, cache, image cache)
- [x] Window host + event normalization + timers + DPI
- [x] Showcase shell + `--self-test`

## M1 — host hardening (done)

- [x] Occlusion/visibility filtering with layered windows excluded as occluders
- [x] Minimized/hidden paint suppression and restore repaint
- [x] Mouse capture + release outside the window
- [x] Cursor shapes
- [x] Forced invalidation (`invalidate_force`) + synchronous `flush()`
- [x] `--bench` in showcase (frames / ticks / invalidations / paint µs / private WS)
- [x] Two-rectangle invariant verified by bench (`invalids ≈ 2 × ticks`)
- [ ] Native `EDIT` host skeleton — moved to M2 (TextEdit widget)

## M2 — widgets (done except the native-EDIT pair and cover wall)

- [x] `Ui<M>` container, message drain, `Invalidator` seam
- [x] Layout helpers: `VStack`, `HStack`, `split_h/v`, `grid`, `padded`
- [x] Button (glyph/primary/disabled), Toggle, Segmented, Tabs, Slider
      (drag + keyboard adjust), ProgressBar, ListView (virtualized + wheel +
      integrated scrollbar), Pager, ColorSwatch, Card, SectionTitle, StatCard,
      EmptyState, Toast
- [x] Focus ring + Tab/arrow navigation + adjust mode + Esc
- [x] Showcase: 17 widgets, 600-row list; each standard control is 1 line
- [x] Automated tests: hover invalidates exactly two rects, click emits one
      message, Tab focuses and Enter activates, Esc leaves adjust mode
- [ ] `TextEdit` / `NumberInput` native `EDIT` host — next task
- [ ] `CoverWall` (image grid) — after the image API is exposed through `Ui`
- [ ] Scroll container widget other than `ListView`
- [ ] Gamepad module inside the framework (apps currently synthesize keys)

## M3 — accessibility

- [ ] `A11ySink`, roles/values derived from widget type + props
- [ ] List rows: publish only visible rows
- [ ] UIA provider port (root/control providers, fragment navigation)
- [ ] Patterns: Invoke, Toggle, RangeValue, Selection/SelectionItem
- [ ] Focus events + stable runtime ids
- [ ] Showcase: Narrator reads every control; focus dwell triggers tooltip

## M4 — practical APIs

- [ ] Declarative context menu (checked/disabled/separator/submenu) over
      `TrackPopupMenu`, command replay after close, Shift+F10 / menu key
- [ ] Tooltip host: hover dwell 450 ms, hide 5 s, also on a11y focus dwell
- [ ] Native dialogs: file/folder/font/color/message (return values)
- [ ] Tray icon + menu
- [ ] Hotkey manager (parse/register/dedup/conflict/capture)
- [ ] `LayeredSurface` (DIB + software D2D + dirty publish + fallback)

## M5 — showcase + docs

- [ ] Multi-page showcase: all controls, menus, a11y, keyboard/gamepad
- [ ] `--bench` acceptance: idle GPU ~0, private WS target < 40 MB
- [ ] `docs/API.md` complete with every public item
- [ ] CHANGELOG

## M6 — player integration (parent repo)

- [ ] Record `--bench 3` baseline before switching
- [ ] Root `Cargo.toml`: `bamboo-native-ui = { path = "native-ui/crates/native-ui" }`
- [ ] Replace `layout::Rect`, `theme::Palette`, `ui::Interaction`, `paint::Painter`
      (field names and `Rect` methods unchanged)
- [ ] Delete duplicated paint primitives from `src/paint.rs`
- [ ] `cargo build` 0 warnings, `cargo test`, `--self-test` all pages,
      `--bench 3` no regression
- [ ] Root `HANDOFF.md`: record before/after numbers

## M7 — opt-in XML layout + debug form

- [ ] Cargo features `layout-xml` + `debug-form` (default off)
- [ ] Schema design and review (deliberately undecided; not in M6)
- [ ] XML assigns rectangles to existing widget ids; does not create widgets
- [ ] Hot reload: success → full invalidate once; failure → keep last layout,
      log the error, do not crash
- [ ] Debug form: widget tree, current rects, hover/focus ids, last-frame dirty
      count and paint time, invalidation overlay, reload/save/reset
- [ ] Log capture into a ring buffer visible in the debug form
- [ ] Save writes normalized XML with a `.bak` backup
- [ ] Default build contains none of this

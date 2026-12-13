# Platform support

> Which operating systems run which parts of the framework, what the Linux/X11
> host supports today, and what a Windows-only API does when you call it on
> Linux.

Windows is the complete target. Linux (Ubuntu 24.04) is a working host — X11 by
default, with an opt-in Wayland backend (`--features wayland`) — for the
container, the widgets, the painter and the software canvas, and it
covers the desktop shell surfaces without GTK: self-painted menus, portal file
pickers plus themed dialogs, IBus input methods, tray icons (with their menus),
desktop notifications and an AT-SPI accessibility tree. The Wayland host adds
`xdg-shell`/client-side decorations, `xdg_popup` menus, `wl_data_device`
clipboard and drag and drop, `zwp_text_input_v3`/v1 IME, fractional scaling and
xdg-foreign dialog parents. A few Windows-only calls remain neutral stubs so a
cross-platform application compiles without `#[cfg]`.

## At a glance

| Area | Windows | Linux/X11 | Notes |
|---|---|---|---|
| Window host | GDI host (`Win32`) | `x11rb` host | Same `WindowBuilder`/`WindowHandle`. |
| Rendering | GDI (default), Direct2D software/hardware | `SoftwareCanvas` (BGRA CPU) | Linux `renderer()` reports `Renderer::Software`. |
| Damaged-region blit | GDI dirty bounding box; D2D variants | MIT-SHM upload, `PutImage` fallback | `invalidate`/`invalidate_all`/`flush` unchanged. |
| Text | GDI/DirectWrite | `cosmic-text` shaping | Fallback, ellipsis and CJK on both. |
| DPI | Per-monitor DPI | `Xft.dpi` and `BAMBOO_UI_DPI` | Same `dpi`/`scale` contract. |
| Mouse, wheel, double click | yes | yes | Same `Event` stream. |
| Keyboard | VK mapping | X11 keysym mapping | `KeyCode`, modifiers unchanged. |
| Cursors | yes | yes | `Cursor` per widget behavior. |
| Clipboard | yes | ICCCM `CLIPBOARD`/`UTF8_STRING` | Both directions; painted editors paste/copy. |
| Widgets, `Ui<M>`, layout helpers | yes | yes | Platform-neutral; every widget paints on both. |
| `.buixml`/`.buitheme` documents | yes | yes | Feature-gated, not platform-gated. |
| Painted text editors | opt-in | default | `TextEdit`/`TextArea`/`PasswordBox` default to `.painted()` off Windows. |
| Native text editors (`EDIT`) | yes | no | Windows-only; Linux uses the painted editor. |
| Window menu bar | yes | no (model stored) | No top-level non-client bar on Linux; applications use the `MenuBar` widget, whose drop-downs open through the popup menu path. |
| Context/popup menus | yes | yes (self-painted) | `open_menu`/`menu_click`/`dismiss_menu` and the `MenuBar`/`MenuButton`/`SplitButton` drop-downs open override-redirect X11 popups painted with the theme (`MenuEvent` lifecycle and `Host::menu_command` replay unchanged). A menu taller than the work area scrolls (wheel, keyboard and ▴/▾ indicators), and printable characters highlight the next prefix match (`&` access keys still match too). |
| Tooltips | yes | yes (self-painted popup) | The `Ui` reports the hover/focus target; the host owns the 450 ms dwell, the 5 s auto-hide and an override-redirect window painted with the small font. A tip takes no input, so moving onto it dismisses it (the X11 equivalent of the Windows click-through popup). `tooltip_visible()` is real. |
| System dialogs + color window | yes | yes (themed windows, files via XDG portal) | `show_dialog`/`show_color_window` run on a worker thread and report `Host::dialog_finished`. Files/folders go through `org.freedesktop.portal.FileChooser` (multiple selection, directory mode, filters, `x11:<xid>` parent); without a portal the picker reports a cancellation. Messages, fonts and colors are framework-painted owned windows; a modal one sets `WM_TRANSIENT_FOR` + `_NET_WM_STATE_MODAL` and the host drops the owner's input until it closes. |
| Tray icon (notification area) | yes | yes (StatusNotifier) | Icons, tooltip, click/middle/right actions, and the `TrayIcon` menu as DBusMenu (items, separators, checkmarks, submenus); selections arrive as `TrayEvent::Command`. |
| Notifications / balloons | yes | yes (freedesktop) | `notify`/`show_tray_balloon` post an `org.freedesktop.Notifications` message; needs a session bus and a notification daemon. |
| Global hotkeys | yes (`RegisterHotKey`) | yes (`XGrabKey`) | `register_hotkey` returns `false` when the chord has no keycode or another client owns it. |
| Window shortcuts | yes | yes | Same chord matching and `menu_bar_command` routing. |
| UI Automation | yes | no | Windows provider; Linux exposes the same tree through AT-SPI. |
| AT-SPI | no | yes (basic) | Root + node Accessible/Component/Action/Value served over the a11y bus; text elements also serve `Text` (character offsets, boundary navigation, caret/selection actions) and the tree is announced through the cache interface. Actions arrive as `Host::a11y_action`; refresh emits `StateChanged`/`PropertyChange`/`TextChanged`/`TextCaretMoved`/`TextSelectionChanged` and `a11y_announce` sends `Announcement`. Accessible attributes (`toolkit`, `accessible-id`), the container-membership relations derivable from the tree (`member-of`, `node-child-of`) and the process locale are served. |
| IME composition | yes | yes (IBus engines; the Wayland host uses text-input v3/v1) | `platform/linux/ibus.rs` is a direct `org.freedesktop.IBus` D-Bus client: the focused painted editor's keys go through `ProcessKeyEvent` per window on a background thread, the composition is drawn inline (`UpdatePreeditText` → `Ui::ime_compose`) and results insert through `CommitText` → `Ui::ime_commit`; `SetCursorLocation` follows the caret and `SetSurroundingText` carries the field text. IBus engines only (Ubuntu's default); fcitx5's X11 frontend is not covered, and a run with no IBus daemon keeps local key handling. The Wayland host enables `zwp_text_input_v3` (v1 on WSLg) for the same editor sessions; the compositor forwards it to the desktop's input method. |
| Drag and drop | yes (OLE) | yes (XDND) | Both directions: `text/uri-list` files or plain text, with a modal drag loop. `set_system_drag_enabled(false)` keeps the in-window session. |
| Gamepad (XInput) | yes | yes (evdev) | Linux reads `/dev/input/event*`; needs the `input` group. |
| `CustomBackend` (GPU present) | yes | no | Handles are exposed on both; only Windows presents. |
| `--self-test` | full catalog (diagnostic) | 4-frame smoke | The Linux smoke is the Linux CI gate; Windows CI opens and closes normally. |
| `--a11y-dump` / `--bench` | yes (diagnostics) | not implemented | Not part of the Windows CI gate. |

## Windows-only APIs on Linux

The `WindowHandle` surface is identical on both targets. On Linux a
Windows-only call is a safe stub rather than a compile error, so application
code that uses one still builds and runs (it just does nothing). The behavior
is chosen to be harmless and predictable:

| Method | Returns on Linux |
|---|---|
| `menu_bar_installed`, `edit_active` | `false` |
| `register_notification_shortcut`, `edit_open_menu` | `false` |
| `set_menu_bar`, `edit_menu_bar` | the model is stored and read back by `menu_bar()`; no top-level bar is drawn |
| `end_edit`, `a11y_announce*`, `flush`, `resync_overlay` | no-op |

The menu API is real on Linux as well: `open_menu`, `menu_click`,
`is_menu_open`/`menu_active`, `active_menu_widget`/`active_menu_source` and
`dismiss_menu` operate on the self-painted popups (`edit_open_menu` returns
`false`: the popup is modal and owns the model while it is up — edit the menu
in the `MenuEvent::Opening`/`Opened` hook instead).

Real on Linux as well: `copy_text` (X11 clipboard) and `raise` (restack); the
whole hotkey API (window shortcuts, `XGrabKey` globals, capture); XDND in both
directions (`start_drag` as source, `drag_enter`/`drag_over`/`drag_drop`/
`drag_leave` and `files_dropped` as target); tray icons
(`set_tray_icon*`/`tray_icon_visible` as StatusNotifierItems, with
`Activate`/`SecondaryActivate`/`ContextMenu` mapped to `TrayAction::Click`/
`MiddleClick`/`RightClick`, and the icon menu served as a DBusMenu whose
selections arrive as `TrayEvent::Command`); desktop notifications
(`notify`/`show_tray_balloon*`, a `group:tag` replaces the previous
notification); AT-SPI (`a11y_refresh`/`a11y_focus` publish the tree and emit focus/state/
property events, `a11y_announce*` sends announcements, and
`Host::a11y_action` receives invoke/toggle/select/focus/set-value); popup
menus; tooltips (dwell, auto-hide and the self-painted popup); dialogs
(`show_dialog`/`show_color_window` run on a worker thread: file and folder
pickers use the XDG Desktop Portal, message/font/color are themed owned
windows, and a modal one drops the owner's input until it reports back); the
Windows access-key policy (an Alt tap shows `&` underlines until the next key,
pointer press or focus change); `read_gamepad`; and `invalidations()`, which
counts damage on both targets.
`BAMBOO_UI_MENU_TIMEOUT_MS` makes the next popup close itself after that many
milliseconds, and `BAMBOO_UI_DIALOG_TIMEOUT_MS` answers the next message box
itself, which the Linux smoke test uses to exercise both lifecycles
unattended. Text editors report `set_ime_active`, so the IBus context follows
the focus (see the IME row). Notifications and tray
icons need a D-Bus session (and a status-notifier watcher for the tray); AT-SPI
needs the accessibility bus from `AT_SPI_BUS_ADDRESS` or `org.a11y.Bus`. When
one is missing the matching calls report `Failed`/`false` or do nothing.
`register_notification_shortcut` stays a Windows AppUserModelID concept.

XDND delivers the payload only at drop time, so `drag_enter`/`drag_over` see an
empty `DragData` of the offered kind (`Files` for `text/uri-list`, `Text`
otherwise); `drag_drop` receives the decoded files/text. A drag started with
`start_drag` runs a modal loop from the event loop (never inside a callback)
and reports `Host::drag_finished`; Escape or 60 seconds cancels it.

An application that needs the *result* of a Windows-only feature should gate
that feature on the target, for example with `cfg!(windows)` around a tray
menu, instead of relying on the stub's neutral return value.

## Selecting the platform

The target decides the host: `platform/mod.rs` compiles `platform/windows` or
`platform/linux`; `lib.rs` re-exports `WindowBuilder`, `WindowHandle` and
`RunResult` from whichever is active. `RunResult` is `windows::core::Result` on
Windows and `std::io::Result` on Linux.

Only the target's crates are compiled: `windows`/`windows-core` under
`cfg(windows)`, `x11rb`/`cosmic-text`/`libc`/`zbus` under
`cfg(target_os = "linux")`. Verify with:

```console
$ cargo tree --target x86_64-unknown-linux-gnu    # no windows crate
$ cargo tree | grep -E 'wgpu|ash'                 # nothing, in every mode
```

The `gdi` feature is the only default and is inert on Linux; the Linux host is
always present so a default `cargo build` opens a window there. `Renderer`
names `Gdi`/`D2dSoftware`/`D2dHardware` parse on both but only Windows switches
painters; Linux paints with the software canvas.

## Building and testing

Windows (PowerShell):

```powershell
cargo build                                       # 0 warnings
cargo test
cargo run -p bamboo-native-ui-showcase            # startup smoke: open, inspect, close
```

The Windows gate is a plain startup smoke: the showcase opens its window and
stays up. `--self-test` and `--a11y-dump` still exist as diagnostics, but they
are not part of the per-change gate.

Linux (Ubuntu 24.04; WSL is the reference environment):

```bash
sudo apt-get install -y build-essential pkg-config xvfb fonts-noto-cjk
cargo build
cargo test
bash scripts/linux-smoke.sh      # starts Xvfb over TCP, runs --self-test
```

The smoke script passes an explicit display number (`98` by default) and
connects through `DISPLAY=127.0.0.1:98` because `x11rb` does not connect to the
abstract local socket that some `xvfb-run` versions create. For a manual look,
run the showcase directly under WSLg (`DISPLAY=:0`).

The opt-in Wayland host builds with `--features wayland`; CI compiles it
without running a compositor. `bash scripts/wayland-smoke.sh` (after
`cargo build -p bamboo-native-ui-showcase --features wayland`) starts sway with
the headless backend on a private runtime dir, drives the showcase through
`showcase --wayland-inject` — one persistent virtual keyboard and pointer, so
clicks, typing and press-move-release drags survive between commands — captures
frames with `grim` and asserts that each step repainted. WSLg's Weston remains
the manual check for the real RDP input path.

`.github/workflows/ci.yml` runs both jobs: `windows-latest` builds, tests and
opens the showcase (startup smoke); `ubuntu-latest` builds, tests, compiles the
opt-in Wayland host and runs the TCP-Xvfb smoke. There are no GPU tests in M8.

## Linux parity status (P5)

Linux parity landed in P5 **without GTK**. GTK, GLib and Cairo stay out of the
dependency tree on every target; each surface is either a D-Bus protocol or
painted by the framework itself:

- **AT-SPI relations, attributes and locale** — done: the snapshot serves
  accessible attributes (`toolkit`, `accessible-id`), the container-membership
  relations it can derive (`member-of` for rows/options/cells, `node-child-of`
  for tree items) and the process locale (also the `Text` run's `lang`).
  Relations that need data the snapshot does not carry (`labelled-by` and the
  like) stay out; screen readers degrade gracefully without them.
- **Menus** — done: self-painted X11 popups (override-redirect windows with
  pointer and keyboard grabs, theme fonts and colors), shared by the context,
  chrome, programmatic and `MenuBar` drop-down paths. The menu content is a
  surface-independent module that the Wayland host reuses through
  `xdg_popup`. Tooltips reuse the painted popup (no grabs); the top-level
  window menu bar stays Windows-only (`set_menu_bar` stores the model; a Linux
  application draws the `MenuBar` widget). A menu taller than the work area is clamped and scrolls
  (wheel, keyboard, ▴/▾ bands); printable characters extend a 700 ms prefix and
  highlight the next matching label, with `&` access keys as the single-key
  fallback.
- **Dialogs** — done: files and folders through the XDG Desktop Portal
  (`org.freedesktop.portal.FileChooser` over D-Bus, with multiple selection,
  directory mode, filters, `x11:<xid>` parent and a request subscribed before
  the call); message, font and color dialogs are the framework's own themed
  windows (`ColorWindow` is shared with Windows, the font list comes from the
  system font database). A system without a portal reports the picker as
  cancelled. The 16 shell custom-color wells of the Windows chooser have no
  Linux equivalent.
- **IME** — done on X11: a direct IBus D-Bus client (the same protocol GTK's
  and Qt's IBus modules speak; IBus engines only, which is Ubuntu's default).
  One process-wide signal pump routes each window's `InputContext`; a
  background thread answers keys, and a key the engine returns unconsumed is
  dispatched locally in order. On Wayland a shared `TextInputState` turns
  `zwp_text_input_v3` events into the same `ime_compose`/`ime_commit`/
  `ime_delete_surrounding` calls (v1 is the WSLg fallback); offsets convert
  between the protocol's UTF-8 bytes and the Ui's characters.
- **Wayland host** — opt-in, `--features wayland`: a working `xdg_toplevel`
  over a double-buffered `wl_shm` surface, `wl_seat` keyboard/pointer/wheel
  input, integer output scale plus fractional scaling
  (`wp_fractional_scale_v1` with `wp_viewporter`: buffers at the fractional
  scale, destinations in logical pixels), and
  client-side decorations (title bar, close button, drag; server-side when the
  compositor offers `xdg-decoration`). Popup menus use `xdg_popup` with the
  shared menu layout and painting, including nested submenus and viewport
  clamping/scrolling. Text clipboard copy/paste and drag and drop use
  `wl_data_device` — text and `text/uri-list` files in both directions, with the
  source serving the payload at drop time. The display-independent services are
  shared with the X11 host through `platform/linux_common`: freedesktop
  notifications, the StatusNotifier tray with DBusMenu, AT-SPI (window-relative
  extents — Wayland has no global coordinates, so screen-reader geometry is
  approximate) and the portal + themed dialogs. A modal dialog imports the
  owner's exported toplevel (`zxdg_exporter_v2`/`zxdg_importer_v2`) and sets
  itself as its parent; the portal receives the same handle as a `wayland:`
  parent, so the picker is transient too. A parallel dialog has no parent, like
  the X11 host, and a modal one drops the owner's input meanwhile.
  Tooltips are input-transparent `xdg_popup`s and window shortcuts are matched
  by the host. Pinyin/candidate-window behaviour still needs a real desktop
  input method (the headless smoke has no engine; WSLg only speaks v1).
  Global hotkeys stay X11-only on Ubuntu 24.04's GNOME 46; the GlobalShortcuts
  portal arrives with GNOME 48 (KDE supports it earlier).

## Deferred

- Richer drag payloads (XDND `DragData` carries text or files).
- A built-in Vulkan presenter is re-evaluated only if an application asks; the
  current GPU story is the [`CustomBackend`](custom-backend.md) seam.

## See also

- [Architecture](../overview/architecture.md) — the platform/backend split.
- [Feature flags](feature-flags.md) — build combinations.
- [Custom GPU backends](custom-backend.md) — presenting pixels yourself.
- [Testing](testing.md) — the test matrix.

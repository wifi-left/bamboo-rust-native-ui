# Platform support

> Which operating systems run which parts of the framework, what the Linux/X11
> host supports today, and what a Windows-only API does when you call it on
> Linux.

Windows is the complete target. Linux (Ubuntu 24.04, X11) is a working host
for the container, the widgets, the painter and the software canvas; the
platform-integrated surfaces that need a desktop shell — native menus, dialogs,
IME — are Windows only and stubbed on Linux so a cross-platform application
compiles without `#[cfg]`. Tray icons (with their menus), desktop notifications
and a basic AT-SPI accessibility tree work on both.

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
| Window menu bar | yes | no (model stored) | Commands and accelerators are Windows only. |
| Context/popup menus | yes | no | `open_menu`, `menu_click`, `dismiss_menu` are stubs. |
| Tooltips | yes | no | `tooltip_visible()` returns `false`. |
| System dialogs + color window | yes | no | `show_dialog` returns `DialogId(0)`; no callback. |
| Tray icon (notification area) | yes | yes (StatusNotifier) | Icons, tooltip, click/middle/right actions, and the `TrayIcon` menu as DBusMenu (items, separators, checkmarks, submenus); selections arrive as `TrayEvent::Command`. |
| Notifications / balloons | yes | yes (freedesktop) | `notify`/`show_tray_balloon` post an `org.freedesktop.Notifications` message; needs a session bus and a notification daemon. |
| Global hotkeys | yes (`RegisterHotKey`) | yes (`XGrabKey`) | `register_hotkey` returns `false` when the chord has no keycode or another client owns it. |
| Window shortcuts | yes | yes | Same chord matching and `menu_bar_command` routing. |
| UI Automation | yes | no | Windows provider; Linux exposes the same tree through AT-SPI. |
| AT-SPI | no | yes (basic) | Root + node Accessible/Component/Action/Value served over the a11y bus; actions arrive as `Host::a11y_action`; refresh emits `StateChanged`/`PropertyChange` and `a11y_announce` sends `Announcement`. No `Text`, cache or relations yet. |
| IME composition | yes | no | Linux IME is planned via IBus/GTK IM module (P5). |
| Drag and drop | yes (OLE) | yes (XDND) | Both directions: `text/uri-list` files or plain text, with a modal drag loop. `set_system_drag_enabled(false)` keeps the in-window session. |
| Gamepad (XInput) | yes | yes (evdev) | Linux reads `/dev/input/event*`; needs the `input` group. |
| `CustomBackend` (GPU present) | yes | no | Handles are exposed on both; only Windows presents. |
| `--self-test` | full catalog (diagnostic) | 4-frame smoke | The Linux smoke is the Linux CI gate; Windows CI opens and closes normally. |
| `--a11y-dump` / `--bench` | yes (diagnostics) | not implemented | Not part of the Windows CI gate. |

## Windows-only APIs on Linux

The `WindowHandle` surface is identical on both targets. On Linux a
Windows-only call is a safe stub rather than a compile error, so application
code that wires menus or a dialog still builds and runs (it just does
nothing). The behavior is chosen to be harmless and predictable:

| Method | Returns on Linux |
|---|---|
| `tooltip_visible`, `menu_active`, `is_menu_open`, `menu_bar_installed`, `edit_active` | `false` |
| `active_menu_widget`, `active_menu_source` | `None` |
| `menu_click`, `register_notification_shortcut`, `edit_open_menu` | `false` |
| `show_dialog`, `show_color_window` | `DialogId(0)`; no `Host::dialog_finished` follows |
| `set_menu_bar`, `edit_menu_bar` | the model is stored and read back by `menu_bar()`; no native bar is drawn |
| `open_menu`, `dismiss_menu`, `dismiss_context_menu`, `end_edit`, `a11y_announce*`, `flush`, `resync_overlay` | no-op |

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
`Host::a11y_action` receives invoke/toggle/select/focus/set-value); `read_gamepad`; and
`invalidations()`, which counts damage on both targets. Notifications and tray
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

`.github/workflows/ci.yml` runs both jobs: `windows-latest` builds, tests and
opens the showcase (startup smoke); `ubuntu-latest` builds, tests and runs the
TCP-Xvfb smoke. There are no GPU tests in M8.

## What is planned

Linux parity continues in later milestones (P5), and each item is a decision,
not a promise of parity with Win32:

- IME via the **IBus/GTK IM module**.
- Native menus and dialogs via **GTK / XDG portal**.
- AT-SPI `Text`, cache and relations, and a Wayland host.
- Richer drag payloads (XDND `DragData` carries text or files).
- A built-in Vulkan presenter is re-evaluated only if an application asks; the
  current GPU story is the [`CustomBackend`](custom-backend.md) seam.

## See also

- [Architecture](../overview/architecture.md) — the platform/backend split.
- [Feature flags](feature-flags.md) — build combinations.
- [Custom GPU backends](custom-backend.md) — presenting pixels yourself.
- [Testing](testing.md) — the test matrix.

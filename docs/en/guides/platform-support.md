# Platform support

> Which operating systems run which parts of the framework, what the Linux/X11
> host supports today, and what a Windows-only API does when you call it on
> Linux.

Windows is the complete target. Linux (Ubuntu 24.04, X11) is a working host
for the container, the widgets, the painter and the software canvas; the
platform-integrated surfaces that need a desktop shell — native menus, dialogs,
tray, UI Automation, IME — are Windows only and stubbed on Linux so a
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
| Window menu bar | yes | no (model stored) | Commands and accelerators are Windows only. |
| Context/popup menus | yes | no | `open_menu`, `menu_click`, `dismiss_menu` are stubs. |
| Tooltips | yes | no | `tooltip_visible()` returns `false`. |
| System dialogs + color window | yes | no | `show_dialog` returns `DialogId(0)`; no callback. |
| Tray icon, balloons, notifications | yes | no | `set_tray_icon_at`, `notify`, `show_tray_balloon*` are stubs. |
| Global hotkeys (`RegisterHotKey`) | yes | no | `register_hotkey` returns `false`. |
| Window shortcuts | yes | no | `register_window_hotkey` returns `false`. |
| UI Automation | yes | no | Tree building is shared; the provider is Windows only. |
| AT-SPI | no | no | Planned (P5). |
| IME composition | yes | no | Linux IME is planned via IBus/GTK IM module (P5). |
| OLE drag and drop | yes | no | `start_drag` returns `false`; `files_dropped` never fires. |
| Gamepad (XInput) | yes | no | `read_gamepad` returns `None` off Windows. |
| `CustomBackend` (GPU present) | yes | no | Handles are exposed on both; only Windows presents. |
| `--self-test` | full catalog (diagnostic) | 4-frame smoke | The Linux smoke is the Linux CI gate; Windows CI opens and closes normally. |
| `--a11y-dump` / `--bench` | yes (diagnostics) | not implemented | Not part of the Windows CI gate. |

## Windows-only APIs on Linux

The `WindowHandle` surface is identical on both targets. On Linux a
Windows-only call is a safe stub rather than a compile error, so application
code that wires menus, a tray icon or a hotkey still builds and runs (it just
does nothing). The behavior is chosen to be harmless and predictable:

| Method | Returns on Linux |
|---|---|
| `tooltip_visible`, `menu_active`, `is_menu_open`, `menu_bar_installed`, `tray_icon_visible`, `hotkey_capture_active`, `edit_active` | `false` |
| `active_menu_widget`, `active_menu_source` | `None` |
| `menu_click`, `set_tray_icon_at`, `register_notification_shortcut`, `register_hotkey`, `unregister_hotkey`, `register_window_hotkey`, `unregister_window_hotkey`, `show_tray_balloon`, `show_tray_balloon_on`, `edit_open_menu` | `false` |
| `registered_hotkeys`, `registered_window_hotkeys`, `window_hotkeys`, `menu_hotkeys` | empty |
| `show_dialog`, `show_color_window` | `DialogId(0)`; no `Host::dialog_finished` follows |
| `notify` | `NotificationResult::Failed` |
| `set_menu_bar`, `edit_menu_bar` | the model is stored and read back by `menu_bar()`; no native bar is drawn |
| `open_menu`, `dismiss_menu`, `dismiss_context_menu`, `clear_window_hotkeys`, `begin_hotkey_capture`, `cancel_hotkey_capture`, `end_edit`, `a11y_refresh`, `a11y_focus`, `a11y_announce*`, `flush`, `resync_overlay` | no-op |

Two calls are real on Linux: `copy_text` writes the X11 clipboard (and returns
`true`), and `raise` restacks the window above its siblings. `invalidations()`
counts damage on both targets.

An application that needs the *result* of a Windows-only feature should gate
that feature on the target, for example with `cfg!(windows)` around a tray
menu, instead of relying on the stub's neutral return value.

## Selecting the platform

The target decides the host: `platform/mod.rs` compiles `platform/windows` or
`platform/linux`; `lib.rs` re-exports `WindowBuilder`, `WindowHandle` and
`RunResult` from whichever is active. `RunResult` is `windows::core::Result` on
Windows and `std::io::Result` on Linux.

Only the target's crates are compiled: `windows`/`windows-core` under
`cfg(windows)`, `x11rb`/`cosmic-text`/`libc` under `cfg(target_os = "linux")`.
Verify with:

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

Linux parity is a later milestone (P5), and each item is a decision, not a
promise of parity with Win32:

- IME via the **IBus/GTK IM module**.
- Native menus and dialogs via **GTK / XDG portal**.
- Tray/notifications, `XGrabKey` hotkeys, XDND drag and drop, AT-SPI, evdev
  gamepads, and a Wayland host.
- A built-in Vulkan presenter is re-evaluated only if an application asks; the
  current GPU story is the [`CustomBackend`](custom-backend.md) seam.

## See also

- [Architecture](../overview/architecture.md) — the platform/backend split.
- [Feature flags](feature-flags.md) — build combinations.
- [Custom GPU backends](custom-backend.md) — presenting pixels yourself.
- [Testing](testing.md) — the test matrix.

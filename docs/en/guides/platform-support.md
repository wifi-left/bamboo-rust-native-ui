# Windows, X11 and Wayland

Windows and X11 use the default build. For Wayland enable `wayland` on the app’s `bamboo-native-ui` dependency. The showcase forwards the same feature.

| Capability | Windows | Linux X11 | Linux Wayland |
|---|---|---|---|
| Painting | GDI or Direct2D | Software, MIT-SHM or PutImage | Software, double-buffered wl_shm |
| Scale | Per-monitor DPI | Xft.dpi or BAMBOO_UI_DPI | Integer output scale or fractional scale when available |
| Editing | Native or painted controls | Painted controls, IBus | Painted controls, XKB, text-input v3 or v1 |
| Menus and tips | Win32 | Painted popups | xdg_popup |
| Drag and drop | OLE | XDND | wl_data_device, text or file copy |
| Shortcuts | Window and global | Window and global | Window only |
| Accessibility | UI Automation | AT-SPI | AT-SPI with window-relative coordinates |
| Custom GPU presentation | Supported | Unavailable | Unavailable |

Linux notifications, tray icons and accessibility use desktop D-Bus services. File selection requires an XDG Desktop Portal. Use the `MenuBar` widget for an in-window menu on either Linux host.

## Run on Wayland

On Debian or Ubuntu, run these commands from the repository root.

```bash
sudo apt install build-essential pkg-config libxkbcommon-dev xkb-data fonts-dejavu-core
cargo run -p bamboo-native-ui-showcase --features wayland
```

- **Window fails to open.** Use a terminal in the graphical session. Check that `XDG_RUNTIME_DIR` and `WAYLAND_DISPLAY` belong to that session. A Wayland build has no automatic X11 fallback.
- **Unexpected size.** When a window spans outputs, the host takes the highest integer scale. If the compositor supports both `wp_fractional_scale_v1` and `wp_viewporter`, the preferred surface scale takes precedence. Pass logical dimensions to the framework.
- **Missing IME candidates.** Check the desktop input method, compositor text-input support, `WindowBuilder::ime(true)` and focus on the editor. Ordinary typing follows the compositor’s keyboard layout.
- **Missing cursor.** The host prefers `wp_cursor_shape_manager_v1`. Older compositors need an installed Xcursor theme.
- **Copy or shortcuts fail.** Call `copy_text` after a user input event so the host has an input serial. Arbitrary global coordinates and system-wide keyboard grabs are unavailable. `register_hotkey` returns `false`.

## Headless tests

Install the test tools and run these commands as an ordinary user. Sway refuses to run as root.

```bash
sudo apt install weston xvfb dbus sway grim wl-clipboard
bash scripts/linux-smoke.sh
bash scripts/linux-smoke.sh 99 -extension MIT-SHM
cargo build -p bamboo-native-ui-showcase --features wayland
dbus-run-session -- bash scripts/wayland-weston-smoke.sh
BAMBOO_TEST_SCALE=2 dbus-run-session -- bash scripts/wayland-weston-smoke.sh
dbus-run-session -- bash scripts/wayland-smoke.sh
```

Xvfb reads back pixels after full and partial paints. Weston checks menus, dialogs and tooltips at scales 1 and 2. Sway uses a private clipboard and virtual input devices to check typing, copy and paste, dragging text into the editor, menu dismissal, tooltips and clicks after moving between two outputs. Find the cropped screenshots under `target/wayland-smoke/` or in the configured Cargo target directory.

Check physical touch, fractional scaling and the desktop input method on the target system. On Windows start the showcase normally, confirm it stays open and close it.

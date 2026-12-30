# Bamboo Native UI

Build Windows and Linux desktop apps in Rust. Position widgets in Rust or describe the layout in XML. Your app handles messages while the framework routes input and repaints changed areas.

## Open a window

Run these commands from the repository root with a stable Rust toolchain supporting edition 2024. On Windows install the MSVC toolchain and Windows SDK. On Debian or Ubuntu install the build tools, fonts and keyboard support.

```bash
sudo apt install build-essential pkg-config fonts-dejavu-core libxkbcommon-dev xkb-data
```

| Desktop | Command | What opens |
|---|---|---|
| Windows | `cargo run -p bamboo-native-ui-showcase` | Widget catalog |
| Linux X11 | `cargo run -p bamboo-native-ui-showcase` | Input, menu and dialog demo |
| Linux Wayland | `cargo run -p bamboo-native-ui-showcase --features wayland` | The same demo on Wayland |

Linux defaults to X11. The `wayland` feature selects the backend at build time. Run that build inside a Wayland session.

## Try an XML layout

Use the first command for Windows or X11 and the second for Wayland.

```bash
cargo run -p bamboo-native-ui --example responsive --features layout-xml
cargo run -p bamboo-native-ui --example responsive --features layout-xml,wayland
```

Click **Add one** to increment the counter. Resize the window and watch the button follow half the client width, bounded between 120 and 320 logical pixels.

## Find the next step

| Goal | Guide |
|---|---|
| Build your first window | [Quick start](quickstart/index.md) |
| Position and style widgets in XML | [Layout tutorial](guides/xml-layout-authoring.md) · [Attributes and expressions](reference/xml-elements.md) |
| Compile a layout to Rust | [Compiled layouts](quickstart/06-xml-compiled.md) |
| Find widgets, events and methods | [Widget catalog](widgets/index.md) · [API](api/index.md) |
| Select a backend or investigate rendering | [Platform support](guides/platform-support.md) · [Performance](guides/performance.md) |
| Understand the implementation | [Architecture](overview/architecture.md) · [Feature flags](guides/feature-flags.md) |

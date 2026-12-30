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

The [window code](crates/native-ui/examples/responsive.rs) handles clicks and the count. The [layout](crates/native-ui/examples/responsive.buixml) controls placement, size and corner radius. Rerun the command after editing either file.

## Use the library in your project

If this checkout lives in your app’s `native-ui/` directory, add the following dependency to the app’s `Cargo.toml`. For a Wayland build use `["layout-xml", "wayland"]`.

```toml
[dependencies]
bamboo-native-ui = { path = "native-ui/crates/native-ui", features = ["layout-xml"] }
```

## Find the next step

| Goal | Guide |
|---|---|
| Build your first window | [Quick start](docs/en/quickstart/index.md) |
| Position and style widgets in XML | [Layout tutorial](docs/en/guides/xml-layout-authoring.md) · [Attributes and expressions](docs/en/reference/xml-elements.md) |
| Compile a layout to Rust | [Compiled layouts](docs/en/quickstart/06-xml-compiled.md) |
| Find widgets, events and methods | [Widget catalog](docs/en/widgets/index.md) · [API](docs/en/api/index.md) |
| Select a backend or investigate rendering | [Platform support](docs/en/guides/platform-support.md) · [Performance](docs/en/guides/performance.md) |
| Understand the implementation | [Architecture](docs/en/overview/architecture.md) · [Feature flags](docs/en/guides/feature-flags.md) |

[Documentation](docs/en/index.md) · [简体中文](README.zh-CN.md) · [Contributing](CONTRIBUTING.md)

This project uses AI-assisted development. Test your app on each target desktop. Distributed under [Apache-2.0](LICENSE). Retain the [NOTICE](NOTICE) when redistributing.

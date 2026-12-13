# Quickstart

> Thirteen tutorials that take you from an empty folder to a running window —
> first the six core steps, then seven practical recipes for layout, data,
> chrome, desktop integration, theming, text input and a player page.

The six core tutorials are linear: each builds on the previous project, but
every page repeats the commands it needs, so you can also jump to the one you
care about and copy the project state it assumes. The practical tutorials reuse
the same project and add a complete feature area.

## Terms used in these tutorials

You do not need to memorise this list. Pages 01–04 open with a short block that
defines only the terms they use, and the last column says where a term is first
explained in context.

| Term | What it means | Introduced on |
|---|---|---|
| Rust | The programming language your application and this framework are written in; its compiler checks the whole program before it runs. | 01 |
| Cargo | Rust's build tool and package manager: it creates projects, fetches dependencies, compiles them and runs the result. | 01 |
| crate | One Rust package that compiles as a unit; the framework is a library crate, and your program is a binary crate. | 01 |
| workspace | A Cargo project that groups several crates and shares one `Cargo.lock` and one `target/` build folder. | 01 |
| dependency | Another crate your crate builds on, listed under `[dependencies]` in a `Cargo.toml`. | 02 |
| feature flag | A named, optional switch inside a crate that turns extra code on when it is listed in `features = [...]`. | 02 |
| path dependency | A dependency found by a folder path on your disk, used for a local checkout you can edit. | 02 |
| git dependency | A dependency Cargo clones from a Git URL, used when you do not keep a local checkout. | 02 |
| widget | One element on the page — a button, a label, or your own bar — with a stable id, a rectangle, paint code and input handling. | 03 |
| `Host` | The trait (Rust's word for an interface) your application implements so the window can call it for paint, resize and input. | 03 |
| `Ui<M>` | The container that owns all widgets of one page and routes input to them; `M` is the message type you define. | 03 |
| message (`M`) | A value a widget returns to say what happened, such as "the button was clicked"; you define it as an `enum`. | 03 |
| event | A normalized input or window occurrence (pointer move, click, key press) delivered to `Host`; an event is not a message. | 03 |
| DIP | Device-independent pixel: 1/96 inch, which the host scales by the monitor DPI so a size looks the same on any screen. | 03 |
| dirty rectangle | A rectangle whose pixels changed and must be repainted; the framework merges them and copies only those pieces to the window. | 03 |
| layout document (`.buixml`) | An XML file that declares widget rectangles and properties instead of writing them in Rust code. | 05 |
| theme document (`.buitheme`) | An XML file of palette and theme values that is applied to the running application. | 11 |
| code generation | A build step that writes Rust source from a `.buixml` file, so the shipped program contains no XML parser. | 06 |
| proc macro | A Rust macro that runs during compilation and expands into code; `layout_xml!` is one. | 06 |

## Before you start

- **Operating system:** Windows 10/11 on x64 is the reference configuration.
  Linux/X11 runs the same tutorials through the default Linux host; the opt-in
  Wayland host (`--features wayland`) runs them too. Windows-only examples
  (native `EDIT`, UIA, shell dialogs) are called out on their pages.
- **Rust:** a stable toolchain that supports edition 2024 (Rust 1.85 or newer).
  Install it from <https://rustup.rs> and make sure the MSVC target is active:
  `rustup show`.
- **C++ build tools:** Visual Studio 2022 Build Tools with the
  **Desktop development with C++** workload, which provides `link.exe` and the
  Windows SDK.
- A terminal. The examples use PowerShell notation; the commands are the same in
  cmd.

## Core tutorials

| Page | Topic | Adds |
|---|---|---|
| [01 — Create the project](01-create-project.md) | `cargo new`, a workspace, Windows prerequisites | A compilable binary |
| [02 — Add the crate](02-add-the-crate.md) | GitHub clone, path/git dependency, feature flags, first build | The framework linked |
| [03 — First window](03-first-window.md) | `Host`, `Ui<M>`, `WindowBuilder`, paint/resize/event | A window with a label and a button |
| [04 — Custom widgets](04-custom-widgets.md) | `CustomWidget`, implementing `Widget<M>`, skin protocol | A painted bar that emits a message |
| [05 — Dynamic XML](05-xml-dynamic.md) | `.buixml` at runtime (`feature = "layout-xml"`) | Rectangles, properties and created widgets from a file, with hot reload |
| [06 — Compiled XML](06-xml-compiled.md) | Codegen CLI and `layout_xml!` (`feature = "layout-compiled"`) | The same layout as generated Rust, no parser |

## Practical tutorials

| Page | Topic | Adds |
|---|---|---|
| [07 — Layout and breakpoints](07-layout-and-breakpoints.md) | `VStack`/`HStack`/`split_h`/`grid`, `.buixml` variants and expressions | A responsive sidebar shell |
| [08 — Lists, tables and trees](08-lists-tables-trees.md) | `ListView`, `Table`, `TreeView`, XML child lists | A virtualized track browser |
| [09 — Menus, toolbars and status](09-menus-toolbars-status.md) | `MenuBar`, menu buttons, `Toolbar`, `StatusBar`, context menus | Application chrome routed by command ids |
| [10 — Dialogs, tray and hotkeys](10-dialogs-tray-hotkeys.md) | Native dialogs, tray icon, notifications, global hotkeys and capture | Desktop integration |
| [11 — Theming and images](11-theming-and-images.md) | `ThemeSettings`/`Palette`, `.buitheme` (`theme-xml`), RGBA images | Runtime theming and media assets |
| [12 — Text editing and IME](12-text-editing-and-ime.md) | Native/painted `TextEdit`, `SearchBox`, `NumberInput`, IME composition | Text input |
| [13 — Player UI](13-player-ui.md) | `CoverWall`, `PlaylistView`, `PlaybackTransport`, `WaveformSeekBar` | A media-player page |

## What you need from each page

- Pages 01 and 02 are setup; the code appears in 03.
- Page 03 is the complete reference program. Most later pages modify it.
- Pages 05 and 06 are alternative ways to position widgets. They replace the
  `ui.set_rect` calls of page 03, not the `Host` implementation.
- Pages 07–13 are independent recipes; each names the earlier page whose
  project it assumes.

## Where to go next

- [Architecture](../overview/architecture.md) for how the layers fit.
- [Design principles](../overview/design-principles.md) for the dirty-rectangle
  contract.
- [Host and window](../api/host-and-window.md) for the full `Host` and
  `WindowHandle` surface.

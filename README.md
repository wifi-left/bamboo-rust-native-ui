# Bamboo Native UI

> **AI 生成提示**
>
> 本仓库的代码、文档与测试主要由 AI 编码助手生成或在其协助下编写，可能包含
> 错误、遗漏或未经验证的实现。请在使用前自行审查与测试；作者不对因使用本项目
> 造成的任何损失负责。

A small, declarative native Windows UI framework built for Bamboo Music Player.
GDI + dirty-rectangle rendering, backend-abstracted, no egui/wgpu/WebView.

> Status: **M0 + M1 complete** (skeleton, GDI backend, window host with
> occlusion/capture/cursors, showcase with `--self-test` and `--bench`).
> See `docs/HANDOFF.md` for what is done and what comes next.

## Why

egui-style immediate mode relayouts and repaints the whole window every frame.
This framework keeps the opposite contract:

- The application computes widget rectangles; the framework only paints the
  dirty rectangles and routes normalized events.
- One persistent back buffer per window; only the dirty bounding box is blitted.
- Idle means zero paints. No periodic repaint without an explicit timer.
- Paint-path allocations are forbidden; brushes, fonts and converted images are
  cached for the lifetime of the window.

## Layout

```
native-ui/                 (this repository)
  Cargo.toml               workspace
  crates/native-ui/        the framework (bamboo-native-ui)
  crates/showcase/         all-controls demo app (bin: showcase)
  docs/
```

## Quick start

```powershell
cargo test                      # framework unit tests
cargo run -p bamboo-native-ui-showcase
cargo run -p bamboo-native-ui-showcase -- --self-test   # paints once, exits 0
cargo run -p bamboo-native-ui-showcase -- --light
```

## Using it from the player

The player references the framework by path and will become a git submodule:

```toml
bamboo-native-ui = { path = "native-ui/crates/native-ui" }
```

### Wiring it as a GitHub submodule

The player repository already tracks this repository as a submodule at
`native-ui/`. Fresh clones must use `git clone --recursive` (or
`git submodule update --init --recursive`) so the `path` dependency resolves.
Do **not** add `native-ui/` to the parent `.gitignore`: the parent must track the
gitlink, otherwise a fresh clone cannot build.

## Design

See `docs/DECISIONS.md` and `docs/API.md`.

## License

Licensed under the **Apache License, Version 2.0**. See [`LICENSE`](LICENSE) and
[`NOTICE`](NOTICE).

In short: commercial and closed-source use is allowed, but you must keep the
copyright notice and the `NOTICE` file with any distribution, and state
significant changes if you modify the source. This is attribution by notice,
not a requirement to display credit in the application UI. If you use the
framework in a project, a README or documentation credit is appreciated but not
required.

This is a permissive license, so it does not conflict with the player's own
(non-commercial) license: a combined distribution only has to keep this
project's `LICENSE` and `NOTICE` alongside the player's terms.

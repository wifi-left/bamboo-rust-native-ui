# Steps

Numbered steps with a current position and keyboard navigation.

Use **Left**, **Right**, **Home** or **End** to change steps. Navigation skips disabled steps. A check marks each step before the current one. Labels hide below 40 DIPs in height.

## Rust

```rust
use bamboo_native_ui::widgets::Steps;

let mut steps = Steps::new("steps", &["Select", "Mix", "Export"], 1, |index| index);
steps.set_step_disabled(2, true);
assert_eq!(steps.current(), Some(1));
```

## XML

```xml
<widget id="steps" type="steps" command="101" selected="1" x="0" y="0" w="300" h="56">
  <option label="Select"/>
  <option label="Mix"/>
  <option label="Export"/>
</widget>
```

## Properties and methods

| Method | Behavior |
|---|---|
| `current()` | Current zero-based index, or `None` for an empty list. |
| `set_current(index)` | Updates silently. Ignores invalid indices. |
| `set_labels(labels)` | Replaces the labels and clamps the current step. |
| `set_step_disabled(index, disabled)` | Blocks pointer, keyboard and accessibility selection. |

## Events and XML

The callback receives the step index. For a document-created control, map `command` to an application message and read `current()`. XML applies the `<option label="…"/>` children before `selected`.

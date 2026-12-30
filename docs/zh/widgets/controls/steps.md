# Steps

可用键盘切换的编号步骤条。

用**左右方向键**、**Home** 或 **End** 切换步骤。键盘导航会跳过禁用项。当前步骤之前的步骤显示对勾。高度小于 40 DIP 时只显示标记。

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

## 属性与方法

| 方法 | 说明 |
|---|---|
| `current()` | 当前步骤的零基索引，空列表返回 `None`。 |
| `set_current(index)` | 静默切换，忽略越界索引。 |
| `set_labels(labels)` | 替换标签，并将当前步骤限制在新范围内。 |
| `set_step_disabled(index, disabled)` | 禁用后阻止点击、键盘和无障碍选择。 |

## 事件与 XML

回调接收步骤索引。通过 XML 创建时，将 `command` 映射到应用消息后读取 `current()`。布局先应用 `<option label="…"/>` 子元素，再应用 `selected`。

# TagGroup

一行可独立开关的多选筛选标签。

适合短列表筛选。每个标签等宽。用左右方向键移动光标，Home 和 End 定位到首尾可用标签，空格或回车切换当前标签。

## Rust

```rust
use bamboo_native_ui::widgets::TagGroup;

let tags = TagGroup::new("tags", &["Voice", "Piano", "Guitar"], |indices| indices)
    .checked(&[0, 2]);
assert_eq!(tags.selected(), vec![0, 2]);
```

## XML

```xml
<widget id="tags" type="tag-group" command="101" x="0" y="60" w="300" h="32">
  <option label="Voice" checked="true"/>
  <option label="Piano"/>
  <option label="Guitar" disabled="true"/>
</widget>
```

## 属性与方法

| 方法 | 说明 |
|---|---|
| `selected()` | 按显示顺序返回选中索引。 |
| `set_selection(&[0, 2])` | 静默替换选择，忽略重复和越界的索引。 |
| `set_labels(labels)` | 标签变化时清空选择。 |
| `set_tag_disabled(index, disabled)` | 锁定单个标签，保留选中状态。 |

## 事件与 XML

切换后回调接收 `Vec<usize>`。通过 XML 创建时，在命令处理函数中读取 `selected()`。每个 `<option>` 都需要非空的 `label`。`checked` 和 `disabled` 默认为 `false`。

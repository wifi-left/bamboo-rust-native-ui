# TagGroup

A row of independent multi-select filters.

Use a tag group for a short list of filters. Each tag gets the same width. Left and Right move the cursor, Home and End jump to the first or last enabled tag, and Space or Enter toggles the current tag.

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

## Properties and methods

| Method | Behavior |
|---|---|
| `selected()` | Checked indices in display order. |
| `set_selection(&[0, 2])` | Replaces the selection silently and ignores duplicates or unknown indices. |
| `set_labels(labels)` | Clears the selection when labels change. |
| `set_tag_disabled(index, disabled)` | Locks one tag without changing its checked state. |

## Events and XML

The callback receives a `Vec<usize>` after each toggle. For a document-created group, read `selected()` in the command handler. Each `<option>` needs a nonempty `label`. Both `checked` and `disabled` default to `false`.

# Lay out a counter in XML

Run the first command on Windows or X11. Use the second on Wayland.

```bash
cargo run -p bamboo-native-ui --example responsive --features layout-xml
cargo run -p bamboo-native-ui --example responsive --features layout-xml,wayland
```

Open `crates/native-ui/examples/responsive.buixml`. Change the maximum width from `320` to `240`, run the example again and widen the window.

```xml
<layouts version="1">
  <const name="pad" value="16"/>
  <layout id="base">
    <widget id="status" x="pad" y="pad" right="pad" h="28"/>
    <widget id="count" x="pad" y="56" w="clamp(120,round(50%),320)"
            h="floor(min(48,max(36,25%)))" radius="medium"/>
  </layout>
</layouts>
```

## Read the layout

1. `pad` is a document constant. Setting `x` and `right` gives `status` a 16-pixel margin on both sides.
2. The button takes half the client width, rounded to the nearest integer and bounded between 120 and 320. Client widths of 200, 481 and 800 give button widths of 120, 241 and 320.
3. In `h`, `25%` uses the client height. `min` and `max` bound the result between 36 and 48. `floor` rounds it down.

Choose two horizontal attributes from `x`, `right` and `w`, then two vertical attributes from `y`, `bottom` and `h`. The right and bottom values are margins. See the [attribute reference](../reference/xml-elements.md).

## Connect the layout to Rust

Read `responsive.rs` in the same directory in this order.

1. `Counter::new` adds the widgets to `Ui` with matching IDs. It parses the XML once.
2. `resize` calls `apply_layout` with the client size and palette. The dimensions are already in logical pixels.
3. `event` routes input to `Ui`, drains button messages, updates the count and flushes damage.
4. `paint` fills each background region in `ctx.dirty` and calls `ui.paint(ctx)`.

## Choose a loading strategy

| Goal | Approach |
|---|---|
| Bundle the XML | Use `layout-xml` and `include_str!`. Rebuild after editing the file |
| Reload at runtime | Read from disk. Replace the old document only after parsing and applying succeed. See [dynamic loading](../quickstart/05-xml-dynamic.md) |
| Generate Rust at build time | Enable `layout-compiled` and use `layout_xml!` or the CLI. See [compiled layouts](../quickstart/06-xml-compiled.md) |

## Extend the example

- For breakpoints, keep one base `layout` with zero minimums. Add variants with `min-width` or `min-height`. Among those that fit, the largest minimum width wins, then the largest minimum height.
- To create controls in XML, install a `WidgetRegistry` and use attributes such as `type="button" command="101"`. Keep the type, command, parent and initial content consistent across variants.
- For `xml.id.unknown-widget`, check the ID and registry. For `xml.expr.syntax`, check parentheses, argument counts and percent signs. Constants may reference only earlier constants.
- Geometry functions work in both modes. Use `rust:` only in trusted compiled inputs.

## Custom widgets { #custom-widgets }

Register a factory with `WidgetRegistry::register` before applying a document that creates your widget. Use a stable `type` name and keep the same `id` across breakpoints. Map commands to application messages in Rust. See [widget creation](../api/widget-registry-and-creation.md) and the [custom widget example](../widgets/custom/custom-widget.md).

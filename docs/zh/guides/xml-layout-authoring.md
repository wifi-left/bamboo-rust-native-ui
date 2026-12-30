# 用 XML 布局一个计数器

先运行示例。第一条命令适用于 Windows 或 X11，第二条适用于 Wayland。

```bash
cargo run -p bamboo-native-ui --example responsive --features layout-xml
cargo run -p bamboo-native-ui --example responsive --features layout-xml,wayland
```

打开 `crates/native-ui/examples/responsive.buixml`。把按钮宽度上限 `320` 改成 `240`，重新运行，在宽窗口中观察结果。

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

## 读懂这个布局

1. `pad` 是整个文件共享的常量。`status` 同时指定 `x` 和 `right`，左右各留 16 个逻辑像素。
2. `count` 的宽度取窗口内容区的一半，四舍五入后限制在 120 到 320 之间。内容区宽度为 200、481、800 时，按钮宽度分别是 120、241、320。
3. `h` 中的 `25%` 按高度计算。`min` 和 `max` 把按钮高度限制为 36 到 48，`floor` 向下取整。

每个方向选两个属性。横向从 `x`、`right`、`w` 中选，纵向从 `y`、`bottom`、`h` 中选。`right` 和 `bottom` 表示距边缘的距离。完整规则见[属性表](../reference/xml-elements.md)。

## 把布局接到 Rust

打开同目录的 `responsive.rs`，按以下顺序阅读。

1. `Counter::new` 用 `Ui::add` 添加控件，控件 ID 与 XML 一致。`LayoutDocument::parse` 只在加载时调用一次。
2. `resize` 把当前内容尺寸和调色板传给 `apply_layout`。输入宽高已经是逻辑像素，无需再乘 DPI 比例。
3. `event` 把输入交给 `Ui`，取出按钮消息，更新计数并调用 `flush_damage`。
4. `paint` 先填充 `ctx.dirty` 里的背景，再调用 `ui.paint(ctx)`。

## 选择加载方式

| 目标 | 做法 |
|---|---|
| 随程序打包 XML | 使用 `layout-xml` 和 `include_str!`。修改后重新构建 |
| 运行时替换布局 | 从磁盘读文本，解析并应用成功后再替换当前文档。出错时保留原布局。参见[动态加载](../quickstart/05-xml-dynamic.md) |
| 构建时生成 Rust | 开启 `layout-compiled`，使用 `layout_xml!` 或命令行生成器。参见[编译教程](../quickstart/06-xml-compiled.md) |

## 扩展示例

- 需要不同的排布时，保留一个没有最小尺寸的基础 `layout`，再增加带 `min-width` 或 `min-height` 的变体。符合条件时先选最小宽度最大的变体，再比较最小高度。
- 要从 XML 创建控件，先在 Rust 安装 `WidgetRegistry`，再写 `type="button" command="101"`。同一控件在各变体中的类型、命令、父级和初始内容要一致。
- 遇到 `xml.id.unknown-widget`，检查 ID 或注册表。遇到 `xml.expr.syntax`，检查括号、参数个数和百分号。常量只能引用之前声明的常量。
- 几何函数在两种模式中都可用。`rust:` 只适用于受信任的编译输入。

## 自定义控件 { #custom-widgets }

先用 `WidgetRegistry::register` 注册工厂，再应用会创建该控件的 XML 文档。为 `type` 选一个固定名称，各布局变体共用相同的 `id`。在 Rust 中把命令编号映射到应用消息。参见[控件注册与创建](../api/widget-registry-and-creation.md)和[自定义控件示例](../widgets/custom/custom-widget.md)。

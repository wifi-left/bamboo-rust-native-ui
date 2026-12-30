# LevelMeter

带峰值标记的分段仪表。

显示归一化信号或占比。最后一个点亮的分段按比例填充。宽度不足时自动减少显示段数。设置 `WidgetProps::expose(true)` 可向屏幕阅读器提供百分比。

## Rust

```rust
use bamboo_native_ui::widgets::LevelMeter;

let mut meter = LevelMeter::new("level", 0.5).segments(16).peak(0.75);
meter.set_value(0.625);
assert_eq!(meter.segment_count(), 16);
```

## XML

```xml
<widget id="level" type="level-meter" value="0.5" segments="16" peak="0.75"
        x="0" y="100" w="300" h="20"/>
```

## 属性与方法

| 方法 | 说明 |
|---|---|
| `value_now() / set_value(value)` | 范围为 `0..=1`，加入界面后可用 `Ui::set_value` 更新。 |
| `segments(count) / set_segments(count)` | 段数范围为 1 到 128，默认 20。 |
| `peak(value) / set_peak(Some(value))` | 设置归一化峰值标记，`set_peak(None)` 可移除标记。 |

## 事件与 XML

仪表不处理输入事件，无需命令。应用控制峰值保持和衰减。XML 支持 `value`、1 到 128 的整数 `segments`，以及可选的 `peak`（0 到 1）。

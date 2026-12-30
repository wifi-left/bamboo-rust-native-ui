# LevelMeter

Segmented level display with a peak marker.

Display a normalized signal or fraction. The last active segment fills proportionally. The widget reduces the visible segment count on narrow layouts. Enable `WidgetProps::expose(true)` for screen readers.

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

## Properties and methods

| Method | Behavior |
|---|---|
| `value_now() / set_value(value)` | Level in `0..=1`. Update an installed meter with `Ui::set_value`. |
| `segments(count) / set_segments(count)` | Requested count from 1 to 128. Defaults to 20. |
| `peak(value) / set_peak(Some(value))` | Sets a normalized marker. `set_peak(None)` removes it. |

## Events and XML

This display has no input events and needs no command. The application controls peak hold and decay. XML accepts `value`, an integer `segments` from 1 to 128 and an optional `peak` from 0 to 1.

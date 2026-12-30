// SPDX-License-Identifier: Apache-2.0

//! Wayland sends evdev codes. Only the XKB API takes the extra eight.
use std::fs::File;
use std::os::unix::fs::FileExt;
use std::time::{Duration, Instant};

use xkbcommon::xkb::{self, compose};

use super::{KeyCode, wire_key};

pub(super) struct Layout {
    state: xkb::State,
    map: xkb::Keymap,
    compose: Option<compose::State>,
    mods: [xkb::ModIndex; 4],
}

impl Layout {
    pub fn read(file: File, size: u32) -> Option<Self> {
        if !(1..=16 * 1024 * 1024).contains(&size) {
            return None;
        }
        let mut bytes = vec![0; size as usize];
        file.read_exact_at(&mut bytes, 0).ok()?;
        if bytes.last() == Some(&0) {
            bytes.pop();
        }
        let context = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
        let map = xkb::Keymap::new_from_string(
            &context,
            String::from_utf8(bytes).ok()?,
            xkb::KEYMAP_FORMAT_TEXT_V1,
            xkb::KEYMAP_COMPILE_NO_FLAGS,
        )?;
        Some(Self::new(&context, map))
    }

    fn new(context: &xkb::Context, map: xkb::Keymap) -> Self {
        let locale = ["LC_ALL", "LC_CTYPE", "LANG"]
            .into_iter()
            .filter_map(std::env::var_os)
            .find(|v| !v.is_empty())
            .unwrap_or_else(|| "C".into());
        let compose = compose::Table::new_from_locale(context, &locale, compose::COMPILE_NO_FLAGS)
            .ok()
            .map(|t| compose::State::new(&t, compose::STATE_NO_FLAGS));
        let mods = [
            xkb::MOD_NAME_SHIFT,
            xkb::MOD_NAME_CTRL,
            xkb::MOD_NAME_ALT,
            xkb::MOD_NAME_LOGO,
        ]
        .map(|name| map.mod_get_index(name));
        Self {
            state: xkb::State::new(&map),
            map,
            compose,
            mods,
        }
    }

    pub fn update(&mut self, down: u32, latched: u32, locked: u32, group: u32) -> u32 {
        self.state.update_mask(down, latched, locked, 0, 0, group);
        // Normalize compositor-specific indices for the host's shortcut masks.
        let mut mask = 0;
        for (index, bit) in self.mods.into_iter().zip([1, 4, 8, 64]) {
            if self
                .state
                .mod_index_is_active(index, xkb::STATE_MODS_EFFECTIVE)
            {
                mask |= bit;
            }
        }
        mask
    }

    pub fn reset_compose(&mut self) {
        if let Some(compose) = &mut self.compose {
            compose.reset();
        }
    }

    pub fn repeats(&self, evdev: u32) -> bool {
        self.map
            .key_repeats(xkb::Keycode::new(evdev.saturating_add(8)))
    }

    pub fn key(&mut self, evdev: u32, typing: bool) -> Option<(KeyCode, Option<char>)> {
        let key = xkb::Keycode::new(evdev.checked_add(8)?);
        let symbol = self.state.key_get_one_sym(key);
        let mut ch = char::from_u32(self.state.key_get_utf32(key)).filter(|c| !c.is_control());
        // Resolve shortcuts at the unshifted level, even under Ctrl or AltGr.
        let group = self.state.key_get_layout(key);
        let base = self
            .map
            .key_get_syms_by_level(key, group, 0)
            .first()
            .and_then(|sym| char::from_u32(xkb::keysym_to_utf32(*sym)));
        let code = match base {
            Some(c) if c.is_ascii_alphanumeric() => KeyCode::from_vk(c.to_ascii_uppercase() as u16),
            _ => super::key_code(evdev).or_else(|| ch.map(|_| KeyCode::Other(0)))?,
        };
        if typing && let Some(compose) = &mut self.compose {
            compose.feed(symbol);
            match compose.status() {
                compose::Status::Composing => ch = None,
                compose::Status::Composed => {
                    ch = compose.utf8().and_then(|s| s.chars().next());
                    compose.reset();
                }
                compose::Status::Cancelled => {
                    compose.reset();
                    ch = None;
                }
                compose::Status::Nothing => {}
            }
        }
        Some((code, ch))
    }
}

pub(super) fn translate(
    layout: &mut Option<Layout>,
    evdev: u32,
    shift: bool,
    typing: bool,
) -> Option<(KeyCode, Option<char>)> {
    match layout {
        Some(layout) => layout.key(evdev, typing),
        None => wire_key(evdev, shift),
    }
}

#[derive(Default)]
pub(super) struct Repeat {
    delay: Duration,
    period: Option<Duration>,
    active: Option<(u32, Instant)>,
}

impl Repeat {
    pub fn configure(&mut self, rate: i32, delay: i32) {
        self.cancel();
        self.delay = Duration::from_millis(delay.max(0) as u64);
        self.period = (rate > 0).then(|| Duration::from_secs(1) / rate.min(1000) as u32);
    }

    pub fn press(&mut self, evdev: u32, now: Instant) {
        self.active = self.period.map(|_| (evdev, now + self.delay));
    }

    pub fn release(&mut self, evdev: u32) {
        if self.active.is_some_and(|(key, _)| key == evdev) {
            self.cancel();
        }
    }

    pub fn cancel(&mut self) {
        self.active = None;
    }

    pub fn deadline(&self) -> Option<Instant> {
        self.active.map(|(_, at)| at)
    }

    pub fn tick(&mut self, now: Instant) -> Option<u32> {
        let (key, at) = self.active?;
        if now < at {
            return None;
        }
        // Avoid flooding the application after a delayed paint.
        self.active = Some((key, now + self.period?));
        Some(key)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compositor_layout_controls_shortcuts_characters_and_caps_lock() {
        let context = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
        let map =
            xkb::Keymap::new_from_names(&context, "evdev", "pc105", "us,de", "", None, 0).unwrap();
        let caps = 1 << map.mod_get_index(xkb::MOD_NAME_CAPS);
        let mut layout = Layout::new(&context, map);
        assert_eq!(layout.key(21, true), Some((KeyCode::Letter(24), Some('y'))));
        layout.update(0, 0, caps, 1);
        assert_eq!(layout.key(21, true), Some((KeyCode::Letter(25), Some('Z'))));
        assert_eq!(layout.key(1, false), Some((KeyCode::Escape, None)));
        assert!(layout.repeats(14));
        assert!(!layout.repeats(42));
    }

    #[test]
    fn repeat_respects_delay_disable_and_key_release() {
        let mut repeat = Repeat::default();
        let start = Instant::now();
        repeat.configure(25, 300);
        repeat.press(14, start);
        repeat.release(15);
        let first = start + Duration::from_millis(300);
        assert_eq!(repeat.tick(start), None);
        assert_eq!(repeat.tick(first), Some(14));
        assert_eq!(repeat.deadline(), Some(first + Duration::from_millis(40)));
        repeat.release(14);
        assert_eq!(repeat.deadline(), None);
        repeat.configure(0, 0);
        repeat.press(30, first);
        assert_eq!(repeat.tick(first), None);
    }
}

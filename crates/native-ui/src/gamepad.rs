// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 wifi-left

//! Gamepad input mapped to the keyboard events focus navigation consumes.
//!
//! A pad is polled by the host (XInput, 33 ms is plenty for menus) and the
//! changes become ordinary [`KeyEvent`]s: the D-pad or left stick presses the
//! arrow keys, **A** is Enter, **B** is Escape, **RB** is Tab, **LB** is
//! Shift+Tab, **Y** opens the focus's context menu (Shift+F10) and **X** is
//! Space. The application forwards the keys to [`crate::Ui::pad_key`] (or
//! [`crate::Ui::key`]), so a page written for the keyboard works without a
//! second input model; `pad_key` also raises the Windows on-screen keyboard
//! when a pad opens a text field.
//!
//! Held directions repeat (400 ms delay, then every 90 ms) so a long list
//! scrolls without re-tapping. The mapping is pure and tested without hardware;
//! [`read_state`] is the only platform call.

use crate::event::{KeyCode, KeyEvent};
use std::time::{Duration, Instant};

/// Button bits (the XInput `wButtons` layout).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PadButtons(pub u16);

impl PadButtons {
    pub const DPAD_UP: u16 = 0x0001;
    pub const DPAD_DOWN: u16 = 0x0002;
    pub const DPAD_LEFT: u16 = 0x0004;
    pub const DPAD_RIGHT: u16 = 0x0008;
    pub const START: u16 = 0x0010;
    pub const BACK: u16 = 0x0020;
    pub const LEFT_THUMB: u16 = 0x0040;
    pub const RIGHT_THUMB: u16 = 0x0080;
    pub const LEFT_SHOULDER: u16 = 0x0100;
    pub const RIGHT_SHOULDER: u16 = 0x0200;
    pub const A: u16 = 0x1000;
    pub const B: u16 = 0x2000;
    pub const X: u16 = 0x4000;
    pub const Y: u16 = 0x8000;

    pub fn contains(self, bit: u16) -> bool {
        self.0 & bit != 0
    }

    /// Bits pressed in `self` but not in `previous`.
    pub fn pressed_since(self, previous: PadButtons) -> PadButtons {
        PadButtons(self.0 & !previous.0)
    }
}

/// One pad sample: buttons, both sticks (-1.0..=1.0, y up) and triggers.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PadState {
    pub buttons: PadButtons,
    pub left_stick: (f32, f32),
    pub right_stick: (f32, f32),
    pub left_trigger: u8,
    pub right_trigger: u8,
}

/// Analog dead zone for a stick to count as a direction.
const STICK_THRESHOLD: f32 = 0.55;
/// A held direction fires on press, then after this delay…
const REPEAT_DELAY: Duration = Duration::from_millis(400);
/// …and then this often.
const REPEAT_INTERVAL: Duration = Duration::from_millis(90);

/// One slot's polling state: the previous buttons and the direction repeat.
pub struct Gamepad {
    slot: u32,
    /// The application switch: a disabled pad is polled but emits nothing.
    enabled: bool,
    previous: PadButtons,
    direction: Option<KeyCode>,
    next_repeat: Option<Instant>,
}

impl Gamepad {
    pub fn new(slot: u32) -> Self {
        Self {
            slot: slot.min(3),
            enabled: true,
            previous: PadButtons::default(),
            direction: None,
            next_repeat: None,
        }
    }

    pub fn slot(&self) -> u32 {
        self.slot
    }

    /// Application switch for the whole gamepad layer. Disabling it drops the
    /// held-direction state, so re-enabling never resumes a stale repeat.
    pub fn set_enabled(&mut self, enabled: bool) {
        if self.enabled != enabled {
            self.enabled = enabled;
            self.reset();
        }
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    /// Forget the held state (window deactivated, pad unplugged, disabled).
    /// The next press always fires immediately instead of resuming a repeat.
    pub fn reset(&mut self) {
        self.previous = PadButtons::default();
        self.direction = None;
        self.next_repeat = None;
    }

    /// Read the pad and translate the change since the last update. `active`
    /// is the window's focus state: a background window never receives pad
    /// navigation (the same contract as a console dashboard).
    pub fn poll(&mut self, now: Instant, active: bool) -> Vec<KeyEvent> {
        if !self.enabled || !active {
            self.reset();
            return Vec::new();
        }
        match read_state(self.slot) {
            Some(state) => self.update(state, now),
            None => {
                self.reset();
                Vec::new()
            }
        }
    }

    /// Translate one sample (the pure half of [`Gamepad::poll`]).
    pub fn update(&mut self, state: PadState, now: Instant) -> Vec<KeyEvent> {
        let mut keys = Vec::new();
        let pressed = state.buttons.pressed_since(self.previous);
        self.previous = state.buttons;
        // Face/shoulder buttons are edge-triggered.
        for (bit, code, shift) in [
            (PadButtons::A, KeyCode::Enter, false),
            (PadButtons::START, KeyCode::Enter, false),
            (PadButtons::B, KeyCode::Escape, false),
            (PadButtons::BACK, KeyCode::Escape, false),
            (PadButtons::X, KeyCode::Space, false),
            (PadButtons::Y, KeyCode::Function(10), true),
            (PadButtons::RIGHT_SHOULDER, KeyCode::Tab, false),
            (PadButtons::LEFT_SHOULDER, KeyCode::Tab, true),
        ] {
            if pressed.contains(bit) {
                keys.push(key(code, shift));
            }
        }
        // A direction is held, not tapped: repeat while it stays the same.
        let direction = direction_of(state);
        if direction != self.direction {
            self.direction = direction;
            match direction {
                Some(code) => {
                    keys.push(key(code, false));
                    self.next_repeat = Some(now + REPEAT_DELAY);
                }
                None => self.next_repeat = None,
            }
        } else if let (Some(code), Some(next)) = (direction, self.next_repeat)
            && now >= next
        {
            keys.push(key(code, false));
            self.next_repeat = Some(next + REPEAT_INTERVAL);
        }
        keys
    }
}

/// The dominant direction of the D-pad or left stick, if any.
fn direction_of(state: PadState) -> Option<KeyCode> {
    let buttons = state.buttons;
    if buttons.contains(PadButtons::DPAD_UP) {
        return Some(KeyCode::Up);
    }
    if buttons.contains(PadButtons::DPAD_DOWN) {
        return Some(KeyCode::Down);
    }
    if buttons.contains(PadButtons::DPAD_LEFT) {
        return Some(KeyCode::Left);
    }
    if buttons.contains(PadButtons::DPAD_RIGHT) {
        return Some(KeyCode::Right);
    }
    let (x, y) = state.left_stick;
    if x.abs() < STICK_THRESHOLD && y.abs() < STICK_THRESHOLD {
        return None;
    }
    Some(if x.abs() >= y.abs() {
        if x < 0.0 {
            KeyCode::Left
        } else {
            KeyCode::Right
        }
    } else if y < 0.0 {
        // XInput y grows upward, the keyboard's Down is negative y.
        KeyCode::Down
    } else {
        KeyCode::Up
    })
}

fn key(code: KeyCode, shift: bool) -> KeyEvent {
    KeyEvent {
        code,
        vk: 0,
        ctrl: false,
        shift,
        alt: false,
        repeat: false,
    }
}

/// Read one pad slot. `None` means no controller is connected or readable.
///
/// Windows polls XInput; Linux reads the evdev `event*` nodes directly
/// (`/dev/input` must be readable, which needs the `input` group on most
/// distributions). Both report the same XInput-shaped [`PadState`].
#[cfg(any(windows, target_os = "linux"))]
pub fn read_state(slot: u32) -> Option<PadState> {
    #[cfg(windows)]
    {
        use windows::Win32::UI::Input::XboxController::{XInputGetState, XINPUT_STATE};
        let mut state = XINPUT_STATE::default();
        // ERROR_SUCCESS is zero; anything else is "not connected".
        if unsafe { XInputGetState(slot.min(3), &mut state) } != 0 {
            return None;
        }
        let pad = state.Gamepad;
        Some(PadState {
            buttons: PadButtons(pad.wButtons.0),
            left_stick: (
                pad.sThumbLX as f32 / 32768.0,
                pad.sThumbLY as f32 / 32768.0,
            ),
            right_stick: (
                pad.sThumbRX as f32 / 32768.0,
                pad.sThumbRY as f32 / 32768.0,
            ),
            left_trigger: pad.bLeftTrigger,
            right_trigger: pad.bRightTrigger,
        })
    }
    #[cfg(target_os = "linux")]
    {
        linux_pad::read_state(slot)
    }
}

#[cfg(not(any(windows, target_os = "linux")))]
pub fn read_state(_slot: u32) -> Option<PadState> {
    None
}

/// Linux evdev gamepad polling. A pad is any readable `/dev/input/event*`
/// node that advertises the standard gamepad buttons; the nodes are sorted by
/// name and `slot` picks one, so four pads map to four stable slots. Each slot
/// keeps an open file descriptor and applies the queued `input_event`s to the
/// previous snapshot; a device that disappears is dropped and re-scanned after
/// a short backoff.
#[cfg(target_os = "linux")]
mod linux_pad {
    use super::{PadButtons, PadState};
    use std::fs::{File, OpenOptions};
    use std::io::Read;
    use std::os::unix::fs::OpenOptionsExt;
    use std::os::unix::io::AsRawFd;
    use std::sync::{Mutex, OnceLock};
    use std::time::{Duration, Instant};

    const EV_KEY: u16 = 1;
    const EV_ABS: u16 = 3;

    const BTN_SOUTH: u16 = 0x130;
    const BTN_EAST: u16 = 0x131;
    const BTN_NORTH: u16 = 0x133;
    const BTN_WEST: u16 = 0x134;
    const BTN_TL: u16 = 0x136;
    const BTN_TR: u16 = 0x137;
    const BTN_SELECT: u16 = 0x13a;
    const BTN_START: u16 = 0x13b;
    const BTN_THUMBL: u16 = 0x13d;
    const BTN_THUMBR: u16 = 0x13e;
    const BTN_DPAD_UP: u16 = 0x220;
    const BTN_DPAD_DOWN: u16 = 0x221;
    const BTN_DPAD_LEFT: u16 = 0x222;
    const BTN_DPAD_RIGHT: u16 = 0x223;

    const ABS_X: u16 = 0x00;
    const ABS_Y: u16 = 0x01;
    const ABS_Z: u16 = 0x02;
    const ABS_RX: u16 = 0x03;
    const ABS_RY: u16 = 0x04;
    const ABS_RZ: u16 = 0x05;
    const ABS_GAS: u16 = 0x09;
    const ABS_BRAKE: u16 = 0x0a;
    const ABS_HAT0X: u16 = 0x10;
    const ABS_HAT0Y: u16 = 0x11;

    const IOC_READ: u32 = 2;

    fn ioc(dir: u32, kind: u32, nr: u32, size: u32) -> libc::c_ulong {
        ((dir as libc::c_ulong) << 30)
            | ((size as libc::c_ulong) << 16)
            | ((kind as libc::c_ulong) << 8)
            | nr as libc::c_ulong
    }

    fn evio_cgbit(effect: u16) -> libc::c_ulong {
        ioc(IOC_READ, b'E' as u32, 0x20 + effect as u32, 96)
    }

    fn evio_cgabs(abs: u16) -> libc::c_ulong {
        ioc(
            IOC_READ,
            b'E' as u32,
            0x40 + abs as u32,
            std::mem::size_of::<libc::input_absinfo>() as u32,
        )
    }

    fn abs_range(fd: i32, code: u16) -> (i32, i32) {
        let mut info: libc::input_absinfo = unsafe { std::mem::zeroed() };
        let result = unsafe { libc::ioctl(fd, evio_cgabs(code), &mut info) };
        if result < 0 || info.maximum <= info.minimum {
            (-32768, 32767)
        } else {
            (info.minimum, info.maximum)
        }
    }

    fn supports_gamepad(fd: i32) -> bool {
        let mut bits = [0u8; 96];
        let result = unsafe { libc::ioctl(fd, evio_cgbit(EV_KEY), bits.as_mut_ptr()) };
        if result < 0 {
            return false;
        }
        let pressed = |code: u16| {
            let byte = (code as usize) / 8;
            byte < bits.len() && bits[byte] & (1 << (code % 8)) != 0
        };
        pressed(BTN_SOUTH) || pressed(BTN_EAST)
    }

    fn normalize(value: i32, (min, max): (i32, i32)) -> f32 {
        let span = (max - min) as f32;
        if span <= 0.0 {
            return 0.0;
        }
        ((value - min) as f32 / span) * 2.0 - 1.0
    }

    fn trigger(value: i32, (min, max): (i32, i32)) -> u8 {
        let span = (max - min) as f32;
        if span <= 0.0 {
            return 0;
        }
        (((value - min) as f32 / span) * 255.0).clamp(0.0, 255.0) as u8
    }

    struct Pad {
        file: File,
        state: PadState,
        sticks: [(i32, i32); 4],
        triggers: [(i32, i32); 2],
    }

    impl Pad {
        fn open(path: &std::path::Path) -> Option<Self> {
            let file = OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NONBLOCK)
                .open(path)
                .ok()?;
            let fd = file.as_raw_fd();
            if !supports_gamepad(fd) {
                return None;
            }
            Some(Self {
                file,
                state: PadState::default(),
                sticks: [
                    abs_range(fd, ABS_X),
                    abs_range(fd, ABS_Y),
                    abs_range(fd, ABS_RX),
                    abs_range(fd, ABS_RY),
                ],
                triggers: [abs_range(fd, ABS_Z), abs_range(fd, ABS_RZ)],
            })
        }

        fn poll(&mut self) -> Option<PadState> {
            let size = std::mem::size_of::<libc::input_event>();
            let mut bytes = vec![0u8; size];
            loop {
                match self.file.read(&mut bytes) {
                    Ok(n) if n == size => {
                        let event = unsafe {
                            std::ptr::read_unaligned(bytes.as_ptr() as *const libc::input_event)
                        };
                        self.apply(&event);
                    }
                    Ok(_) => break,
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => break,
                    Err(_) => return None,
                }
            }
            Some(self.state)
        }

        fn apply(&mut self, event: &libc::input_event) {
            match event.type_ {
                EV_KEY => self.key(event.code, event.value != 0),
                EV_ABS => self.absolute(event.code, event.value),
                _ => {}
            }
        }

        fn key(&mut self, code: u16, pressed: bool) {
            let bit = match code {
                BTN_SOUTH => PadButtons::A,
                BTN_EAST => PadButtons::B,
                BTN_NORTH => PadButtons::Y,
                BTN_WEST => PadButtons::X,
                BTN_TL => PadButtons::LEFT_SHOULDER,
                BTN_TR => PadButtons::RIGHT_SHOULDER,
                BTN_SELECT => PadButtons::BACK,
                BTN_START => PadButtons::START,
                BTN_THUMBL => PadButtons::LEFT_THUMB,
                BTN_THUMBR => PadButtons::RIGHT_THUMB,
                BTN_DPAD_UP => PadButtons::DPAD_UP,
                BTN_DPAD_DOWN => PadButtons::DPAD_DOWN,
                BTN_DPAD_LEFT => PadButtons::DPAD_LEFT,
                BTN_DPAD_RIGHT => PadButtons::DPAD_RIGHT,
                _ => return,
            };
            if pressed {
                self.state.buttons.0 |= bit;
            } else {
                self.state.buttons.0 &= !bit;
            }
        }

        fn absolute(&mut self, code: u16, value: i32) {
            match code {
                ABS_X => self.state.left_stick.0 = normalize(value, self.sticks[0]).clamp(-1.0, 1.0),
                // evdev y grows downward; `PadState` y grows upward.
                ABS_Y => self.state.left_stick.1 = -normalize(value, self.sticks[1]).clamp(-1.0, 1.0),
                ABS_RX => self.state.right_stick.0 = normalize(value, self.sticks[2]).clamp(-1.0, 1.0),
                ABS_RY => self.state.right_stick.1 = -normalize(value, self.sticks[3]).clamp(-1.0, 1.0),
                ABS_Z | ABS_GAS => {
                    self.state.left_trigger = trigger(value, self.triggers[0])
                }
                ABS_RZ | ABS_BRAKE => {
                    self.state.right_trigger = trigger(value, self.triggers[1])
                }
                ABS_HAT0X => {
                    let (left, right) = (PadButtons::DPAD_LEFT, PadButtons::DPAD_RIGHT);
                    self.hat(left, right, value);
                }
                ABS_HAT0Y => {
                    let (up, down) = (PadButtons::DPAD_UP, PadButtons::DPAD_DOWN);
                    self.hat(up, down, value);
                }
                _ => {}
            }
        }

        fn hat(&mut self, negative: u16, positive: u16, value: i32) {
            set_bit(&mut self.state.buttons, negative, value < 0);
            set_bit(&mut self.state.buttons, positive, value > 0);
        }
    }

    fn set_bit(buttons: &mut PadButtons, bit: u16, pressed: bool) {
        if pressed {
            buttons.0 |= bit;
        } else {
            buttons.0 &= !bit;
        }
    }

    struct Cache {
        slots: [Option<Pad>; 4],
        retry_at: Instant,
    }

    static PADS: OnceLock<Mutex<Cache>> = OnceLock::new();

    /// Scan `/dev/input/event*` sorted by name and open the `index`-th pad.
    fn open_slot(index: usize) -> Option<Pad> {
        let mut paths: Vec<_> = std::fs::read_dir("/dev/input")
            .ok()?
            .filter_map(|entry| entry.ok().map(|entry| entry.path()))
            .filter(|path| {
                path.file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.starts_with("event"))
            })
            .collect();
        paths.sort();
        paths.into_iter().nth(index).and_then(|path| Pad::open(&path))
    }

    pub(super) fn read_state(slot: u32) -> Option<PadState> {
        let cache = PADS.get_or_init(|| {
            Mutex::new(Cache {
                slots: [None, None, None, None],
                retry_at: Instant::now(),
            })
        });
        let mut cache = cache.lock().ok()?;
        let index = slot.min(3) as usize;
        if cache.slots[index].is_none() {
            if Instant::now() < cache.retry_at {
                return None;
            }
            cache.slots[index] = open_slot(index);
            if cache.slots[index].is_none() {
                cache.retry_at = Instant::now() + Duration::from_secs(2);
                return None;
            }
        }
        match cache.slots[index].as_mut()?.poll() {
            Some(state) => Some(state),
            None => {
                // Unplugged or unreadable: drop it so the next call rescans.
                cache.slots[index] = None;
                cache.retry_at = Instant::now() + Duration::from_secs(2);
                None
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn sticks_map_their_range_to_minus_one_plus_one() {
            assert!(normalize(0, (-32768, 32767)).abs() < 0.001);
            assert!(normalize(-32768, (-32768, 32767)) <= -0.99);
            assert!(normalize(32767, (-32768, 32767)) >= 0.99);
            assert_eq!(normalize(5, (10, 10)), 0.0);
        }

        #[test]
        fn triggers_map_to_a_byte() {
            assert_eq!(trigger(0, (0, 255)), 0);
            assert_eq!(trigger(255, (0, 255)), 255);
            assert_eq!(trigger(128, (0, 255)), 128);
            assert_eq!(trigger(50, (100, 0)), 0);
        }

        #[test]
        fn hats_set_and_clear_directions() {
            let mut buttons = PadButtons::default();
            set_bit(&mut buttons, PadButtons::DPAD_UP, true);
            set_bit(&mut buttons, PadButtons::DPAD_LEFT, true);
            assert!(buttons.contains(PadButtons::DPAD_UP));
            assert!(buttons.contains(PadButtons::DPAD_LEFT));
            set_bit(&mut buttons, PadButtons::DPAD_UP, false);
            assert!(!buttons.contains(PadButtons::DPAD_UP));
            assert!(buttons.contains(PadButtons::DPAD_LEFT));
        }
    }
}


#[cfg(test)]
mod tests {
    use super::*;

    fn state(buttons: u16, stick: (f32, f32)) -> PadState {
        PadState {
            buttons: PadButtons(buttons),
            left_stick: stick,
            ..Default::default()
        }
    }

    #[test]
    fn face_and_shoulder_buttons_become_edge_triggered_keys() {
        let mut pad = Gamepad::new(0);
        let now = Instant::now();
        let keys = pad.update(state(PadButtons::A, (0.0, 0.0)), now);
        assert_eq!(keys.len(), 1);
        assert_eq!(keys[0].code, KeyCode::Enter);
        // Holding A does not repeat.
        assert!(pad.update(state(PadButtons::A, (0.0, 0.0)), now).is_empty());
        // B is Escape, RB is Tab, LB is Shift+Tab, Y is the context chord.
        let keys = pad.update(
            state(
                PadButtons::B | PadButtons::RIGHT_SHOULDER | PadButtons::Y,
                (0.0, 0.0),
            ),
            now,
        );
        let codes: Vec<KeyCode> = keys.iter().map(|key| key.code).collect();
        assert!(codes.contains(&KeyCode::Escape));
        assert!(codes.contains(&KeyCode::Tab));
        let context = keys
            .iter()
            .find(|key| key.code == KeyCode::Function(10))
            .expect("Y is Shift+F10");
        assert!(context.shift);
        // Releasing everything and pressing LB alone is Shift+Tab.
        pad.update(state(0, (0.0, 0.0)), now);
        let keys = pad.update(state(PadButtons::LEFT_SHOULDER, (0.0, 0.0)), now);
        assert_eq!(keys[0].code, KeyCode::Tab);
        assert!(keys[0].shift);
    }

    #[test]
    fn the_enable_switch_drops_held_state() {
        let mut pad = Gamepad::new(0);
        let now = Instant::now();
        pad.update(state(PadButtons::A | PadButtons::DPAD_DOWN, (0.0, 0.0)), now);
        assert!(pad.is_enabled());
        pad.set_enabled(false);
        assert!(!pad.is_enabled());
        pad.set_enabled(true);
        // The held state was forgotten, so pressing A again is a fresh edge.
        let keys = pad.update(state(PadButtons::A, (0.0, 0.0)), now);
        assert_eq!(keys.len(), 1);
        assert_eq!(keys[0].code, KeyCode::Enter);
        // `reset` does the same for a window that lost focus.
        pad.update(state(PadButtons::DPAD_UP, (0.0, 0.0)), now);
        pad.reset();
        assert_eq!(
            pad.update(state(PadButtons::DPAD_UP, (0.0, 0.0)), now)[0].code,
            KeyCode::Up
        );
    }

    #[test]
    fn a_held_direction_repeats_after_the_delay() {
        let mut pad = Gamepad::new(0);
        let start = Instant::now();
        let down = state(PadButtons::DPAD_DOWN, (0.0, 0.0));
        assert_eq!(pad.update(down, start)[0].code, KeyCode::Down);
        assert!(pad.update(down, start + Duration::from_millis(100)).is_empty());
        assert!(pad.update(down, start + Duration::from_millis(399)).is_empty());
        assert_eq!(
            pad.update(down, start + REPEAT_DELAY)[0].code,
            KeyCode::Down
        );
        assert_eq!(
            pad.update(down, start + REPEAT_DELAY + REPEAT_INTERVAL)[0].code,
            KeyCode::Down
        );
        // Releasing and re-pressing fires immediately again.
        pad.update(state(0, (0.0, 0.0)), start);
        assert_eq!(
            pad.update(state(PadButtons::DPAD_UP, (0.0, 0.0)), start)[0].code,
            KeyCode::Up
        );
    }

    #[test]
    fn the_left_stick_maps_its_dominant_axis() {
        assert_eq!(direction_of(state(0, (0.9, 0.2))), Some(KeyCode::Right));
        assert_eq!(direction_of(state(0, (-0.9, -0.7))), Some(KeyCode::Left));
        assert_eq!(direction_of(state(0, (0.1, 0.8))), Some(KeyCode::Up));
        assert_eq!(direction_of(state(0, (0.2, -0.8))), Some(KeyCode::Down));
        assert_eq!(direction_of(state(0, (0.3, 0.3))), None);
        // The D-pad wins over a diagonal stick.
        assert_eq!(
            direction_of(state(PadButtons::DPAD_LEFT, (0.9, 0.9))),
            Some(KeyCode::Left)
        );
    }
}

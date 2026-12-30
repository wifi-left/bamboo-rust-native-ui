// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 wifi-left

//! Hidden `--wayland-inject` tool for the headless Wayland smoke (P5k).
//!
//! `wtype` and `wlrctl` create and destroy their virtual device per invocation,
//! so the seat's pointer capability comes and goes and pointer focus, clicks
//! and press-move-release drags between two invocations are lost. This tool
//! holds one virtual keyboard and one virtual pointer for the whole session
//! and reads simple commands from stdin.
//!
//! ```text
//! key <text>           type US characters
//! ctrl <letter>        press a US Ctrl shortcut
//! keycode <wire>       press and release one XKB keycode (evdev + 8)
//! tap <evdev>          press and release one evdev keycode
//! down [button]        pointer button press (left by default)
//! up [button]          pointer button release
//! click [button]       down + up
//! abs <x> <y>          absolute motion in a 0..extent space
//! move <dx> <dy>       relative motion
//! scroll <dy>          vertical wheel
//! sleep <ms>
//! quit
//! ```
//!
//! Both virtual and physical devices send evdev codes. The `abs` extent comes from
//! `BAMBOO_UI_INJECT_EXTENT` (`WxH`, default `1000x700`).

use std::io::{self, BufRead, Write};
use std::os::fd::{AsFd, FromRawFd, OwnedFd};
use std::time::{Duration, Instant};

use wayland_client::protocol::{wl_pointer, wl_registry, wl_seat};
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle};
use wayland_protocols_wlr::virtual_pointer::v1::client::{
    zwlr_virtual_pointer_manager_v1, zwlr_virtual_pointer_v1,
};

mod virtual_keyboard {
    pub mod v1 {
        mod generated {
            #![allow(dead_code, non_camel_case_types, unused_unsafe, unused_variables)]
            #![allow(non_upper_case_globals, non_snake_case, unused_imports)]
            #![allow(missing_docs, clippy::all)]
            pub mod client {
                use wayland_client;
                use wayland_client::protocol::*;

                pub mod __interfaces {
                    use wayland_client::protocol::__interfaces::*;
                    wayland_scanner::generate_interfaces!(
                        "./protocols/virtual-keyboard-unstable-v1.xml"
                    );
                }
                use self::__interfaces::*;

                wayland_scanner::generate_client_code!(
                    "./protocols/virtual-keyboard-unstable-v1.xml"
                );
            }
        }
        pub use self::generated::client;
    }
}

use virtual_keyboard::v1::client::{
    zwp_virtual_keyboard_manager_v1, zwp_virtual_keyboard_v1,
};

/// Use the same keymap for every test session.
const KEYMAP: &str = r#"xkb_keymap {
    xkb_keycodes  { include "evdev+aliases(qwerty)" };
    xkb_types     { include "complete" };
    xkb_compatibility { include "complete" };
    xkb_symbols   { include "pc+us+inet(evdev)" };
    xkb_geometry  { include "pc(pc105)" };
};"#;

const SHIFT_EVDEV: u32 = 42;
const BTN_LEFT: u32 = 0x110;
const BTN_RIGHT: u32 = 0x111;
const BTN_MIDDLE: u32 = 0x112;

/// evdev keycodes of `a`..`z`.
const LETTERS: [u32; 26] = [
    30, 48, 46, 32, 18, 33, 34, 35, 23, 36, 37, 38, 50, 49, 24, 25, 16, 19, 31, 20, 22, 47,
    17, 45, 21, 44,
];

#[derive(Default)]
struct State {
    seat: Option<wl_seat::WlSeat>,
    keyboard_manager: Option<zwp_virtual_keyboard_manager_v1::ZwpVirtualKeyboardManagerV1>,
    pointer_manager: Option<zwlr_virtual_pointer_manager_v1::ZwlrVirtualPointerManagerV1>,
    keyboard: Option<zwp_virtual_keyboard_v1::ZwpVirtualKeyboardV1>,
    pointer: Option<zwlr_virtual_pointer_v1::ZwlrVirtualPointerV1>,
}

impl Dispatch<wl_registry::WlRegistry, ()> for State {
    fn event(
        state: &mut Self,
        registry: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        _data: &(),
        _conn: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        let wl_registry::Event::Global {
            name,
            interface,
            version,
        } = event
        else {
            return;
        };
        match interface.as_str() {
            "wl_seat" => state.seat = Some(registry.bind(name, version.min(7), qh, ())),
            "zwp_virtual_keyboard_manager_v1" => {
                state.keyboard_manager = Some(registry.bind(name, version.min(1), qh, ()))
            }
            "zwlr_virtual_pointer_manager_v1" => {
                state.pointer_manager = Some(registry.bind(name, version.min(2), qh, ()))
            }
            _ => {}
        }
    }
}

macro_rules! ignore_events {
    ($($proxy:ty),* $(,)?) => {
        $(impl Dispatch<$proxy, ()> for State {
            fn event(
                _state: &mut Self,
                _proxy: &$proxy,
                _event: <$proxy as Proxy>::Event,
                _data: &(),
                _conn: &Connection,
                _qh: &QueueHandle<Self>,
            ) {
            }
        })*
    };
}

ignore_events!(
    wl_seat::WlSeat,
    zwp_virtual_keyboard_manager_v1::ZwpVirtualKeyboardManagerV1,
    zwp_virtual_keyboard_v1::ZwpVirtualKeyboardV1,
    zwlr_virtual_pointer_manager_v1::ZwlrVirtualPointerManagerV1,
    zwlr_virtual_pointer_v1::ZwlrVirtualPointerV1,
);

/// Run the injector until stdin closes or a `quit` command arrives.
pub fn run() -> io::Result<()> {
    let conn = Connection::connect_to_env().map_err(io::Error::other)?;
    let mut queue = conn.new_event_queue::<State>();
    let qh = queue.handle();
    let _registry = conn.display().get_registry(&qh, ());
    let mut state = State::default();
    queue.roundtrip(&mut state).map_err(io::Error::other)?;

    let seat = state
        .seat
        .clone()
        .ok_or_else(|| io::Error::other("compositor has no wl_seat"))?;
    let keyboard_manager = state
        .keyboard_manager
        .clone()
        .ok_or_else(|| io::Error::other("compositor has no virtual keyboard manager"))?;
    let pointer_manager = state
        .pointer_manager
        .clone()
        .ok_or_else(|| io::Error::other("compositor has no virtual pointer manager"))?;

    let keyboard = keyboard_manager.create_virtual_keyboard(&seat, &qh, ());
    upload_keymap(&keyboard)?;
    let pointer = pointer_manager.create_virtual_pointer(Some(&seat), &qh, ());
    state.keyboard = Some(keyboard);
    state.pointer = Some(pointer);
    conn.flush().map_err(io::Error::other)?;

    let keyboard = state
        .keyboard
        .as_ref()
        .ok_or_else(|| io::Error::other("virtual keyboard unavailable"))?;
    let pointer = state
        .pointer
        .as_ref()
        .ok_or_else(|| io::Error::other("virtual pointer unavailable"))?;
    let extent = extent();
    let start = Instant::now();
    let mut position = (0.0_f64, 0.0_f64);

    for line in io::stdin().lock().lines() {
        let line = line?;
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let (command, rest) = match trimmed.split_once(char::is_whitespace) {
            Some((command, rest)) => (command, rest.trim_start()),
            None => (trimmed, ""),
        };
        let time = start.elapsed().as_millis() as u32;
        match command {
            "key" => type_text(keyboard, time, rest),
            "ctrl" => {
                if let [letter @ b'a'..=b'z'] = rest.as_bytes() {
                    // The injector's US keymap assigns Control to modifier bit 2.
                    keyboard.modifiers(1 << 2, 0, 0, 0);
                    press(keyboard, time, LETTERS[(letter - b'a') as usize]);
                    keyboard.modifiers(0, 0, 0, 0);
                }
            }
            "keycode" => {
                if let Some(evdev) = number(rest).and_then(|xkb| xkb.checked_sub(8)) {
                    press(keyboard, time, evdev);
                }
            }
            "tap" => {
                if let Some(evdev) = number(rest) {
                    press(keyboard, time, evdev);
                }
            }
            "down" => {
                pointer.button(time, button_code(rest), wl_pointer::ButtonState::Pressed);
                pointer.frame();
            }
            "up" => {
                pointer.button(time, button_code(rest), wl_pointer::ButtonState::Released);
                pointer.frame();
            }
            "click" => {
                let button = button_code(rest);
                pointer.button(time, button, wl_pointer::ButtonState::Pressed);
                pointer.button(time, button, wl_pointer::ButtonState::Released);
                pointer.frame();
            }
            "abs" => {
                let mut words = rest.split_whitespace();
                let x = words.next().and_then(|word| word.parse::<u32>().ok());
                let y = words.next().and_then(|word| word.parse::<u32>().ok());
                if let (Some(x), Some(y)) = (x, y) {
                    if pointer.version() >= 2 {
                        pointer.motion_absolute(time, x, y, extent.0, extent.1);
                    } else {
                        pointer.motion(time, x as f64 - position.0, y as f64 - position.1);
                    }
                    position = (x as f64, y as f64);
                    pointer.frame();
                }
            }
            "move" => {
                let mut words = rest.split_whitespace();
                let dx = words.next().and_then(|word| word.parse::<f64>().ok());
                let dy = words.next().and_then(|word| word.parse::<f64>().ok());
                if let (Some(dx), Some(dy)) = (dx, dy) {
                    pointer.motion(time, dx, dy);
                    pointer.frame();
                    position = (position.0 + dx, position.1 + dy);
                }
            }
            "scroll" => {
                if let Some(dy) = rest
                    .split_whitespace()
                    .next()
                    .and_then(|word| word.parse::<f64>().ok())
                {
                    pointer.axis(time, wl_pointer::Axis::VerticalScroll, dy);
                    pointer.frame();
                }
            }
            "sleep" => {
                if let Some(ms) = number(rest) {
                    std::thread::sleep(Duration::from_millis(ms as u64));
                }
            }
            "quit" => break,
            other => eprintln!("wayland-inject: unknown command {other:?}"),
        }
        conn.flush().map_err(io::Error::other)?;
    }
    Ok(())
}

fn upload_keymap(keyboard: &zwp_virtual_keyboard_v1::ZwpVirtualKeyboardV1) -> io::Result<()> {
    let bytes = KEYMAP.as_bytes();
    let name = std::ffi::CString::new("bamboo-wayland-inject").expect("no nul");
    let fd = unsafe { libc::memfd_create(name.as_ptr(), libc::MFD_CLOEXEC) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    let mut file = unsafe { std::fs::File::from_raw_fd(fd) };
    file.write_all(bytes)?;
    file.flush()?;
    let owned: OwnedFd = file.into();
    keyboard.keymap(1, owned.as_fd(), bytes.len() as u32);
    Ok(())
}

fn press(keyboard: &zwp_virtual_keyboard_v1::ZwpVirtualKeyboardV1, time: u32, wire: u32) {
    keyboard.key(time, wire, 1);
    keyboard.key(time, wire, 0);
}

fn type_text(
    keyboard: &zwp_virtual_keyboard_v1::ZwpVirtualKeyboardV1,
    time: u32,
    text: &str,
) {
    for ch in text.chars() {
        let Some((evdev, shift)) = evdev_for(ch) else {
            eprintln!("wayland-inject: no US key for {ch:?}");
            continue;
        };
        if shift {
            keyboard.key(time, SHIFT_EVDEV, 1);
            keyboard.modifiers(1, 0, 0, 0);
        }
        keyboard.key(time, evdev, 1);
        keyboard.key(time, evdev, 0);
        if shift {
            keyboard.key(time, SHIFT_EVDEV, 0);
            keyboard.modifiers(0, 0, 0, 0);
        }
    }
}

fn number(text: &str) -> Option<u32> {
    text.split_whitespace().next()?.parse().ok()
}

fn button_code(text: &str) -> u32 {
    match text.split_whitespace().next() {
        Some("right") => BTN_RIGHT,
        Some("middle") => BTN_MIDDLE,
        _ => BTN_LEFT,
    }
}

fn extent() -> (u32, u32) {
    std::env::var("BAMBOO_UI_INJECT_EXTENT")
        .ok()
        .and_then(|value| {
            let (width, height) = value.split_once('x')?;
            Some((width.trim().parse().ok()?, height.trim().parse().ok()?))
        })
        .unwrap_or((1000, 700))
}

/// The US-layout evdev keycode and whether Shift is needed.
fn evdev_for(ch: char) -> Option<(u32, bool)> {
    Some(match ch {
        '1'..='9' => ((ch as u32 - '1' as u32) + 2, false),
        '0' => (11, false),
        '!' => (2, true),
        '@' => (3, true),
        '#' => (4, true),
        '$' => (5, true),
        '%' => (6, true),
        '^' => (7, true),
        '&' => (8, true),
        '*' => (9, true),
        '(' => (10, true),
        ')' => (11, true),
        '-' => (12, false),
        '_' => (12, true),
        '=' => (13, false),
        '+' => (13, true),
        '[' => (26, false),
        '{' => (26, true),
        ']' => (27, false),
        '}' => (27, true),
        ';' => (39, false),
        ':' => (39, true),
        '\'' => (40, false),
        '"' => (40, true),
        '`' => (41, false),
        '~' => (41, true),
        '\\' => (43, false),
        '|' => (43, true),
        ',' => (51, false),
        '<' => (51, true),
        '.' => (52, false),
        '>' => (52, true),
        '/' => (53, false),
        '?' => (53, true),
        ' ' => (57, false),
        'a'..='z' => (LETTERS[(ch as u8 - b'a') as usize], false),
        'A'..='Z' => (LETTERS[(ch as u8 - b'A') as usize], true),
        _ => return None,
    })
}

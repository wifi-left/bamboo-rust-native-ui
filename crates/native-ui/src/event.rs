// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 wifi-left

//! Normalized input events.
//!
//! The backend turns `WM_*` messages into these types; widgets never see
//! Win32 constants. Positions are in DIPs, so hit-testing and layout share the
//! same coordinate space.

use crate::geometry::{Point, Size};

/// A named key, or an unclassified virtual-key code.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum KeyCode {
    Backspace,
    Tab,
    Enter,
    Escape,
    Space,
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
    PageUp,
    PageDown,
    Insert,
    Delete,
    /// `A`..`Z` as 0..=25.
    Letter(u8),
    /// `0`..`9` as 0..=9.
    Digit(u8),
    /// `F1`..`F24` as 1..=24.
    Function(u8),
    /// Any other virtual-key code.
    Other(u16),
}

impl KeyCode {
    pub fn is_letter(self, letter: u8) -> bool {
        matches!(self, KeyCode::Letter(value) if value.eq_ignore_ascii_case(&letter))
    }

    /// Resolve a Windows virtual-key code. Platform-neutral on purpose: the
    /// numeric values happen to match Win32 VK constants.
    pub fn from_vk(vk: u16) -> Self {
        match vk {
            0x08 => KeyCode::Backspace,
            0x09 => KeyCode::Tab,
            0x0D => KeyCode::Enter,
            0x1B => KeyCode::Escape,
            0x20 => KeyCode::Space,
            0x25 => KeyCode::Left,
            0x26 => KeyCode::Up,
            0x27 => KeyCode::Right,
            0x28 => KeyCode::Down,
            0x24 => KeyCode::Home,
            0x23 => KeyCode::End,
            0x21 => KeyCode::PageUp,
            0x22 => KeyCode::PageDown,
            0x2D => KeyCode::Insert,
            0x2E => KeyCode::Delete,
            0x41..=0x5A => KeyCode::Letter((vk - 0x41) as u8),
            0x30..=0x39 => KeyCode::Digit((vk - 0x30) as u8),
            0x70..=0x87 => KeyCode::Function((vk - 0x70 + 1) as u8),
            other => KeyCode::Other(other),
        }
    }
}

/// A keyboard event with modifier state sampled at dispatch time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyEvent {
    pub code: KeyCode,
    pub vk: u16,
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
    /// Auto-repeat (the key was already down).
    pub repeat: bool,
}

/// Mouse button identity.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MouseButton {
    Left,
    Right,
    Middle,
    Other(u16),
}

/// Whether a pointer event was left, right, middle, etc.
impl MouseButton {
    pub fn from_wparam(wparam: u32) -> Option<Self> {
        match wparam {
            0x0001 => Some(MouseButton::Left),
            0x0002 => Some(MouseButton::Right),
            0x0004 => Some(MouseButton::Middle),
            0x0005 => Some(MouseButton::Other(4)),
            0x0006 => Some(MouseButton::Other(5)),
            _ => None,
        }
    }
}

/// A normalized input event.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Event {
    PointerMove {
        pos: Point,
        /// Bitmask of currently pressed buttons (MOUSE_BUTTON_* style bits).
        buttons: u32,
    },
    PointerDown {
        pos: Point,
        button: MouseButton,
    },
    PointerUp {
        pos: Point,
        button: MouseButton,
    },
    PointerLeave,
    Wheel {
        pos: Point,
        /// Positive means scroll up / left.
        delta_x: f32,
        delta_y: f32,
    },
    Key(KeyEvent),
    Char(char),
    Focus(bool),
    Resize(Size),
    DpiChanged(f32),
}

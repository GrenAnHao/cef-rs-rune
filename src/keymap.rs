//! Mapping from Rune keyboard, modifier, and physical key events to CEF
//! `InputKind` commands on Windows.

use cef_rs_core::{
    input::{InputKind, MAX_INPUT_TEXT_UTF16},
    keymap::{
        EVENTFLAG_ALT_DOWN, EVENTFLAG_COMMAND_DOWN, EVENTFLAG_CONTROL_DOWN,
        EVENTFLAG_LEFT_MOUSE_BUTTON, EVENTFLAG_MIDDLE_MOUSE_BUTTON, EVENTFLAG_RIGHT_MOUSE_BUTTON,
        EVENTFLAG_SHIFT_DOWN,
    },
    ports::MouseModifiers,
};
use rune::{Key, KeyEvent, KeyModifierState, Mods, PhysicalKeyCode};

/// Converts Rune [`Mods`] into CEF [`MouseModifiers`] on Windows.
///
/// Rune mirrors Ctrl into `mods.cmd` on Windows, so we read `mods.ctrl` and
/// `mods.logo` explicitly and ignore `mods.cmd`.
#[must_use]
pub fn mouse_modifiers_from_rune(mods: Mods) -> MouseModifiers {
    MouseModifiers {
        shift: mods.shift,
        control: mods.ctrl,
        alt: mods.alt,
        platform: mods.logo,
    }
}

/// Converts Rune [`Mods`] and active mouse button flags into CEF `cef_event_flags_t`.
#[must_use]
pub fn cef_event_flags(mods: Mods, left_down: bool, middle_down: bool, right_down: bool) -> u32 {
    let mut flags = 0;
    if mods.shift {
        flags |= EVENTFLAG_SHIFT_DOWN;
    }
    if mods.ctrl {
        flags |= EVENTFLAG_CONTROL_DOWN;
    }
    if mods.alt {
        flags |= EVENTFLAG_ALT_DOWN;
    }
    if mods.logo {
        flags |= EVENTFLAG_COMMAND_DOWN;
    }
    if left_down {
        flags |= EVENTFLAG_LEFT_MOUSE_BUTTON;
    }
    if middle_down {
        flags |= EVENTFLAG_MIDDLE_MOUSE_BUTTON;
    }
    if right_down {
        flags |= EVENTFLAG_RIGHT_MOUSE_BUTTON;
    }
    flags
}

/// Derives a Windows virtual-key code from a Rune [`PhysicalKeyCode`].
#[must_use]
pub fn vk_from_physical_key(code: PhysicalKeyCode) -> Option<i32> {
    use PhysicalKeyCode::*;
    Some(match code {
        KeyA => 0x41,
        KeyB => 0x42,
        KeyC => 0x43,
        KeyD => 0x44,
        KeyE => 0x45,
        KeyF => 0x46,
        KeyG => 0x47,
        KeyH => 0x48,
        KeyI => 0x49,
        KeyJ => 0x4A,
        KeyK => 0x4B,
        KeyL => 0x4C,
        KeyM => 0x4D,
        KeyN => 0x4E,
        KeyO => 0x4F,
        KeyP => 0x50,
        KeyQ => 0x51,
        KeyR => 0x52,
        KeyS => 0x53,
        KeyT => 0x54,
        KeyU => 0x55,
        KeyV => 0x56,
        KeyW => 0x57,
        KeyX => 0x58,
        KeyY => 0x59,
        KeyZ => 0x5A,
        Digit0 => 0x30,
        Digit1 => 0x31,
        Digit2 => 0x32,
        Digit3 => 0x33,
        Digit4 => 0x34,
        Digit5 => 0x35,
        Digit6 => 0x36,
        Digit7 => 0x37,
        Digit8 => 0x38,
        Digit9 => 0x39,
        Numpad0 => 0x60,
        Numpad1 => 0x61,
        Numpad2 => 0x62,
        Numpad3 => 0x63,
        Numpad4 => 0x64,
        Numpad5 => 0x65,
        Numpad6 => 0x66,
        Numpad7 => 0x67,
        Numpad8 => 0x68,
        Numpad9 => 0x69,
        NumpadMultiply => 0x6A,
        NumpadAdd => 0x6B,
        NumpadSubtract => 0x6D,
        NumpadDecimal => 0x6E,
        NumpadDivide => 0x6F,
        NumpadEnter => 0x0D,
        Enter => 0x0D,
        Escape => 0x1B,
        Backspace => 0x08,
        Tab => 0x09,
        Space => 0x20,
        Minus => 0xBD,
        Equal => 0xBB,
        BracketLeft => 0xDB,
        BracketRight => 0xDD,
        Backslash => 0xDC,
        Semicolon => 0xBA,
        Quote => 0xDE,
        Backquote => 0xC0,
        Comma => 0xBC,
        Period => 0xBE,
        Slash => 0xBF,
        CapsLock => 0x14,
        NumLock => 0x90,
        ScrollLock => 0x91,
        PrintScreen => 0x2C,
        Pause => 0x13,
        Insert => 0x2D,
        Home => 0x24,
        PageUp => 0x21,
        Delete => 0x2E,
        End => 0x23,
        PageDown => 0x22,
        ArrowRight => 0x27,
        ArrowLeft => 0x25,
        ArrowDown => 0x28,
        ArrowUp => 0x26,
        F1 => 0x70,
        F2 => 0x71,
        F3 => 0x72,
        F4 => 0x73,
        F5 => 0x74,
        F6 => 0x75,
        F7 => 0x76,
        F8 => 0x77,
        F9 => 0x78,
        F10 => 0x79,
        F11 => 0x7A,
        F12 => 0x7B,
        F13 => 0x7C,
        F14 => 0x7D,
        F15 => 0x7E,
        F16 => 0x7F,
        F17 => 0x80,
        F18 => 0x81,
        F19 => 0x82,
        F20 => 0x83,
        F21 => 0x84,
        F22 => 0x85,
        F23 => 0x86,
        F24 => 0x87,
        ShiftLeft | ShiftRight => 0x10,
        ControlLeft | ControlRight => 0x11,
        AltLeft | AltRight => 0x12,
        SuperLeft => 0x5B,
        SuperRight => 0x5C,
        ContextMenu => 0x5D,
        BrowserBack => 0xA6,
        BrowserForward => 0xA7,
        _ => return None,
    })
}

fn vk_from_char(ch: char) -> Option<i32> {
    Some(match ch {
        'a'..='z' => (ch as i32) - ('a' as i32) + 0x41,
        'A'..='Z' => (ch as i32) - ('A' as i32) + 0x41,
        '0'..='9' => (ch as i32) - ('0' as i32) + 0x30,
        ' ' => 0x20,
        ';' | ':' => 0xBA,
        '=' | '+' => 0xBB,
        ',' | '<' => 0xBC,
        '-' | '_' => 0xBD,
        '.' | '>' => 0xBE,
        '/' | '?' => 0xBF,
        '`' | '~' => 0xC0,
        '[' | '{' => 0xDB,
        '\\' | '|' => 0xDC,
        ']' | '}' => 0xDD,
        '\'' | '"' => 0xDE,
        ')' => 0x30,
        '!' => 0x31,
        '@' => 0x32,
        '#' => 0x33,
        '$' => 0x34,
        '%' => 0x35,
        '^' => 0x36,
        '&' => 0x37,
        '*' => 0x38,
        '(' => 0x39,
        _ => return None,
    })
}

fn vk_for_key(
    ev: &KeyEvent,
    physical: Option<PhysicalKeyCode>,
    key_base: Option<char>,
) -> Option<i32> {
    if let Some(code) = physical
        && let Some(vk) = vk_from_physical_key(code)
    {
        return Some(vk);
    }
    match &ev.key {
        Key::Enter => Some(0x0D),
        Key::Backspace => Some(0x08),
        Key::Delete => Some(0x2E),
        Key::Tab => Some(0x09),
        Key::Escape => Some(0x1B),
        Key::Insert => Some(0x2D),
        Key::Home => Some(0x24),
        Key::End => Some(0x23),
        Key::PageUp => Some(0x21),
        Key::PageDown => Some(0x22),
        Key::Left => Some(0x25),
        Key::Up => Some(0x26),
        Key::Right => Some(0x27),
        Key::Down => Some(0x28),
        Key::Function(n) if (1..=24).contains(n) => Some(0x70 + i32::from(*n) - 1),
        Key::ContextMenu => Some(0x5D),
        Key::BrowserBack => Some(0xA6),
        Key::BrowserForward => Some(0xA7),
        Key::CapsLock => Some(0x14),
        Key::NumLock => Some(0x90),
        Key::ScrollLock => Some(0x91),
        Key::PrintScreen => Some(0x2C),
        Key::Pause => Some(0x13),
        Key::Command(ch) => vk_from_char(*ch).or_else(|| key_base.and_then(vk_from_char)),
        Key::Text(s) => key_base
            .and_then(vk_from_char)
            .or_else(|| s.chars().next().and_then(vk_from_char))
            .or_else(|| (!s.is_empty()).then_some(0xE7)), // VK_PACKET for non-ASCII Unicode
        _ => None,
    }
}

/// Converts a Rune [`KeyEvent`] (key-down or key-up) into ordered CEF [`InputKind`] items.
///
/// Emits `InputKind::Key` (`RawKeyDown` / `KeyUp`) when a Windows virtual key applies,
/// followed by `InputKind::Text` (`Char`) on key-down when text insertion is appropriate.
#[must_use]
pub fn key_event_to_cef_inputs(
    ev: &KeyEvent,
    physical: Option<PhysicalKeyCode>,
    _mod_state: KeyModifierState,
    key_base: Option<char>,
    repeat: bool,
    up: bool,
) -> Vec<InputKind> {
    let mut modifiers = mouse_modifiers_from_rune(ev.mods);
    if matches!(ev.key, Key::Command(_)) {
        // On Windows, Key::Command is emitted for Ctrl+key combinations.
        modifiers.control = true;
    }

    let mut out = Vec::with_capacity(2);
    if let Some(vk) = vk_for_key(ev, physical, key_base) {
        out.push(InputKind::Key {
            windows_key_code: vk,
            native_key_code: 0,
            up,
            repeat: !up && repeat,
            system: modifiers.alt && !modifiers.control,
            modifiers,
        });
    }

    if !up {
        let is_alt_gr = modifiers.control && modifiers.alt;
        let blocks_text = (modifiers.control && !is_alt_gr)
            || (modifiers.alt && !is_alt_gr)
            || modifiers.platform;

        match &ev.key {
            Key::Enter if !modifiers.control && !modifiers.alt && !modifiers.platform => {
                out.push(InputKind::Text("\r".to_owned()));
            }
            Key::Tab if !modifiers.control && !modifiers.alt && !modifiers.platform => {
                out.push(InputKind::Text("\t".to_owned()));
            }
            Key::Text(text)
                if !blocks_text
                    && !text.is_empty()
                    && text.encode_utf16().count() <= MAX_INPUT_TEXT_UTF16 =>
            {
                out.push(InputKind::Text(text.clone()));
            }
            _ => {}
        }
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ctrl_c_ignores_cmd_mirror_and_emits_no_text() {
        let ev = KeyEvent {
            key: Key::Command('c'),
            mods: Mods {
                shift: false,
                cmd: true,
                alt: false,
                ctrl: true,
                logo: false,
            },
        };
        let inputs = key_event_to_cef_inputs(
            &ev,
            Some(PhysicalKeyCode::KeyC),
            KeyModifierState::default(),
            Some('c'),
            false,
            false,
        );
        assert_eq!(inputs.len(), 1);
        match &inputs[0] {
            InputKind::Key {
                windows_key_code,
                up,
                repeat,
                modifiers,
                ..
            } => {
                assert_eq!(*windows_key_code, 0x43);
                assert!(!up);
                assert!(!repeat);
                assert!(modifiers.control);
                assert!(!modifiers.platform);
                assert!(!modifiers.alt);
                assert!(!modifiers.shift);
            }
            other => panic!("unexpected input {other:?}"),
        }
    }

    #[test]
    fn enter_tab_and_text_emit_key_plus_char_on_down_only() {
        let enter = KeyEvent {
            key: Key::Enter,
            mods: Mods::default(),
        };
        let down = key_event_to_cef_inputs(
            &enter,
            Some(PhysicalKeyCode::Enter),
            KeyModifierState::default(),
            None,
            false,
            false,
        );
        assert_eq!(down.len(), 2);
        assert!(matches!(
            down[0],
            InputKind::Key {
                windows_key_code: 0x0D,
                up: false,
                ..
            }
        ));
        assert!(matches!(&down[1], InputKind::Text(s) if s == "\r"));

        let up = key_event_to_cef_inputs(
            &enter,
            Some(PhysicalKeyCode::Enter),
            KeyModifierState::default(),
            None,
            false,
            true,
        );
        assert_eq!(up.len(), 1);
        assert!(matches!(
            up[0],
            InputKind::Key {
                windows_key_code: 0x0D,
                up: true,
                ..
            }
        ));

        let unicode = KeyEvent {
            key: Key::Text("中".to_owned()),
            mods: Mods::default(),
        };
        let unicode_down = key_event_to_cef_inputs(
            &unicode,
            None,
            KeyModifierState::default(),
            None,
            false,
            false,
        );
        assert_eq!(unicode_down.len(), 2);
        assert!(matches!(
            unicode_down[0],
            InputKind::Key {
                windows_key_code: 0xE7,
                ..
            }
        ));
        assert!(matches!(&unicode_down[1], InputKind::Text(s) if s == "中"));
    }

    #[test]
    fn arrows_function_keys_and_numpad_map_to_expected_vks() {
        let arrow = KeyEvent {
            key: Key::Left,
            mods: Mods::default(),
        };
        let out = key_event_to_cef_inputs(
            &arrow,
            Some(PhysicalKeyCode::ArrowLeft),
            KeyModifierState::default(),
            None,
            true,
            false,
        );
        assert_eq!(out.len(), 1);
        assert!(matches!(
            out[0],
            InputKind::Key {
                windows_key_code: 0x25,
                repeat: true,
                ..
            }
        ));

        let f5 = KeyEvent {
            key: Key::Function(5),
            mods: Mods::default(),
        };
        let out = key_event_to_cef_inputs(
            &f5,
            Some(PhysicalKeyCode::F5),
            KeyModifierState::default(),
            None,
            false,
            false,
        );
        assert!(matches!(
            out[0],
            InputKind::Key {
                windows_key_code: 0x74,
                ..
            }
        ));

        assert_eq!(vk_from_physical_key(PhysicalKeyCode::Numpad0), Some(0x60));
        assert_eq!(
            vk_from_physical_key(PhysicalKeyCode::NumpadEnter),
            Some(0x0D)
        );
    }
}

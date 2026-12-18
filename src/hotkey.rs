use eframe::egui;
use std::fmt;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct HotkeySpec {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub win: bool,
    pub vk: u32,
}

impl HotkeySpec {
    pub fn has_modifier(self) -> bool {
        self.ctrl || self.alt || self.shift || self.win
    }

    pub fn win32_modifiers(self) -> HOT_KEY_MODIFIERS {
        let mut m = MOD_NOREPEAT;
        if self.ctrl {
            m |= MOD_CONTROL;
        }
        if self.alt {
            m |= MOD_ALT;
        }
        if self.shift {
            m |= MOD_SHIFT;
        }
        if self.win {
            m |= MOD_WIN;
        }
        m
    }

    pub fn parse(input: &str) -> Result<Self, String> {
        let mut spec = HotkeySpec {
            ctrl: false,
            alt: false,
            shift: false,
            win: false,
            vk: 0,
        };
        for raw_part in input.split('+') {
            let part = raw_part.trim();
            if part.is_empty() {
                continue;
            }
            match part.to_ascii_uppercase().as_str() {
                "CTRL" | "CONTROL" => spec.ctrl = true,
                "ALT" => spec.alt = true,
                "SHIFT" => spec.shift = true,
                "WIN" | "SUPER" | "META" | "CMD" => spec.win = true,
                other => {
                    if spec.vk != 0 {
                        return Err(format!("Phím tắt có nhiều hơn 1 phím chính: '{input}'"));
                    }
                    spec.vk = str_to_vk(other)
                        .ok_or_else(|| format!("Không nhận diện được phím '{part}'"))?;
                }
            }
        }
        if spec.vk == 0 {
            return Err("Thiếu phím chính (ví dụ Space, F, K...)".into());
        }
        if !spec.has_modifier() {
            return Err("Phím tắt toàn cục cần ít nhất 1 phím bổ trợ (Ctrl, Alt, Shift hoặc Win)".into());
        }
        Ok(spec)
    }

    pub fn from_egui(modifiers: egui::Modifiers, key: egui::Key) -> Option<Self> {
        let vk = egui_key_to_vk(key)?;
        let spec = Self {
            ctrl: modifiers.ctrl,
            alt: modifiers.alt,
            shift: modifiers.shift,
            win: modifiers.mac_cmd || (modifiers.command && !modifiers.ctrl),
            vk,
        };
        if spec.has_modifier() {
            Some(spec)
        } else {
            None
        }
    }
}

impl fmt::Display for HotkeySpec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut parts: Vec<String> = Vec::new();
        if self.ctrl {
            parts.push("Ctrl".into());
        }
        if self.alt {
            parts.push("Alt".into());
        }
        if self.win {
            parts.push("Win".into());
        }
        if self.shift {
            parts.push("Shift".into());
        }
        parts.push(vk_to_string(self.vk));
        write!(f, "{}", parts.join("+"))
    }
}

fn str_to_vk(s: &str) -> Option<u32> {
    if s.len() == 1 {
        let b = s.as_bytes()[0];
        if b.is_ascii_uppercase() || b.is_ascii_digit() {
            return Some(b as u32);
        }
    }
    match s {
        "SPACE" => Some(0x20),
        "TAB" => Some(0x09),
        "ENTER" | "RETURN" => Some(0x0D),
        "BACKSPACE" => Some(0x08),
        "INSERT" => Some(0x2D),
        "DELETE" | "DEL" => Some(0x2E),
        "HOME" => Some(0x24),
        "END" => Some(0x23),
        "PAGEUP" => Some(0x21),
        "PAGEDOWN" => Some(0x22),
        "LEFT" => Some(0x25),
        "UP" => Some(0x26),
        "RIGHT" => Some(0x27),
        "DOWN" => Some(0x28),
        "F1" => Some(0x70),
        "F2" => Some(0x71),
        "F3" => Some(0x72),
        "F4" => Some(0x73),
        "F5" => Some(0x74),
        "F6" => Some(0x75),
        "F7" => Some(0x76),
        "F8" => Some(0x77),
        "F9" => Some(0x78),
        "F10" => Some(0x79),
        "F11" => Some(0x7A),
        "F12" => Some(0x7B),
        ";" | "SEMICOLON" => Some(0xBA),
        "=" | "EQUALS" => Some(0xBB),
        "," | "COMMA" => Some(0xBC),
        "-" | "MINUS" => Some(0xBD),
        "." | "PERIOD" => Some(0xBE),
        "/" | "SLASH" => Some(0xBF),
        "`" | "BACKTICK" => Some(0xC0),
        "[" | "OPENBRACKET" => Some(0xDB),
        "\\" | "BACKSLASH" => Some(0xDC),
        "]" | "CLOSEBRACKET" => Some(0xDD),
        "'" | "QUOTE" => Some(0xDE),
        _ => None,
    }
}

fn vk_to_string(vk: u32) -> String {
    if (0x30..=0x39).contains(&vk) || (0x41..=0x5A).contains(&vk) {
        return ((vk as u8) as char).to_string();
    }
    if (0x70..=0x7B).contains(&vk) {
        return format!("F{}", vk - 0x6F);
    }
    match vk {
        0x20 => "Space",
        0x09 => "Tab",
        0x0D => "Enter",
        0x08 => "Backspace",
        0x2D => "Insert",
        0x2E => "Delete",
        0x24 => "Home",
        0x23 => "End",
        0x21 => "PageUp",
        0x22 => "PageDown",
        0x25 => "Left",
        0x26 => "Up",
        0x27 => "Right",
        0x28 => "Down",
        0xBA => ";",
        0xBB => "=",
        0xBC => ",",
        0xBD => "-",
        0xBE => ".",
        0xBF => "/",
        0xC0 => "`",
        0xDB => "[",
        0xDC => "\\",
        0xDD => "]",
        0xDE => "'",
        _ => return format!("0x{vk:02X}"),
    }
    .to_string()
}

fn egui_key_to_vk(key: egui::Key) -> Option<u32> {
    use egui::Key;
    Some(match key {
        Key::A => b'A' as u32,
        Key::B => b'B' as u32,
        Key::C => b'C' as u32,
        Key::D => b'D' as u32,
        Key::E => b'E' as u32,
        Key::F => b'F' as u32,
        Key::G => b'G' as u32,
        Key::H => b'H' as u32,
        Key::I => b'I' as u32,
        Key::J => b'J' as u32,
        Key::K => b'K' as u32,
        Key::L => b'L' as u32,
        Key::M => b'M' as u32,
        Key::N => b'N' as u32,
        Key::O => b'O' as u32,
        Key::P => b'P' as u32,
        Key::Q => b'Q' as u32,
        Key::R => b'R' as u32,
        Key::S => b'S' as u32,
        Key::T => b'T' as u32,
        Key::U => b'U' as u32,
        Key::V => b'V' as u32,
        Key::W => b'W' as u32,
        Key::X => b'X' as u32,
        Key::Y => b'Y' as u32,
        Key::Z => b'Z' as u32,
        Key::Num0 => b'0' as u32,
        Key::Num1 => b'1' as u32,
        Key::Num2 => b'2' as u32,
        Key::Num3 => b'3' as u32,
        Key::Num4 => b'4' as u32,
        Key::Num5 => b'5' as u32,
        Key::Num6 => b'6' as u32,
        Key::Num7 => b'7' as u32,
        Key::Num8 => b'8' as u32,
        Key::Num9 => b'9' as u32,
        Key::Space => 0x20,
        Key::Tab => 0x09,
        Key::F1 => 0x70,
        Key::F2 => 0x71,
        Key::F3 => 0x72,
        Key::F4 => 0x73,
        Key::F5 => 0x74,
        Key::F6 => 0x75,
        Key::F7 => 0x76,
        Key::F8 => 0x77,
        Key::F9 => 0x78,
        Key::F10 => 0x79,
        Key::F11 => 0x7A,
        Key::F12 => 0x7B,
        Key::Insert => 0x2D,
        Key::Delete => 0x2E,
        Key::Home => 0x24,
        Key::End => 0x23,
        Key::PageUp => 0x21,
        Key::PageDown => 0x22,
        Key::Semicolon => 0xBA,
        Key::Equals => 0xBB,
        Key::Comma => 0xBC,
        Key::Minus => 0xBD,
        Key::Period => 0xBE,
        Key::Slash => 0xBF,
        Key::Backtick => 0xC0,
        Key::OpenBracket => 0xDB,
        Key::Backslash => 0xDC,
        Key::CloseBracket => 0xDD,
        Key::Quote => 0xDE,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_hotkeys() {
        for s in ["Ctrl+Space", "Alt+Space", "Ctrl+Shift+F", "Ctrl+Alt+F12", "Win+Shift+S"] {
            let parsed = HotkeySpec::parse(s).expect(s);
            assert_eq!(parsed.to_string(), s);
        }
        assert_eq!(
            HotkeySpec::parse("  ctrl + shift + k ").unwrap().to_string(),
            "Ctrl+Shift+K"
        );
    }

    #[test]
    fn reject_invalid_hotkeys() {
        assert!(HotkeySpec::parse("Space").is_err());
        assert!(HotkeySpec::parse("Ctrl+").is_err());
        assert!(HotkeySpec::parse("Ctrl+UnknownKey").is_err());
        assert!(HotkeySpec::parse("Ctrl+A+B").is_err());
    }
}

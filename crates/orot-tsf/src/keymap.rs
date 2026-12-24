//! Windows 물리 스캔코드(Set 1 XT) 및 Virtual-Key -> `orot_core::KeyEvent` 매퍼.
//!
//! OS 독립 pure-std 모듈이므로 macOS/Linux에서도 유닛 테스트가 가능하다.

use orot_core::{KeyEvent, KeyStroke};

// Windows Virtual-Key 상수 (WinUser.h)
pub const VK_BACK: u16 = 0x08;
pub const VK_TAB: u16 = 0x09;
pub const VK_RETURN: u16 = 0x0D;
pub const VK_ESCAPE: u16 = 0x1B;
pub const VK_SPACE: u16 = 0x20;
pub const VK_PRIOR: u16 = 0x21; // PageUp
pub const VK_NEXT: u16 = 0x22;  // PageDown
pub const VK_END: u16 = 0x23;
pub const VK_HOME: u16 = 0x24;
pub const VK_LEFT: u16 = 0x25;
pub const VK_UP: u16 = 0x26;
pub const VK_RIGHT: u16 = 0x27;
pub const VK_DOWN: u16 = 0x28;
pub const VK_DELETE: u16 = 0x2E;
pub const VK_HANJA: u16 = 0x19;
pub const VK_HANGUL: u16 = 0x15; // 한/영 키 (VK_KANA 동일)

/// Shift/Ctrl/Alt/Win/Caps처럼 혼자 눌러서는 아무 일도 없어야 하는 키
pub fn is_modifier(vk: u16) -> bool {
    matches!(vk, 0x10..=0x12 | 0x14 | 0x5B | 0x5C | 0xA0..=0xA5)
}

/// Set 1 물리 스캔코드 -> QWERTY 소문자 ASCII.
/// Windows 현재 키보드 레이아웃에 흔들리지 않고 물리 키 위치를 그대로 얻는다.
#[inline]
pub fn scancode_to_qwerty_letter(scancode: u8) -> Option<char> {
    Some(match scancode {
        0x10 => 'q', 0x11 => 'w', 0x12 => 'e', 0x13 => 'r', 0x14 => 't',
        0x15 => 'y', 0x16 => 'u', 0x17 => 'i', 0x18 => 'o', 0x19 => 'p',
        0x1E => 'a', 0x1F => 's', 0x20 => 'd', 0x21 => 'f', 0x22 => 'g',
        0x23 => 'h', 0x24 => 'j', 0x25 => 'k', 0x26 => 'l',
        0x2C => 'z', 0x2D => 'x', 0x2E => 'c', 0x2F => 'v', 0x30 => 'b',
        0x31 => 'n', 0x32 => 'm',
        _ => return None,
    })
}

/// Windows `OnKeyDown(wParam=vk, lParam)` + Shift/Caps 상태 -> `orot_core::KeyEvent`.
/// - 한글 모드에서 Caps Lock 켜짐 시 쌍자음·쌍모음 입력 지원 (`caps_double`)
/// - 한글 모드에서 백틱 스캔코드(0x29)를 ₩ 대신 `` ` `` / `~`로 입력
pub fn map_windows_key(
    vk: u16,
    lparam: isize,
    shift: bool,
    caps_on: bool,
    is_korean: bool,
    caps_double: bool,
    translated_char: Option<char>,
    sebeolsik: bool,
) -> Option<KeyEvent> {
    if vk == VK_HANGUL {
        return Some(KeyEvent::LangSwitch);
    }
    let scancode = ((lparam >> 16) & 0xFF) as u8;
    if scancode == 0x29 && is_korean {
        return Some(KeyEvent::ForcedPunct(if shift { '~' } else { '`' }));
    }
    if let Some(ch) = scancode_to_qwerty_letter(scancode) {
        let upper_or_double = shift || (caps_on && (!is_korean || (caps_double && !sebeolsik)));
        return Some(KeyEvent::Letter(KeyStroke::new(ch, upper_or_double)));
    }
    match vk {
        VK_SPACE => Some(KeyEvent::Space),
        VK_RETURN => Some(KeyEvent::Enter),
        VK_TAB => Some(KeyEvent::Tab),
        VK_BACK => Some(KeyEvent::Backspace),
        VK_ESCAPE => Some(KeyEvent::Escape),
        VK_LEFT | VK_RIGHT | VK_UP | VK_DOWN | VK_HOME | VK_END | VK_PRIOR | VK_NEXT
        | VK_DELETE => Some(KeyEvent::NavOrBoundary),
        _ => match translated_char {
            // 숫자 키패드는 세벌식에서도 숫자다
            Some(c) if sebeolsik && (0x60..=0x6F).contains(&vk) => Some(KeyEvent::ForcedPunct(c)),
            Some(c) if (c as u32) >= 0x21 && (c as u32) != 0x7F => Some(KeyEvent::Punct(c)),
            _ => None,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_qwerty_scancodes_and_boundaries() {
        // 'd' = scancode 0x20
        let ev = map_windows_key(0x44, 0x20 << 16, false, false, true, true, Some('d'), false);
        assert_eq!(ev, Some(KeyEvent::Letter(KeyStroke::new('d', false))));

        // Shift + 't' (scancode 0x14) -> 'T' (ㅆ)
        let ev_shift = map_windows_key(0x54, 0x14 << 16, true, false, true, true, Some('T'), false);
        assert_eq!(ev_shift, Some(KeyEvent::Letter(KeyStroke::new('t', true))));

        // Caps Lock 쌍자음을 꺼도 영문 대문자는 그대로다
        for (korean, upper) in [(true, false), (false, true)] {
            assert_eq!(
                map_windows_key(0x54, 0x14 << 16, false, true, korean, false, None, false),
                Some(KeyEvent::Letter(KeyStroke::new('t', upper)))
            );
        }

        for (sebeolsik, want) in [(false, KeyEvent::Punct('3')), (true, KeyEvent::ForcedPunct('3'))] {
            assert_eq!(map_windows_key(0x63, 0x51 << 16, false, false, true, true, Some('3'), sebeolsik), Some(want));
        }

        assert_eq!(
            map_windows_key(VK_HANGUL, 0, false, false, true, true, None, false),
            Some(KeyEvent::LangSwitch)
        );
        assert_eq!(
            map_windows_key(VK_SPACE, 0x39 << 16, false, false, true, true, Some(' '), false),
            Some(KeyEvent::Space)
        );
    }
}

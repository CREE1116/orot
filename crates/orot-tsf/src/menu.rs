//! 한자 키로 여는 후보 목록. 윈도우 기본 메뉴라서 방향키, 숫자, 마우스, 화면 낭독이 그대로 된다.

use std::cell::RefCell;
use windows::core::{HSTRING, PCWSTR};
use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::UI::Input::KeyboardAndMouse::GetFocus;
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyMenu, GetCursorPos, KillTimer, SetTimer, TrackPopupMenu, MF_MENUBARBREAK,
    MF_STRING, TPM_NONOTIFY, TPM_RETURNCMD, TPM_TOPALIGN,
};

/// 한 줄에 세로로 늘어놓는 후보 수
const ROWS: usize = 20;

/// 메뉴에서 하나를 고를 때까지 기다린다. `at`은 커서 바로 아래의 화면 좌표.
pub fn choose(items: &[(String, String)], at: Option<POINT>, owner: Option<HWND>) -> Option<usize> {
    unsafe {
        let menu = CreatePopupMenu().ok()?;
        for (i, (text, note)) in items.iter().enumerate() {
            // `&` 다음 글자가 고르는 키다
            let digit = if i < 9 { format!("&{}  ", i + 1) } else { "    ".into() };
            let label = format!("{digit}{}\t{}", text.replace('&', "&&").replace(['\t', '\n', '\r'], " "), note.replace('&', "&&"));
            let flags = if i > 0 && i % ROWS == 0 { MF_STRING | MF_MENUBARBREAK } else { MF_STRING };
            let _ = AppendMenuW(menu, flags, i + 1, PCWSTR(HSTRING::from(label).as_ptr()));
        }
        let mut p = POINT::default();
        let _ = GetCursorPos(&mut p);
        let p = at.unwrap_or(p);
        // shortcut: 창이 다른 스레드의 것이면(일부 스토어 앱) 메뉴가 안 열린다. 그런 앱에서 쓴다면 직접 그린 창으로 바꾼다
        let owner = owner.unwrap_or_else(|| GetFocus());
        let picked = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_NONOTIFY | TPM_TOPALIGN, p.x, p.y, 0, owner, None).0;
        let _ = DestroyMenu(menu);
        (picked as usize).checked_sub(1).filter(|&i| i < items.len())
    }
}

thread_local! {
    static LATER: RefCell<Option<Box<dyn FnOnce()>>> = const { RefCell::new(None) };
}

/// 지금 처리하는 키가 끝난 뒤에 부른다. 키를 처리하는 도중에 메뉴를 열면 앱의 입력 처리가 그 안에서 멈춘다.
pub fn later(f: impl FnOnce() + 'static) {
    unsafe extern "system" fn fire(_: HWND, _: u32, id: usize, _: u32) {
        let _ = KillTimer(None, id);
        if let Some(f) = LATER.with(|l| l.borrow_mut().take()) {
            crate::tsf_com::guarded((), f);
        }
    }
    LATER.with(|l| *l.borrow_mut() = Some(Box::new(f)));
    unsafe { SetTimer(None, 0, 1, Some(fire)) };
}

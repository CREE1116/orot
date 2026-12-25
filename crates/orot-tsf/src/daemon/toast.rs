//! 자동/수동을 바꾸면 커서 옆에 잠깐 보이는 표시. 트레이 스레드에서만 다루고 포커스와 클릭을 받지 않는다.

use crate::settings_window::{px, rgb};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, ClientToScreen, CreateFontW, CreateRoundRectRgn, CreateSolidBrush, DeleteObject, DrawTextW, EndPaint,
    GetMonitorInfoW, InvalidateRect, MonitorFromPoint, SelectObject, SetBkMode, SetTextColor, SetWindowRgn,
    DT_CENTER, DT_SINGLELINE, DT_VCENTER, FW_SEMIBOLD, MONITORINFO, MONITOR_DEFAULTTONEAREST, PAINTSTRUCT,
    TRANSPARENT,
};
use windows::Win32::UI::HiDpi::GetDpiForSystem;
use windows::Win32::UI::WindowsAndMessaging::*;

const W: i32 = 52;
const H: i32 = 28;

/// 치던 글자의 바로 아래. 커서 자리를 알려 주지 않는 앱에서는 그 창의 아래쪽 가운데.
unsafe fn place(w: i32, h: i32, gap: i32) -> POINT {
    let mut gui = GUITHREADINFO { cbSize: std::mem::size_of::<GUITHREADINFO>() as u32, ..Default::default() };
    let _ = GetGUIThreadInfo(0, &mut gui);
    let caret = gui.rcCaret;
    let mut p = POINT { x: caret.left, y: caret.bottom + gap };
    if gui.hwndCaret.is_invalid() || caret.bottom <= caret.top || !ClientToScreen(gui.hwndCaret, &mut p).as_bool() {
        let mut r = RECT::default();
        let _ = GetWindowRect(GetForegroundWindow(), &mut r);
        p = POINT { x: (r.left + r.right - w) / 2, y: r.bottom - h - gap * 8 };
    }
    let mut m = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
    if GetMonitorInfoW(MonitorFromPoint(p, MONITOR_DEFAULTTONEAREST), &mut m).as_bool() {
        let r = m.rcWork;
        p.x = p.x.min(r.right - w).max(r.left);
        p.y = p.y.min(r.bottom - h).max(r.top);
    }
    p
}

pub unsafe fn show(label: PCWSTR) {
    let class = w!("OrotToastClass");
    let hwnd = FindWindowW(class, PCWSTR::null()).or_else(|_| {
        RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(wnd_proc), hbrBackground: CreateSolidBrush(rgb(0x2D2D2A)), lpszClassName: class, ..Default::default() });
        CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED | WS_EX_TRANSPARENT,
            class, None, WS_POPUP, 0, 0, 0, 0, None, None, None, None,
        )
    });
    let Ok(hwnd) = hwnd else { return };
    let dpi = GetDpiForSystem();
    let (w, h) = (px(W, dpi), px(H, dpi));
    let _ = SetWindowTextW(hwnd, label);
    let _ = SetLayeredWindowAttributes(hwnd, rgb(0), 245, LWA_ALPHA);
    SetWindowRgn(hwnd, CreateRoundRectRgn(0, 0, w + 1, h + 1, h, h), true);
    let at = place(w, h, px(6, dpi));
    let _ = SetWindowPos(hwnd, HWND_TOPMOST, at.x, at.y, w, h, SWP_NOACTIVATE | SWP_SHOWWINDOW);
    let _ = InvalidateRect(hwnd, None, true);
    SetTimer(hwnd, 1, 900, None);
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_TIMER => {
            let _ = KillTimer(hwnd, 1);
            let _ = ShowWindow(hwnd, SW_HIDE);
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let dc = BeginPaint(hwnd, &mut ps);
            let dpi = GetDpiForSystem();
            let mut r = RECT { right: px(W, dpi), bottom: px(H, dpi), ..Default::default() };
            let font = CreateFontW(-px(14, dpi), 0, 0, 0, FW_SEMIBOLD.0 as i32, 0, 0, 0, 1, 0, 0, 5, 0, w!("Malgun Gothic"));
            let old = SelectObject(dc, font);
            SetBkMode(dc, TRANSPARENT);
            SetTextColor(dc, rgb(0xEFEEE9));
            let mut label = [0u16; 8];
            let n = GetWindowTextW(hwnd, &mut label) as usize;
            DrawTextW(dc, &mut label[..n], &mut r, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
            SelectObject(dc, old);
            let _ = DeleteObject(font);
            let _ = EndPaint(hwnd, &ps);
        }
        _ => return DefWindowProcW(hwnd, msg, wparam, lparam),
    }
    LRESULT(0)
}

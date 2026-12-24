//! 설정 창. 트레이 스레드에서만 만들고 다룬다.
//!
//! 윈도우 기본 컨트롤만 쓰고, 카드·토글·목록 줄만 직접 그린다. 이 창이 잘못돼 데몬이 죽어도 입력은 각 앱의 DLL에서 계속된다.

use std::collections::BTreeSet;
use std::ffi::{c_void, OsString};
use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicIsize, Ordering};

use windows::core::{w, HSTRING, PCWSTR, PWSTR};
use windows::Win32::Foundation::{
    CloseHandle, BOOL, COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM,
};
use windows::Win32::Graphics::Gdi::{
    CreateFontIndirectW, CreateSolidBrush, DeleteObject, DrawTextW, FillRect, GetStockObject,
    GetSysColor, SelectObject, SetBkColor, SetBkMode, SetTextColor, COLOR_HIGHLIGHT,
    DRAW_TEXT_FORMAT, DT_END_ELLIPSIS, DT_LEFT, DT_NOPREFIX, DT_RIGHT, DT_SINGLELINE, DT_VCENTER,
    HBRUSH, HDC, HFONT, HGDIOBJ, TRANSPARENT, WHITE_BRUSH,
};
use windows::Win32::Graphics::GdiPlus::{
    FillModeAlternate, GdipAddPathArc, GdipClosePathFigure, GdipCreateFromHDC, GdipCreatePath,
    GdipCreatePen1, GdipCreateSolidFill, GdipDeleteBrush, GdipDeleteGraphics, GdipDeletePath,
    GdipDeletePen, GdipDrawPath, GdipFillPath, GdipSetSmoothingMode, GdiplusStartup,
    GdiplusStartupInput, SmoothingModeAntiAlias, UnitPixel,
};
use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::Controls::{
    InitCommonControlsEx, BST_CHECKED, CB_SETCUEBANNER, CDDS_PREPAINT, CDIS_FOCUS,
    CDIS_SHOWKEYBOARDCUES, CDRF_DODEFAULT, CDRF_SKIPDEFAULT, DRAWITEMSTRUCT, EM_SETCUEBANNER,
    ICC_STANDARD_CLASSES, INITCOMMONCONTROLSEX, NMCUSTOMDRAW, NMHDR, NM_CUSTOMDRAW,
    ODS_SELECTED,
};
use windows::Win32::UI::Controls::Dialogs::{
    GetOpenFileNameW, GetSaveFileNameW, OFN_EXPLORER, OFN_FILEMUSTEXIST, OFN_NOCHANGEDIR, OFN_OVERWRITEPROMPT,
    OPENFILENAMEW,
};
use windows::Win32::UI::HiDpi::{
    AdjustWindowRectExForDpi, GetDpiForSystem, SystemParametersInfoForDpi,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{EnableWindow, IsWindowEnabled};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::update::{self, State};
use crate::{exe_name, tray_icon, SNIPPET_MARK, TRAY};
use orot_tsf::protocol::ToggleKey;

static WINDOW: AtomicIsize = AtomicIsize::new(0);
/// 제목, 구역 이름, 본문, 설명 순서
static FONTS: [AtomicIsize; 4] = [const { AtomicIsize::new(0) }; 4];
const HEAD: usize = 0;
const SECTION: usize = 1;
const BODY: usize = 2;
const SMALL: usize = 3;

const PAGE: u32 = 0xF3F3F3;
const WHITE: u32 = 0xFFFFFF;
const LINE: u32 = 0xE5E5E5;
const TEXT: u32 = 0x1B1B1B;
const MUTED: u32 = 0x6B6B6B;
const FAINT: u32 = 0xA8A8A8;

// CI가 이 번호로 컨트롤을 찾는다 (.github/workflows/windows.yml)
const AUTO_MODE: i32 = 101;
const AUTO_SWITCH: i32 = 102;
const TYPO_FIX: i32 = 103;
const TOGGLE_KEY: i32 = 104;
const DOUBLE_TAP: i32 = 105;
const ESC_ENGLISH: i32 = 106;
const CAPS_DOUBLE: i32 = 107;
const APPS: i32 = 108;
const APP_NAME: i32 = 109;
const APP_ADD: i32 = 110;
const APP_REMOVE: i32 = 111;
const WORDS: i32 = 112;
const WORD_REMOVE: i32 = 113;
const WORD_CLEAR: i32 = 114;
const MODEL: i32 = 115;
const UPDATE: i32 = 116;
const APPS_EMPTY: i32 = 117;
const WORDS_EMPTY: i32 = 118;
const LEARN_WORDS: i32 = 119;
const SEBEOLSIK: i32 = 120;
const NEW_WORD: i32 = 121;
const NEW_TEXT: i32 = 122;
const WORD_ADD: i32 = 123;
const IMPORT: i32 = 124;
const EXPORT: i32 = 125;
// 글자만 있는 칸: 카드 위 본문, 카드 위 설명, 카드 밖
const LABEL: i32 = -1;
const NOTE: i32 = -2;
const OUTSIDE: i32 = -3;

/// 줄 전체가 토글인 체크박스와 그 설명
const TOGGLES: [(i32, i32, &str, &str); 7] = [
    (AUTO_MODE, 100, "자동 모드", "끄면 한/영 키로만 바꿉니다"),
    (AUTO_SWITCH, 152, "자동 한/영 전환", "dkssud을 치면 안녕으로 바꿉니다"),
    (TYPO_FIX, 204, "두벌식 오타 교정", "Shift가 밀리거나 순서가 바뀐 것을 바로잡습니다"),
    (LEARN_WORDS, 256, "자주 쓰는 말 배우기", "두 번 이상 쓴 말을 이 PC에만 기억합니다"),
    (ESC_ENGLISH, 456, "ESC를 누르면 영문으로", "Vim이나 IDE를 쓸 때 편합니다"),
    (CAPS_DOUBLE, 508, "Caps Lock으로 쌍자음", "켜져 있는 동안 ㄱ을 ㄲ으로 칩니다"),
    (SEBEOLSIK, 560, "세벌식 최종 자판", "두벌식 대신 세벌식으로 칩니다"),
];
const ROW: i32 = 52;
const COL: i32 = 356;
const LEFT: i32 = 20;
const RIGHT: i32 = 392;
/// 흰 카드와 그 안의 목록 테두리 (x, y, 너비, 높이)
const CARDS: [(i32, i32, i32, i32); 6] = [
    (LEFT, 100, COL, ROW * 6),
    (LEFT, 456, COL, ROW * 3),
    (RIGHT, 100, COL, 204),
    (RIGHT, 344, COL, 268),
    (RIGHT + 14, 136, COL - 28, 112),
    (RIGHT + 14, 380, COL - 28, 144),
];
/// 카드 안에서 줄을 나누는 선의 y
const DIVIDERS: [i32; 7] = [152, 204, 256, 308, 360, 508, 560];

const TOGGLE_KEYS: [(ToggleKey, &str); 3] = [
    (ToggleKey::DoubleTap, "한/영 두 번 누르기"),
    (ToggleKey::Ctrl, "Ctrl + 한/영"),
    (ToggleKey::Off, "사용 안 함"),
];
const DOUBLE_TAP_MS: [(u16, &str); 5] = [
    (150, "아주 빠르게 (150ms)"),
    (250, "빠르게 (250ms)"),
    (320, "보통 (320ms)"),
    (450, "느리게 (450ms)"),
    (600, "아주 느리게 (600ms)"),
];

/// 열려 있는 설정 창
pub fn window() -> Option<HWND> {
    match WINDOW.load(Ordering::Relaxed) {
        0 => None,
        h => Some(HWND(h as *mut c_void)),
    }
}

/// 설정 창을 열거나, 이미 열려 있으면 앞으로 가져온다.
pub unsafe fn open() {
    if let Some(hwnd) = window() {
        let _ = ShowWindow(hwnd, SW_RESTORE);
        let _ = SetForegroundWindow(hwnd);
        return;
    }
    let _ = InitCommonControlsEx(&INITCOMMONCONTROLSEX {
        dwSize: std::mem::size_of::<INITCOMMONCONTROLSEX>() as u32,
        dwICC: ICC_STANDARD_CLASSES,
    });
    static GDIPLUS: std::sync::Once = std::sync::Once::new();
    GDIPLUS.call_once(|| {
        let input = GdiplusStartupInput { GdiplusVersion: 1, ..Default::default() };
        let mut token = 0usize;
        GdiplusStartup(&mut token, &input, std::ptr::null_mut());
    });
    let hinst = GetModuleHandleW(None).unwrap_or_default();
    let class = w!("OrotSettingsClass");
    // 두 번째부터는 이미 등록돼 있어 실패하지만 상관없다
    RegisterClassW(&WNDCLASSW {
        lpfnWndProc: Some(wnd_proc),
        hInstance: hinst.into(),
        lpszClassName: class,
        hIcon: tray_icon(),
        hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
        ..Default::default()
    });

    let dpi = GetDpiForSystem();
    let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX | WS_CLIPCHILDREN;
    let mut r = RECT {
        left: 0,
        top: 0,
        right: px(RIGHT + COL + LEFT, dpi),
        bottom: px(632, dpi),
    };
    let _ = AdjustWindowRectExForDpi(&mut r, style, false, WINDOW_EX_STYLE(0), dpi);
    let (w, h) = (r.right - r.left, r.bottom - r.top);
    let Ok(hwnd) = CreateWindowExW(
        WINDOW_EX_STYLE(0),
        class,
        w!("오롯 설정"),
        style,
        ((GetSystemMetrics(SM_CXSCREEN) - w) / 2).max(0),
        ((GetSystemMetrics(SM_CYSCREEN) - h) / 2).max(0),
        w,
        h,
        None,
        None,
        hinst,
        None,
    ) else {
        return;
    };
    WINDOW.store(hwnd.0 as isize, Ordering::Relaxed);

    let mut m = NONCLIENTMETRICSW {
        cbSize: std::mem::size_of::<NONCLIENTMETRICSW>() as u32,
        ..Default::default()
    };
    let _ = SystemParametersInfoForDpi(
        SPI_GETNONCLIENTMETRICS.0,
        m.cbSize,
        Some(&mut m as *mut _ as *mut c_void),
        0,
        dpi,
    );
    for (slot, (size, weight)) in FONTS.iter().zip([(24, 600), (14, 600), (14, 400), (12, 400)]) {
        let mut f = m.lfMessageFont;
        f.lfHeight = -px(size, dpi);
        f.lfWeight = weight;
        slot.store(CreateFontIndirectW(&f).0 as isize, Ordering::Relaxed);
    }

    build(hwnd, dpi);
    refresh(hwnd);
    let _ = ShowWindow(hwnd, SW_SHOW);
    let _ = SetForegroundWindow(hwnd);
}

/// 업데이트 스레드가 상태를 바꿨을 때 부른다. 창은 트레이 스레드의 것이라 메시지로 알린다.
pub fn update_changed() {
    if let Some(hwnd) = window() {
        let _ = unsafe { PostMessageW(hwnd, WM_UPDATE_CHANGED, WPARAM(0), LPARAM(0)) };
    }
}
const WM_UPDATE_CHANGED: u32 = WM_APP + 2;

fn font(i: usize) -> HFONT {
    HFONT(FONTS[i].load(Ordering::Relaxed) as *mut c_void)
}

fn rgb(c: u32) -> COLORREF {
    COLORREF((c & 0xFF) << 16 | c & 0xFF00 | c >> 16)
}

fn px(v: i32, dpi: u32) -> i32 {
    v * dpi as i32 / 96
}

unsafe fn build(hwnd: HWND, dpi: u32) {
    const BUTTON: PCWSTR = w!("BUTTON");
    const STATIC: PCWSTR = w!("STATIC");
    const COMBO: PCWSTR = w!("COMBOBOX");
    const LIST: PCWSTR = w!("LISTBOX");
    const EDIT: PCWSTR = w!("EDIT");
    let add = |class: PCWSTR, text: &str, style: i32, id: i32, x: i32, y: i32, w: i32, h: i32, f: usize| {
        if let Ok(c) = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            class,
            &HSTRING::from(text),
            WS_CHILD | WS_VISIBLE | WINDOW_STYLE(style as u32),
            px(x, dpi),
            px(y, dpi),
            px(w, dpi),
            px(h, dpi),
            hwnd,
            HMENU(id as isize as *mut c_void),
            None,
            None,
        ) {
            SendMessageW(c, WM_SETFONT, WPARAM(font(f).0 as usize), LPARAM(1));
        }
    };
    let tab = WS_TABSTOP.0 as i32;
    let select = tab | CBS_DROPDOWNLIST | WS_VSCROLL.0 as i32;
    let list = tab
        | LBS_NOINTEGRALHEIGHT
        | LBS_OWNERDRAWFIXED
        | LBS_HASSTRINGS
        | LBS_NOTIFY
        | WS_VSCROLL.0 as i32;
    let right = 0x2; // SS_RIGHT
    let middle = 0x201; // SS_CENTER | SS_CENTERIMAGE
    let toggle = |i: usize| {
        let (id, y, title, _) = TOGGLES[i];
        add(BUTTON, title, tab | BS_AUTOCHECKBOX, id, LEFT + 1, y + 1, COL - 2, ROW - 2, BODY);
    };

    add(STATIC, "오롯", 0, OUTSIDE, LEFT, 18, 200, 34, HEAD);

    // 만드는 순서가 Tab 순서다
    add(STATIC, "자동 변환", 0, OUTSIDE, LEFT, 74, COL, 20, SECTION);
    toggle(0);
    toggle(1);
    toggle(2);
    toggle(3);
    add(STATIC, "자동 모드 켜고 끄는 키", 0, LABEL, LEFT + 14, 324, 160, 20, BODY);
    add(COMBO, "", select, TOGGLE_KEY, LEFT + 182, 320, 160, 200, BODY);
    add(STATIC, "두 번 누르는 속도", 0, LABEL, LEFT + 14, 376, 160, 20, BODY);
    add(COMBO, "", select, DOUBLE_TAP, LEFT + 182, 372, 160, 200, BODY);
    add(STATIC, "키", 0, OUTSIDE, LEFT, 430, COL, 20, SECTION);
    toggle(4);
    toggle(5);
    toggle(6);

    let (x, w) = (RIGHT + 14, COL - 28);
    add(STATIC, "한글로 바꾸지 않을 앱", 0, OUTSIDE, RIGHT, 74, COL, 20, SECTION);
    add(STATIC, "이 앱에서는 영문으로 친 글자를 그대로 둡니다.", 0, NOTE, x, 112, w, 18, SMALL);
    add(LIST, "", list, APPS, x + 4, 140, w - 8, 104, BODY);
    add(STATIC, "추가한 앱이 없습니다", middle, APPS_EMPTY, x + 4, 140, w - 8, 104, SMALL);
    add(COMBO, "", tab | CBS_DROPDOWN | CBS_AUTOHSCROLL | WS_VSCROLL.0 as i32, APP_NAME, x, 260, 184, 240, BODY);
    add(BUTTON, "추가", tab, APP_ADD, x + 192, 259, 64, 30, BODY);
    add(BUTTON, "삭제", tab, APP_REMOVE, x + 264, 259, 64, 30, BODY);

    add(STATIC, "단어와 상용구", 0, OUTSIDE, RIGHT, 318, COL, 20, SECTION);
    add(STATIC, "배운 말과 직접 넣은 말입니다. (ㅈㅅ → 죄송합니다)", 0, NOTE, x, 356, w, 18, SMALL);
    add(LIST, "", list, WORDS, x + 4, 384, w - 8, 136, BODY);
    add(STATIC, "아직 없습니다", middle, WORDS_EMPTY, x + 4, 384, w - 8, 136, SMALL);
    let edit = tab | WS_BORDER.0 as i32 | ES_AUTOHSCROLL;
    add(EDIT, "", edit, NEW_WORD, x, 533, 96, 28, BODY);
    add(EDIT, "", edit, NEW_TEXT, x + 104, 533, 152, 28, BODY);
    add(BUTTON, "추가", tab, WORD_ADD, x + 264, 532, 64, 30, BODY);
    add(BUTTON, "가져오기", tab, IMPORT, x, 571, 76, 30, BODY);
    add(BUTTON, "내보내기", tab, EXPORT, x + 80, 571, 76, 30, BODY);
    add(BUTTON, "모두 지우기", tab, WORD_CLEAR, x + 160, 571, 100, 30, BODY);
    add(BUTTON, "삭제", tab, WORD_REMOVE, x + 264, 571, 64, 30, BODY);

    add(STATIC, "", right, MODEL, LEFT + 200, 28, 368, 18, SMALL);
    add(BUTTON, "", tab, UPDATE, RIGHT + COL - 148, 21, 148, 30, BODY);

    for id in [APPS, WORDS] {
        send(hwnd, id, LB_SETITEMHEIGHT, 0, px(30, dpi) as isize);
    }
    let hint = HSTRING::from("앱 이름 (code.exe)");
    send(hwnd, APP_NAME, CB_SETCUEBANNER, 0, hint.as_ptr() as isize);
    for (id, hint) in [(NEW_WORD, "단어·줄임말"), (NEW_TEXT, "풀어 쓸 글 (없어도 됨)")] {
        let hint = HSTRING::from(hint);
        send(hwnd, id, EM_SETCUEBANNER, 1, hint.as_ptr() as isize);
    }
    for (_, label) in TOGGLE_KEYS {
        add_string(hwnd, TOGGLE_KEY, CB_ADDSTRING, label);
    }
    for (_, label) in DOUBLE_TAP_MS {
        add_string(hwnd, DOUBLE_TAP, CB_ADDSTRING, label);
    }
}

/// 모서리가 둥근 사각형. GDI는 곡선이 계단처럼 보여 GDI+로 그린다.
unsafe fn round_rect(dc: HDC, r: RECT, radius: i32, fill: Option<u32>, line: Option<(u32, i32)>) {
    let (mut g, mut path) = (std::ptr::null_mut(), std::ptr::null_mut());
    GdipCreateFromHDC(dc, &mut g);
    GdipSetSmoothingMode(g, SmoothingModeAntiAlias);
    GdipCreatePath(FillModeAlternate, &mut path);
    let d = (radius * 2) as f32;
    let (x, y) = (r.left as f32, r.top as f32);
    let (x2, y2) = (r.right as f32 - 1.0 - d, r.bottom as f32 - 1.0 - d);
    for (cx, cy, from) in [(x, y, 180.0), (x2, y, 270.0), (x2, y2, 0.0), (x, y2, 90.0)] {
        GdipAddPathArc(path, cx, cy, d, d, from, 90.0);
    }
    GdipClosePathFigure(path);
    if let Some(c) = fill {
        let mut brush = std::ptr::null_mut();
        GdipCreateSolidFill(0xFF00_0000 | c, &mut brush);
        GdipFillPath(g, brush.cast(), path);
        GdipDeleteBrush(brush.cast());
    }
    if let Some((c, width)) = line {
        let mut pen = std::ptr::null_mut();
        GdipCreatePen1(0xFF00_0000 | c, width as f32, UnitPixel, &mut pen);
        GdipDrawPath(g, pen, path);
        GdipDeletePen(pen);
    }
    GdipDeletePath(path);
    GdipDeleteGraphics(g);
}

unsafe fn fill(dc: HDC, r: &RECT, color: u32) {
    let brush = CreateSolidBrush(rgb(color));
    FillRect(dc, r, brush);
    let _ = DeleteObject(brush);
}

unsafe fn text(dc: HDC, s: &str, mut r: RECT, f: usize, color: u32, align: DRAW_TEXT_FORMAT) {
    // 빈 Vec의 주소는 읽을 수 없는데 DrawTextW는 길이 0이어도 읽는다
    if s.is_empty() {
        return;
    }
    let old = SelectObject(dc, font(f));
    SetTextColor(dc, rgb(color));
    SetBkMode(dc, TRANSPARENT);
    let mut wide: Vec<u16> = s.encode_utf16().collect();
    let flags = align | DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX | DT_END_ELLIPSIS;
    DrawTextW(dc, &mut wide, &mut r, flags);
    SelectObject(dc, old);
}

/// 배경과 카드. 테마 버튼이 둥근 모서리 뒤를 채울 때도 부모의 이 그림을 가져간다.
unsafe fn draw_page(hwnd: HWND, dc: HDC) {
    let dpi = GetDpiForSystem();
    let mut all = RECT::default();
    let _ = GetClientRect(hwnd, &mut all);
    fill(dc, &all, PAGE);
    let at = |x, y, w, h| RECT {
        left: px(x, dpi),
        top: px(y, dpi),
        right: px(x + w, dpi),
        bottom: px(y + h, dpi),
    };
    for (x, y, w, h) in CARDS {
        round_rect(dc, at(x, y, w, h), px(6, dpi), Some(WHITE), Some((LINE, px(1, dpi))));
    }
    for y in DIVIDERS {
        let mut r = at(LEFT + 1, y, COL - 2, 1);
        r.bottom = r.top + px(1, dpi).max(1);
        fill(dc, &r, LINE);
    }
}

/// 체크박스를 제목·설명·스위치가 있는 한 줄로 그린다. 누르기와 화면 낭독은 기본 컨트롤이 맡는다.
unsafe fn draw_toggle(n: &NMCUSTOMDRAW) -> bool {
    let id = n.hdr.idFrom as i32;
    let Some((_, _, title, note)) = TOGGLES.iter().find(|t| t.0 == id) else { return false };
    let dpi = GetDpiForSystem();
    let (dc, r) = (n.hdc, n.rc);
    let enabled = IsWindowEnabled(n.hdr.hwndFrom).as_bool();
    let on = SendMessageW(n.hdr.hwndFrom, BM_GETCHECK, WPARAM(0), LPARAM(0)).0 == BST_CHECKED.0 as isize;
    fill(dc, &r, WHITE);

    let x = r.left + px(13, dpi);
    let (w, h) = (px(40, dpi), px(20, dpi));
    let sx = r.right - px(13, dpi) - w;
    let row = |top: i32, height: i32| RECT {
        left: x,
        top: r.top + px(top, dpi),
        right: sx - px(8, dpi),
        bottom: r.top + px(top + height, dpi),
    };
    text(dc, title, row(6, 20), BODY, if enabled { TEXT } else { FAINT }, DT_LEFT);
    text(dc, note, row(26, 18), SMALL, if enabled { MUTED } else { FAINT }, DT_LEFT);

    let sy = (r.top + r.bottom - h) / 2;
    let track = RECT { left: sx, top: sy, right: sx + w, bottom: sy + h };
    let bgr = GetSysColor(COLOR_HIGHLIGHT);
    let accent = if enabled { (bgr & 0xFF) << 16 | bgr & 0xFF00 | bgr >> 16 & 0xFF } else { 0xC8C8C8 };
    let edge = if enabled { 0x8A8A8A } else { 0xC8C8C8 };
    let radius = (h - 1) / 2;
    if on {
        round_rect(dc, track, radius, Some(accent), None);
    } else {
        round_rect(dc, track, radius, Some(WHITE), Some((edge, px(1, dpi))));
    }
    let k = px(12, dpi);
    let kx = if on { sx + w - k - px(4, dpi) } else { sx + px(4, dpi) };
    let ky = sy + (h - k) / 2;
    let knob = RECT { left: kx, top: ky, right: kx + k, bottom: ky + k };
    round_rect(dc, knob, (k - 1) / 2, Some(if on { WHITE } else { edge }), None);

    let state = n.uItemState.0;
    if state & CDIS_FOCUS.0 != 0 && state & CDIS_SHOWKEYBOARDCUES.0 != 0 {
        let m = px(2, dpi);
        let ring = RECT { left: r.left + m, top: r.top + m, right: r.right - m, bottom: r.bottom - m };
        round_rect(dc, ring, px(4, dpi), None, Some((TEXT, px(2, dpi))));
    }
    true
}

/// 목록의 한 줄. 탭 앞은 왼쪽, 뒤는 오른쪽에 흐리게.
unsafe fn draw_row(d: &DRAWITEMSTRUCT) {
    let (dc, r) = (d.hDC, d.rcItem);
    fill(dc, &r, WHITE);
    let Some(row) = row_text(d.hwndItem, d.itemID as usize) else { return };
    let dpi = GetDpiForSystem();
    if d.itemState.0 & ODS_SELECTED.0 != 0 {
        round_rect(dc, r, px(4, dpi), Some(0xE9F1FA), None);
    }
    let inner = RECT { left: r.left + px(10, dpi), right: r.right - px(10, dpi), ..r };
    let (name, note) = row.split_once('\t').unwrap_or((&row, ""));
    text(dc, name, RECT { right: inner.right - px(110, dpi), ..inner }, BODY, TEXT, DT_LEFT);
    text(dc, note, RECT { left: inner.right - px(106, dpi), ..inner }, SMALL, MUTED, DT_RIGHT);
}

unsafe fn send(hwnd: HWND, id: i32, msg: u32, wparam: usize, lparam: isize) -> isize {
    match GetDlgItem(hwnd, id) {
        Ok(c) => SendMessageW(c, msg, WPARAM(wparam), LPARAM(lparam)).0,
        Err(_) => -1,
    }
}

unsafe fn add_string(hwnd: HWND, id: i32, msg: u32, text: &str) {
    let text = HSTRING::from(text);
    send(hwnd, id, msg, 0, text.as_ptr() as isize);
}

unsafe fn enable(hwnd: HWND, id: i32, on: bool) {
    if let Ok(c) = GetDlgItem(hwnd, id) {
        let _ = EnableWindow(c, on);
    }
}

unsafe fn show(hwnd: HWND, id: i32, on: bool) {
    if let Ok(c) = GetDlgItem(hwnd, id) {
        let _ = ShowWindow(c, if on { SW_SHOWNA } else { SW_HIDE });
    }
}

unsafe fn fill_list(hwnd: HWND, id: i32, rows: &[String]) {
    let selected = send(hwnd, id, LB_GETCURSEL, 0, 0).max(0) as usize;
    send(hwnd, id, LB_RESETCONTENT, 0, 0);
    for row in rows {
        add_string(hwnd, id, LB_ADDSTRING, row);
    }
    if !rows.is_empty() {
        send(hwnd, id, LB_SETCURSEL, selected.min(rows.len() - 1), 0);
    }
    let empty = if id == APPS { APPS_EMPTY } else { WORDS_EMPTY };
    show(hwnd, id, !rows.is_empty());
    show(hwnd, empty, rows.is_empty());
}

unsafe fn row_text(list: HWND, i: usize) -> Option<String> {
    let len = SendMessageW(list, LB_GETTEXTLEN, WPARAM(i), LPARAM(0)).0;
    let mut buf = vec![0u16; usize::try_from(len).ok()? + 1];
    SendMessageW(list, LB_GETTEXT, WPARAM(i), LPARAM(buf.as_mut_ptr() as isize));
    Some(String::from_utf16_lossy(&buf[..len as usize]))
}

/// 선택한 줄
unsafe fn selected(hwnd: HWND, id: i32) -> Option<String> {
    let i = usize::try_from(send(hwnd, id, LB_GETCURSEL, 0, 0)).ok()?;
    row_text(GetDlgItem(hwnd, id).ok()?, i)
}

unsafe fn edit_text(hwnd: HWND, id: i32) -> String {
    let mut buf = [0u16; 1001];
    let n = GetDlgItemTextW(hwnd, id, &mut buf) as usize;
    String::from_utf16_lossy(&buf[..n]).trim().to_string()
}

unsafe fn tell(hwnd: HWND, text: &str) {
    MessageBoxW(hwnd, &HSTRING::from(text), w!("오롯 설정"), MB_OK | MB_ICONINFORMATION);
}

/// 저장하거나 열 파일을 고르게 한다
unsafe fn ask_file(hwnd: HWND, save: bool) -> Option<PathBuf> {
    let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    let mut path = [0u16; 1024];
    if save {
        for (d, s) in path.iter_mut().zip("오롯 단어와 설정.tsv".encode_utf16()) {
            *d = s;
        }
    }
    let mut ask = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: hwnd,
        lpstrFilter: w!("오롯 파일 (*.tsv)\0*.tsv\0모든 파일\0*.*\0"),
        lpstrFile: PWSTR(path.as_mut_ptr()),
        nMaxFile: path.len() as u32,
        lpstrDefExt: w!("tsv"),
        Flags: OFN_EXPLORER | OFN_NOCHANGEDIR | if save { OFN_OVERWRITEPROMPT } else { OFN_FILEMUSTEXIST },
        ..Default::default()
    };
    let ok = if save { GetSaveFileNameW(&mut ask) } else { GetOpenFileNameW(&mut ask) };
    let len = path.iter().position(|&c| c == 0)?;
    ok.as_bool().then(|| OsString::from_wide(&path[..len]).into())
}

/// 현재 설정을 화면에 옮긴다. 트레이나 단축키로 바뀌었을 수 있어 창이 앞으로 올 때마다 부른다.
unsafe fn refresh(hwnd: HWND) {
    let Some(d) = TRAY.get() else { return };
    let cfg = d.config().clone();
    let o = cfg.opts;
    for (id, on) in [
        (AUTO_MODE, !o.manual_mode),
        (AUTO_SWITCH, o.auto_switch),
        (TYPO_FIX, o.typo_fix),
        (LEARN_WORDS, o.learn_words),
        (ESC_ENGLISH, o.esc_to_english),
        (CAPS_DOUBLE, o.caps_double),
        (SEBEOLSIK, o.sebeolsik),
    ] {
        send(hwnd, id, BM_SETCHECK, on as usize, 0);
    }
    enable(hwnd, AUTO_SWITCH, !o.manual_mode);
    enable(hwnd, TYPO_FIX, !o.manual_mode && !o.sebeolsik);
    enable(hwnd, CAPS_DOUBLE, !o.sebeolsik);
    enable(hwnd, DOUBLE_TAP, o.toggle_key == ToggleKey::DoubleTap);
    let key = TOGGLE_KEYS.iter().position(|(k, _)| *k == o.toggle_key);
    send(hwnd, TOGGLE_KEY, CB_SETCURSEL, key.unwrap_or(0), 0);
    let speed = DOUBLE_TAP_MS.iter().position(|(ms, _)| *ms >= o.double_tap_ms);
    send(hwnd, DOUBLE_TAP, CB_SETCURSEL, speed.unwrap_or(DOUBLE_TAP_MS.len() - 1), 0);

    fill_list(hwnd, APPS, &cfg.excluded);
    let words = d.learned_words();
    fill_list(hwnd, WORDS, &words);
    enable(hwnd, APP_REMOVE, !cfg.excluded.is_empty());
    enable(hwnd, WORD_REMOVE, !words.is_empty());
    enable(hwnd, WORD_CLEAR, !words.is_empty());

    let model = d.advisor().model.as_ref().map(|m| m.version().to_string());
    let version = match model {
        Some(v) => format!("버전 {} · 모델 {v}", env!("CARGO_PKG_VERSION")),
        None => "모델을 읽지 못했습니다. 두벌식 입력만 됩니다.".to_string(),
    };
    let (status, action, ready) = match &*update::state() {
        State::Idle => (version, "업데이트 확인".to_string(), true),
        State::Checking => (version, "확인하는 중…".into(), false),
        State::Latest => (format!("최신입니다 · {version}"), "업데이트 확인".into(), true),
        State::Available(r) => (version, format!("{} 설치", r.version), true),
        State::Installing => (version, "내려받는 중…".into(), false),
        State::Failed(why) => (why.to_string(), "다시 시도".into(), true),
    };
    for (id, label) in [(MODEL, status), (UPDATE, action)] {
        if let Ok(c) = GetDlgItem(hwnd, id) {
            let _ = SetWindowTextW(c, &HSTRING::from(label));
        }
    }
    enable(hwnd, UPDATE, ready);
}

/// 창이 떠 있는 앱들의 실행 파일 이름
unsafe fn running_apps() -> BTreeSet<String> {
    unsafe extern "system" fn each(hwnd: HWND, out: LPARAM) -> BOOL {
        let out = &mut *(out.0 as *mut BTreeSet<String>);
        if IsWindowVisible(hwnd).as_bool() && GetWindowTextLengthW(hwnd) > 0 {
            let mut pid = 0;
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            if let Ok(p) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) {
                let mut buf = [0u16; 1024];
                let mut n = buf.len() as u32;
                if QueryFullProcessImageNameW(p, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut n)
                    .is_ok()
                {
                    out.extend(exe_name(&String::from_utf16_lossy(&buf[..n as usize])));
                }
                let _ = CloseHandle(p);
            }
        }
        BOOL(1)
    }
    let mut out = BTreeSet::new();
    let _ = EnumWindows(Some(each), LPARAM(&mut out as *mut _ as isize));
    out.remove("orot-daemon.exe");
    // 스토어 앱의 창틀일 뿐 실제 앱이 아니다
    out.remove("applicationframehost.exe");
    out
}

unsafe fn on_command(hwnd: HWND, id: i32, code: u32) {
    let Some(d) = TRAY.get() else { return };
    let checked = || send(hwnd, id, BM_GETCHECK, 0, 0) == BST_CHECKED.0 as isize;
    match (id, code) {
        (AUTO_MODE, BN_CLICKED) => d.update(|c| c.opts.manual_mode = !checked()),
        (AUTO_SWITCH, BN_CLICKED) => d.update(|c| c.opts.auto_switch = checked()),
        (TYPO_FIX, BN_CLICKED) => d.update(|c| c.opts.typo_fix = checked()),
        (LEARN_WORDS, BN_CLICKED) => d.update(|c| c.opts.learn_words = checked()),
        (ESC_ENGLISH, BN_CLICKED) => d.update(|c| c.opts.esc_to_english = checked()),
        (CAPS_DOUBLE, BN_CLICKED) => d.update(|c| c.opts.caps_double = checked()),
        (SEBEOLSIK, BN_CLICKED) => d.update(|c| c.opts.sebeolsik = checked()),
        (TOGGLE_KEY, CBN_SELCHANGE) => {
            let i = send(hwnd, id, CB_GETCURSEL, 0, 0) as usize;
            if let Some((key, _)) = TOGGLE_KEYS.get(i) {
                d.update(|c| c.opts.toggle_key = *key);
            }
        }
        (DOUBLE_TAP, CBN_SELCHANGE) => {
            let i = send(hwnd, id, CB_GETCURSEL, 0, 0) as usize;
            if let Some((ms, _)) = DOUBLE_TAP_MS.get(i) {
                d.update(|c| c.opts.double_tap_ms = *ms);
            }
        }
        (UPDATE, BN_CLICKED) => update::advance(d),
        (APP_NAME, CBN_DROPDOWN) => {
            send(hwnd, id, CB_RESETCONTENT, 0, 0);
            for app in running_apps() {
                add_string(hwnd, id, CB_ADDSTRING, &app);
            }
            return;
        }
        (APP_ADD, BN_CLICKED) => {
            let Ok(edit) = GetDlgItem(hwnd, APP_NAME) else { return };
            let mut buf = [0u16; 512];
            let n = GetWindowTextW(edit, &mut buf) as usize;
            let Some(app) = exe_name(&String::from_utf16_lossy(&buf[..n])) else { return };
            d.update(|c| {
                if !c.excluded.contains(&app) {
                    c.excluded.push(app);
                    c.excluded.sort();
                }
            });
            let _ = SetWindowTextW(edit, w!(""));
        }
        (APP_REMOVE, BN_CLICKED) => {
            let Some(app) = selected(hwnd, APPS) else { return };
            d.update(|c| c.excluded.retain(|a| *a != app));
        }
        (WORD_REMOVE, BN_CLICKED) => {
            let Some(row) = selected(hwnd, WORDS) else { return };
            match row.split_once('\t') {
                Some((key, note)) if note.starts_with(SNIPPET_MARK) => d.remove_snippet(key),
                Some((word, _)) => d.forget(Some(word)),
                None => return,
            }
        }
        (WORD_ADD, BN_CLICKED) => {
            if !d.add_word(&edit_text(hwnd, NEW_WORD), &edit_text(hwnd, NEW_TEXT)) {
                tell(hwnd, "띄어쓰기와 숫자, 기호 없이 글자로만 된 낱말을 넣어 주세요.");
                return;
            }
            for id in [NEW_WORD, NEW_TEXT] {
                let _ = SetDlgItemTextW(hwnd, id, w!(""));
            }
        }
        (EXPORT, BN_CLICKED) => {
            let Some(path) = ask_file(hwnd, true) else { return };
            tell(hwnd, match d.export(&path) {
                Ok(()) => "내보냈습니다. 자주 쓴 말이 들어 있으니 다른 사람에게 주지 마세요.",
                Err(_) => "파일을 쓰지 못했습니다.",
            });
        }
        (IMPORT, BN_CLICKED) => {
            let Some(path) = ask_file(hwnd, false) else { return };
            let ok = d.import(&path);
            refresh(hwnd);
            tell(hwnd, if ok { "단어와 상용구를 더하고 설정을 바꿨습니다." } else { "오롯에서 내보낸 파일이 아닙니다." });
            return;
        }
        (WORD_CLEAR, BN_CLICKED) => {
            let answer = MessageBoxW(
                hwnd,
                w!("배운 단어와 직접 넣은 단어를 모두 지울까요? 되돌릴 수 없습니다. 상용구는 남습니다."),
                w!("오롯 설정"),
                MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2,
            );
            if answer != IDYES {
                return;
            }
            d.forget(None);
        }
        _ => return,
    }
    refresh(hwnd);
}

unsafe fn page_brush() -> HBRUSH {
    static BRUSH: std::sync::OnceLock<isize> = std::sync::OnceLock::new();
    HBRUSH(*BRUSH.get_or_init(|| CreateSolidBrush(rgb(PAGE)).0 as isize) as *mut c_void)
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_COMMAND => {
            let id = (wparam.0 & 0xFFFF) as i32;
            // ESC는 IsDialogMessage가 IDCANCEL로 바꿔 보낸다
            if id == IDCANCEL.0 {
                let _ = DestroyWindow(hwnd);
            } else {
                on_command(hwnd, id, (wparam.0 >> 16 & 0xFFFF) as u32);
            }
            LRESULT(0)
        }
        WM_ACTIVATE if wparam.0 & 0xFFFF != 0 => {
            refresh(hwnd);
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_UPDATE_CHANGED => {
            refresh(hwnd);
            LRESULT(0)
        }
        WM_ERASEBKGND => {
            draw_page(hwnd, HDC(wparam.0 as *mut c_void));
            LRESULT(1)
        }
        WM_NOTIFY if (*(lparam.0 as *const NMHDR)).code == NM_CUSTOMDRAW => {
            let n = &*(lparam.0 as *const NMCUSTOMDRAW);
            let skip = n.dwDrawStage == CDDS_PREPAINT && draw_toggle(n);
            LRESULT(if skip { CDRF_SKIPDEFAULT } else { CDRF_DODEFAULT } as isize)
        }
        WM_DRAWITEM => {
            draw_row(&*(lparam.0 as *const DRAWITEMSTRUCT));
            LRESULT(1)
        }
        WM_CTLCOLORLISTBOX | WM_CTLCOLORBTN => LRESULT(GetStockObject(WHITE_BRUSH).0 as isize),
        WM_CTLCOLORSTATIC => {
            let dc = HDC(wparam.0 as *mut c_void);
            let id = GetDlgCtrlID(HWND(lparam.0 as *mut c_void));
            let muted = matches!(id, NOTE | MODEL | APPS_EMPTY | WORDS_EMPTY);
            SetTextColor(dc, rgb(if muted { MUTED } else { TEXT }));
            if matches!(id, OUTSIDE | MODEL) {
                SetBkColor(dc, rgb(PAGE));
                return LRESULT(page_brush().0 as isize);
            }
            SetBkColor(dc, rgb(WHITE));
            LRESULT(GetStockObject(WHITE_BRUSH).0 as isize)
        }
        WM_DESTROY => {
            WINDOW.store(0, Ordering::Relaxed);
            for f in &FONTS {
                let _ = DeleteObject(HGDIOBJ(f.swap(0, Ordering::Relaxed) as *mut c_void));
            }
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

//! 설정 창. 트레이 스레드에서만 만들고 다룬다.
//!
//! 색과 모양은 맥 설정 창(macos/OrotIM/Sources/Theme.swift)과 같다. 컨트롤은 윈도우 기본 것이고 그리기만 직접 한다. 이 창이 잘못돼 데몬이 죽어도 입력은 각 앱의 DLL에서 계속된다.

use std::collections::BTreeSet;
use std::ffi::{c_void, OsString};
use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicIsize, AtomicUsize, Ordering};

use windows::core::{w, HSTRING, PCWSTR, PWSTR};
use windows::Win32::Foundation::{
    CloseHandle, BOOL, COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM,
};
use windows::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMWA_CAPTION_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE,
};
use windows::Win32::Graphics::Gdi::{
    AddFontMemResourceEx, CreateFontIndirectW, DeleteObject, DrawTextW, FillRect, GetStockObject,
    InvalidateRect, SelectObject, SetBkColor, SetBkMode, SetDCBrushColor, SetTextColor, DC_BRUSH,
    DEFAULT_CHARSET, DRAW_TEXT_FORMAT, DT_CENTER, DT_END_ELLIPSIS, DT_LEFT, DT_NOPREFIX, DT_RIGHT,
    DT_SINGLELINE, DT_VCENTER, HBRUSH, HDC, HFONT, HGDIOBJ, TRANSPARENT,
};
use windows::Win32::Graphics::GdiPlus::{
    FillModeAlternate, GdipAddPathArc, GdipClosePathFigure, GdipCreateFromHDC, GdipCreatePath,
    GdipCreatePen1, GdipCreateSolidFill, GdipDeleteBrush, GdipDeleteGraphics, GdipDeletePath,
    GdipDeletePen, GdipDrawPath, GdipFillPath, GdipSetSmoothingMode, GdiplusStartup,
    GdiplusStartupInput, SmoothingModeAntiAlias, UnitPixel,
};
use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};
use windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::Controls::{
    InitCommonControlsEx, SetWindowTheme, BST_CHECKED, CDDS_PREPAINT, CDIS_FOCUS, CDIS_HOT,
    CDIS_SELECTED, CDIS_SHOWKEYBOARDCUES, CDRF_DODEFAULT, CDRF_SKIPDEFAULT, DRAWITEMSTRUCT, EM_SETCUEBANNER,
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
use windows::Win32::UI::Input::KeyboardAndMouse::{EnableWindow, GetActiveWindow, GetFocus, IsWindowEnabled, SetFocus};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::update::{self, State};
use crate::{bring_to_front, exe_name, tray_icon, SNIPPET_MARK, TRAY};
use orot_core::Mode;
use orot_tsf::protocol::{Opts, ToggleKey};

static WINDOW: AtomicIsize = AtomicIsize::new(0);
/// 다른 창으로 갔다 돌아올 때 되찾을 컨트롤
static FOCUS: AtomicIsize = AtomicIsize::new(0);
/// 보이는 쪽
static PAGE_NOW: AtomicUsize = AtomicUsize::new(0);
static DARK: AtomicUsize = AtomicUsize::new(0);
static FONTS: [AtomicIsize; 5] = [const { AtomicIsize::new(0) }; 5];
const HEAD: usize = 0;
const NAME: usize = 1;
const SECTION: usize = 2;
const BODY: usize = 3;
const SMALL: usize = 4;
static TITLE_FONT: &[u8] = include_bytes!("../../../../macos/OrotIM/Resources/OrotSebeol-Serif.ttf");

const PAPER: usize = 0;
const SIDE: usize = 1;
const SHEET: usize = 2;
const FIELD: usize = 3;
const INK: usize = 4;
const SOFT: usize = 5;
const FAINT: usize = 6;
const LINE: usize = 7;
const WASH: usize = 8;
const PALETTE: [[u32; 9]; 2] = [
    [0xF4F4F1, 0xEAEAE5, 0xFFFFFF, 0xF4F4F1, 0x141413, 0x52524D, 0x6E6C65, 0xE1E1DE, 0xDADAD5],
    [0x121211, 0x181816, 0x1E1E1B, 0x151513, 0xEFEEE9, 0xACA9A0, 0x918E85, 0x383835, 0x2D2D2A],
];

fn c(name: usize) -> u32 {
    PALETTE[DARK.load(Ordering::Relaxed)][name]
}

/// 꺼진 컨트롤에 쓰는, 바탕에 섞인 색
fn dim(color: u32, back: u32) -> u32 {
    let mix = |shift: u32| ((color >> shift & 0xFF) * 2 + (back >> shift & 0xFF) * 3) / 5 << shift;
    mix(16) | mix(8) | mix(0)
}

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
const NEW_WORD: i32 = 121;
const NEW_TEXT: i32 = 122;
const WORD_ADD: i32 = 123;
const IMPORT: i32 = 124;
const EXPORT: i32 = 125;
const APP_PICK: i32 = 126;
const LANGS: i32 = 140;
const LAYOUTS: i32 = 141;
const LANG_ADD: i32 = 142;
const LANG_REMOVE: i32 = 143;
/// 왼쪽 목록의 첫 번호. 쪽 번호를 더한다.
const NAV: i32 = 130;
// 글자만 있는 칸: 카드 위, 카드 밖
const LABEL: i32 = -1;
const OUTSIDE: i32 = -2;

const INPUT: usize = 0;
const KEYS: usize = 1;
const WORD: usize = 2;
const APP: usize = 3;
const GENERAL: usize = 4;
/// 어느 쪽에서나 보이는 것
const NONE: usize = usize::MAX;
const PAGES: [&str; 5] = ["입력", "키보드", "단어장", "예외 앱", "일반"];

/// 쪽, y, 이름. 줄 전체가 토글인 체크박스다.
const TOGGLES: [(i32, usize, i32, &str); 6] = [
    (AUTO_MODE, INPUT, 80, "자동 모드"),
    (AUTO_SWITCH, INPUT, 126, "자동 한/영 전환"),
    (TYPO_FIX, INPUT, 172, "두벌식 오타 교정"),
    (LEARN_WORDS, INPUT, 218, "자주 쓰는 단어 학습"),
    (ESC_ENGLISH, KEYS, 282, "ESC로 영문 전환"),
    (CAPS_DOUBLE, KEYS, 328, "Caps Lock으로 쌍자음 입력"),
];
const WIDTH: i32 = 740;
const HEIGHT: i32 = 540;
const SIDE_W: i32 = 176;
const LEFT: i32 = SIDE_W + 28;
const COL: i32 = WIDTH - LEFT - 28;
const ROW: i32 = 46;
/// 카드 (쪽, y, 높이)
const CARDS: [(usize, i32, i32); 9] = [
    (INPUT, 80, ROW * 4),
    (INPUT, 316, ROW * 2),
    (KEYS, 80, 186),
    (KEYS, 282, ROW * 2),
    (WORD, 80, 58),
    (WORD, 152, 312),
    (APP, 80, 58),
    (APP, 152, 312),
    (GENERAL, 80, 58),
];
/// 카드 안에서 줄을 나누는 선 (쪽, y)
const DIVIDERS: [(usize, i32); 6] = [(INPUT, 126), (INPUT, 172), (INPUT, 218), (INPUT, 362), (KEYS, 222), (KEYS, 328)];
/// 글자를 치는 칸 (쪽, 번호, x, 너비, 안내)
const EDITS: [(usize, i32, i32, i32, &str); 3] = [
    (WORD, NEW_WORD, LEFT + 14, 150, "단어"),
    (WORD, NEW_TEXT, LEFT + 172, 250, "상용구 (선택)"),
    (APP, APP_NAME, LEFT + 14, 276, "code.exe"),
];

/// 언어 목록의 너비
const LANG_W: i32 = 190;
const KOREAN: [&str; 3] = ["두벌식", "세벌식 최종", "세벌식 390"];
const ENGLISH: [&str; 3] = ["QWERTY", "Colemak", "Dvorak"];
const JAPANESE: [&str; 1] = ["로마자 (Mozc)"];
const CHINESE: [&str; 1] = ["병음 (Rime-Ice)"];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Lang {
    Ko,
    En,
    Ja,
    Zh,
}

impl Lang {
    const ALL: [Self; 4] = [Self::Ko, Self::En, Self::Ja, Self::Zh];
    fn title(self) -> &'static str {
        match self {
            Self::Ko => "한국어",
            Self::En => "영어",
            Self::Ja => "일본어",
            Self::Zh => "중국어",
        }
    }
}
const TOGGLE_KEYS: [(ToggleKey, &str); 3] = [
    (ToggleKey::DoubleTap, "한/영 2연타"),
    (ToggleKey::Ctrl, "Ctrl + 한/영"),
    (ToggleKey::Off, "사용 안 함"),
];
const DOUBLE_TAP_MS: [(u16, &str); 5] =
    [(150, "150ms"), (250, "250ms"), (320, "320ms"), (450, "450ms"), (600, "600ms")];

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
        bring_to_front(hwnd);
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
        hIcon: tray_icon(16),
        hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
        ..Default::default()
    });

    let mut light = 1u32;
    let _ = RegGetValueW(
        HKEY_CURRENT_USER,
        w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
        w!("AppsUseLightTheme"),
        RRF_RT_REG_DWORD,
        None,
        Some(&mut light as *mut _ as *mut c_void),
        Some(&mut 4),
    );
    DARK.store((light == 0) as usize, Ordering::Relaxed);

    let dpi = GetDpiForSystem();
    let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX | WS_CLIPCHILDREN;
    let mut r = RECT {
        left: 0,
        top: 0,
        right: px(WIDTH, dpi),
        bottom: px(HEIGHT, dpi),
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
    // 윈도우 10은 제목줄 색을 모른다. 그때는 기본 색으로 남는다.
    let (dark, caption) = (BOOL(DARK.load(Ordering::Relaxed) as i32), rgb(c(PAPER)));
    let _ = DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, &dark as *const _ as *const c_void, 4);
    let _ = DwmSetWindowAttribute(hwnd, DWMWA_CAPTION_COLOR, &caption as *const _ as *const c_void, 4);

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
    static LOAD: std::sync::Once = std::sync::Once::new();
    LOAD.call_once(|| {
        // 선언은 읽기 전용이지만 윈도우가 여기에 글꼴 수를 쓴다
        let mut count = 0u32;
        AddFontMemResourceEx(TITLE_FONT.as_ptr() as *const c_void, TITLE_FONT.len() as u32, None, &mut count);
    });
    let sizes = [(32, 400), (22, 400), (13, 600), (14, 400), (12, 400)];
    for (i, (slot, (size, weight))) in FONTS.iter().zip(sizes).enumerate() {
        let mut f = m.lfMessageFont;
        f.lfHeight = -px(size, dpi);
        f.lfWeight = weight;
        if i <= NAME {
            f.lfCharSet = DEFAULT_CHARSET;
            f.lfFaceName = [0; 32];
            for (d, s) in f.lfFaceName.iter_mut().zip("Orot Sebeol Serif".encode_utf16()) {
                *d = s;
            }
        }
        slot.store(CreateFontIndirectW(&f).0 as isize, Ordering::Relaxed);
    }

    build(hwnd, dpi);
    show_page(hwnd, PAGE_NOW.load(Ordering::Relaxed));
    let _ = ShowWindow(hwnd, SW_SHOW);
    bring_to_front(hwnd);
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

pub fn rgb(v: u32) -> COLORREF {
    COLORREF((v & 0xFF) << 16 | v & 0xFF00 | v >> 16)
}

pub fn px(v: i32, dpi: u32) -> i32 {
    v * dpi as i32 / 96
}

unsafe fn build(hwnd: HWND, dpi: u32) {
    const BUTTON: PCWSTR = w!("BUTTON");
    const STATIC: PCWSTR = w!("STATIC");
    const LIST: PCWSTR = w!("LISTBOX");
    const EDIT: PCWSTR = w!("EDIT");
    // 컨트롤마다 제 쪽 번호 + 1을 적어 둔다. 0은 늘 보인다.
    let add = |page: usize, class: PCWSTR, text: &str, style: i32, id: i32, (x, y, w, h): (i32, i32, i32, i32), f: usize| {
        if let Ok(c) = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            class,
            &HSTRING::from(text),
            WS_CHILD | WINDOW_STYLE(style as u32),
            px(x, dpi),
            px(y, dpi),
            px(w, dpi),
            px(h, dpi),
            hwnd,
            HMENU(id as isize as *mut c_void),
            None,
            None,
        ) {
            SetWindowLongPtrW(c, GWLP_USERDATA, page.wrapping_add(1) as isize);
            SendMessageW(c, WM_SETFONT, WPARAM(font(f).0 as usize), LPARAM(1));
            if class.0 == LIST.0 && DARK.load(Ordering::Relaxed) == 1 {
                let _ = SetWindowTheme(c, w!("DarkMode_Explorer"), PCWSTR::null());
            }
        }
    };
    let tab = WS_TABSTOP.0 as i32;
    let list = tab
        | LBS_NOINTEGRALHEIGHT
        | LBS_OWNERDRAWFIXED
        | LBS_HASSTRINGS
        | LBS_NOTIFY
        | WS_VSCROLL.0 as i32;
    let middle = 0x201; // SS_CENTER | SS_CENTERIMAGE
    let end = LEFT + COL - 14;

    // 만드는 순서가 Tab 순서다
    for (i, name) in PAGES.iter().enumerate() {
        add(NONE, BUTTON, name, tab, NAV + i as i32, (12, 88 + 36 * i as i32, SIDE_W - 24, 32), BODY);
        add(i, STATIC, name, 0, OUTSIDE, (LEFT, 24, COL, 42), HEAD);
    }
    for (id, page, y, title) in TOGGLES {
        add(page, BUTTON, title, tab | BS_AUTOCHECKBOX, id, (LEFT + 10, y + 1, COL - 20, ROW - 2), BODY);
    }
    add(INPUT, STATIC, "자동 모드 전환", 0, OUTSIDE, (LEFT + 2, 288, COL, 20), SECTION);
    for (i, (id, title)) in [(TOGGLE_KEY, "단축키"), (DOUBLE_TAP, "2연타 간격")].into_iter().enumerate() {
        let y = 316 + ROW * i as i32;
        add(INPUT, STATIC, title, 0, LABEL, (LEFT + 16, y + 13, 200, 20), BODY);
        add(INPUT, BUTTON, "", tab, id, (end - 150, y + 8, 150, 30), BODY);
    }

    add(KEYS, LIST, "", list, LANGS, (LEFT + 6, 88, LANG_W - 12, 128), BODY);
    add(KEYS, LIST, "", list, LAYOUTS, (LEFT + LANG_W + 6, 88, COL - LANG_W - 12, 128), BODY);
    for id in [LANGS, LAYOUTS] {
        send(hwnd, id, LB_SETITEMHEIGHT, 0, px(36, dpi) as isize);
    }
    add(KEYS, BUTTON, "추가", tab, LANG_ADD, (LEFT + 8, 230, 56, 28), BODY);
    add(KEYS, BUTTON, "제거", tab, LANG_REMOVE, (LEFT + 70, 230, 56, 28), BODY);

    for (page, id, x, w, hint) in EDITS {
        add(page, EDIT, "", tab | ES_AUTOHSCROLL, id, (x + 10, 99, w - 20, 20), BODY);
        let hint = HSTRING::from(hint);
        send(hwnd, id, EM_SETCUEBANNER, 1, hint.as_ptr() as isize);
    }
    add(WORD, BUTTON, "추가", tab, WORD_ADD, (end - 64, 94, 64, 30), BODY);
    add(APP, BUTTON, "실행 중인 앱", tab, APP_PICK, (end - 190, 94, 118, 30), BODY);
    add(APP, BUTTON, "추가", tab, APP_ADD, (end - 64, 94, 64, 30), BODY);
    for (page, id, empty) in [(WORD, WORDS, WORDS_EMPTY), (APP, APPS, APPS_EMPTY)] {
        add(page, LIST, "", list, id, (LEFT + 6, 158, COL - 12, 300), BODY);
        add(page, STATIC, "없음", middle, empty, (LEFT + 6, 158, COL - 12, 300), BODY);
        send(hwnd, id, LB_SETITEMHEIGHT, 0, px(36, dpi) as isize);
    }
    let right = LEFT + COL;
    add(WORD, BUTTON, "삭제", tab, WORD_REMOVE, (LEFT, 476, 64, 30), BODY);
    add(WORD, BUTTON, "가져오기", tab, IMPORT, (right - 268, 476, 82, 30), BODY);
    add(WORD, BUTTON, "내보내기", tab, EXPORT, (right - 178, 476, 82, 30), BODY);
    add(WORD, BUTTON, "모두 삭제", tab, WORD_CLEAR, (right - 88, 476, 88, 30), BODY);
    add(APP, BUTTON, "삭제", tab, APP_REMOVE, (LEFT, 476, 64, 30), BODY);
    add(GENERAL, STATIC, "", 0, MODEL, (LEFT + 16, 100, 320, 20), BODY);
    add(GENERAL, BUTTON, "", tab, UPDATE, (end - 130, 94, 130, 30), BODY);
}

/// 이 컨트롤이 지금 쪽에 있나
unsafe fn on_page(control: HWND) -> bool {
    let page = GetWindowLongPtrW(control, GWLP_USERDATA);
    page == 0 || page == PAGE_NOW.load(Ordering::Relaxed) as isize + 1
}

unsafe fn show_page(hwnd: HWND, page: usize) {
    PAGE_NOW.store(page, Ordering::Relaxed);
    let mut child = GetWindow(hwnd, GW_CHILD).ok();
    while let Some(w) = child {
        let _ = ShowWindow(w, if on_page(w) { SW_SHOWNA } else { SW_HIDE });
        child = GetWindow(w, GW_HWNDNEXT).ok();
    }
    refresh(hwnd);
    let _ = InvalidateRect(hwnd, None, true);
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

/// 만들고 지울 필요가 없는 단색 붓
unsafe fn brush(dc: HDC, color: u32) -> HBRUSH {
    SetDCBrushColor(dc, rgb(color));
    HBRUSH(GetStockObject(DC_BRUSH).0)
}

unsafe fn fill(dc: HDC, r: &RECT, color: u32) {
    FillRect(dc, r, brush(dc, color));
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

/// 배경과 카드
unsafe fn draw_page(hwnd: HWND, dc: HDC) {
    let dpi = GetDpiForSystem();
    let mut all = RECT::default();
    let _ = GetClientRect(hwnd, &mut all);
    fill(dc, &all, c(PAPER));
    let at = |x, y, w, h| RECT {
        left: px(x, dpi),
        top: px(y, dpi),
        right: px(x + w, dpi),
        bottom: px(y + h, dpi),
    };
    fill(dc, &RECT { right: px(SIDE_W, dpi), ..all }, c(SIDE));
    fill(dc, &RECT { left: px(SIDE_W, dpi), right: px(SIDE_W, dpi) + px(1, dpi).max(1), ..all }, c(LINE));
    static ICON: std::sync::OnceLock<isize> = std::sync::OnceLock::new();
    let icon = HICON(*ICON.get_or_init(|| tray_icon(px(36, dpi)).0 as isize) as *mut c_void);
    let _ = DrawIconEx(dc, px(18, dpi), px(26, dpi), icon, px(36, dpi), px(36, dpi), 0, None, DI_NORMAL);
    // 이 글꼴은 글자가 줄 위쪽에 앉아 조금 내린다
    text(dc, "오롯", at(64, 24, 100, 26), NAME, c(INK), DT_LEFT);
    text(dc, concat!("v", env!("CARGO_PKG_VERSION")), at(64, 48, 100, 16), SMALL, c(FAINT), DT_LEFT);

    let page = PAGE_NOW.load(Ordering::Relaxed);
    let line = Some((c(LINE), px(1, dpi)));
    for (_, y, h) in CARDS.into_iter().filter(|p| p.0 == page) {
        round_rect(dc, at(LEFT, y, COL, h), px(10, dpi), Some(c(SHEET)), line);
    }
    for (_, y) in DIVIDERS.into_iter().filter(|p| p.0 == page) {
        let mut r = at(LEFT + 1, y, COL - 2, 1);
        r.bottom = r.top + px(1, dpi).max(1);
        fill(dc, &r, c(LINE));
    }
    if page == KEYS {
        let mut r = at(LEFT + LANG_W, 81, 1, 141);
        r.right = r.left + px(1, dpi).max(1);
        fill(dc, &r, c(LINE));
    }
    for (_, _, x, w, _) in EDITS.into_iter().filter(|p| p.0 == page) {
        round_rect(dc, at(x, 94, w, 30), px(7, dpi), Some(c(FIELD)), line);
    }
}

/// 버튼을 그린다. 누르기와 화면 낭독은 기본 컨트롤이 맡는다.
unsafe fn draw_button(n: &NMCUSTOMDRAW) {
    let id = n.hdr.idFrom as i32;
    let dpi = GetDpiForSystem();
    let (dc, r) = (n.hdc, n.rc);
    let enabled = IsWindowEnabled(n.hdr.hwndFrom).as_bool();
    let state = n.uItemState.0;
    let hot = state & (CDIS_HOT.0 | CDIS_SELECTED.0) != 0;
    let label = window_text(n.hdr.hwndFrom);
    let inset = |by: i32| RECT { left: r.left + px(by, dpi), right: r.right - px(by, dpi), ..r };
    let nav = (NAV..NAV + PAGES.len() as i32).contains(&id);
    let back = match id {
        _ if nav => c(SIDE),
        WORD_REMOVE | WORD_CLEAR | APP_REMOVE | IMPORT | EXPORT => c(PAPER),
        _ => c(SHEET),
    };
    let ink = |color: u32| if enabled { color } else { dim(color, back) };
    fill(dc, &r, back);

    if nav {
        let on = (id - NAV) as usize == PAGE_NOW.load(Ordering::Relaxed);
        if on || hot {
            round_rect(dc, r, px(7, dpi), Some(if on { c(WASH) } else { c(LINE) }), None);
        }
        text(dc, &label, inset(12), if on { SECTION } else { BODY }, if on { c(INK) } else { c(SOFT) }, DT_LEFT);
    } else if TOGGLES.iter().any(|t| t.0 == id) {
        let on = SendMessageW(n.hdr.hwndFrom, BM_GETCHECK, WPARAM(0), LPARAM(0)).0 == BST_CHECKED.0 as isize;
        text(dc, &label, inset(6), BODY, ink(c(INK)), DT_LEFT);
        let (w, h, k) = (px(38, dpi), px(22, dpi), px(16, dpi));
        let (x, y) = (r.right - px(6, dpi) - w, (r.top + r.bottom - h) / 2);
        let track = RECT { left: x, top: y, right: x + w, bottom: y + h };
        let edge = if on { None } else { Some((c(LINE), px(1, dpi))) };
        round_rect(dc, track, (h - 1) / 2, Some(ink(if on { c(INK) } else { c(WASH) })), edge);
        let gap = (h - k) / 2;
        let kx = if on { x + w - k - gap } else { x + gap };
        let knob = RECT { left: kx, top: y + gap, right: kx + k, bottom: y + gap + k };
        round_rect(dc, knob, (k - 1) / 2, Some(if on { c(SHEET) } else { ink(c(FAINT)) }), None);
    } else if matches!(id, WORD_ADD | APP_ADD) {
        round_rect(dc, r, px(7, dpi), Some(ink(if hot { c(SOFT) } else { c(INK) })), None);
        text(dc, &label, r, SECTION, c(PAPER), DT_CENTER);
    } else {
        round_rect(dc, r, px(7, dpi), Some(if hot { c(WASH) } else { c(FIELD) }), Some((c(LINE), px(1, dpi))));
        if matches!(id, TOGGLE_KEY | DOUBLE_TAP | APP_PICK) {
            text(dc, &label, inset(12), BODY, ink(c(INK)), DT_LEFT);
            text(dc, "▾", inset(10), BODY, ink(c(FAINT)), DT_RIGHT);
        } else {
            text(dc, &label, r, BODY, ink(c(INK)), DT_CENTER);
        }
    }

    if state & CDIS_FOCUS.0 != 0 && state & CDIS_SHOWKEYBOARDCUES.0 != 0 {
        let m = px(1, dpi);
        let ring = RECT { left: r.left + m, top: r.top + m, right: r.right - m, bottom: r.bottom - m };
        round_rect(dc, ring, px(7, dpi), None, Some((c(INK), px(2, dpi))));
    }
}

/// 목록의 한 줄. 탭 앞은 왼쪽, 뒤는 오른쪽에 흐리게.
unsafe fn draw_row(d: &DRAWITEMSTRUCT) {
    let (dc, r) = (d.hDC, d.rcItem);
    fill(dc, &r, c(SHEET));
    let Some(row) = row_text(d.hwndItem, d.itemID as usize) else { return };
    let dpi = GetDpiForSystem();
    if d.itemState.0 & ODS_SELECTED.0 != 0 {
        round_rect(dc, r, px(7, dpi), Some(c(WASH)), None);
    }
    let inner = RECT { left: r.left + px(12, dpi), right: r.right - px(12, dpi), ..r };
    let half = (inner.left + inner.right) / 2;
    let (name, note) = row.split_once('\t').unwrap_or((&row, ""));
    text(dc, name, RECT { right: if note.is_empty() { inner.right } else { half }, ..inner }, BODY, c(INK), DT_LEFT);
    text(dc, note, RECT { left: half, ..inner }, SMALL, c(FAINT), DT_RIGHT);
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
        let _ = ShowWindow(c, if on && on_page(c) { SW_SHOWNA } else { SW_HIDE });
    }
}

/// 버튼 아래에 고를 것을 펼친다
unsafe fn pick<'a>(hwnd: HWND, id: i32, items: impl IntoIterator<Item = &'a str>) -> Option<usize> {
    let button = GetDlgItem(hwnd, id).ok()?;
    let menu = CreatePopupMenu().ok()?;
    let now = window_text(button);
    for (i, item) in items.into_iter().enumerate() {
        let check = if item == now { MF_CHECKED } else { MF_UNCHECKED };
        let _ = AppendMenuW(menu, MF_STRING | check, i + 1, &HSTRING::from(item));
    }
    let mut r = RECT::default();
    let _ = GetWindowRect(button, &mut r);
    let picked = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_NONOTIFY, r.left, r.bottom, 0, hwnd, None).0;
    let _ = DestroyMenu(menu);
    (picked as usize).checked_sub(1)
}

unsafe fn window_text(w: HWND) -> String {
    let mut buf = [0u16; 512];
    let n = GetWindowTextW(w, &mut buf) as usize;
    String::from_utf16_lossy(&buf[..n])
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
    let empty = match id {
        APPS => APPS_EMPTY,
        WORDS => WORDS_EMPTY,
        _ => return,
    };
    show(hwnd, id, !rows.is_empty());
    show(hwnd, empty, rows.is_empty());
}

fn languages(o: &Opts) -> Vec<Lang> {
    let mut out = Vec::with_capacity(4);
    if o.only != Some(Mode::English) {
        out.push(Lang::Ko);
    }
    if o.only != Some(Mode::Korean) {
        out.push(Lang::En);
    }
    if o.ja_enabled {
        out.push(Lang::Ja);
    }
    if o.zh_enabled {
        out.push(Lang::Zh);
    }
    out
}

/// 왼쪽에서 고른 언어
unsafe fn language(hwnd: HWND, o: &Opts) -> Lang {
    let list = languages(o);
    list[(send(hwnd, LANGS, LB_GETCURSEL, 0, 0).max(0) as usize).min(list.len() - 1)]
}

/// 고른 언어의 자판을 오른쪽에 보인다
unsafe fn fill_layouts(hwnd: HWND, o: &Opts) {
    let lang = language(hwnd, o);
    let (rows, sel): (&[&str], usize) = match lang {
        Lang::Ko => (&KOREAN, (o.ko_layout as usize).min(KOREAN.len() - 1)),
        Lang::En => (&ENGLISH, (o.en_layout as usize).min(ENGLISH.len() - 1)),
        Lang::Ja => (&JAPANESE, 0),
        Lang::Zh => (&CHINESE, 0),
    };
    fill_list(hwnd, LAYOUTS, &rows.iter().map(|r| r.to_string()).collect::<Vec<_>>());
    send(hwnd, LAYOUTS, LB_SETCURSEL, sel, 0);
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
    ] {
        send(hwnd, id, BM_SETCHECK, on as usize, 0);
    }
    let active_langs = languages(&o);
    let langs = active_langs.iter().map(|l| match l {
        Lang::Ko => format!("한국어\t{}", KOREAN[(o.ko_layout as usize).min(KOREAN.len() - 1)]),
        Lang::En => format!("영어\t{}", ENGLISH[(o.en_layout as usize).min(ENGLISH.len() - 1)]),
        Lang::Ja => format!("일본어\t{}", JAPANESE[0]),
        Lang::Zh => format!("중국어\t{}", CHINESE[0]),
    });
    fill_list(hwnd, LANGS, &langs.collect::<Vec<_>>());
    fill_layouts(hwnd, &o);
    let multi = active_langs.len() > 1;
    enable(hwnd, LANG_ADD, active_langs.len() < Lang::ALL.len());
    enable(hwnd, LANG_REMOVE, multi);
    enable(hwnd, ESC_ENGLISH, o.only.is_none());
    enable(hwnd, AUTO_SWITCH, !o.manual_mode && o.only.is_none());
    enable(hwnd, TYPO_FIX, !o.manual_mode && !o.is_sebeolsik());
    enable(hwnd, CAPS_DOUBLE, !o.is_sebeolsik());
    enable(hwnd, DOUBLE_TAP, o.toggle_key == ToggleKey::DoubleTap);
    let key = TOGGLE_KEYS.iter().find(|(k, _)| *k == o.toggle_key).unwrap_or(&TOGGLE_KEYS[0]).1;
    let speed = format!("{}ms", o.double_tap_ms);

    fill_list(hwnd, APPS, &cfg.excluded);
    let words = d.learned_words();
    fill_list(hwnd, WORDS, &words);
    enable(hwnd, APP_REMOVE, !cfg.excluded.is_empty());
    enable(hwnd, WORD_REMOVE, !words.is_empty());
    enable(hwnd, WORD_CLEAR, !words.is_empty());

    let model = d.advisor().model.as_ref().map(|m| m.version().to_string());
    let version = match model {
        Some(v) => format!("오롯 {} · 모델 {v}", env!("CARGO_PKG_VERSION")),
        None => "모델을 불러오지 못했습니다".to_string(),
    };
    let (status, action, ready) = match &*update::state() {
        State::Idle => (version, "업데이트 확인".to_string(), true),
        State::Checking => (version, "확인 중…".into(), false),
        State::Latest => (version, "최신 버전".into(), true),
        State::Available(r) => (version, format!("{} 설치", r.version), true),
        State::Installing => (version, "내려받는 중…".into(), false),
        State::Failed(why) => (why.to_string(), "다시 시도".into(), true),
    };
    for (id, label) in [(MODEL, status), (UPDATE, action), (TOGGLE_KEY, key.into()), (DOUBLE_TAP, speed)] {
        if let Ok(c) = GetDlgItem(hwnd, id) {
            let _ = SetWindowTextW(c, &HSTRING::from(label));
        }
    }
    enable(hwnd, UPDATE, ready);
    // 누른 버튼이 꺼지거나 숨으면 키가 갈 곳이 없어 Tab과 ESC도 듣지 않는다
    if GetActiveWindow() == hwnd && !takes_keys(GetFocus()) {
        let _ = SetFocus(hwnd);
    }
}

unsafe fn takes_keys(w: HWND) -> bool {
    IsWindowVisible(w).as_bool() && IsWindowEnabled(w).as_bool()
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
    if let Some(page) = (id - NAV).try_into().ok().filter(|&p: &usize| p < PAGES.len()) {
        show_page(hwnd, page);
        return;
    }
    let checked = || send(hwnd, id, BM_GETCHECK, 0, 0) == BST_CHECKED.0 as isize;
    match (id, code) {
        (AUTO_MODE, BN_CLICKED) => d.update(|c| c.opts.manual_mode = !checked()),
        (AUTO_SWITCH, BN_CLICKED) => d.update(|c| c.opts.auto_switch = checked()),
        (TYPO_FIX, BN_CLICKED) => d.update(|c| c.opts.typo_fix = checked()),
        (LEARN_WORDS, BN_CLICKED) => d.update(|c| c.opts.learn_words = checked()),
        (ESC_ENGLISH, BN_CLICKED) => d.update(|c| c.opts.esc_to_english = checked()),
        (CAPS_DOUBLE, BN_CLICKED) => d.update(|c| c.opts.caps_double = checked()),
        (LANGS, LBN_SELCHANGE) => {
            fill_layouts(hwnd, &d.config().opts);
            return;
        }
        (LAYOUTS, LBN_SELCHANGE) => {
            let i = send(hwnd, id, LB_GETCURSEL, 0, 0).max(0) as u8;
            let lang = {
                let opts = d.config().opts;
                language(hwnd, &opts)
            };
            match lang {
                Lang::Ko => d.update(|c| c.opts.ko_layout = i.min((KOREAN.len() - 1) as u8)),
                Lang::En => d.update(|c| c.opts.en_layout = i.min((ENGLISH.len() - 1) as u8)),
                Lang::Ja | Lang::Zh => {}
            }
            // 목록이 알리는 중에 그 목록을 다시 채우지 않는다
            let _ = PostMessageW(hwnd, WM_UPDATE_CHANGED, WPARAM(0), LPARAM(0));
            return;
        }
        (LANG_ADD, BN_CLICKED) => {
            let active = languages(&d.config().opts);
            let avail: Vec<Lang> = Lang::ALL.into_iter().filter(|l| !active.contains(l)).collect();
            let chosen = if avail.len() == 1 {
                Some(avail[0])
            } else {
                pick(hwnd, id, avail.iter().map(|l| l.title())).map(|i| avail[i])
            };
            let Some(add) = chosen else { return };
            d.update(|c| match add {
                Lang::Ko | Lang::En => c.opts.only = None,
                Lang::Ja => c.opts.ja_enabled = true,
                Lang::Zh => c.opts.zh_enabled = true,
            });
        }
        (LANG_REMOVE, BN_CLICKED) => {
            let opts = d.config().opts;
            if languages(&opts).len() < 2 {
                return;
            }
            let removed = language(hwnd, &opts);
            d.update(|c| match removed {
                Lang::Ko => c.opts.only = Some(Mode::English),
                Lang::En => c.opts.only = Some(Mode::Korean),
                Lang::Ja => c.opts.ja_enabled = false,
                Lang::Zh => c.opts.zh_enabled = false,
            });
        }
        (TOGGLE_KEY, BN_CLICKED) => {
            let Some(i) = pick(hwnd, id, TOGGLE_KEYS.map(|k| k.1)) else { return };
            d.update(|c| c.opts.toggle_key = TOGGLE_KEYS[i].0);
        }
        (DOUBLE_TAP, BN_CLICKED) => {
            let Some(i) = pick(hwnd, id, DOUBLE_TAP_MS.map(|k| k.1)) else { return };
            d.update(|c| c.opts.double_tap_ms = DOUBLE_TAP_MS[i].0);
        }
        (UPDATE, BN_CLICKED) => update::advance(d),
        (APP_PICK | APP_ADD, BN_CLICKED) => {
            let name = if id == APP_PICK {
                let apps = running_apps();
                pick(hwnd, id, apps.iter().map(String::as_str)).and_then(|i| apps.into_iter().nth(i))
            } else {
                Some(edit_text(hwnd, APP_NAME))
            };
            let Some(app) = name.and_then(|n| exe_name(&n)) else { return };
            d.update(|c| {
                if !c.excluded.contains(&app) {
                    c.excluded.push(app);
                    c.excluded.sort();
                }
            });
            let _ = SetDlgItemTextW(hwnd, APP_NAME, w!(""));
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
                tell(hwnd, "공백, 숫자, 기호는 사용할 수 없습니다.");
                return;
            }
            for id in [NEW_WORD, NEW_TEXT] {
                let _ = SetDlgItemTextW(hwnd, id, w!(""));
            }
        }
        (EXPORT, BN_CLICKED) => {
            let Some(path) = ask_file(hwnd, true) else { return };
            tell(hwnd, match d.export(&path) {
                Ok(()) => "내보내기 완료. 학습한 단어가 포함되어 있습니다.",
                Err(_) => "파일을 저장하지 못했습니다.",
            });
        }
        (IMPORT, BN_CLICKED) => {
            let Some(path) = ask_file(hwnd, false) else { return };
            let ok = d.import(&path);
            refresh(hwnd);
            tell(hwnd, if ok { "가져오기 완료" } else { "오롯에서 내보낸 파일이 아닙니다." });
            return;
        }
        (WORD_CLEAR, BN_CLICKED) => {
            let answer = MessageBoxW(
                hwnd,
                w!("학습한 단어를 모두 삭제할까요? 직접 추가한 단어도 함께 삭제되며 되돌릴 수 없습니다. 상용구는 유지됩니다."),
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
        WM_ACTIVATE => {
            if wparam.0 & 0xFFFF == 0 {
                FOCUS.store(GetFocus().0 as isize, Ordering::Relaxed);
            } else {
                refresh(hwnd);
                let last = HWND(FOCUS.load(Ordering::Relaxed) as *mut c_void);
                let _ = SetFocus(if IsChild(hwnd, last).as_bool() && takes_keys(last) { last } else { hwnd });
            }
            LRESULT(0)
        }
        // 빈 곳을 누르면 글자 칸에서 나온다
        WM_LBUTTONDOWN => {
            let _ = SetFocus(hwnd);
            LRESULT(0)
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
            if n.dwDrawStage != CDDS_PREPAINT {
                return LRESULT(CDRF_DODEFAULT as isize);
            }
            draw_button(n);
            LRESULT(CDRF_SKIPDEFAULT as isize)
        }
        WM_DRAWITEM => {
            draw_row(&*(lparam.0 as *const DRAWITEMSTRUCT));
            LRESULT(1)
        }
        WM_CTLCOLORLISTBOX | WM_CTLCOLORBTN | WM_CTLCOLOREDIT | WM_CTLCOLORSTATIC => {
            let dc = HDC(wparam.0 as *mut c_void);
            let (color, back) = match GetDlgCtrlID(HWND(lparam.0 as *mut c_void)) {
                APPS_EMPTY | WORDS_EMPTY => (FAINT, SHEET),
                OUTSIDE => (INK, PAPER),
                _ if msg == WM_CTLCOLOREDIT => (INK, FIELD),
                _ => (INK, SHEET),
            };
            SetTextColor(dc, rgb(c(color)));
            SetBkColor(dc, rgb(c(back)));
            LRESULT(brush(dc, c(back)).0 as isize)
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

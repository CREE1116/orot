//! 설정 창. 트레이 스레드에서만 만들고 다룬다.
//!
//! 윈도우 기본 컨트롤만 쓴다. 이 창이 잘못돼 데몬이 죽어도 입력은 각 앱의 DLL에서 계속된다.

use std::collections::BTreeSet;
use std::ffi::c_void;
use std::sync::atomic::{AtomicIsize, Ordering};

use windows::core::{w, HSTRING, PCWSTR, PWSTR};
use windows::Win32::Foundation::{CloseHandle, BOOL, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateFontIndirectW, DeleteObject, COLOR_3DFACE, HBRUSH, HFONT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::Controls::{
    InitCommonControlsEx, BST_CHECKED, ICC_STANDARD_CLASSES, INITCOMMONCONTROLSEX,
};
use windows::Win32::UI::HiDpi::{
    AdjustWindowRectExForDpi, GetDpiForSystem, SystemParametersInfoForDpi,
};
use windows::Win32::UI::Input::KeyboardAndMouse::EnableWindow;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::{exe_name, tray_icon, TRAY};
use orot_tsf::protocol::ToggleKey;

static WINDOW: AtomicIsize = AtomicIsize::new(0);
static FONT: AtomicIsize = AtomicIsize::new(0);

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
const NONE: i32 = -1;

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
    let hinst = GetModuleHandleW(None).unwrap_or_default();
    let class = w!("OrotSettingsClass");
    // 두 번째부터는 이미 등록돼 있어 실패하지만 상관없다
    RegisterClassW(&WNDCLASSW {
        lpfnWndProc: Some(wnd_proc),
        hInstance: hinst.into(),
        lpszClassName: class,
        hIcon: tray_icon(),
        hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
        hbrBackground: HBRUSH((COLOR_3DFACE.0 + 1) as isize as *mut c_void),
        ..Default::default()
    });

    let dpi = GetDpiForSystem();
    let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX;
    let mut r = windows::Win32::Foundation::RECT {
        left: 0,
        top: 0,
        right: px(720, dpi),
        bottom: px(400, dpi),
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
    let font = CreateFontIndirectW(&m.lfMessageFont);
    FONT.store(font.0 as isize, Ordering::Relaxed);

    build(hwnd, dpi, font);
    refresh(hwnd);
    let _ = ShowWindow(hwnd, SW_SHOW);
    let _ = SetForegroundWindow(hwnd);
}

fn px(v: i32, dpi: u32) -> i32 {
    v * dpi as i32 / 96
}

unsafe fn build(hwnd: HWND, dpi: u32, font: HFONT) {
    let add = |class: PCWSTR, text: &str, style: i32, id: i32, x: i32, y: i32, w: i32, h: i32| {
        if let Ok(c) = CreateWindowExW(
            if class == LIST { WS_EX_CLIENTEDGE } else { WINDOW_EX_STYLE(0) },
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
            SendMessageW(c, WM_SETFONT, WPARAM(font.0 as usize), LPARAM(1));
        }
    };
    const BUTTON: PCWSTR = w!("BUTTON");
    const STATIC: PCWSTR = w!("STATIC");
    const COMBO: PCWSTR = w!("COMBOBOX");
    const LIST: PCWSTR = w!("LISTBOX");
    let tab = WS_TABSTOP.0 as i32;
    let check = tab | BS_AUTOCHECKBOX;
    let group = BS_GROUPBOX;
    let select = tab | CBS_DROPDOWNLIST | WS_VSCROLL.0 as i32;
    let list = tab | LBS_NOINTEGRALHEIGHT | LBS_USETABSTOPS | WS_VSCROLL.0 as i32;

    add(BUTTON, "자동 변환", group, NONE, 12, 8, 340, 184);
    add(BUTTON, "자동 모드", check, AUTO_MODE, 26, 30, 310, 22);
    add(BUTTON, "자동 한/영 전환", check, AUTO_SWITCH, 46, 56, 290, 22);
    add(BUTTON, "두벌식 오타 교정", check, TYPO_FIX, 46, 82, 290, 22);
    add(STATIC, "자동/수동 전환 키", 0, NONE, 26, 118, 120, 20);
    add(COMBO, "", select, TOGGLE_KEY, 150, 114, 186, 200);
    add(STATIC, "두 번 누르는 속도", 0, NONE, 26, 152, 120, 20);
    add(COMBO, "", select, DOUBLE_TAP, 150, 148, 186, 200);

    add(BUTTON, "키", group, NONE, 12, 200, 340, 84);
    add(BUTTON, "ESC를 누르면 영문으로 (Vim, IDE용)", check, ESC_ENGLISH, 26, 222, 310, 22);
    add(BUTTON, "Caps Lock이 켜져 있으면 쌍자음", check, CAPS_DOUBLE, 26, 248, 310, 22);
    add(STATIC, "", 0, MODEL, 26, 300, 310, 20);

    add(BUTTON, "영문 자동 전환 예외 앱", group, NONE, 364, 8, 344, 180);
    add(STATIC, "이 앱에서는 영문으로 친 글자를 한글로 바꾸지 않습니다.", 0, NONE, 376, 30, 320, 20);
    add(LIST, "", list, APPS, 376, 54, 320, 86);
    add(COMBO, "", tab | CBS_DROPDOWN | CBS_AUTOHSCROLL | WS_VSCROLL.0 as i32, APP_NAME, 376, 150, 180, 240);
    add(BUTTON, "추가", tab, APP_ADD, 564, 149, 62, 26);
    add(BUTTON, "삭제", tab, APP_REMOVE, 634, 149, 62, 26);

    add(BUTTON, "변환하지 않는 단어", group, NONE, 364, 196, 344, 192);
    add(STATIC, "자동 변환을 되돌린 단어는 다음부터 그대로 둡니다.", 0, NONE, 376, 218, 320, 20);
    add(LIST, "", list, WORDS, 376, 242, 320, 102);
    add(BUTTON, "모두 지우기", tab, WORD_CLEAR, 526, 353, 100, 26);
    add(BUTTON, "삭제", tab, WORD_REMOVE, 634, 353, 62, 26);

    for (_, label) in TOGGLE_KEYS {
        add_string(hwnd, TOGGLE_KEY, CB_ADDSTRING, label);
    }
    for (_, label) in DOUBLE_TAP_MS {
        add_string(hwnd, DOUBLE_TAP, CB_ADDSTRING, label);
    }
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

unsafe fn fill_list(hwnd: HWND, id: i32, rows: &[String]) {
    let selected = send(hwnd, id, LB_GETCURSEL, 0, 0).max(0) as usize;
    send(hwnd, id, LB_RESETCONTENT, 0, 0);
    for row in rows {
        add_string(hwnd, id, LB_ADDSTRING, row);
    }
    if !rows.is_empty() {
        send(hwnd, id, LB_SETCURSEL, selected.min(rows.len() - 1), 0);
    }
}

/// 선택한 줄의 첫 칸 (탭 앞)
unsafe fn selected(hwnd: HWND, id: i32) -> Option<String> {
    let i = usize::try_from(send(hwnd, id, LB_GETCURSEL, 0, 0)).ok()?;
    let len = usize::try_from(send(hwnd, id, LB_GETTEXTLEN, i, 0)).ok()?;
    let mut buf = vec![0u16; len + 1];
    send(hwnd, id, LB_GETTEXT, i, buf.as_mut_ptr() as isize);
    let row = String::from_utf16_lossy(&buf[..len]);
    row.split('\t').next().map(str::to_string)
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
        (ESC_ENGLISH, o.esc_to_english),
        (CAPS_DOUBLE, o.caps_double),
    ] {
        send(hwnd, id, BM_SETCHECK, on as usize, 0);
    }
    enable(hwnd, AUTO_SWITCH, !o.manual_mode);
    enable(hwnd, TYPO_FIX, !o.manual_mode);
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
    let text = match model {
        Some(v) => format!("모델 {v}"),
        None => "모델을 읽지 못했습니다. 두벌식 입력만 됩니다.".to_string(),
    };
    if let Ok(c) = GetDlgItem(hwnd, MODEL) {
        let _ = SetWindowTextW(c, &HSTRING::from(text));
    }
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
        (ESC_ENGLISH, BN_CLICKED) => d.update(|c| c.opts.esc_to_english = checked()),
        (CAPS_DOUBLE, BN_CLICKED) => d.update(|c| c.opts.caps_double = checked()),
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
            let Some(word) = selected(hwnd, WORDS) else { return };
            d.forget(Some(&word));
        }
        (WORD_CLEAR, BN_CLICKED) => {
            let answer = MessageBoxW(
                hwnd,
                w!("배운 단어를 모두 지울까요? 되돌릴 수 없습니다."),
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
        WM_ACTIVATE if wparam.0 & 0xFFFF != 0 => {
            refresh(hwnd);
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_DESTROY => {
            WINDOW.store(0, Ordering::Relaxed);
            let _ = DeleteObject(HFONT(FONT.swap(0, Ordering::Relaxed) as *mut c_void));
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

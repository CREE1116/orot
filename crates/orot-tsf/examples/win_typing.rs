//! 실제 창에 키를 쳐서 글자가 제대로 조합되는지 본다 (CI에서 DLL을 등록한 뒤 실행).
//! 카톡처럼 TSF를 직접 쓰지 않는 앱은 윈도우가 IMM32로 옮겨 주므로 그 경로를 지난다.

#[cfg(windows)]
fn main() {
    use orot_tsf::tsf_com::{CLSID_OROT_TSF, GUID_OROT_PROFILE_KO};
    use std::time::{Duration, Instant};
    use windows::core::{w, PCWSTR};
    use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED,
    };
    use windows::Win32::System::LibraryLoader::LoadLibraryW;
    use windows::Win32::UI::Input::KeyboardAndMouse::*;
    use windows::Win32::UI::TextServices::{
        CLSID_TF_InputProcessorProfiles, CLSID_TF_LangBarItemMgr, ITfInputProcessorProfileMgr,
        ITfLangBarItemMgr, GUID_LBI_INPUTMODE, TF_IPPMF_FORSESSION,
        TF_PROFILETYPE_INPUTPROCESSOR,
    };
    use windows::Win32::UI::WindowsAndMessaging::*;

    unsafe fn pump(ms: u64) {
        let end = Instant::now() + Duration::from_millis(ms);
        let mut m = MSG::default();
        while Instant::now() < end {
            while PeekMessageW(&mut m, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&m);
                DispatchMessageW(&m);
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    }
    unsafe fn click(x: i32, y: i32) {
        SetCursorPos(x, y).expect("cursor");
        for flag in [MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP] {
            let click = INPUT {
                r#type: INPUT_MOUSE,
                Anonymous: INPUT_0 { mi: MOUSEINPUT { dwFlags: flag, ..Default::default() } },
            };
            SendInput(&[click], std::mem::size_of::<INPUT>() as i32);
            pump(50);
        }
    }
    unsafe fn hold(vk: u16, up: KEYBD_EVENT_FLAGS) {
        let input = INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VIRTUAL_KEY(vk),
                    wScan: MapVirtualKeyW(vk as u32, MAPVK_VK_TO_VSC) as u16,
                    dwFlags: up,
                    ..Default::default()
                },
            },
        };
        assert_eq!(SendInput(&[input], std::mem::size_of::<INPUT>() as i32), 1, "SendInput");
    }
    unsafe fn key(vk: u16, gap: u64) {
        hold(vk, KEYBD_EVENT_FLAGS(0));
        hold(vk, KEYEVENTF_KEYUP);
        if gap > 0 {
            pump(gap);
        }
    }
    /// 다른 창이 앞을 가로챘으면 누구인지 남기고 되찾는다
    unsafe fn retake(top: HWND, edit: HWND) -> bool {
        let front = GetForegroundWindow();
        if front == top {
            return false;
        }
        let mut b = [0u16; 64];
        let n = GetClassNameW(front, &mut b);
        println!("  front taken by {}", String::from_utf16_lossy(&b[..n as usize]));
        click(200, 150);
        let _ = SetFocus(edit);
        pump(500);
        true
    }
    unsafe fn text(h: HWND) -> String {
        let mut b = [0u16; 256];
        let n = SendMessageW(h, WM_GETTEXT, WPARAM(256), LPARAM(b.as_mut_ptr() as isize)).0;
        String::from_utf16_lossy(&b[..n as usize])
    }

    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().expect("CoInitializeEx");
        if std::env::args().any(|a| a == "keys") {
            // 앞에 떠 있는 창(터미널)에 그대로 친다
            let mgr: ITfInputProcessorProfileMgr =
                CoCreateInstance(&CLSID_TF_InputProcessorProfiles, None, CLSCTX_INPROC_SERVER).expect("profiles");
            mgr.ActivateProfile(
                TF_PROFILETYPE_INPUTPROCESSOR, 0x0412, &CLSID_OROT_TSF, &GUID_OROT_PROFILE_KO,
                HKL::default(), TF_IPPMF_FORSESSION,
            ).expect("ActivateProfile");
            pump(1500);
            let mut b = [0u16; 64];
            let n = GetClassNameW(GetForegroundWindow(), &mut b);
            println!("foreground {}", String::from_utf16_lossy(&b[..n as usize]));
            for ch in "ZKXHRDPTJ DKSSUD".bytes() {
                key(ch as u16, 60);
            }
            key(VK_RETURN.0, 60);
            return;
        }
        for dll in [w!("Msftedit.dll"), w!("Riched20.dll")] {
            LoadLibraryW(dll).expect("rich edit");
        }
        let mut failed = false;
        for (name, class) in [
            ("EDIT", w!("EDIT")),
            ("RICHEDIT50W", w!("RICHEDIT50W")),
            ("RichEdit20W", w!("RichEdit20W")),
        ] {
            let top = CreateWindowExW(
                WS_EX_TOPMOST, w!("STATIC"), w!("orot typing"), WS_OVERLAPPEDWINDOW | WS_VISIBLE,
                50, 50, 500, 200, None, None, None, None,
            ).expect("window");
            let edit = CreateWindowExW(
                WINDOW_EX_STYLE(0), class, PCWSTR::null(),
                WS_CHILD | WS_VISIBLE | WINDOW_STYLE((ES_MULTILINE | ES_AUTOVSCROLL) as u32),
                0, 0, 480, 150, top, None, None, None,
            ).expect(name);
            pump(200);
            click(200, 150); // 사람처럼 눌러서 창을 앞으로 가져온다
            let _ = SetFocus(edit);
            pump(300);
            let mgr: ITfInputProcessorProfileMgr =
                CoCreateInstance(&CLSID_TF_InputProcessorProfiles, None, CLSCTX_INPROC_SERVER).expect("profiles");
            mgr.ActivateProfile(
                TF_PROFILETYPE_INPUTPROCESSOR, 0x0412, &CLSID_OROT_TSF, &GUID_OROT_PROFILE_KO,
                HKL::default(), TF_IPPMF_FORSESSION,
            ).expect("ActivateProfile");
            pump(500);
            println!("[{name}]");
            // 소문자와 숫자는 그 자리의 글쇠, <는 백스페이스, |는 커서 맨 앞으로 클릭, ^는 Ctrl+Home
            let sebeolsik = std::env::args().any(|a| a == "sebeolsik");
            let cases: &[(&str, &str)] = if sebeolsik {
                &[("jfshea ", "안녕 "), ("kf3hduf ", "갑니다 "), ("0f ", "카 "), ("kf3<w ", "갈 "), ("jfshea\n", "안녕\r\n")]
            } else {
                &[
                ("zkxhrdptj ", "카톡에서 "),
                ("hello ", "hello "),
                ("dkssud hello rksek ", "안녕 hello 간다 "),
                ("zkxhr<<<xhrdptj ", "카톡에서 "),
                ("hellp<o ", "hello "),
                ("dkssud\n", "안녕\r\n"),
                ("hello\n", "hello\r\n"),
                ("dkssud hell|", "안녕 ㅗ디ㅣ"),
                ("hello^ ", " ㅗ디ㅣㅐ"),
                ]
            };
            let mut stolen = false;
            for &(keys, want) in cases {
                for (gap, last) in [(60, false), (60, true), (0, false), (0, true)] {
                    if last && !stolen {
                        continue;
                    }
                    stolen = false;
                    let _ = SetWindowTextW(edit, w!(""));
                    pump(30);
                    for ch in keys.chars() {
                        match ch {
                            '<' => key(VK_BACK.0, gap),
                            '\n' => key(VK_RETURN.0, gap),
                            '^' => {
                                hold(VK_CONTROL.0, KEYBD_EVENT_FLAGS(0));
                                key(VK_HOME.0, 100);
                                hold(VK_CONTROL.0, KEYEVENTF_KEYUP);
                                pump(50);
                            }
                            '|' => {
                                pump(100);
                                click(60, 90);
                                key(VK_SPACE.0, 100);
                            }
                            _ => key(ch.to_ascii_uppercase() as u16, gap),
                        }
                    }
                    pump(250);
                    let got = text(edit);
                    // 클릭한 뒤에는 이미 친 글자가 하나도 지워지지 않아야 한다
                    let ok = if keys.ends_with('|') { got.replace(' ', "") == want.replace(' ', "") } else {
                        // 두 번째에는 이미 영문 모드라 친 그대로가 hello다
                        got == want || keys == "hello^ " && got == " hello"
                    };
                    // 키를 빼앗겼으면 한 번만 다시 친다
                    if !ok && !last && retake(top, edit) {
                        stolen = true;
                        continue;
                    }
                    println!("  {} {keys:?} ({gap} ms) -> {got:?}", if ok { "ok" } else { "WRONG" });
                    failed |= !ok;
                }
            }
            // 메뉴가 열려 있으면 글자는 메뉴의 것이다 (Win+X 다음 I)
            let menu = CreatePopupMenu().expect("menu");
            AppendMenuW(menu, MF_STRING, 7, w!("&Item")).expect("item");
            AppendMenuW(menu, MF_STRING, 8, w!("&Other")).expect("item");
            std::thread::spawn(|| {
                std::thread::sleep(Duration::from_millis(400));
                key(b'I' as u16, 0);
                std::thread::sleep(Duration::from_millis(400));
                key(VK_ESCAPE.0, 0); // 글자를 빼앗겼으면 메뉴를 닫아 시험이 멈추지 않게 한다
            });
            let picked = TrackPopupMenu(menu, TPM_RETURNCMD, 100, 100, 0, top, None).0;
            println!("  {} menu -> {picked}", if picked == 7 { "ok" } else { "WRONG" });
            failed |= picked != 7;
            pump(600);
            // 한자 키: 조합 중이거나 글자를 선택했을 때 메뉴가 열린다
            let cases = [
                ("gkrry", "", b'3', "學校"),
                ("gkrry", "", VK_ESCAPE.0 as u8, "학교"),
                ("", "ㅗ디ㅣㅐ", b'1', "hello"),
                ("", "~학교", b'1', "1~학교"), // 선택하지 않았으면 열리지 않는다
                ("gkrry", "", b'3', "學校"), // 앱이 한자 키를 받은 뒤에도 그대로 쳐진다
            ];
            for (typed, selected, pick, want) in cases.into_iter().filter(|_| !sebeolsik) {
                for first in [true, false] {
                    let _ = SetWindowTextW(edit, w!(""));
                    pump(30);
                    // 흔한 한글 낱말로 한글 모드를 만들고 조합을 끊는다
                    for ch in "DKSSUD ".bytes() {
                        key(ch as u16, 60);
                    }
                    pump(200);
                    // 빈 HSTRING은 NULL이라 글자를 지우지 않는다
                    let _ = SetWindowTextW(edit, w!(""));
                    let _ = SetWindowTextW(edit, &windows::core::HSTRING::from(selected));
                    if !selected.is_empty() && !selected.starts_with('~') {
                        SendMessageW(edit, windows::Win32::UI::Controls::EM_SETSEL, WPARAM(0), LPARAM(-1));
                    }
                    pump(100);
                    for ch in typed.bytes() {
                        key(ch.to_ascii_uppercase() as u16, 60);
                    }
                    let picker = std::thread::spawn(move || {
                        std::thread::sleep(Duration::from_millis(700));
                        key(pick as u16, 0);
                        std::thread::sleep(Duration::from_millis(400));
                        key(VK_ESCAPE.0, 0);
                    });
                    key(VK_KANJI.0, 1600);
                    // 기계가 느려 늦게 누른 Esc가 다음 시험에 섞이지 않게 한다
                    while !picker.is_finished() {
                        pump(100);
                    }
                    pump(100);
                    let got = text(edit);
                    if got != want && first && retake(top, edit) {
                        continue;
                    }
                    println!("  {} hanja {typed:?}{selected:?} -> {got:?}", if got == want { "ok" } else { "WRONG" });
                    failed |= got != want;
                    break;
                }
            }
            // 한/영을 빠르게 두 번 누르면 수동이 되고 그 표시가 보인다. 수동에서는 hello를 영문으로 바꾸지 않는다
            for (label, want) in [("수동", "안녕 ㅗ디ㅣㅐ "), ("자동", "안녕 hello ")].into_iter().filter(|_| !sebeolsik) {
                for first in [true, false] {
                    // 앞의 ESC가 영문으로 바꿔 두었을 수 있다
                    if label == "수동" && first {
                        for ch in "DKSSUD ".bytes() {
                            key(ch as u16, 60);
                        }
                        pump(400);
                    }
                    let _ = SetWindowTextW(edit, w!(""));
                    if first {
                        key(VK_HANGUL.0, 60);
                        key(VK_HANGUL.0, 0);
                    }
                    // 느린 기계에서는 처음 뜨기까지 시간이 걸린다
                    let seen = !first || (0..20).any(|_| {
                        pump(100);
                        let toast = FindWindowW(w!("OrotToastClass"), PCWSTR::null()).unwrap_or_default();
                        IsWindowVisible(toast).as_bool() && text(toast) == label
                    });
                    // 한/영을 누른 바로 다음 낱말은 자동에서도 고른 언어 그대로라, 그다음 낱말을 본다
                    for ch in "DKSSUD HELLO ".bytes() {
                        key(ch as u16, 60);
                    }
                    pump(250);
                    let got = text(edit);
                    if got != want && first && retake(top, edit) {
                        continue;
                    }
                    println!("  {} {label} shown {seen} -> {got:?}", if seen && got == want { "ok" } else { "WRONG" });
                    failed |= !seen || got != want;
                    break;
                }
            }
            // 다른 앱에서 바꾼 자동/수동이, 이 창으로 돌아오면 키를 치지 않아도 표시에 반영된다
            for want in ["수동", "자동"].into_iter().filter(|_| !sebeolsik) {
                let tip = || {
                    let bar: ITfLangBarItemMgr = CoCreateInstance(&CLSID_TF_LangBarItemMgr, None, CLSCTX_INPROC_SERVER).expect("lang bar");
                    bar.GetItem(&GUID_LBI_INPUTMODE).and_then(|i| i.GetTooltipString()).map(|t| t.to_string()).unwrap_or_default()
                };
                click(900, 600);
                pump(300);
                let away = GetForegroundWindow() != top;
                // 데몬은 바꾸고 설정을 저장한 다음 답한다. 느린 기계에서는 답만 늦으므로 바뀐 결과로 판정한다
                if orot_tsf::pipe::call("T\n").is_err() {
                    println!("  no reply to the mode change in time");
                    pump(1000);
                }
                click(200, 150);
                pump(500);
                let got = tip();
                let ok = away && got.contains(want);
                println!("  {} changed elsewhere (away {away}) -> {got:?}", if ok { "ok" } else { "WRONG" });
                failed |= !ok;
            }
            let _ = DestroyWindow(top);
            pump(100);
        }
        if let Ok(log) = std::fs::read_to_string(std::env::temp_dir().join("orot_tsf.log")) {
            println!("orot_tsf.log:\n{log}");
        }
        assert!(!failed, "글자가 제대로 조합되지 않았다");
    }
}

#[cfg(not(windows))]
fn main() {}

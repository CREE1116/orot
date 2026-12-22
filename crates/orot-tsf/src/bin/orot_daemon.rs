//! `orot-daemon`: 로그인 세션당 1개만 실행되는 모델 데몬.
//!
//! 모델을 프로세스 1개에만 올리고, 앱에 로드된 `orot_tsf.dll`이 단어 끝에서 묻는 조언에 답한다.
//! 조합 상태는 들고 있지 않으므로 언제 죽거나 재시작해도 입력에 영향이 없다.
//! (macOS/Linux에서는 stdin/stdout 테스트 모드로 바로 프로토콜 검증 가능.)

#[cfg(not(windows))]
use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
#[cfg(windows)]
use std::time::Duration;

use orot_advisor::{Model, ModelAdvisor};
use orot_core::{Advisor, AdvisorContext, Feedback};
use orot_tsf::protocol::{decode_request, encode_response, Opts, Request, Response};

/// 데몬 전역 실시간 옵션 (`%APPDATA%\Orot\config.ini` 영속화, 트레이 메뉴와 즉시 동기화).
struct DaemonOpts {
    manual_mode: AtomicBool,
    auto_switch: AtomicBool,
    typo_fix: AtomicBool,
    esc_to_english: AtomicBool,
    config_path: Option<PathBuf>,
}

impl DaemonOpts {
    fn load(config_path: Option<PathBuf>) -> Self {
        let mut manual_mode = false;
        let mut auto_switch = true;
        let mut typo_fix = true;
        let mut esc_to_english = true;
        if let Some(ref p) = config_path {
            if let Ok(txt) = std::fs::read_to_string(p) {
                for line in txt.lines() {
                    if let Some((k, v)) = line.split_once('=') {
                        let on = v.trim() == "1" || v.trim().eq_ignore_ascii_case("true");
                        match k.trim() {
                            "manual_mode" => manual_mode = on,
                            "auto_switch" => auto_switch = on,
                            "typo_fix" => typo_fix = on,
                            "esc_to_english" => esc_to_english = on,
                            _ => {}
                        }
                    }
                }
            }
        }
        Self {
            manual_mode: AtomicBool::new(manual_mode),
            auto_switch: AtomicBool::new(auto_switch),
            typo_fix: AtomicBool::new(typo_fix),
            esc_to_english: AtomicBool::new(esc_to_english),
            config_path,
        }
    }

    fn save(&self) {
        let Some(ref p) = self.config_path else {
            return;
        };
        if let Some(parent) = p.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let body = format!(
            "manual_mode={}\nauto_switch={}\ntypo_fix={}\nesc_to_english={}\n",
            u8::from(self.manual_mode.load(Ordering::Relaxed)),
            u8::from(self.auto_switch.load(Ordering::Relaxed)),
            u8::from(self.typo_fix.load(Ordering::Relaxed)),
            u8::from(self.esc_to_english.load(Ordering::Relaxed)),
        );
        let _ = std::fs::write(p, body);
    }

    fn snapshot(&self) -> Opts {
        Opts {
            manual_mode: self.manual_mode.load(Ordering::Relaxed),
            auto_switch: self.auto_switch.load(Ordering::Relaxed),
            typo_fix: self.typo_fix.load(Ordering::Relaxed),
            esc_to_english: self.esc_to_english.load(Ordering::Relaxed),
        }
    }
}

struct Daemon {
    advisor: Mutex<ModelAdvisor>,
    personal_path: Option<PathBuf>,
    opts: DaemonOpts,
}

impl Daemon {
    /// 어느 스레드가 패닉했더라도 데몬이 영영 답하지 않는 상태가 되면 안 된다.
    fn advisor(&self) -> MutexGuard<'_, ModelAdvisor> {
        self.advisor.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn respond(&self, line: &str) -> Option<String> {
        let suggestion = match decode_request(line)? {
            Request::Hello => None,
            Request::OpenMenu => {
                #[cfg(windows)]
                open_settings_menu();
                None
            }
            Request::ToggleManual => {
                self.opts.manual_mode.fetch_xor(true, Ordering::Relaxed);
                self.opts.save();
                None
            }
            Request::WordEnd {
                keys,
                mode,
                manual_switch,
                profile,
                prev,
            } => {
                let opts = self.opts.snapshot();
                let mut adv = self.advisor();
                adv.auto_switch = opts.auto();
                adv.typo_fix = opts.typo();
                adv.on_word_end(&AdvisorContext {
                    keys: &keys,
                    mode,
                    manual_switch,
                    prev_words: &prev,
                    app_profile: profile,
                })
            }
            Request::Reverted {
                keys,
                intended,
                by_lang_key,
                reason,
            } => {
                let mut adv = self.advisor();
                adv.feedback(if by_lang_key {
                    Feedback::RevertedByLangKey {
                        keys,
                        expected_mode: intended,
                        reason,
                    }
                } else {
                    Feedback::DeletedAfterAutoChange {
                        keys,
                        original_mode: intended,
                        reason,
                    }
                });
                if let (Some(m), Some(p)) = (&adv.model, &self.personal_path) {
                    let _ = m.save_personal(p);
                }
                None
            }
        };
        Some(encode_response(&Response {
            opts: self.opts.snapshot(),
            suggestion,
        }))
    }
}

/// 설치본과 내려받은 모델 중 새 버전을 고른다. 한쪽이 깨졌으면 다른 쪽을 쓴다.
fn load_newest_model(installed: &Path, downloaded: Option<&Path>) -> Option<Model> {
    let base = Model::load_from_path(installed).ok();
    let user = downloaded.and_then(|p| Model::load_from_path(p).ok());
    match (base, user) {
        (Some(b), Some(u)) => Some(if is_newer_version(u.version(), b.version()) { u } else { b }),
        (b, u) => u.or(b),
    }
}

#[cfg(windows)]
fn ensure_single_instance() -> bool {
    use windows::core::w;
    use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError};
    use windows::Win32::System::Threading::CreateMutexW;
    unsafe {
        let Ok(h) = CreateMutexW(None, false, w!("Local\\OrotImeDaemon7")) else {
            return true;
        };
        if GetLastError() == ERROR_ALREADY_EXISTS {
            return false;
        }
        // 핸들을 닫지 않아 프로세스가 끝날 때까지 유지된다
        let _ = h;
        true
    }
}

fn parse_ver_tuple(v: &str) -> Vec<u32> {
    v.trim()
        .trim_start_matches(['v', 'V'])
        .split('.')
        .filter_map(|s| s.parse::<u32>().ok())
        .collect()
}

fn is_newer_version(cand: &str, cur: &str) -> bool {
    let a = parse_ver_tuple(cand);
    let b = parse_ver_tuple(cur);
    let n = a.len().max(b.len());
    for i in 0..n {
        let va = *a.get(i).unwrap_or(&0);
        let vb = *b.get(i).unwrap_or(&0);
        if va != vb {
            return va > vb;
        }
    }
    false
}

/// Windows 10/11 내장 `curl.exe`로 `model-v6.*` 릴리즈를 확인해 무중단 핫스왑한다.
#[cfg(windows)]
fn check_and_hotswap_model(daemon: Arc<Daemon>) {
    use std::os::windows::process::CommandExt;
    use std::process::Command;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    let Ok(out) = Command::new("curl.exe")
        .args([
            "-fsSL",
            "--max-time",
            "15",
            "-H",
            "Accept: application/vnd.github+json",
            "-H",
            "User-Agent: OrotDaemon/0.6",
            "https://api.github.com/repos/CREE1116/orot/releases?per_page=15",
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
    else {
        return;
    };
    if !out.status.success() {
        return;
    }
    let body = String::from_utf8_lossy(&out.stdout);
    let cur_ver = daemon
        .advisor()
        .model
        .as_ref()
        .map(|m| m.version().to_string())
        .unwrap_or_default();

    // JSON에서 `"tag_name":"model-v6.X"` 이후 나오는 `"browser_download_url":"...model.orot"` 추출
    let mut best: Option<(String, String)> = None;
    for chunk in body.split("\"tag_name\"") {
        let Some(q1) = chunk.find("\"model-v6.") else {
            continue;
        };
        let rest = &chunk[q1 + 1..];
        let Some(q2) = rest.find('"') else { continue };
        let tag = &rest[..q2];
        let ver = tag.trim_start_matches("model-");
        if !is_newer_version(ver, &cur_ver) {
            continue;
        }
        let Some(u_pos) = rest.find("\"browser_download_url\"") else {
            continue;
        };
        let u_rest = &rest[u_pos + "\"browser_download_url\"".len()..];
        let Some(h_pos) = u_rest.find("https://") else {
            continue;
        };
        let h_rest = &u_rest[h_pos..];
        let Some(h_end) = h_rest.find('"') else { continue };
        let dl_url = &h_rest[..h_end];
        if !dl_url.ends_with(".orot") {
            continue;
        }
        if best
            .as_ref()
            .is_none_or(|(bv, _)| is_newer_version(ver, bv))
        {
            best = Some((ver.to_string(), dl_url.to_string()));
        }
    }

    let Some((_ver, dl_url)) = best else { return };
    let Ok(appdata) = std::env::var("APPDATA") else {
        return;
    };
    let dir = PathBuf::from(appdata).join("Orot");
    let _ = std::fs::create_dir_all(&dir);
    let tmp_path = dir.join(".model.orot.tmp");
    let dst_path = dir.join("model.orot");

    let dl_ok = Command::new("curl.exe")
        .args(["-fsSL", "--max-time", "60", "-o"])
        .arg(&tmp_path)
        .arg(&dl_url)
        .creation_flags(CREATE_NO_WINDOW)
        .status()
        .is_ok_and(|s| s.success());
    if !dl_ok {
        let _ = std::fs::remove_file(&tmp_path);
        return;
    }

    // 먼저 갈아 끼워야 기존 model.orot의 파일 매핑이 풀려 덮어쓸 수 있다
    if daemon.advisor().reload(&tmp_path).is_err() {
        let _ = std::fs::remove_file(&tmp_path);
        return;
    }
    let _ = std::fs::rename(&tmp_path, &dst_path);
}

#[cfg(windows)]
static TRAY: std::sync::OnceLock<Arc<Daemon>> = std::sync::OnceLock::new();
/// 트레이 창 핸들. 0이면 아직 없다.
#[cfg(windows)]
static TRAY_HWND: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);
#[cfg(windows)]
const WM_TRAY: u32 = windows::Win32::UI::WindowsAndMessaging::WM_APP + 1;

/// 작업 표시줄의 가/A를 우클릭했을 때 트레이와 같은 설정 메뉴를 커서 위치에 띄운다.
#[cfg(windows)]
fn open_settings_menu() {
    use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_RBUTTONUP};
    let hwnd = TRAY_HWND.load(Ordering::Relaxed);
    if hwnd != 0 {
        let _ = unsafe {
            PostMessageW(HWND(hwnd as *mut _), WM_TRAY, WPARAM(0), LPARAM(WM_RBUTTONUP as isize))
        };
    }
}

/// `orot-daemon.exe` 옆의 `Orot.ico`. 없으면 기본 아이콘.
#[cfg(windows)]
unsafe fn tray_icon() -> windows::Win32::UI::WindowsAndMessaging::HICON {
    use windows::core::PCWSTR;
    use windows::Win32::UI::WindowsAndMessaging::{
        GetSystemMetrics, LoadIconW, LoadImageW, HICON, IDI_APPLICATION, IMAGE_ICON,
        LR_LOADFROMFILE, SM_CXSMICON, SM_CYSMICON,
    };
    use std::os::windows::ffi::OsStrExt;
    std::env::current_exe()
        .ok()
        .and_then(|exe| {
            let path: Vec<u16> =
                exe.with_file_name("Orot.ico").as_os_str().encode_wide().chain([0]).collect();
            LoadImageW(
                None,
                PCWSTR(path.as_ptr()),
                IMAGE_ICON,
                GetSystemMetrics(SM_CXSMICON),
                GetSystemMetrics(SM_CYSMICON),
                LR_LOADFROMFILE,
            )
            .ok()
        })
        .map(|h| HICON(h.0))
        .unwrap_or_else(|| LoadIconW(None, IDI_APPLICATION).unwrap_or_default())
}

#[cfg(windows)]
unsafe fn add_tray_icon(hwnd: windows::Win32::Foundation::HWND) {
    use windows::Win32::UI::Shell::{
        Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NOTIFYICONDATAW,
    };
    let mut nid = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: 1,
        uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
        uCallbackMessage: WM_TRAY,
        hIcon: tray_icon(),
        ..Default::default()
    };
    for (d, s) in nid.szTip.iter_mut().zip("오롯 · 클릭하면 설정".encode_utf16()) {
        *d = s;
    }
    let _ = Shell_NotifyIconW(NIM_ADD, &nid);
}

#[cfg(windows)]
fn spawn_tray_thread(daemon: Arc<Daemon>) {
    let _ = TRAY.set(daemon);

    std::thread::spawn(|| {
        use windows::core::{w, PCWSTR};
        use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
        use windows::Win32::System::LibraryLoader::GetModuleHandleW;
        use windows::Win32::UI::Shell::{
            Shell_NotifyIconW, NIM_DELETE, NOTIFYICONDATAW,
        };
        use windows::Win32::UI::WindowsAndMessaging::{
            AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu,
            DispatchMessageW, GetCursorPos, GetMessageW, PostQuitMessage,
            RegisterClassW, SetForegroundWindow, TrackPopupMenu, TranslateMessage,
            RegisterWindowMessageW, MF_CHECKED, MF_SEPARATOR, MF_STRING, MF_UNCHECKED, MSG,
            TPM_BOTTOMALIGN, TPM_LEFTALIGN, WM_COMMAND, WM_DESTROY, WM_LBUTTONUP, WM_RBUTTONUP,
            WNDCLASSW, WINDOW_EX_STYLE, WINDOW_STYLE,
        };

        /// 탐색기가 다시 시작되면 오는 메시지. 그때 아이콘을 다시 넣지 않으면 사라진 채로 남는다.
        static TASKBAR_CREATED: std::sync::atomic::AtomicU32 =
            std::sync::atomic::AtomicU32::new(0);
        const ID_AUTO_MODE: usize = 1001;
        const ID_AUTO_SWITCH: usize = 1002;
        const ID_TYPO_FIX: usize = 1003;
        const ID_ESC_EN: usize = 1004;
        const ID_MODEL_UPDATE: usize = 1005;
        const ID_QUIT: usize = 1006;

        unsafe extern "system" fn wnd_proc(
            hwnd: HWND,
            msg: u32,
            wparam: WPARAM,
            lparam: LPARAM,
        ) -> LRESULT {
            match msg {
                m if m != 0 && m == TASKBAR_CREATED.load(Ordering::Relaxed) => {
                    add_tray_icon(hwnd);
                    LRESULT(0)
                }
                WM_TRAY if matches!(lparam.0 as u32, WM_LBUTTONUP | WM_RBUTTONUP) => {
                    if let (Ok(hmenu), Some(opts)) = (CreatePopupMenu(), TRAY.get().map(|d| &d.opts)) {
                        let auto_mode = !opts.manual_mode.load(Ordering::Relaxed);
                        let f_auto = if auto_mode { MF_CHECKED } else { MF_UNCHECKED };
                        let f_sw = if opts.auto_switch.load(Ordering::Relaxed) {
                            MF_CHECKED
                        } else {
                            MF_UNCHECKED
                        };
                        let f_ty = if opts.typo_fix.load(Ordering::Relaxed) {
                            MF_CHECKED
                        } else {
                            MF_UNCHECKED
                        };
                        let f_esc = if opts.esc_to_english.load(Ordering::Relaxed) {
                            MF_CHECKED
                        } else {
                            MF_UNCHECKED
                        };
                        let _ = AppendMenuW(
                            hmenu,
                            MF_STRING | f_auto,
                            ID_AUTO_MODE,
                            w!("자동 모드 (한/영 2연타)"),
                        );
                        let _ = AppendMenuW(hmenu, MF_STRING | f_sw, ID_AUTO_SWITCH, w!("자동 한/영 전환"));
                        let _ = AppendMenuW(hmenu, MF_STRING | f_ty, ID_TYPO_FIX, w!("두벌식 오타 교정"));
                        let _ = AppendMenuW(hmenu, MF_SEPARATOR, 0, PCWSTR::null());
                        let _ = AppendMenuW(
                            hmenu,
                            MF_STRING | f_esc,
                            ID_ESC_EN,
                            w!("ESC 영문 전환 (Vim/IDE용)"),
                        );
                        let _ = AppendMenuW(hmenu, MF_SEPARATOR, 0, PCWSTR::null());
                        let _ = AppendMenuW(
                            hmenu,
                            MF_STRING,
                            ID_MODEL_UPDATE,
                            w!("최신 모델 업데이트 확인"),
                        );
                        let _ = AppendMenuW(hmenu, MF_STRING, ID_QUIT, w!("오롯 종료"));

                        let mut pt = POINT::default();
                        let _ = GetCursorPos(&mut pt);
                        let _ = SetForegroundWindow(hwnd);
                        let _ = TrackPopupMenu(
                            hmenu,
                            TPM_LEFTALIGN | TPM_BOTTOMALIGN,
                            pt.x,
                            pt.y,
                            0,
                            hwnd,
                            None,
                        );
                        let _ = DestroyMenu(hmenu);
                    }
                    LRESULT(0)
                }
                WM_COMMAND => {
                    let id = wparam.0 & 0xFFFF;
                    if let Some(opts) = TRAY.get().map(|d| &d.opts) {
                        match id {
                            ID_AUTO_MODE => {
                                opts.manual_mode.fetch_xor(true, Ordering::Relaxed);
                                opts.save();
                            }
                            ID_AUTO_SWITCH => {
                                opts.auto_switch.fetch_xor(true, Ordering::Relaxed);
                                opts.save();
                            }
                            ID_TYPO_FIX => {
                                opts.typo_fix.fetch_xor(true, Ordering::Relaxed);
                                opts.save();
                            }
                            ID_ESC_EN => {
                                opts.esc_to_english.fetch_xor(true, Ordering::Relaxed);
                                opts.save();
                            }
                            ID_MODEL_UPDATE => {
                                if let Some(d) = TRAY.get() {
                                    let d = Arc::clone(d);
                                    std::thread::spawn(move || check_and_hotswap_model(d));
                                }
                            }
                            ID_QUIT => {
                                let mut nid = NOTIFYICONDATAW {
                                    cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
                                    hWnd: hwnd,
                                    uID: 1,
                                    ..Default::default()
                                };
                                let _ = Shell_NotifyIconW(NIM_DELETE, &mut nid);
                                PostQuitMessage(0);
                                std::process::exit(0);
                            }
                            _ => {}
                        }
                    }
                    LRESULT(0)
                }
                WM_DESTROY => {
                    PostQuitMessage(0);
                    LRESULT(0)
                }
                _ => DefWindowProcW(hwnd, msg, wparam, lparam),
            }
        }

        unsafe {
            let hinst = GetModuleHandleW(None).unwrap_or_default();
            let class_name = w!("OrotTrayClass");
            let wc = WNDCLASSW {
                lpfnWndProc: Some(wnd_proc),
                hInstance: hinst.into(),
                lpszClassName: class_name,
                ..Default::default()
            };
            RegisterClassW(&wc);
            TASKBAR_CREATED.store(RegisterWindowMessageW(w!("TaskbarCreated")), Ordering::Relaxed);
            let Ok(hwnd) = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                class_name,
                w!("Orot"),
                WINDOW_STYLE(0),
                0,
                0,
                0,
                0,
                None,
                None,
                hinst,
                None,
            ) else {
                return;
            };

            TRAY_HWND.store(hwnd.0 as isize, Ordering::Relaxed);
            add_tray_icon(hwnd);

            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).into() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    });
}

#[cfg(windows)]
fn serve_windows_pipe(daemon: Arc<Daemon>) {
    use orot_tsf::{pipe, protocol::MAX_MSG};
    use std::ffi::c_void;
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{
        CloseHandle, GetLastError, BOOL, ERROR_PIPE_CONNECTED, HANDLE, INVALID_HANDLE_VALUE,
    };
    use windows::Win32::Security::SECURITY_ATTRIBUTES;
    use windows::Win32::Storage::FileSystem::{
        FlushFileBuffers, ReadFile, WriteFile, FILE_FLAGS_AND_ATTRIBUTES,
        FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_DUPLEX,
    };
    use windows::Win32::System::Pipes::{
        ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_READMODE_BYTE,
        PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
    };

    // 권한을 좁히지 못하면 열지 않는다. 데몬이 없어도 입력은 된다.
    let (Some(name), Ok(sd)) = (pipe::name(), pipe::security_descriptor()) else {
        return;
    };
    let sa = SECURITY_ATTRIBUTES {
        nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: sd.0,
        bInheritHandle: BOOL(0),
    };
    let make_pipe = |first: FILE_FLAGS_AND_ATTRIBUTES| unsafe {
        CreateNamedPipeW(
            PCWSTR(name.as_ptr()),
            PIPE_ACCESS_DUPLEX | first,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            PIPE_UNLIMITED_INSTANCES,
            MAX_MSG as u32,
            MAX_MSG as u32,
            0,
            Some(&sa),
        )
    };

    // 다른 프로세스가 이름을 선점했으면 끼어들지 않는다
    let mut handle = make_pipe(FILE_FLAG_FIRST_PIPE_INSTANCE);
    if handle == INVALID_HANDLE_VALUE {
        return;
    }

    loop {
        let connected = unsafe {
            ConnectNamedPipe(handle, None).is_ok() || GetLastError() == ERROR_PIPE_CONNECTED
        };
        // 처리 전에 다음 인스턴스를 열어 두어 동시 접속 시 ERROR_PIPE_BUSY를 줄인다
        let next = make_pipe(FILE_FLAGS_AND_ATTRIBUTES(0));
        let raw = handle.0 as usize;
        if connected {
            let daemon = Arc::clone(&daemon);
            std::thread::spawn(move || unsafe {
                let h = HANDLE(raw as *mut c_void);
                let mut buf = [0u8; MAX_MSG];
                let mut n = 0u32;
                if ReadFile(h, Some(&mut buf), Some(&mut n), None).is_ok() {
                    let reply = std::str::from_utf8(&buf[..n as usize])
                        .ok()
                        .and_then(|line| daemon.respond(line));
                    if let Some(reply) = reply {
                        let mut written = 0u32;
                        let _ = WriteFile(h, Some(reply.as_bytes()), Some(&mut written), None);
                        let _ = FlushFileBuffers(h);
                    }
                }
                let _ = DisconnectNamedPipe(h);
                let _ = CloseHandle(h);
            });
        } else {
            unsafe {
                let _ = CloseHandle(handle);
            }
        }
        handle = next;
        while handle == INVALID_HANDLE_VALUE {
            std::thread::sleep(Duration::from_millis(50));
            handle = make_pipe(FILE_FLAGS_AND_ATTRIBUTES(0));
        }
    }
}

fn main() {
    #[cfg(windows)]
    if !ensure_single_instance() {
        return;
    }

    let installed = std::env::args().nth(1).map(PathBuf::from).unwrap_or_else(|| {
        std::env::current_exe()
            .ok()
            .and_then(|exe| Some(exe.parent()?.join("model.orot")))
            .unwrap_or_else(|| "model.orot".into())
    });
    let user_dir = std::env::var_os("APPDATA").map(|a| PathBuf::from(a).join("Orot"));
    let file = |name: &str| user_dir.as_ref().map(|d| d.join(name));

    // 모델을 못 읽어도 떠 있어야 설정과 모델 업데이트가 된다
    let mut model = load_newest_model(&installed, file("model.orot").as_deref());
    let personal_path = file("personal.tsv");
    if let (Some(m), Some(p)) = (model.as_mut(), &personal_path) {
        let _ = m.load_personal(p);
    }
    let daemon = Arc::new(Daemon {
        advisor: Mutex::new(ModelAdvisor::new(model)),
        personal_path,
        opts: DaemonOpts::load(file("config.ini")),
    });

    #[cfg(windows)]
    {
        spawn_tray_thread(Arc::clone(&daemon));
        // 시작 15초 후 백그라운드에서 최신 호환 모델(`model-v6.*`) 1회 확인 & 자동 핫스왑
        let bg = Arc::clone(&daemon);
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(15));
            check_and_hotswap_model(bg);
        });
        serve_windows_pipe(daemon);
    }

    #[cfg(not(windows))]
    for line in io::stdin().lock().lines().map_while(Result::ok) {
        if let Some(reply) = daemon.respond(&format!("{line}\n")) {
            let mut out = io::stdout();
            let _ = out.write_all(reply.as_bytes());
            let _ = out.flush();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHIPPED: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../models/model.orot");

    #[test]
    fn picks_newest_model_and_survives_a_broken_download() {
        assert!(is_newer_version("v6.10", "v6.9"));
        assert!(!is_newer_version("v6.3", "v6.3"));
        let dir = std::env::temp_dir().join(format!("orot_daemon_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let bad = dir.join("model.orot");
        std::fs::write(&bad, b"OROT3BIN").unwrap();
        assert!(load_newest_model(Path::new(SHIPPED), Some(&bad)).is_some());
        assert!(load_newest_model(&bad, None).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn answers_without_a_model() {
        let d = Daemon {
            advisor: Mutex::new(ModelAdvisor::new(None)),
            personal_path: None,
            opts: DaemonOpts::load(None),
        };
        assert_eq!(d.respond("W\t0d0k\t0\t0\t0\n").as_deref(), Some("R\t14\n"));
        assert_eq!(d.respond("T\n").as_deref(), Some("R\t15\n"));
        assert_eq!(d.respond("garbage"), None);
    }
}

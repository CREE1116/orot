//! `orot-daemon`: 사용자당 1개만 실행되는 v6 모델 공유 데몬.
//!
//! 모델(`model_v6.orot`, Peak RSS ~31 MB)을 프로세스 1개에만 올리고,
//! 각 Windows 앱에 로드된 `orot_tsf.dll` 세션들의 키 요청을 처리한다.
//! (macOS/Linux에서는 stdin/stdout 테스트 모드로 바로 프로토콜 검증 가능.)

use std::collections::HashMap;
use std::io::{self, BufRead, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use orot_core::{
    Advisor as CoreAdvisor, AdvisorContext as CoreCtx, EngineOutput, Feedback as CoreFeedback,
    KeyEvent, Mode, OrotEngine, Suggestion as CoreSuggestion, SuggestionReason as CoreReason,
};
use orot_ml::{
    Advisor as MlAdvisor, AdvisorContext as MlCtx, Feedback as MlFeedback, KeyStroke as MlKeyStroke,
    Mode as MlMode, PrevWord as MlPrevWord, SuggestionReason as MlReason, V6Decoder,
};
use orot_tsf::protocol::{decode_request, encode_output, Request};

const LANG_DOUBLE_TAP_WINDOW: Duration = Duration::from_millis(320);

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

    #[inline]
    fn effective_auto(&self) -> bool {
        !self.manual_mode.load(Ordering::Relaxed) && self.auto_switch.load(Ordering::Relaxed)
    }

    #[inline]
    fn effective_typo(&self) -> bool {
        !self.manual_mode.load(Ordering::Relaxed) && self.typo_fix.load(Ordering::Relaxed)
    }
}

/// 여러 TSF 세션이 하나의 `V6Decoder`(+ 반복 오탐 증분 가드, 실시간 옵션)를 공유하는 경량 어댑터.
struct SharedV6Advisor {
    dec: Arc<Mutex<V6Decoder>>,
    personal_path: Option<PathBuf>,
    opts: Arc<DaemonOpts>,
}

fn to_ml_mode(m: Mode) -> MlMode {
    match m {
        Mode::Korean => MlMode::Korean,
        Mode::English => MlMode::English,
    }
}

fn keys_to_string(keys: &[orot_core::KeyStroke]) -> String {
    let mut s = String::with_capacity(keys.len());
    for k in keys {
        s.push(if k.shift {
            k.key.to_ascii_uppercase()
        } else {
            k.key.to_ascii_lowercase()
        });
    }
    s
}

impl CoreAdvisor for SharedV6Advisor {
    fn wants_english_preedit(&self) -> bool {
        self.opts.effective_auto() || self.opts.effective_typo()
    }

    fn needs_word_preedit(&self) -> bool {
        self.opts.effective_auto() || self.opts.effective_typo()
    }

    fn on_word_end(&mut self, ctx: &CoreCtx) -> Option<CoreSuggestion> {
        let allow_auto = self.opts.effective_auto();
        let allow_typo = self.opts.effective_typo();
        if !allow_auto && !allow_typo {
            return None;
        }
        let ml_keys: Vec<MlKeyStroke> = ctx
            .keys
            .iter()
            .map(|k| MlKeyStroke {
                key: k.key,
                shift: k.shift,
            })
            .collect();
        let ml_prev: Vec<MlPrevWord> = ctx
            .prev_words
            .iter()
            .map(|pw| MlPrevWord {
                text: pw.text.clone(),
                mode: to_ml_mode(pw.mode),
            })
            .collect();
        let ml_ctx = MlCtx {
            keys: &ml_keys,
            mode: to_ml_mode(ctx.mode),
            manual_switch: ctx.manual_switch,
            prev_words: &ml_prev,
            app_profile: orot_ml::AppProfile::Normal,
        };
        let mut dec = self.dec.lock().ok()?;
        let sug = dec.on_word_end(&ml_ctx)?;
        let reason = match sug.reason {
            MlReason::AutoLangSwitch => CoreReason::AutoLangSwitch,
            MlReason::MixedLang => CoreReason::MixedLang,
            MlReason::Choseong => CoreReason::Choseong,
            MlReason::TypoCorrection => CoreReason::TypoCorrection,
        };
        match reason {
            CoreReason::TypoCorrection if !allow_typo => return None,
            CoreReason::AutoLangSwitch | CoreReason::MixedLang | CoreReason::Choseong
                if !allow_auto =>
            {
                return None;
            }
            _ => {}
        }
        Some(CoreSuggestion {
            text: sug.text,
            mode: match sug.mode {
                MlMode::Korean => Mode::Korean,
                MlMode::English => Mode::English,
            },
            reason,
            score: sug.score,
        })
    }

    fn feedback(&mut self, signal: CoreFeedback) {
        let ml_sig = match signal {
            CoreFeedback::Accepted { keys, mode, .. } => MlFeedback::Accepted {
                keys: keys_to_string(&keys),
                mode: to_ml_mode(mode),
            },
            CoreFeedback::RevertedByLangKey {
                keys,
                expected_mode,
                ..
            } => MlFeedback::Reverted {
                keys: keys_to_string(&keys),
                intended_mode: to_ml_mode(expected_mode),
            },
            CoreFeedback::DeletedAfterAutoChange {
                keys,
                original_mode,
                ..
            } => MlFeedback::Reverted {
                keys: keys_to_string(&keys),
                intended_mode: to_ml_mode(original_mode),
            },
        };
        let is_revert = matches!(ml_sig, MlFeedback::Reverted { .. });
        if let Ok(mut dec) = self.dec.lock() {
            dec.feedback(ml_sig);
            if is_revert {
                if let Some(ref p) = self.personal_path {
                    if let Some(parent) = p.parent() {
                        let _ = std::fs::create_dir_all(parent);
                    }
                    let _ = dec.save_personal(p);
                }
            }
        }
    }
}

struct DaemonState {
    sessions: HashMap<u32, OrotEngine<SharedV6Advisor>>,
    dec: Arc<Mutex<V6Decoder>>,
    personal_path: Option<PathBuf>,
    opts: Arc<DaemonOpts>,
    last_lang_switch: HashMap<u32, Instant>,
}

impl DaemonState {
    fn new(dec: Arc<Mutex<V6Decoder>>, personal_path: Option<PathBuf>, opts: Arc<DaemonOpts>) -> Self {
        Self {
            sessions: HashMap::new(),
            dec,
            personal_path,
            opts,
            last_lang_switch: HashMap::new(),
        }
    }

    fn engine(&mut self, session: u32) -> &mut OrotEngine<SharedV6Advisor> {
        if self.sessions.len() > 128 && !self.sessions.contains_key(&session) {
            self.sessions.retain(|_, eng| eng.is_composing());
        }
        let dec = &self.dec;
        let personal_path = &self.personal_path;
        let opts = &self.opts;
        let esc_on = opts.esc_to_english.load(Ordering::Relaxed);
        let eng = self.sessions.entry(session).or_insert_with(|| {
            let mut e = OrotEngine::with_advisor(SharedV6Advisor {
                dec: Arc::clone(dec),
                personal_path: personal_path.clone(),
                opts: Arc::clone(opts),
            });
            e.set_esc_to_english(esc_on);
            e
        });
        eng.set_esc_to_english(esc_on);
        eng
    }

    fn dispatch(&mut self, req: Request) -> EngineOutput {
        match req {
            Request::Key { session, event } => {
                if matches!(event, KeyEvent::LangSwitch) {
                    let now = Instant::now();
                    let is_double = self
                        .last_lang_switch
                        .get(&session)
                        .is_some_and(|prev| now.duration_since(*prev) <= LANG_DOUBLE_TAP_WINDOW);
                    if is_double {
                        self.last_lang_switch.remove(&session);
                        self.opts.manual_mode.fetch_xor(true, Ordering::Relaxed);
                        self.opts.save();
                    } else {
                        self.last_lang_switch.insert(session, now);
                    }
                } else {
                    self.last_lang_switch.remove(&session);
                }
                self.engine(session).handle_key(event)
            }
            Request::SetMode { session, mode } => {
                self.last_lang_switch.remove(&session);
                self.engine(session).set_mode(mode)
            }
            Request::SetProfile { session, profile } => {
                let eng = self.engine(session);
                eng.set_app_profile(profile);
                EngineOutput {
                    commit: None,
                    preedit: eng.current_preedit(),
                    mode: eng.mode(),
                    consume_key: false,
                    sync_mode_icon: false,
                }
            }
            Request::SyncContext {
                session,
                text_before,
            } => {
                let eng = self.engine(session);
                eng.sync_context_before_cursor(&text_before);
                EngineOutput {
                    commit: None,
                    preedit: eng.current_preedit(),
                    mode: eng.mode(),
                    consume_key: false,
                    sync_mode_icon: false,
                }
            }
            Request::ForceCommit { session } => {
                self.last_lang_switch.remove(&session);
                self.engine(session).force_commit()
            }
        }
    }
}

#[cfg(windows)]
fn serve_windows_pipe(state: Arc<Mutex<DaemonState>>) {
    use std::ffi::c_void;
    use std::panic::{catch_unwind, AssertUnwindSafe};
    use windows::core::{w, PCWSTR};
    use windows::Win32::Foundation::{
        CloseHandle, GetLastError, BOOL, ERROR_PIPE_CONNECTED, HANDLE, INVALID_HANDLE_VALUE,
    };
    use windows::Win32::Security::Authorization::{
        ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
    };
    use windows::Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};
    use windows::Win32::Storage::FileSystem::{
        FlushFileBuffers, ReadFile, WriteFile, PIPE_ACCESS_DUPLEX,
    };
    use windows::Win32::System::Pipes::{
        ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_READMODE_BYTE,
        PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
    };
    use orot_tsf::protocol::PIPE_NAME;

    // 일반 앱(WD) + Windows 11 메모장/Edge 등 AppContainer 샌드박스(AC) 모두 접속 허용
    let mut sd = PSECURITY_DESCRIPTOR::default();
    let has_sd = unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            w!("D:(A;;GRGW;;;WD)(A;;GRGW;;;AC)"),
            SDDL_REVISION_1,
            &mut sd,
            None,
        )
        .is_ok()
    };
    let sa = SECURITY_ATTRIBUTES {
        nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: sd.0,
        bInheritHandle: BOOL(0),
    };
    let sa_ptr = if has_sd {
        Some(&sa as *const SECURITY_ATTRIBUTES)
    } else {
        None
    };

    let pipe_wide: Vec<u16> = PIPE_NAME.encode_utf16().chain(std::iter::once(0)).collect();
    let make_pipe = || unsafe {
        CreateNamedPipeW(
            PCWSTR(pipe_wide.as_ptr()),
            PIPE_ACCESS_DUPLEX,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT,
            PIPE_UNLIMITED_INSTANCES,
            4096,
            4096,
            0,
            sa_ptr,
        )
    };

    // 연결마다 새 파이프 인스턴스를 먼저 열어 두어 동시 접속 시 ERROR_PIPE_BUSY를 원천 차단
    let mut handle = make_pipe();
    if handle == INVALID_HANDLE_VALUE {
        return;
    }

    loop {
        let connected = unsafe {
            ConnectNamedPipe(handle, None).is_ok() || GetLastError() == ERROR_PIPE_CONNECTED
        };
        let next_handle = make_pipe();
        if connected {
            let raw_h = handle.0 as usize;
            let st = Arc::clone(&state);
            std::thread::spawn(move || {
                let h = HANDLE(raw_h as *mut c_void);
                let _ = catch_unwind(AssertUnwindSafe(|| {
                    let mut rbuf = [0u8; 4096];
                    let mut nread = 0u32;
                    let ok = unsafe {
                        ReadFile(h, Some(&mut rbuf), Some(&mut nread), None).is_ok() && nread > 0
                    };
                    if ok {
                        if let Ok(line) = std::str::from_utf8(&rbuf[..nread as usize]) {
                            if let Some(req) = decode_request(line) {
                                if let Ok(mut guard) = st.lock() {
                                    let out = guard.dispatch(req);
                                    drop(guard);
                                    let resp = encode_output(&out);
                                    let mut nwritten = 0u32;
                                    unsafe {
                                        let _ = WriteFile(
                                            h,
                                            Some(resp.as_bytes()),
                                            Some(&mut nwritten),
                                            None,
                                        );
                                        let _ = FlushFileBuffers(h);
                                    }
                                }
                            }
                        }
                    }
                }));
                unsafe {
                    let _ = DisconnectNamedPipe(h);
                    let _ = CloseHandle(h);
                }
            });
        } else {
            unsafe {
                let _ = CloseHandle(handle);
            }
        }
        if next_handle == INVALID_HANDLE_VALUE {
            std::thread::sleep(Duration::from_millis(50));
            handle = make_pipe();
            if handle == INVALID_HANDLE_VALUE {
                continue;
            }
        } else {
            handle = next_handle;
        }
    }
}

#[cfg(windows)]
fn ensure_single_instance() -> bool {
    use windows::core::w;
    use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError};
    use windows::Win32::System::Threading::CreateMutexW;
    unsafe {
        let Ok(h) = CreateMutexW(None, false, w!("Local\\OrotImeDaemonV6")) else {
            return true;
        };
        if GetLastError() == ERROR_ALREADY_EXISTS {
            return false;
        }
        // 프로세스 수명 동안 핸들 유지 (leaking intentionally until exit)
        std::mem::forget(h);
        true
    }
}

#[cfg(windows)]
fn parse_ver_tuple(v: &str) -> Vec<u32> {
    v.trim()
        .trim_start_matches(['v', 'V'])
        .split('.')
        .filter_map(|s| s.parse::<u32>().ok())
        .collect()
}

#[cfg(windows)]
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
fn check_and_hotswap_model(dec: Arc<Mutex<V6Decoder>>, personal_path: Option<PathBuf>) {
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
    let cur_ver = dec
        .lock()
        .map(|d| d.model_version().to_string())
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

    // 임시 파일로 먼저 파싱·검증 후 성공 시에만 원자적 교체 & 무중단 핫스왑
    let Ok(mut new_dec) = V6Decoder::load_from_path(&tmp_path) else {
        let _ = std::fs::remove_file(&tmp_path);
        return;
    };
    if let Some(ref pp) = personal_path {
        let _ = new_dec.load_personal(pp);
    }
    let _ = std::fs::rename(&tmp_path, &dst_path);
    if let Ok(mut guard) = dec.lock() {
        *guard = new_dec;
    }
}

#[cfg(windows)]
static TRAY_OPTS: std::sync::OnceLock<Arc<DaemonOpts>> = std::sync::OnceLock::new();
#[cfg(windows)]
static TRAY_DEC: std::sync::OnceLock<(Arc<Mutex<V6Decoder>>, Option<PathBuf>)> =
    std::sync::OnceLock::new();

#[cfg(windows)]
fn spawn_tray_thread(
    opts: Arc<DaemonOpts>,
    dec: Arc<Mutex<V6Decoder>>,
    personal_path: Option<PathBuf>,
) {
    let _ = TRAY_OPTS.set(opts);
    let _ = TRAY_DEC.set((dec, personal_path));

    std::thread::spawn(|| {
        use windows::core::{w, PCWSTR};
        use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
        use windows::Win32::System::LibraryLoader::GetModuleHandleW;
        use windows::Win32::UI::Shell::{
            Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE,
            NOTIFYICONDATAW,
        };
        use windows::Win32::UI::WindowsAndMessaging::{
            AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu,
            DispatchMessageW, GetCursorPos, GetMessageW, LoadIconW, PostQuitMessage,
            RegisterClassW, SetForegroundWindow, TrackPopupMenu, TranslateMessage,
            IDI_APPLICATION, MF_CHECKED, MF_SEPARATOR, MF_STRING, MF_UNCHECKED, MSG,
            TPM_BOTTOMALIGN, TPM_LEFTALIGN, WM_APP, WM_COMMAND, WM_DESTROY, WM_RBUTTONUP,
            WNDCLASSW, WINDOW_EX_STYLE, WINDOW_STYLE,
        };

        const WM_TRAY: u32 = WM_APP + 1;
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
                WM_TRAY if lparam.0 as u32 == WM_RBUTTONUP => {
                    if let (Ok(hmenu), Some(opts)) = (CreatePopupMenu(), TRAY_OPTS.get()) {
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
                    if let Some(opts) = TRAY_OPTS.get() {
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
                                if let Some((d, pp)) = TRAY_DEC.get() {
                                    let d = Arc::clone(d);
                                    let pp = pp.clone();
                                    std::thread::spawn(move || check_and_hotswap_model(d, pp));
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

            let mut tip = [0u16; 128];
            let tip_src: Vec<u16> = "오롯 (Orot) · 우클릭으로 설정".encode_utf16().collect();
            let n = tip_src.len().min(tip.len() - 1);
            tip[..n].copy_from_slice(&tip_src[..n]);

            let mut nid = NOTIFYICONDATAW {
                cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
                hWnd: hwnd,
                uID: 1,
                uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
                uCallbackMessage: WM_TRAY,
                hIcon: LoadIconW(None, IDI_APPLICATION).unwrap_or_default(),
                szTip: tip,
                ..Default::default()
            };
            let _ = Shell_NotifyIconW(NIM_ADD, &mut nid);

            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).into() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            let _ = Shell_NotifyIconW(NIM_DELETE, &mut nid);
        }
    });
}

fn main() {
    #[cfg(windows)]
    {
        if !ensure_single_instance() {
            return;
        }
    }

    let model_path = std::env::args()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            // 핫스왑 최신 모델(%APPDATA%\Orot\model.orot)을 우선 탐색
            if let Ok(appdata) = std::env::var("APPDATA") {
                for sub in ["Orot", "orot"] {
                    let p = PathBuf::from(&appdata).join(sub).join("model.orot");
                    if p.exists() {
                        return p;
                    }
                }
            }
            if let Ok(pf) = std::env::var("ProgramFiles") {
                let p = PathBuf::from(pf).join("Orot").join("model.orot");
                if p.exists() {
                    return p;
                }
            }
            PathBuf::from("models/model_v6.orot")
        });
    let appdata_dir = std::env::var("APPDATA")
        .ok()
        .map(|a| PathBuf::from(a).join("Orot"));
    let personal_path = appdata_dir.as_ref().map(|d| d.join("personal.tsv"));
    let config_path = appdata_dir.as_ref().map(|d| d.join("config.ini"));
    let opts = Arc::new(DaemonOpts::load(config_path));

    let mut decoder = V6Decoder::load_from_path(&model_path)
        .unwrap_or_else(|e| panic!("failed to load {}: {}", model_path.display(), e));
    if let Some(ref p) = personal_path {
        let _ = decoder.load_personal(p);
    }
    let dec = Arc::new(Mutex::new(decoder));
    let state = Arc::new(Mutex::new(DaemonState::new(
        Arc::clone(&dec),
        personal_path.clone(),
        Arc::clone(&opts),
    )));

    #[cfg(windows)]
    {
        spawn_tray_thread(Arc::clone(&opts), Arc::clone(&dec), personal_path.clone());
        // 시작 15초 후 백그라운드에서 최신 호환 모델(`model-v6.*`) 1회 확인 & 자동 핫스왑
        let d_bg = Arc::clone(&dec);
        let p_bg = personal_path.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(15));
            check_and_hotswap_model(d_bg, p_bg);
        });
        serve_windows_pipe(state);
    }

    #[cfg(not(windows))]
    {
        let stdin = io::stdin();
        let mut stdout = io::stdout();
        for line in stdin.lock().lines().flatten() {
            if let Some(req) = decode_request(&line) {
                if let Ok(mut guard) = state.lock() {
                    let out = guard.dispatch(req);
                    let _ = stdout.write_all(encode_output(&out).as_bytes());
                    let _ = stdout.flush();
                }
            }
        }
    }
}

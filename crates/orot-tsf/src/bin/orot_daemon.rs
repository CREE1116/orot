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

/// 여러 TSF 세션이 하나의 `V6Decoder`(+ 반복 오탐 증분 가드, 수동/자동 모드)를 공유하는 경량 어댑터.
struct SharedV6Advisor {
    dec: Arc<Mutex<V6Decoder>>,
    personal_path: Option<PathBuf>,
    manual_mode: Arc<AtomicBool>,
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
        !self.manual_mode.load(Ordering::Relaxed)
    }

    fn needs_word_preedit(&self) -> bool {
        !self.manual_mode.load(Ordering::Relaxed)
    }

    fn on_word_end(&mut self, ctx: &CoreCtx) -> Option<CoreSuggestion> {
        if self.manual_mode.load(Ordering::Relaxed) {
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
        Some(CoreSuggestion {
            text: sug.text,
            mode: match sug.mode {
                MlMode::Korean => Mode::Korean,
                MlMode::English => Mode::English,
            },
            reason: match sug.reason {
                MlReason::AutoLangSwitch => CoreReason::AutoLangSwitch,
                MlReason::MixedLang => CoreReason::MixedLang,
                MlReason::Choseong => CoreReason::Choseong,
                MlReason::TypoCorrection => CoreReason::TypoCorrection,
            },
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
    manual_mode: Arc<AtomicBool>,
    last_lang_switch: HashMap<u32, Instant>,
}

impl DaemonState {
    fn new(dec: Arc<Mutex<V6Decoder>>, personal_path: Option<PathBuf>) -> Self {
        Self {
            sessions: HashMap::new(),
            dec,
            personal_path,
            manual_mode: Arc::new(AtomicBool::new(false)),
            last_lang_switch: HashMap::new(),
        }
    }

    fn engine(&mut self, session: u32) -> &mut OrotEngine<SharedV6Advisor> {
        let dec = &self.dec;
        let personal_path = &self.personal_path;
        let manual_mode = &self.manual_mode;
        self.sessions.entry(session).or_insert_with(|| {
            OrotEngine::with_advisor(SharedV6Advisor {
                dec: Arc::clone(dec),
                personal_path: personal_path.clone(),
                manual_mode: Arc::clone(manual_mode),
            })
        })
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
                        self.manual_mode.fetch_xor(true, Ordering::Relaxed);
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
fn serve_windows_pipe(state: &mut DaemonState) {
    use std::ffi::c_void;
    use windows::core::{w, PCWSTR};
    use windows::Win32::Foundation::{BOOL, ERROR_PIPE_CONNECTED, GetLastError, INVALID_HANDLE_VALUE};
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
    // 파이프 핸들을 1개 영구 유지해 요청 사이 틈(ERROR_FILE_NOT_FOUND) 제거
    let handle = unsafe {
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
    if handle == INVALID_HANDLE_VALUE {
        return;
    }

    let mut rbuf = [0u8; 4096];
    loop {
        unsafe {
            let connected = ConnectNamedPipe(handle, None).is_ok()
                || GetLastError() == ERROR_PIPE_CONNECTED;
            if connected {
                let mut nread = 0u32;
                if ReadFile(handle, Some(&mut rbuf), Some(&mut nread), None).is_ok() && nread > 0 {
                    if let Ok(line) = std::str::from_utf8(&rbuf[..nread as usize]) {
                        if let Some(req) = decode_request(line) {
                            let out = state.dispatch(req);
                            let resp = encode_output(&out);
                            let mut nwritten = 0u32;
                            let _ = WriteFile(
                                handle,
                                Some(resp.as_bytes()),
                                Some(&mut nwritten),
                                None,
                            );
                            let _ = FlushFileBuffers(handle);
                        }
                    }
                }
            }
            let _ = DisconnectNamedPipe(handle);
        }
    }
    #[allow(unreachable_code)]
    let _ = std::ptr::null::<c_void>();
}

fn main() {
    let model_path = std::env::args()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            if let Ok(pf) = std::env::var("ProgramFiles") {
                let p = PathBuf::from(pf).join("Orot").join("model.orot");
                if p.exists() {
                    return p;
                }
            }
            if let Ok(appdata) = std::env::var("APPDATA") {
                let p = PathBuf::from(appdata).join("orot").join("model.orot");
                if p.exists() {
                    return p;
                }
            }
            PathBuf::from("models/model_v6.orot")
        });
    let personal_path = std::env::var("APPDATA")
        .ok()
        .map(|a| PathBuf::from(a).join("Orot").join("personal.tsv"));
    let mut decoder = V6Decoder::load_from_path(&model_path)
        .unwrap_or_else(|e| panic!("failed to load {}: {}", model_path.display(), e));
    if let Some(ref p) = personal_path {
        let _ = decoder.load_personal(p);
    }
    let dec = Arc::new(Mutex::new(decoder));
    let mut state = DaemonState::new(dec, personal_path);

    #[cfg(windows)]
    {
        serve_windows_pipe(&mut state);
    }

    #[cfg(not(windows))]
    {
        let stdin = io::stdin();
        let mut stdout = io::stdout();
        for line in stdin.lock().lines().flatten() {
            if let Some(req) = decode_request(&line) {
                let out = state.dispatch(req);
                let _ = stdout.write_all(encode_output(&out).as_bytes());
                let _ = stdout.flush();
            }
        }
    }
}

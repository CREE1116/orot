//! `orot-daemon`: 사용자당 1개만 실행되는 v6 모델 공유 데몬.
//!
//! 모델(`model_v6.orot`, Peak RSS ~31 MB)을 프로세스 1개에만 올리고,
//! 각 Windows 앱에 로드된 `orot_tsf.dll` 세션들의 키 요청을 처리한다.
//! (macOS/Linux에서는 stdin/stdout 테스트 모드로 바로 프로토콜 검증 가능.)

use std::collections::HashMap;
use std::io::{self, BufRead, Write};
use std::path::PathBuf;
use std::sync::Arc;

use orot_core::{
    Advisor as CoreAdvisor, AdvisorContext as CoreCtx, EngineOutput, Mode, OrotEngine,
    Suggestion as CoreSuggestion, SuggestionReason as CoreReason,
};
use orot_ml::{Mode as MlMode, V6Decoder};
use orot_tsf::protocol::{decode_request, encode_output, Request};

/// 여러 TSF 세션이 하나의 불변 `Arc<V6Decoder>`를 공유하는 경량 어댑터.
struct SharedV6Advisor(Arc<V6Decoder>);

impl CoreAdvisor for SharedV6Advisor {
    fn needs_word_preedit(&self) -> bool {
        true
    }

    fn on_word_end(&mut self, ctx: &CoreCtx) -> Option<CoreSuggestion> {
        let mut cur_keys = String::with_capacity(ctx.keys.len());
        for k in ctx.keys {
            cur_keys.push(if k.shift {
                k.key.to_ascii_uppercase()
            } else {
                k.key.to_ascii_lowercase()
            });
        }
        if cur_keys.len() < 2 || !cur_keys.bytes().all(|b| b.is_ascii_alphabetic()) {
            return None;
        }
        let ml_mode = match ctx.mode {
            Mode::Korean => MlMode::Korean,
            Mode::English => MlMode::English,
        };
        let res = self.0.decode_window(&cur_keys, Some(ml_mode), true);
        if !res.changed || (ctx.manual_switch && res.final_mode != ml_mode) {
            return None;
        }
        let reason = if res.segments.len() > 1 {
            CoreReason::MixedLang
        } else if res.final_mode != ml_mode {
            CoreReason::AutoLangSwitch
        } else {
            CoreReason::TypoCorrection
        };
        Some(CoreSuggestion {
            text: res.text,
            mode: match res.final_mode {
                MlMode::Korean => Mode::Korean,
                MlMode::English => Mode::English,
            },
            reason,
            score: 1.0,
        })
    }
}

fn dispatch(
    sessions: &mut HashMap<u32, OrotEngine<SharedV6Advisor>>,
    dec: &Arc<V6Decoder>,
    req: Request,
) -> EngineOutput {
    match req {
        Request::Key { session, event } => sessions
            .entry(session)
            .or_insert_with(|| OrotEngine::with_advisor(SharedV6Advisor(Arc::clone(dec))))
            .handle_key(event),
        Request::SetMode { session, mode } => sessions
            .entry(session)
            .or_insert_with(|| OrotEngine::with_advisor(SharedV6Advisor(Arc::clone(dec))))
            .set_mode(mode),
        Request::SetProfile { session, profile } => {
            let eng = sessions
                .entry(session)
                .or_insert_with(|| OrotEngine::with_advisor(SharedV6Advisor(Arc::clone(dec))));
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
            let eng = sessions
                .entry(session)
                .or_insert_with(|| OrotEngine::with_advisor(SharedV6Advisor(Arc::clone(dec))));
            eng.sync_context_before_cursor(&text_before);
            EngineOutput {
                commit: None,
                preedit: eng.current_preedit(),
                mode: eng.mode(),
                consume_key: false,
                sync_mode_icon: false,
            }
        }
        Request::ForceCommit { session } => sessions
            .entry(session)
            .or_insert_with(|| OrotEngine::with_advisor(SharedV6Advisor(Arc::clone(dec))))
            .force_commit(),
    }
}

#[cfg(windows)]
fn serve_windows_pipe(
    sessions: &mut HashMap<u32, OrotEngine<SharedV6Advisor>>,
    dec: &Arc<V6Decoder>,
) {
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
                            let out = dispatch(sessions, dec, req);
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
    let dec = Arc::new(
        V6Decoder::load_from_path(&model_path)
            .unwrap_or_else(|e| panic!("failed to load {}: {}", model_path.display(), e)),
    );
    let mut sessions: HashMap<u32, OrotEngine<SharedV6Advisor>> = HashMap::new();

    #[cfg(windows)]
    {
        serve_windows_pipe(&mut sessions, &dec);
    }

    #[cfg(not(windows))]
    {
        let stdin = io::stdin();
        let mut stdout = io::stdout();
        for line in stdin.lock().lines().flatten() {
            if let Some(req) = decode_request(&line) {
                let out = dispatch(&mut sessions, &dec, req);
                let _ = stdout.write_all(encode_output(&out).as_bytes());
                let _ = stdout.flush();
            }
        }
    }
}

use orot_core::{
    Advisor as CoreAdvisor, AdvisorContext as CoreAdvisorContext, AppProfile, EngineOutput,
    Feedback as CoreFeedback, KeyEvent, KeyStroke, Mode, OrotEngine, Suggestion as CoreSuggestion,
    SuggestionReason as CoreReason,
};
use orot_ml::{
    Advisor as MlAdvisorTrait, AdvisorContext as MlContext, AppProfile as MlAppProfile,
    Feedback as MlFeedback, KeyStroke as MlKeyStroke, Mode as MlMode, OrotAdvisor,
    PrevWord as MlPrevWord, Suggestion as MlSuggestion, SuggestionReason as MlReason, V6Decoder,
};
use std::io::Cursor;
use std::sync::Mutex;

enum WebModel {
    V5(OrotAdvisor),
    V6(V6Decoder),
}

impl WebModel {
    fn load_from_slice(slice: &[u8]) -> std::io::Result<Self> {
        let head_len = slice.len().min(256);
        let is_v2 = std::str::from_utf8(&slice[..head_len])
            .map(|s| s.lines().any(|l| l.trim() == "format\torot/2"))
            .unwrap_or(false);
        if is_v2 {
            Ok(Self::V6(V6Decoder::load_from_reader(Cursor::new(slice))?))
        } else {
            Ok(Self::V5(OrotAdvisor::load_from_reader(Cursor::new(slice))?))
        }
    }

    fn on_key(&mut self, ctx: &MlContext) -> Option<MlSuggestion> {
        match self {
            Self::V5(m) => m.on_key(ctx),
            Self::V6(m) => m.on_key(ctx),
        }
    }

    fn on_word_end(&mut self, ctx: &MlContext) -> Option<MlSuggestion> {
        match self {
            Self::V5(m) => m.on_word_end(ctx),
            Self::V6(m) => m.on_word_end(ctx),
        }
    }

    fn feedback(&mut self, sig: MlFeedback) {
        match self {
            Self::V5(m) => m.feedback(sig),
            Self::V6(m) => m.feedback(sig),
        }
    }
}

struct WebAdvisor {
    inner: Option<WebModel>,
}

impl WebAdvisor {
    fn convert_mode(m: Mode) -> MlMode {
        match m {
            Mode::Korean => MlMode::Korean,
            Mode::English => MlMode::English,
        }
    }

    fn convert_mode_back(m: MlMode) -> Mode {
        match m {
            MlMode::Korean => Mode::Korean,
            MlMode::English => Mode::English,
        }
    }

    fn convert_app(a: AppProfile) -> MlAppProfile {
        match a {
            AppProfile::Normal => MlAppProfile::Normal,
            AppProfile::Electron => MlAppProfile::Electron,
            AppProfile::Terminal => MlAppProfile::Terminal,
        }
    }

    fn convert_reason(r: MlReason) -> CoreReason {
        match r {
            MlReason::AutoLangSwitch => CoreReason::AutoLangSwitch,
            MlReason::MixedLang => CoreReason::MixedLang,
            MlReason::Choseong => CoreReason::Choseong,
            MlReason::TypoCorrection => CoreReason::TypoCorrection,
        }
    }
}

impl CoreAdvisor for WebAdvisor {
    fn wants_english_preedit(&self) -> bool {
        true
    }

    fn needs_word_preedit(&self) -> bool {
        true
    }

    fn on_key(&mut self, ctx: &CoreAdvisorContext) -> Option<CoreSuggestion> {
        let ml = self.inner.as_mut()?;
        let ml_keys: Vec<MlKeyStroke> = ctx
            .keys
            .iter()
            .map(|k| MlKeyStroke::new(k.key, k.shift))
            .collect();
        let ml_prev: Vec<MlPrevWord> = ctx
            .prev_words
            .iter()
            .map(|p| MlPrevWord {
                text: p.text.clone(),
                mode: Self::convert_mode(p.mode),
            })
            .collect();
        let ml_ctx = MlContext {
            keys: &ml_keys,
            mode: Self::convert_mode(ctx.mode),
            manual_switch: ctx.manual_switch,
            prev_words: &ml_prev,
            app_profile: Self::convert_app(ctx.app_profile),
        };
        let sug = ml.on_key(&ml_ctx)?;
        Some(CoreSuggestion {
            text: sug.text,
            mode: Self::convert_mode_back(sug.mode),
            reason: Self::convert_reason(sug.reason),
            score: sug.score,
        })
    }

    fn on_word_end(&mut self, ctx: &CoreAdvisorContext) -> Option<CoreSuggestion> {
        let ml = self.inner.as_mut()?;
        let ml_keys: Vec<MlKeyStroke> = ctx
            .keys
            .iter()
            .map(|k| MlKeyStroke::new(k.key, k.shift))
            .collect();
        let ml_prev: Vec<MlPrevWord> = ctx
            .prev_words
            .iter()
            .map(|p| MlPrevWord {
                text: p.text.clone(),
                mode: Self::convert_mode(p.mode),
            })
            .collect();
        let ml_ctx = MlContext {
            keys: &ml_keys,
            mode: Self::convert_mode(ctx.mode),
            manual_switch: ctx.manual_switch,
            prev_words: &ml_prev,
            app_profile: Self::convert_app(ctx.app_profile),
        };
        let sug = ml.on_word_end(&ml_ctx)?;
        Some(CoreSuggestion {
            text: sug.text,
            mode: Self::convert_mode_back(sug.mode),
            reason: Self::convert_reason(sug.reason),
            score: sug.score,
        })
    }

    fn feedback(&mut self, signal: CoreFeedback) {
        let Some(ml) = self.inner.as_mut() else {
            return;
        };
        let keys_str = |ks: &[KeyStroke]| -> String {
            ks.iter().map(|k| k.as_english_char()).collect()
        };
        let ml_sig = match signal {
            CoreFeedback::Accepted { keys, mode, .. } => MlFeedback::Accepted {
                keys: keys_str(&keys),
                mode: Self::convert_mode(mode),
            },
            CoreFeedback::RevertedByLangKey {
                keys,
                expected_mode,
                ..
            } => MlFeedback::ManualSwitch {
                keys: keys_str(&keys),
                target_mode: Self::convert_mode(expected_mode),
            },
            CoreFeedback::DeletedAfterAutoChange {
                keys,
                original_mode,
                ..
            } => MlFeedback::Reverted {
                keys: keys_str(&keys),
                intended_mode: Self::convert_mode(original_mode),
            },
        };
        ml.feedback(ml_sig);
    }
}

static ENGINE: Mutex<Option<OrotEngine<WebAdvisor>>> = Mutex::new(None);
static RESULT_BUF: Mutex<Vec<u8>> = Mutex::new(Vec::new());

fn encode_result(out: EngineOutput) -> u32 {
    let mode_ch = match out.mode {
        Mode::Korean => 'K',
        Mode::English => 'E',
    };
    let consume_ch = if out.consume_key { '1' } else { '0' };
    let commit = out.commit.unwrap_or_default().replace('\t', " ");
    let preedit = out.preedit.replace('\t', " ");
    let line = format!("{mode_ch}\t{consume_ch}\t{commit}\t{preedit}");
    let bytes = line.into_bytes();
    let len = bytes.len() as u32;
    if let Ok(mut buf) = RESULT_BUF.lock() {
        *buf = bytes;
    }
    len
}

#[no_mangle]
pub extern "C" fn wasm_alloc(len: usize) -> *mut u8 {
    let mut v = Vec::<u8>::with_capacity(len);
    let ptr = v.as_mut_ptr();
    std::mem::forget(v);
    ptr
}

#[no_mangle]
pub unsafe extern "C" fn wasm_free(ptr: *mut u8, len: usize) {
    if !ptr.is_null() {
        drop(Vec::from_raw_parts(ptr, 0, len));
    }
}

#[no_mangle]
pub unsafe extern "C" fn wasm_init(model_ptr: *const u8, model_len: usize) -> i32 {
    let advisor = if !model_ptr.is_null() && model_len > 0 {
        let slice = std::slice::from_raw_parts(model_ptr, model_len);
        match WebModel::load_from_slice(slice) {
            Ok(a) => Some(a),
            Err(_) => return -1,
        }
    } else {
        None
    };
    let has_model = advisor.is_some();
    if let Ok(mut guard) = ENGINE.lock() {
        *guard = Some(OrotEngine::with_advisor(WebAdvisor { inner: advisor }));
    }
    if has_model { 1 } else { 0 }
}

#[no_mangle]
pub extern "C" fn wasm_handle_key(kind: u8, codepoint: u32, shift: u8) -> u32 {
    let Ok(mut guard) = ENGINE.lock() else {
        return 0;
    };
    let Some(eng) = guard.as_mut() else {
        return 0;
    };
    let shift_b = shift != 0;
    let event = match kind {
        0 => match char::from_u32(codepoint) {
            Some(c) if c.is_ascii_alphabetic() => KeyEvent::Letter(KeyStroke::new(c, shift_b)),
            _ => return 0,
        },
        1 => KeyEvent::Space,
        2 => KeyEvent::Enter,
        3 => KeyEvent::Tab,
        4 => KeyEvent::Backspace,
        5 => KeyEvent::Escape,
        6 => KeyEvent::LangSwitch,
        7 => match char::from_u32(codepoint) {
            Some(c) => KeyEvent::Punct(c),
            None => return 0,
        },
        8 => KeyEvent::NavOrBoundary,
        9 => match char::from_u32(codepoint) {
            Some(c) => KeyEvent::ForcedPunct(c),
            None => return 0,
        },
        _ => return 0,
    };
    encode_result(eng.handle_key(event))
}

#[no_mangle]
pub extern "C" fn wasm_force_commit() -> u32 {
    let Ok(mut guard) = ENGINE.lock() else {
        return 0;
    };
    let Some(eng) = guard.as_mut() else {
        return 0;
    };
    encode_result(eng.force_commit())
}

#[no_mangle]
pub extern "C" fn wasm_set_mode(mode: u8) -> u32 {
    let Ok(mut guard) = ENGINE.lock() else {
        return 0;
    };
    let Some(eng) = guard.as_mut() else {
        return 0;
    };
    let m = if mode == 1 { Mode::English } else { Mode::Korean };
    encode_result(eng.set_mode(m))
}

#[no_mangle]
pub extern "C" fn wasm_result_ptr() -> *const u8 {
    if let Ok(buf) = RESULT_BUF.lock() {
        buf.as_ptr()
    } else {
        std::ptr::null()
    }
}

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
use std::ffi::{c_char, CStr, CString};
use std::fs::File;
use std::io::{self, BufRead, BufReader};
use std::ptr;

enum LoadedModel {
    V5(OrotAdvisor),
    V6(V6Decoder),
}

impl LoadedModel {
    fn is_orot_v2(path: &str) -> bool {
        use std::io::Read;
        let Ok(mut file) = File::open(path) else {
            return false;
        };
        let mut magic = [0u8; 8];
        if file.read_exact(&mut magic).is_ok() && &magic == b"OROT3BIN" {
            return true;
        }
        let Ok(file) = File::open(path) else {
            return false;
        };
        for line in BufReader::new(file).lines().take(12).flatten() {
            if line.trim() == "format\torot/2" {
                return true;
            }
        }
        false
    }

    fn load_from_path(path: &str) -> io::Result<Self> {
        if Self::is_orot_v2(path) {
            Ok(Self::V6(V6Decoder::load_from_path(path)?))
        } else {
            Ok(Self::V5(OrotAdvisor::load_from_path(path)?))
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

    fn model_label(&self) -> String {
        match self {
            Self::V5(m) => m.model_label(),
            Self::V6(m) => m.model_label(),
        }
    }

    fn model_version(&self) -> &str {
        match self {
            Self::V5(m) => m.model_version(),
            Self::V6(m) => m.model_version(),
        }
    }
}

/// `orot-core::Advisor`와 `orot-ml`(v5/v6 자동 감지)을 연결하는 어댑터.
pub struct MlAdvisorBridge {
    inner: Option<LoadedModel>,
    pub auto_switch: bool,
    pub typo_fix: bool,
    pub electron_one_syllable_safe: bool,
}

impl MlAdvisorBridge {
    fn new(inner: Option<LoadedModel>) -> Self {
        Self {
            inner,
            auto_switch: true,
            typo_fix: true,
            electron_one_syllable_safe: false,
        }
    }

    fn has_model(&self) -> bool {
        self.inner.is_some()
    }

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

    fn filter_and_convert(&self, sug: MlSuggestion) -> Option<CoreSuggestion> {
        let reason = Self::convert_reason(sug.reason);
        match reason {
            CoreReason::TypoCorrection if !self.typo_fix => return None,
            CoreReason::AutoLangSwitch | CoreReason::MixedLang | CoreReason::Choseong
                if !self.auto_switch =>
            {
                return None
            }
            _ => {}
        }
        Some(CoreSuggestion {
            text: sug.text,
            mode: Self::convert_mode_back(sug.mode),
            reason,
            score: sug.score,
        })
    }

    fn keys_to_string(keys: &[KeyStroke]) -> String {
        keys.iter().map(|k| k.as_english_char()).collect()
    }
}

impl CoreAdvisor for MlAdvisorBridge {
    fn wants_english_preedit(&self) -> bool {
        self.has_model() && (self.auto_switch || self.typo_fix)
    }

    fn needs_word_preedit(&self) -> bool {
        self.has_model() && (self.auto_switch || self.typo_fix) && !self.electron_one_syllable_safe
    }

    fn on_key(&mut self, ctx: &CoreAdvisorContext) -> Option<CoreSuggestion> {
        if !self.auto_switch && !self.typo_fix {
            return None;
        }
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
        self.filter_and_convert(sug)
    }

    fn on_word_end(&mut self, ctx: &CoreAdvisorContext) -> Option<CoreSuggestion> {
        if !self.auto_switch && !self.typo_fix {
            return None;
        }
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
        self.filter_and_convert(sug)
    }

    fn feedback(&mut self, signal: CoreFeedback) {
        let Some(ml) = self.inner.as_mut() else {
            return;
        };
        let ml_sig = match signal {
            CoreFeedback::Accepted { keys, mode, .. } => MlFeedback::Accepted {
                keys: Self::keys_to_string(&keys),
                mode: Self::convert_mode(mode),
            },
            CoreFeedback::RevertedByLangKey {
                keys,
                expected_mode,
                ..
            } => MlFeedback::ManualSwitch {
                keys: Self::keys_to_string(&keys),
                target_mode: Self::convert_mode(expected_mode),
            },
            CoreFeedback::DeletedAfterAutoChange {
                keys,
                original_mode,
                ..
            } => MlFeedback::Reverted {
                keys: Self::keys_to_string(&keys),
                intended_mode: Self::convert_mode(original_mode),
            },
        };
        ml.feedback(ml_sig);
    }
}

pub struct OrotEngineHandle {
    inner: OrotEngine<MlAdvisorBridge>,
}

#[repr(C)]
pub struct OrotResult {
    pub commit: *mut c_char,
    pub preedit: *mut c_char,
    pub mode: u8,
    pub consume_key: bool,
    pub sync_mode_icon: bool,
}

impl From<EngineOutput> for OrotResult {
    fn from(out: EngineOutput) -> Self {
        let commit = match out.commit {
            Some(s) => CString::new(s)
                .map(|c| c.into_raw())
                .unwrap_or(ptr::null_mut()),
            None => ptr::null_mut(),
        };
        let preedit = CString::new(out.preedit)
            .map(|c| c.into_raw())
            .unwrap_or(ptr::null_mut());
        Self {
            commit,
            preedit,
            mode: out.mode as u8,
            consume_key: out.consume_key,
            sync_mode_icon: out.sync_mode_icon,
        }
    }
}

fn empty_result(mode: Mode) -> OrotResult {
    EngineOutput {
        commit: None,
        preedit: String::new(),
        mode,
        consume_key: false,
        sync_mode_icon: false,
    }
    .into()
}

fn parse_mode(v: u8) -> Mode {
    match v {
        1 => Mode::English,
        _ => Mode::Korean,
    }
}

fn parse_profile(v: u8) -> AppProfile {
    match v {
        1 => AppProfile::Electron,
        2 => AppProfile::Terminal,
        _ => AppProfile::Normal,
    }
}

#[no_mangle]
pub extern "C" fn orot_engine_new() -> *mut OrotEngineHandle {
    let boxed = Box::new(OrotEngineHandle {
        inner: OrotEngine::with_advisor(MlAdvisorBridge::new(None)),
    });
    Box::into_raw(boxed)
}

#[no_mangle]
pub unsafe extern "C" fn orot_engine_new_with_model(
    model_path: *const c_char,
) -> *mut OrotEngineHandle {
    let advisor = if !model_path.is_null() {
        CStr::from_ptr(model_path)
            .to_str()
            .ok()
            .and_then(|p| LoadedModel::load_from_path(p).ok())
    } else {
        None
    };
    let boxed = Box::new(OrotEngineHandle {
        inner: OrotEngine::with_advisor(MlAdvisorBridge::new(advisor)),
    });
    Box::into_raw(boxed)
}

#[no_mangle]
pub unsafe extern "C" fn orot_engine_has_model(handle: *const OrotEngineHandle) -> bool {
    handle
        .as_ref()
        .map_or(false, |h| h.inner.advisor().has_model())
}

#[no_mangle]
pub unsafe extern "C" fn orot_engine_set_ml_options(
    handle: *mut OrotEngineHandle,
    auto_switch: bool,
    typo_fix: bool,
    electron_one_syllable_safe: bool,
) {
    if let Some(h) = handle.as_mut() {
        let adv = h.inner.advisor_mut();
        adv.auto_switch = auto_switch;
        adv.typo_fix = typo_fix;
        adv.electron_one_syllable_safe = electron_one_syllable_safe;
    }
}

#[no_mangle]
pub unsafe extern "C" fn orot_engine_free(handle: *mut OrotEngineHandle) {
    if !handle.is_null() {
        drop(Box::from_raw(handle));
    }
}

#[no_mangle]
pub unsafe extern "C" fn orot_engine_set_app_profile(
    handle: *mut OrotEngineHandle,
    profile: u8,
) {
    if let Some(h) = handle.as_mut() {
        h.inner.set_app_profile(parse_profile(profile));
    }
}

#[no_mangle]
pub unsafe extern "C" fn orot_engine_set_esc_to_english(
    handle: *mut OrotEngineHandle,
    enabled: bool,
) {
    if let Some(h) = handle.as_mut() {
        h.inner.set_esc_to_english(enabled);
    }
}

#[no_mangle]
pub unsafe extern "C" fn orot_engine_get_mode(handle: *const OrotEngineHandle) -> u8 {
    if let Some(h) = handle.as_ref() {
        h.inner.mode() as u8
    } else {
        Mode::Korean as u8
    }
}

#[no_mangle]
pub unsafe extern "C" fn orot_engine_set_mode(
    handle: *mut OrotEngineHandle,
    mode: u8,
) -> OrotResult {
    let Some(h) = handle.as_mut() else {
        return empty_result(Mode::Korean);
    };
    h.inner.set_mode(parse_mode(mode)).into()
}

#[no_mangle]
pub unsafe extern "C" fn orot_engine_force_commit(handle: *mut OrotEngineHandle) -> OrotResult {
    let Some(h) = handle.as_mut() else {
        return empty_result(Mode::Korean);
    };
    h.inner.force_commit().into()
}

/// kind:
/// 0 = Letter (codepoint = ASCII a-z)
/// 1 = Space
/// 2 = Enter
/// 3 = Tab
/// 4 = Backspace
/// 5 = Escape
/// 6 = LangSwitch
/// 7 = Punct (codepoint = Unicode scalar)
/// 8 = NavOrBoundary
/// 9 = ForcedPunct (codepoint = Unicode scalar)
#[no_mangle]
pub unsafe extern "C" fn orot_engine_handle_key(
    handle: *mut OrotEngineHandle,
    kind: u8,
    codepoint: u32,
    shift: bool,
) -> OrotResult {
    let Some(h) = handle.as_mut() else {
        return empty_result(Mode::Korean);
    };

    let event = match kind {
        0 => match char::from_u32(codepoint) {
            Some(c) if c.is_ascii_alphabetic() => KeyEvent::Letter(KeyStroke::new(c, shift)),
            _ => return empty_result(h.inner.mode()),
        },
        1 => KeyEvent::Space,
        2 => KeyEvent::Enter,
        3 => KeyEvent::Tab,
        4 => KeyEvent::Backspace,
        5 => KeyEvent::Escape,
        6 => KeyEvent::LangSwitch,
        7 => match char::from_u32(codepoint) {
            Some(c) => KeyEvent::Punct(c),
            None => return empty_result(h.inner.mode()),
        },
        8 => KeyEvent::NavOrBoundary,
        9 => match char::from_u32(codepoint) {
            Some(c) => KeyEvent::ForcedPunct(c),
            None => return empty_result(h.inner.mode()),
        },
        _ => return empty_result(h.inner.mode()),
    };

    h.inner.handle_key(event).into()
}

#[no_mangle]
pub unsafe extern "C" fn orot_engine_revert_lang_switch(
    handle: *mut OrotEngineHandle,
) -> OrotResult {
    let Some(h) = handle.as_mut() else {
        return empty_result(Mode::Korean);
    };
    h.inner.revert_lang_switch().into()
}

#[no_mangle]
pub unsafe extern "C" fn orot_result_free(result: OrotResult) {
    if !result.commit.is_null() {
        drop(CString::from_raw(result.commit));
    }
    if !result.preedit.is_null() {
        drop(CString::from_raw(result.preedit));
    }
}

#[no_mangle]
pub unsafe extern "C" fn orot_engine_dump_diag(handle: *const OrotEngineHandle) -> *mut c_char {
    let Some(h) = handle.as_ref() else {
        return ptr::null_mut();
    };
    CString::new(h.inner.dump_diag())
        .map(|c| c.into_raw())
        .unwrap_or(ptr::null_mut())
}

#[no_mangle]
pub unsafe extern "C" fn orot_string_free(s: *mut c_char) {
    if !s.is_null() {
        drop(CString::from_raw(s));
    }
}

#[no_mangle]
pub unsafe extern "C" fn orot_engine_load_personal(
    handle: *mut OrotEngineHandle,
    path: *const c_char,
) -> i32 {
    let (Some(h), false) = (handle.as_mut(), path.is_null()) else {
        return -1;
    };
    let Ok(p) = CStr::from_ptr(path).to_str() else {
        return -1;
    };
    let res = match h.inner.advisor_mut().inner.as_mut() {
        Some(LoadedModel::V5(ml)) => ml.load_personal(p),
        Some(LoadedModel::V6(ml)) => ml.load_personal(p),
        None => return 0,
    };
    match res {
        Ok(n) => n as i32,
        Err(_) => 0,
    }
}

#[no_mangle]
pub unsafe extern "C" fn orot_engine_save_personal(
    handle: *const OrotEngineHandle,
    path: *const c_char,
) -> i32 {
    let (Some(h), false) = (handle.as_ref(), path.is_null()) else {
        return -1;
    };
    let Ok(p) = CStr::from_ptr(path).to_str() else {
        return -1;
    };
    let res = match h.inner.advisor().inner.as_ref() {
        Some(LoadedModel::V5(ml)) => ml.save_personal(p),
        Some(LoadedModel::V6(ml)) => ml.save_personal(p),
        None => return 0,
    };
    match res {
        Ok(()) => 0,
        Err(_) => -1,
    }
}

#[no_mangle]
pub unsafe extern "C" fn orot_engine_personal_count(handle: *const OrotEngineHandle) -> usize {
    match handle.as_ref().and_then(|h| h.inner.advisor().inner.as_ref()) {
        Some(LoadedModel::V5(ml)) => ml.personal_entry_count(),
        Some(LoadedModel::V6(ml)) => ml.personal_entry_count(),
        _ => 0,
    }
}

#[no_mangle]
pub unsafe extern "C" fn orot_engine_dump_personal(
    handle: *const OrotEngineHandle,
) -> *mut c_char {
    let dump = match handle.as_ref().and_then(|h| h.inner.advisor().inner.as_ref()) {
        Some(LoadedModel::V5(ml)) => ml.dump_personal_tsv(),
        Some(LoadedModel::V6(ml)) => ml.dump_personal_tsv(),
        None => return ptr::null_mut(),
    };
    CString::new(dump)
        .map(|c| c.into_raw())
        .unwrap_or(ptr::null_mut())
}

#[no_mangle]
pub unsafe extern "C" fn orot_engine_remove_personal(
    handle: *mut OrotEngineHandle,
    key: *const c_char,
) -> bool {
    let (Some(h), false) = (handle.as_mut(), key.is_null()) else {
        return false;
    };
    let Ok(k) = CStr::from_ptr(key).to_str() else {
        return false;
    };
    match h.inner.advisor_mut().inner.as_mut() {
        Some(LoadedModel::V5(ml)) => ml.remove_personal_word(k),
        Some(LoadedModel::V6(ml)) => ml.remove_personal_word(k),
        _ => false,
    }
}

#[no_mangle]
pub unsafe extern "C" fn orot_engine_clear_personal(handle: *mut OrotEngineHandle) {
    match handle
        .as_mut()
        .and_then(|h| h.inner.advisor_mut().inner.as_mut())
    {
        Some(LoadedModel::V5(ml)) => ml.clear_personal(),
        Some(LoadedModel::V6(ml)) => ml.clear_personal(),
        None => {}
    }
}

#[no_mangle]
pub unsafe extern "C" fn orot_engine_reload_model(
    handle: *mut OrotEngineHandle,
    path: *const c_char,
) -> i32 {
    let (Some(h), false) = (handle.as_mut(), path.is_null()) else {
        return -1;
    };
    let Ok(p) = CStr::from_ptr(path).to_str() else {
        return -1;
    };
    let advisor = h.inner.advisor_mut();
    if LoadedModel::is_orot_v2(p) {
        return match V6Decoder::load_from_path(p) {
            Ok(m) => {
                advisor.inner = Some(LoadedModel::V6(m));
                0
            }
            Err(_) => -1,
        };
    }
    match advisor.inner.as_mut() {
        Some(LoadedModel::V5(ml)) => match ml.reload_from_path(p) {
            Ok(()) => 0,
            Err(_) => -1,
        },
        _ => match OrotAdvisor::load_from_path(p) {
            Ok(ml) => {
                advisor.inner = Some(LoadedModel::V5(ml));
                0
            }
            Err(_) => -1,
        },
    }
}

#[no_mangle]
pub unsafe extern "C" fn orot_engine_model_label(
    handle: *const OrotEngineHandle,
) -> *mut c_char {
    let Some(ml) = handle
        .as_ref()
        .and_then(|h| h.inner.advisor().inner.as_ref())
    else {
        return ptr::null_mut();
    };
    CString::new(ml.model_label())
        .map(|c| c.into_raw())
        .unwrap_or(ptr::null_mut())
}

#[no_mangle]
pub unsafe extern "C" fn orot_engine_sync_context(
    handle: *mut OrotEngineHandle,
    utf8_before: *const c_char,
) {
    let (Some(h), false) = (handle.as_mut(), utf8_before.is_null()) else {
        return;
    };
    if let Ok(text) = CStr::from_ptr(utf8_before).to_str() {
        h.inner.sync_context_before_cursor(text);
    }
}

#[no_mangle]
pub unsafe extern "C" fn orot_engine_model_version(
    handle: *const OrotEngineHandle,
) -> *mut c_char {
    let Some(ml) = handle
        .as_ref()
        .and_then(|h| h.inner.advisor().inner.as_ref())
    else {
        return ptr::null_mut();
    };
    CString::new(ml.model_version())
        .map(|c| c.into_raw())
        .unwrap_or(ptr::null_mut())
}

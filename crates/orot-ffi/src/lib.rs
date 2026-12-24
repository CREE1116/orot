use orot_advisor::{Model, ModelAdvisor};
use orot_core::{AppProfile, EngineOutput, KeyEvent, KeyStroke, Layout, Layouts, Mode, OrotEngine};
use std::ffi::{c_char, CStr, CString};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::ptr;

pub struct OrotEngineHandle {
    inner: OrotEngine<ModelAdvisor>,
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
        inner: OrotEngine::with_advisor(ModelAdvisor::new(None)),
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
            .and_then(|p| Model::load_from_path(p).ok())
    } else {
        None
    };
    let boxed = Box::new(OrotEngineHandle {
        inner: OrotEngine::with_advisor(ModelAdvisor::new(advisor)),
    });
    Box::into_raw(boxed)
}

#[no_mangle]
pub unsafe extern "C" fn orot_engine_has_model(handle: *const OrotEngineHandle) -> bool {
    handle
        .as_ref()
        .map_or(false, |h| h.inner.advisor().model.is_some())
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

/// 자주 쓰는 말 배우기 (기본 켬). 꺼도 배운 말은 남는다.
#[no_mangle]
pub unsafe extern "C" fn orot_engine_set_learning(handle: *mut OrotEngineHandle, enabled: bool) {
    if let Some(m) = handle.as_mut().and_then(|h| h.inner.advisor_mut().model.as_mut()) {
        m.set_learning(enabled);
    }
}

/// 한/영 키로 오갈 한글 자판들: 1 두벌식, 2 세벌식 최종, 4 자동 전환은 세벌식으로. 조합 중이 아닐 때 부른다.
#[no_mangle]
pub unsafe extern "C" fn orot_engine_set_layouts(handle: *mut OrotEngineHandle, bits: u8) {
    if let Some(h) = handle.as_mut() {
        h.inner.set_layouts(Layouts::from_bits(bits));
    }
}

/// 지금 한글 자판: 0 두벌식, 1 세벌식 최종. 영문이면 자동 전환이 쓸 자판이다.
#[no_mangle]
pub unsafe extern "C" fn orot_engine_get_layout(handle: *const OrotEngineHandle) -> u8 {
    handle.as_ref().map_or(0, |h| h.inner.layout() as u8)
}

/// 입력 메뉴에서 고른다: 0 두벌식, 1 세벌식 최종, 2 영문
#[no_mangle]
pub unsafe extern "C" fn orot_engine_select_source(handle: *mut OrotEngineHandle, source: u8) -> OrotResult {
    let Some(h) = handle.as_mut() else {
        return empty_result(Mode::Korean);
    };
    h.inner.select((source < 2).then(|| Layout::from_u8(source))).into()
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

/// 앱이 조합을 스스로 끝냈을 때 엔진 상태만 비운다 (확정할 글자를 돌려주지 않는다).
#[no_mangle]
pub unsafe extern "C" fn orot_engine_abandon(handle: *mut OrotEngineHandle) {
    if let Some(h) = handle.as_mut() {
        h.inner.abandon();
    }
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

    // 패닉이 C 경계를 넘으면 입력기 프로세스가 죽는다. 이 키만 앱으로 흘려보내고 계속한다.
    match catch_unwind(AssertUnwindSafe(|| h.inner.handle_key(event))) {
        Ok(out) => out.into(),
        Err(_) => empty_result(h.inner.mode()),
    }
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
    let res = match h.inner.advisor_mut().model.as_mut() {
        Some(m) => m.load_personal(p),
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
    let res = match h.inner.advisor().model.as_ref() {
        Some(m) => m.save_personal(p),
        None => return 0,
    };
    match res {
        Ok(()) => 0,
        Err(_) => -1,
    }
}

#[no_mangle]
pub unsafe extern "C" fn orot_engine_personal_count(handle: *const OrotEngineHandle) -> usize {
    handle
        .as_ref()
        .and_then(|h| h.inner.advisor().model.as_ref())
        .map_or(0, Model::personal_count)
}

#[no_mangle]
pub unsafe extern "C" fn orot_engine_dump_personal(
    handle: *const OrotEngineHandle,
) -> *mut c_char {
    let Some(m) = handle.as_ref().and_then(|h| h.inner.advisor().model.as_ref()) else {
        return ptr::null_mut();
    };
    CString::new(m.dump_personal())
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
    h.inner
        .advisor_mut()
        .model
        .as_mut()
        .is_some_and(|m| m.remove_personal(k))
}

unsafe fn text<'a>(s: *const c_char) -> Option<&'a str> {
    (!s.is_null()).then(|| CStr::from_ptr(s).to_str().ok())?
}

/// 내보낸 파일을 지금 배운 말에 합친다. 읽지 못하면 -1.
#[no_mangle]
pub unsafe extern "C" fn orot_engine_merge_personal(handle: *mut OrotEngineHandle, path: *const c_char) -> i32 {
    let model = handle.as_mut().and_then(|h| h.inner.advisor_mut().model.as_mut());
    model.zip(text(path)).and_then(|(m, p)| m.merge_personal(p).ok()).map_or(-1, |n| n as i32)
}

/// 한 낱말이 아니면 false
#[no_mangle]
pub unsafe extern "C" fn orot_engine_add_word(handle: *mut OrotEngineHandle, word: *const c_char) -> bool {
    let model = handle.as_mut().and_then(|h| h.inner.advisor_mut().model.as_mut());
    model.zip(text(word)).is_some_and(|(m, w)| m.add_word(w))
}

/// 상용구. `expansion`이 비면 지운다. 줄임말이 한 낱말이 아니면 false
#[no_mangle]
pub unsafe extern "C" fn orot_engine_set_snippet(
    handle: *mut OrotEngineHandle,
    key: *const c_char,
    expansion: *const c_char,
) -> bool {
    let model = handle.as_mut().and_then(|h| h.inner.advisor_mut().model.as_mut());
    model.zip(text(key)).zip(text(expansion)).is_some_and(|((m, k), t)| m.set_snippet(k, t))
}

/// 후보마다 `글자 US 설명 RS`. 없으면 NULL. `orot_string_free`로 돌려준다.
#[no_mangle]
pub unsafe extern "C" fn orot_engine_candidates(handle: *const OrotEngineHandle, source: *const c_char) -> *mut c_char {
    let found = handle.as_ref().zip(text(source)).map(|(h, t)| h.inner.advisor().candidates(t)).unwrap_or_default();
    if found.is_empty() {
        return ptr::null_mut();
    }
    let rows: String = found.iter().map(|c| format!("{}\u{1f}{}\u{1e}", c.text, c.note)).collect();
    CString::new(rows).map_or(ptr::null_mut(), CString::into_raw)
}

/// 조합 중이던 글자를 고른 후보로 바꿨다. 글자는 부른 쪽이 넣는다.
#[no_mangle]
pub unsafe extern "C" fn orot_engine_replace_composition(handle: *mut OrotEngineHandle, picked: *const c_char) {
    if let Some((h, t)) = handle.as_mut().zip(text(picked)) {
        h.inner.replace_composition(t);
    }
}

#[no_mangle]
pub unsafe extern "C" fn orot_engine_clear_personal(handle: *mut OrotEngineHandle) {
    if let Some(m) = handle.as_mut().and_then(|h| h.inner.advisor_mut().model.as_mut()) {
        m.clear_personal();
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
    match h.inner.advisor_mut().reload(p) {
        Ok(()) => 0,
        Err(_) => -1,
    }
}

#[no_mangle]
pub unsafe extern "C" fn orot_engine_model_label(
    handle: *const OrotEngineHandle,
) -> *mut c_char {
    let Some(ml) = handle
        .as_ref()
        .and_then(|h| h.inner.advisor().model.as_ref())
    else {
        return ptr::null_mut();
    };
    CString::new(ml.label())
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
        .and_then(|h| h.inner.advisor().model.as_ref())
    else {
        return ptr::null_mut();
    };
    CString::new(ml.version())
        .map(|c| c.into_raw())
        .unwrap_or(ptr::null_mut())
}

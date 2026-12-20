use orot_core::{AppProfile, EngineOutput, KeyEvent, KeyStroke, Mode, NoopAdvisor, OrotEngine};
use std::ffi::{c_char, CString};
use std::ptr;

pub struct OrotEngineHandle {
    inner: OrotEngine<NoopAdvisor>,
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
        inner: OrotEngine::new(),
    });
    Box::into_raw(boxed)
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

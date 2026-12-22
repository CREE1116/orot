use orot_advisor::{Model, ModelAdvisor};
use orot_core::{EngineOutput, KeyEvent, KeyStroke, Mode, OrotEngine};
use std::sync::Mutex;

static ENGINE: Mutex<Option<OrotEngine<ModelAdvisor>>> = Mutex::new(None);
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
        match Model::load_from_bytes(slice) {
            Ok(a) => Some(a),
            Err(_) => return -1,
        }
    } else {
        None
    };
    let has_model = advisor.is_some();
    if let Ok(mut guard) = ENGINE.lock() {
        *guard = Some(OrotEngine::with_advisor(ModelAdvisor::new(advisor)));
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

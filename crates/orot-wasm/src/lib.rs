use orot_advisor::{Model, ModelAdvisor};
use orot_core::{EngineOutput, KeyEvent, KeyStroke, Mode, OrotEngine};
use std::io;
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

/// `ml/scripts/pack_web.py`가 묶은 모델을 orot/2 텍스트로 되돌리며 한 줄씩 내준다.
struct Unpack<'a> {
    keys: &'a [u8],
    vals: &'a [u8],
    rows: usize,
    key: Vec<u8>,
    line: Vec<u8>,
    at: usize,
}

fn take_line<'a>(data: &mut &'a [u8]) -> io::Result<&'a [u8]> {
    let end = data.iter().position(|&b| b == b'\n').ok_or(io::ErrorKind::UnexpectedEof)?;
    let line = &data[..end];
    *data = &data[end + 1..];
    Ok(line)
}

impl<'a> Unpack<'a> {
    fn new(data: &'a [u8]) -> Option<Self> {
        let vals = data.strip_prefix(b"OROTWEB1\n")?;
        Some(Self { keys: &[], vals, rows: 0, key: Vec::new(), line: Vec::new(), at: 0 })
    }

    fn next_line(&mut self) -> io::Result<()> {
        self.line.clear();
        self.at = 0;
        if self.rows > 0 {
            self.rows -= 1;
            let (&n, rest) = take_line(&mut self.keys)?.split_first().ok_or(io::ErrorKind::InvalidData)?;
            self.key.truncate(n.saturating_sub(33) as usize);
            self.key.extend_from_slice(rest);
            self.line.extend_from_slice(&self.key);
            let val = take_line(&mut self.vals)?;
            if !val.is_empty() {
                self.line.push(b'\t');
                self.line.extend_from_slice(val);
            }
        } else if !self.vals.is_empty() {
            // 값은 키가 다 끝난 뒤에 이어진다
            let head = take_line(&mut self.vals)?;
            let (name, rows) = std::str::from_utf8(head)
                .ok()
                .and_then(|h| h.split_once('\t'))
                .and_then(|(name, n)| Some((name, n.parse().ok()?)))
                .ok_or(io::ErrorKind::InvalidData)?;
            self.line.extend_from_slice(name.as_bytes());
            self.rows = rows;
            self.key.clear();
            self.keys = self.vals;
            for _ in 0..rows {
                take_line(&mut self.vals)?;
            }
        } else {
            return Ok(());
        }
        self.line.push(b'\n');
        Ok(())
    }
}

impl io::Read for Unpack<'_> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if self.at == self.line.len() {
            self.next_line()?;
        }
        let n = out.len().min(self.line.len() - self.at);
        out[..n].copy_from_slice(&self.line[self.at..self.at + n]);
        self.at += n;
        Ok(n)
    }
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
        let model = match Unpack::new(slice) {
            Some(text) => Model::load_from_reader(io::BufReader::new(text)),
            None => Model::load_from_bytes(slice),
        };
        match model {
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

#[cfg(test)]
mod tests {
    use super::Unpack;
    use std::io::Read;

    #[test]
    fn unpacks_shared_prefixes_and_missing_values() {
        let read = |packed: &'static str| {
            let mut text = String::new();
            Unpack::new(packed.as_bytes()).unwrap().read_to_string(&mut text).map(|_| text)
        };
        let text = read("OROTWEB1\n[KO_WORD]\t3\n!가\n$나\n!다\n1\n-2.5\n3\n[S]\t1\n!은\n\n");
        assert_eq!(text.unwrap(), "[KO_WORD]\n가\t1\n가나\t-2.5\n다\t3\n[S]\n은\n");
        assert!(read("OROTWEB1\n[S]\t9\n!a\n").is_err());
        assert!(Unpack::new(b"OROT3BIN").is_none());
    }
}

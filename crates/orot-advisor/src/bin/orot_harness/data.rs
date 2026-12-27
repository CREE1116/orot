//! Pure-std data loaders (bench_v2 JSON, splits JSONL, bench_v1 TSV, CRC32 split_of, Dubeolsik encoding).
use orot_ml::hangul::text_to_keys;
use std::fs;
use std::path::Path;

#[derive(Debug, Clone)]
pub struct Row {
    #[allow(dead_code)]
    pub split: String,
    pub track: String,
    pub mode: String, // "KO" | "EN"
    pub keys: String,
    pub gold: String, // may contain '\t'-separated valid variants
    pub cat: String,
}

#[derive(Debug, Clone)]
pub struct SplitItem {
    pub cor_sentence: String,
    #[allow(dead_code)]
    pub err_sentence: String,
    pub token_errors: Vec<(String, String)>, // (err, cor)
}

#[inline]
pub fn is_ok(gold: &str, pred: &str) -> bool {
    let p = pred.trim_end_matches(['\r', '\n', ' ']);
    gold.split('\t').any(|g| p == g.trim_end_matches(['\r', '\n', ' ']))
}

#[inline]
pub fn is_syll_word(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| ('가'..='힣').contains(&c))
}

#[inline]
pub fn is_hangul(c: char) -> bool {
    matches!(c, '가'..='힣' | 'ㄱ'..='ㅣ')
}

pub fn to_keys_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 2);
    let mut buf = String::new();
    for c in s.chars() {
        if is_hangul(c) {
            buf.push(c);
        } else {
            if !buf.is_empty() {
                out.push_str(&text_to_keys(&buf));
                buf.clear();
            }
            out.push(c);
        }
    }
    if !buf.is_empty() {
        out.push_str(&text_to_keys(&buf));
    }
    out
}

/// Exact IEEE CRC32 matching Python `zlib.crc32`.
fn crc32(bytes: &[u8]) -> u32 {
    let mut crc: u32 = 0xFFFF_FFFF;
    for &b in bytes {
        crc ^= b as u32;
        for _ in 0..8 {
            crc = if crc & 1 != 0 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 };
        }
    }
    !crc
}

/// Exact match to `bench_v2.py::split_of(s)`.
pub fn split_of(s: &str) -> &'static str {
    let mut key = Vec::with_capacity(8 + s.len());
    key.extend_from_slice(b"bench_v2");
    for c in s.chars() {
        if c.is_alphanumeric() {
            for lc in c.to_lowercase() {
                let mut tmp = [0u8; 4];
                key.extend_from_slice(lc.encode_utf8(&mut tmp).as_bytes());
            }
        }
    }
    let h = crc32(&key) % 100;
    if h < 5 {
        "dev"
    } else if h < 10 {
        "test"
    } else if h < 30 {
        ["v1", "v2", "w1", "w2"][(h / 5 - 2) as usize]
    } else {
        "train"
    }
}

// --- Minimal exact JSON parser (pure std) ---

#[derive(Debug, Clone)]
enum JsonVal {
    Str(String),
    Arr(Vec<JsonVal>),
    Obj(Vec<(String, JsonVal)>),
    Other,
}

impl JsonVal {
    fn as_str(&self) -> Option<&str> {
        match self {
            JsonVal::Str(s) => Some(s.as_str()),
            _ => None,
        }
    }
    fn get(&self, key: &str) -> Option<&JsonVal> {
        match self {
            JsonVal::Obj(kvs) => kvs.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }
}

struct JsonParser<'a> {
    b: &'a [u8],
    i: usize,
}

impl<'a> JsonParser<'a> {
    fn new(s: &'a str) -> Self {
        Self { b: s.as_bytes(), i: 0 }
    }
    fn skip_ws(&mut self) {
        while self.i < self.b.len() && matches!(self.b[self.i], b' ' | b'\t' | b'\r' | b'\n') {
            self.i += 1;
        }
    }
    fn parse_val(&mut self) -> Result<JsonVal, String> {
        self.skip_ws();
        let &c = self.b.get(self.i).ok_or("unexpected eof")?;
        match c {
            b'"' => Ok(JsonVal::Str(self.parse_str()?)),
            b'[' => self.parse_arr(),
            b'{' => self.parse_obj(),
            _ => {
                while self.i < self.b.len() && !matches!(self.b[self.i], b',' | b']' | b'}' | b' ' | b'\t' | b'\r' | b'\n') {
                    self.i += 1;
                }
                Ok(JsonVal::Other)
            }
        }
    }
    fn parse_hex4(&mut self) -> Result<u16, String> {
        if self.i + 4 > self.b.len() {
            return Err("short unicode escape".into());
        }
        let s = std::str::from_utf8(&self.b[self.i..self.i + 4]).map_err(|_| "bad hex")?;
        self.i += 4;
        u16::from_str_radix(s, 16).map_err(|_| "invalid hex".into())
    }
    fn parse_str(&mut self) -> Result<String, String> {
        if self.b.get(self.i) != Some(&b'"') {
            return Err("expected quote".into());
        }
        self.i += 1;
        let mut out = Vec::new();
        while self.i < self.b.len() {
            let c = self.b[self.i];
            self.i += 1;
            match c {
                b'"' => return String::from_utf8(out).map_err(|e| e.to_string()),
                b'\\' => {
                    let esc = *self.b.get(self.i).ok_or("eof after backslash")?;
                    self.i += 1;
                    match esc {
                        b'"' => out.push(b'"'),
                        b'\\' => out.push(b'\\'),
                        b'/' => out.push(b'/'),
                        b'b' => out.push(0x08),
                        b'f' => out.push(0x0C),
                        b'n' => out.push(b'\n'),
                        b'r' => out.push(b'\r'),
                        b't' => out.push(b'\t'),
                        b'u' => {
                            let u1 = self.parse_hex4()?;
                            let ch = if (0xD800..=0xDBFF).contains(&u1)
                                && self.b.get(self.i..self.i + 2) == Some(b"\\u")
                            {
                                self.i += 2;
                                let u2 = self.parse_hex4()?;
                                let code = 0x10000 + (((u1 as u32 - 0xD800) << 10) | (u2 as u32 - 0xDC00));
                                char::from_u32(code).unwrap_or('\u{FFFD}')
                            } else {
                                char::from_u32(u1 as u32).unwrap_or('\u{FFFD}')
                            };
                            let mut tmp = [0u8; 4];
                            out.extend_from_slice(ch.encode_utf8(&mut tmp).as_bytes());
                        }
                        _ => out.push(esc),
                    }
                }
                _ => out.push(c),
            }
        }
        Err("unterminated string".into())
    }
    fn parse_arr(&mut self) -> Result<JsonVal, String> {
        self.i += 1;
        let mut items = Vec::new();
        loop {
            self.skip_ws();
            if self.b.get(self.i) == Some(&b']') {
                self.i += 1;
                return Ok(JsonVal::Arr(items));
            }
            items.push(self.parse_val()?);
            self.skip_ws();
            match self.b.get(self.i) {
                Some(b',') => self.i += 1,
                Some(b']') => {
                    self.i += 1;
                    return Ok(JsonVal::Arr(items));
                }
                _ => return Err("expected ',' or ']'".into()),
            }
        }
    }
    fn parse_obj(&mut self) -> Result<JsonVal, String> {
        self.i += 1;
        let mut kvs = Vec::new();
        loop {
            self.skip_ws();
            if self.b.get(self.i) == Some(&b'}') {
                self.i += 1;
                return Ok(JsonVal::Obj(kvs));
            }
            let k = self.parse_str()?;
            self.skip_ws();
            if self.b.get(self.i) != Some(&b':') {
                return Err("expected ':'".into());
            }
            self.i += 1;
            let v = self.parse_val()?;
            kvs.push((k, v));
            self.skip_ws();
            match self.b.get(self.i) {
                Some(b',') => self.i += 1,
                Some(b'}') => {
                    self.i += 1;
                    return Ok(JsonVal::Obj(kvs));
                }
                _ => return Err("expected ',' or '}'".into()),
            }
        }
    }
}

pub fn load_bench_v2(bench_dir: &Path, splits: &[String]) -> Result<Vec<Row>, String> {
    let mut out = Vec::new();
    for sp in splits {
        let p = bench_dir.join(format!("{sp}.json"));
        let txt = fs::read_to_string(&p).map_err(|e| format!("read {}: {e}", p.display()))?;
        let mut parser = JsonParser::new(&txt);
        let root = parser.parse_val()?;
        let JsonVal::Arr(items) = root else { return Err("bench_v2 root is not array".into()) };
        for it in items {
            let JsonVal::Arr(cols) = it else { continue };
            if cols.len() < 5 {
                continue;
            }
            if let (Some(tr), Some(m), Some(k), Some(g), Some(c)) = (
                cols[0].as_str(),
                cols[1].as_str(),
                cols[2].as_str(),
                cols[3].as_str(),
                cols[4].as_str(),
            ) {
                out.push(Row {
                    split: sp.clone(),
                    track: tr.to_string(),
                    mode: m.to_string(),
                    keys: k.to_string(),
                    gold: g.to_string(),
                    cat: c.to_string(),
                });
            }
        }
    }
    Ok(out)
}

pub fn load_bench_v1(bench_dir: &Path) -> Result<Vec<Row>, String> {
    let tracks = [
        ("T1_switch", "track1_switch.tsv"),
        ("T2_mixed", "track2_mixed.tsv"),
        ("T3_typo", "track3_typo.tsv"),
        ("T4_computer", "track4_computer.tsv"),
        ("T5_guard", "track5_guard.tsv"),
    ];
    let mut out = Vec::new();
    for (tr, fname) in tracks {
        let p = bench_dir.join(fname);
        let txt = fs::read_to_string(&p).map_err(|e| format!("read {}: {e}", p.display()))?;
        for line in txt.lines() {
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let mut it = line.split('\t');
            if let (Some(m), Some(k), Some(g), Some(c)) = (it.next(), it.next(), it.next(), it.next()) {
                out.push(Row {
                    split: "bench_v1".into(),
                    track: tr.into(),
                    mode: m.into(),
                    keys: k.into(),
                    gold: g.into(),
                    cat: c.into(),
                });
            }
        }
    }
    Ok(out)
}

pub fn load_splits_jsonl(path: &Path) -> Result<Vec<SplitItem>, String> {
    let txt = fs::read_to_string(path).map_err(|e| format!("read {}: {e}", path.display()))?;
    let mut out = Vec::new();
    for line in txt.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let mut p = JsonParser::new(line);
        let Ok(obj) = p.parse_val() else { continue };
        let cor_sentence = obj.get("cor_sentence").and_then(JsonVal::as_str).unwrap_or("").to_string();
        let err_sentence = obj.get("err_sentence").and_then(JsonVal::as_str).unwrap_or("").to_string();
        let mut token_errors = Vec::new();
        if let Some(JsonVal::Arr(tes)) = obj.get("token_errors") {
            for te in tes {
                if let (Some(e), Some(c)) = (te.get("err").and_then(JsonVal::as_str), te.get("cor").and_then(JsonVal::as_str)) {
                    token_errors.push((e.to_string(), c.to_string()));
                }
            }
        }
        out.push(SplitItem { cor_sentence, err_sentence, token_errors });
    }
    Ok(out)
}

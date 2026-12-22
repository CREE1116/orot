//! 오롯(Orot) v6 — 모델 파일과 언어 모델 (키 5-gram, 음절, 어휘). 해석 탐색은 [`word`]에 있다.

mod user;
pub mod word;

use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::Path;
use std::sync::Arc;

use crate::channel::key_geom;
use crate::hangul::{choseong_to_keys, keys_to_hangul, shift_pair};
use crate::lang_pack::{logaddexp, FastMap, FastSet, SyllableLm, LN_2};
use crate::mmap_store::{
    pack_pos_f32, unpack_pos_f32, MappedBuf, StaticCtx34Table, StaticU32F32Table, StaticVocabTable,
    OROT3_HEADER_SIZE, OROT3_MAGIC, OROT3_SECTIONS, OROT3_VERSION, SEC_EN_CTX34, SEC_EN_GRAMS35,
    SEC_EN_VOCAB, SEC_KO_CTX34, SEC_KO_GRAMS35, SEC_KO_VOCAB, SEC_META, SEC_SYLL,
};
use crate::types::{
    Advisor, AdvisorContext, Feedback, KeyStroke, Mode, ScoreBreakdown, Suggestion,
    SuggestionReason,
};

pub const NUM_S2_FEATURES: usize = 7;
const KEY5_ORDER: usize = 5;

const DEFAULT_S2_WEIGHTS: [f32; NUM_S2_FEATURES] = [
    0.37,  // 0: lm_logp
    -0.20, // 1: broken_jamo
    -0.30, // 2: ed_shift
    -2.68, // 3: ed_trans_cross
    -2.94, // 4: ed_trans_same
    -2.36, // 5: ed_del_dtap
    2.39,  // 6: is_keep
];

/// 5-gram 문자 코드 (1..=37, 6비트에 쏙 들어가 5문자 = 30비트 -> u32 하나).
#[inline]
fn sym_code(b: u8) -> u32 {
    match b {
        b'a'..=b'z' => (b - b'a') as u32 + 1, // 1..=26
        b'Q' => 27,
        b'W' => 28,
        b'E' => 29,
        b'R' => 30,
        b'T' => 31,
        b'O' => 32,
        b'P' => 33,
        b' ' | b'_' => 34, // 공백
        b'#' => 35,        // 외래 토큰 자리표시 <X>
        b'^' => 36,        // BOS
        b'$' => 37,        // EOS
        _ => 38,           // OOV 기호 (예: KO 팩에 들어온 비유효 대문자)
    }
}

#[inline]
fn pack_key5(bytes: &[u8]) -> u32 {
    let mut acc = 0u32;
    for &b in bytes {
        acc = (acc << 6) | sym_code(b);
    }
    acc
}

/// 4문자 문맥 슬라이딩 버퍼 (스택 고정 크기, 힙 할당 0).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct Ctx4([u8; 4]);

impl Ctx4 {
    #[inline]
    fn bos() -> Self {
        Self([b'^'; 4])
    }

    #[inline]
    fn push(self, b: u8) -> Self {
        Self([self.0[1], self.0[2], self.0[3], b])
    }
}

const PAIR_ZERO: f32 = 16.0;
const SYM_CARD: usize = 39; // sym_code: 1..=38

#[inline]
fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        h ^= b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

/// FNV-1a 64-bit 해시 기반 어휘 사전 (orot/2 Owned FastMap 또는 orot/3 Zero-Copy mmap 정적 테이블).
enum CompactVocab {
    Owned(FastMap<u64, f32>),
    Mapped(StaticVocabTable),
}

impl CompactVocab {
    fn with_capacity(cap: usize) -> Self {
        Self::Owned(FastMap::with_capacity_and_hasher(cap, Default::default()))
    }

    #[inline]
    fn insert(&mut self, word: &str, val: f32) {
        if let Self::Owned(map) = self {
            map.insert(fnv1a_64(word.as_bytes()), val);
        }
    }

    #[inline]
    fn get(&self, word: &str) -> Option<f32> {
        let h = fnv1a_64(word.as_bytes());
        match self {
            Self::Owned(map) => map.get(&h).copied(),
            Self::Mapped(tbl) => tbl.get(h),
        }
    }

    /// 앞말 짝('이렇게 됨')의 PMI. 표는 0 이하만 담으므로 `PAIR_ZERO`만큼 내려 적는다
    fn insert_pair(&mut self, pair: &str, pmi: f32) {
        self.insert(pair, pmi - PAIR_ZERO);
    }

    fn pair(&self, pair: &str) -> Option<f32> {
        self.get(pair).map(|v| v + PAIR_ZERO)
    }

    #[inline]
    fn contains_key(&self, word: &str) -> bool {
        self.get(word).is_some()
    }

    fn export_entries(&self) -> Vec<(u64, f32)> {
        match self {
            Self::Owned(map) => map.iter().map(|(&k, &v)| (k, v)).collect(),
            Self::Mapped(_) => Vec::new(),
        }
    }
}

enum Grams35Store {
    Owned(FastMap<u32, f32>),
    Mapped(StaticU32F32Table),
}

enum Ctx34Store {
    Owned(FastMap<u32, (f32, f32)>),
    Mapped(StaticCtx34Table),
}

/// Witten-Bell 키 5-gram (L1 직렬 1~2-gram + 3~5-gram Owned FastMap 또는 Zero-Copy mmap 정적 테이블).
pub struct Key5Lm {
    ctx0: (f32, f32),
    uni: [f32; SYM_CARD],
    ctx1: [(f32, f32); SYM_CARD],
    bi: Vec<f32>,          // SYM_CARD * SYM_CARD (6 KB, L1)
    ctx2: Vec<(f32, f32)>, // SYM_CARD * SYM_CARD (12 KB, L1)
    grams35: Grams35Store,
    ctx34: Ctx34Store,
    vocab_size: f32,
}

impl Key5Lm {
    fn with_capacity(gram_cap: usize, ctx_cap: usize) -> Self {
        Self {
            ctx0: (0.0, 0.0),
            uni: [0.0; SYM_CARD],
            ctx1: [(0.0, 0.0); SYM_CARD],
            bi: vec![0.0; SYM_CARD * SYM_CARD],
            ctx2: vec![(0.0, 0.0); SYM_CARD * SYM_CARD],
            grams35: Grams35Store::Owned(FastMap::with_capacity_and_hasher(
                gram_cap,
                Default::default(),
            )),
            ctx34: Ctx34Store::Owned(FastMap::with_capacity_and_hasher(
                ctx_cap,
                Default::default(),
            )),
            vocab_size: 30.0,
        }
    }

    #[inline]
    fn insert_gram(&mut self, gb: &[u8], val: f32) {
        let gk = pack_key5(gb);
        let ck = gk >> 6;
        if ck == 0 {
            let c1 = (gk & 0x3F) as usize;
            if c1 < SYM_CARD {
                self.uni[c1] = val;
            }
            self.ctx0.0 += val;
            self.ctx0.1 += 1.0;
        } else if ck < 64 {
            let c1 = ck as usize;
            let c2 = (gk & 0x3F) as usize;
            if c1 < SYM_CARD && c2 < SYM_CARD {
                self.bi[c1 * SYM_CARD + c2] = val;
                self.ctx1[c1].0 += val;
                self.ctx1[c1].1 += 1.0;
            }
        } else if ck < (1 << 12) {
            let c1 = (ck >> 6) as usize;
            let c2 = (ck & 0x3F) as usize;
            if c1 < SYM_CARD && c2 < SYM_CARD {
                let idx = c1 * SYM_CARD + c2;
                self.ctx2[idx].0 += val;
                self.ctx2[idx].1 += 1.0;
            }
            if let Grams35Store::Owned(ref mut map) = self.grams35 {
                map.insert(gk, val);
            }
        } else {
            if let Ctx34Store::Owned(ref mut map) = self.ctx34 {
                let e = map.entry(ck).or_insert((0.0, 0.0));
                e.0 += val;
                e.1 += 1.0;
            }
            if let Grams35Store::Owned(ref mut map) = self.grams35 {
                map.insert(gk, val);
            }
        }
    }

    fn finish(&mut self, min_vocab: f32) {
        self.vocab_size = if self.ctx0.1 > 0.0 {
            (self.ctx0.1 + 1.0).max(30.0)
        } else {
            min_vocab.max(30.0)
        };
    }

    fn is_empty(&self) -> bool {
        let g_empty = match &self.grams35 {
            Grams35Store::Owned(m) => m.is_empty(),
            Grams35Store::Mapped(t) => t.is_empty(),
        };
        self.ctx0.0 <= 0.0 && g_empty
    }

    #[inline]
    fn lookup_gram35(&self, g_key: u32) -> f32 {
        match &self.grams35 {
            Grams35Store::Owned(m) => m.get(&g_key).copied().unwrap_or(0.0),
            Grams35Store::Mapped(t) => t.get(g_key),
        }
    }

    #[inline]
    fn lookup_ctx34(&self, c_key: u32) -> Option<(f32, f32)> {
        match &self.ctx34 {
            Ctx34Store::Owned(m) => m.get(&c_key).copied(),
            Ctx34Store::Mapped(t) => t.get(c_key),
        }
    }

    #[inline]
    fn logp(&self, ch: u8, ctx: Ctx4) -> f32 {
        let mut p = 1.0f32 / self.vocab_size;
        let c4 = sym_code(ch) as usize;
        // k = 0 (unigram, L1 직렬)
        if self.ctx0.0 <= 0.0 {
            return p.max(1e-12).ln();
        }
        let cnt0 = if c4 < SYM_CARD { self.uni[c4] } else { 0.0 };
        p = (cnt0 + self.ctx0.1 * p) / (self.ctx0.0 + self.ctx0.1);

        // k = 1 (bigram, L1 직렬)
        let c3 = sym_code(ctx.0[3]) as usize;
        if c3 >= SYM_CARD {
            return p.max(1e-12).ln();
        }
        let (tot1, ty1) = self.ctx1[c3];
        if tot1 <= 0.0 {
            return p.max(1e-12).ln();
        }
        let cnt1 = if c4 < SYM_CARD {
            self.bi[c3 * SYM_CARD + c4]
        } else {
            0.0
        };
        p = (cnt1 + ty1 * p) / (tot1 + ty1);

        // k = 2 (trigram: ctx2는 L1 직렬, gram은 Hot/Cold)
        let c2 = sym_code(ctx.0[2]) as usize;
        if c2 >= SYM_CARD {
            return p.max(1e-12).ln();
        }
        let (tot2, ty2) = self.ctx2[c2 * SYM_CARD + c3];
        if tot2 <= 0.0 {
            return p.max(1e-12).ln();
        }
        let ck2 = ((c2 as u32) << 6) | (c3 as u32);
        let gk2 = (ck2 << 6) | (c4 as u32);
        let cnt2 = self.lookup_gram35(gk2);
        p = (cnt2 + ty2 * p) / (tot2 + ty2);

        // k = 3 (4-gram)
        let c1 = sym_code(ctx.0[1]);
        let ck3 = (c1 << 12) | ck2;
        let Some((tot3, ty3)) = self.lookup_ctx34(ck3) else {
            return p.max(1e-12).ln();
        };
        if tot3 <= 0.0 {
            return p.max(1e-12).ln();
        }
        let gk3 = (ck3 << 6) | (c4 as u32);
        let cnt3 = self.lookup_gram35(gk3);
        p = (cnt3 + ty3 * p) / (tot3 + ty3);

        // k = 4 (5-gram)
        let c0 = sym_code(ctx.0[0]);
        let ck4 = (c0 << 18) | ck3;
        if let Some((tot4, ty4)) = self.lookup_ctx34(ck4) {
            if tot4 > 0.0 {
                let gk4 = (ck4 << 6) | (c4 as u32);
                let cnt4 = self.lookup_gram35(gk4);
                p = (cnt4 + ty4 * p) / (tot4 + ty4);
            }
        }
        p.max(1e-12).ln()
    }

    /// 낱말은 끝났지만 문장이 이어질지는 모른다: P(공백) + P(문장 끝).
    /// 문장 끝만 보면 '두', '그'처럼 문장을 닫지 않는 말이 억울하게 진다.
    #[inline]
    fn word_end_logp(&self, ctx: Ctx4) -> f32 {
        logaddexp(self.logp(b' ', ctx), self.logp(b'$', ctx))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SegKind {
    Ko,
    En,
    Space,
}

#[inline]
fn is_slang_jamo(text: &str) -> bool {
    let mut cnt = 0usize;
    for ch in text.chars() {
        if !matches!(ch, 'ㅋ' | 'ㅎ' | 'ㅠ' | 'ㅜ' | 'ㅇ') {
            return false;
        }
        cnt += 1;
    }
    cnt >= 2
}

#[inline]
fn is_camel_or_pascal(s: &str) -> bool {
    let b = s.as_bytes();
    if b.len() < 4 || !b.iter().all(|c| c.is_ascii_alphabetic()) {
        return false;
    }
    let mut has_lower = false;
    let mut has_internal_upper = false;
    let mut lower_run = 0usize;
    for (i, &c) in b.iter().enumerate() {
        if c.is_ascii_lowercase() {
            has_lower = true;
            lower_run += 1;
        } else {
            if i > 0 {
                // 예: useState, OrotEngine, getUserInfo, parseJSON
                if lower_run >= 2 {
                    has_internal_upper = true;
                } else if !has_internal_upper {
                    // 첫 글자 직후 1소문자 뒤 대문자(예: rOot)는 카멜케이스가 아닌 오타로 취급
                    return false;
                }
            }
            lower_run = 0;
        }
    }
    has_lower && has_internal_upper
}

#[inline]
fn is_clean_en_case(s: &str) -> bool {
    let b = s.as_bytes();
    if b.is_empty() {
        return false;
    }
    let all_lower = b.iter().all(|c| c.is_ascii_lowercase());
    let all_upper = b.len() >= 2 && b.iter().all(|c| c.is_ascii_uppercase());
    let title = b[0].is_ascii_uppercase() && b[1..].iter().all(|c| c.is_ascii_lowercase());
    all_lower || all_upper || title || is_camel_or_pascal(s)
}

/// 사용자가 쓴 말이 담기므로 본인만 읽게 만든다.
fn private_file(path: &Path) -> io::Result<File> {
    let mut o = fs::OpenOptions::new();
    o.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    o.open(path)
}

pub struct V6Decoder {
    model_name: String,
    model_version: String,
    ko_lm: Key5Lm,
    en_lm: Key5Lm,
    syll_lm: SyllableLm,
    ko_vocab: CompactVocab,
    en_vocab: CompactVocab,
    ko_suffixes: FastSet<String>,
    suf_logp: f32,
    slang_keys: FastMap<String, String>,
    /// 아래 다섯은 여기서 쓰지 않는다. 0.6 이하 앱도 같은 모델 파일을 받아 쓰므로 그대로 옮겨 적는다.
    s2_weights: [f32; NUM_S2_FEATURES],
    tau_switch: f32,
    tau_typo: f32,
    beta: f32,
    mode_bias: f32,
    pub word_weights: word::Feats,
    /// 방금 읽은 어절들. 스페이스 한 번에 미룰지와 무엇인지를 이어서 묻는다
    recent: std::sync::Mutex<Vec<(String, Vec<word::Hyp>)>>,
    /// 반복 오탐 방지 1단 증분 가드: `keys_lower -> (ko_guard_cnt, en_guard_cnt)`.
    /// 가중치를 건드리지 않으므로 모델 드리프트가 전혀 발생하지 않는다.
    user_guard: FastMap<String, (u16, u16)>,
    /// 사용자가 쓴 말의 횟수. 코퍼스 횟수에 합쳐 읽는다
    user: user::UserCounts,
}

const MAX_USER_GUARD_ENTRIES: usize = 2_048;

impl V6Decoder {
    pub fn load_from_path<P: AsRef<Path>>(path: P) -> io::Result<Self> {
        let mut probe = [0u8; 8];
        {
            let mut f = File::open(&path)?;
            if f.read_exact(&mut probe).is_ok() && &probe == OROT3_MAGIC {
                let mapped = Arc::new(MappedBuf::map_file(&path)?);
                return Self::from_mapped_orot3(mapped);
            }
        }
        let file = File::open(path)?;
        Self::load_from_reader(BufReader::new(file))
    }

    pub fn from_orot3_bytes(bytes: Vec<u8>) -> io::Result<Self> {
        Self::from_mapped_orot3(Arc::new(MappedBuf::from_vec(bytes)))
    }

    fn from_mapped_orot3(buf: Arc<MappedBuf>) -> io::Result<Self> {
        let data = buf.as_slice();
        if data.len() < OROT3_HEADER_SIZE || &data[0..8] != OROT3_MAGIC {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "invalid orot/3 magic"));
        }
        let ver = u32::from_le_bytes(data[8..12].try_into().unwrap());
        if ver != OROT3_VERSION {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "unsupported orot/3 version"));
        }
        let mut secs = [(0usize, 0usize); OROT3_SECTIONS];
        for i in 0..OROT3_SECTIONS {
            let off = 16 + i * 16;
            let s_off = u64::from_le_bytes(data[off..off + 8].try_into().unwrap()) as usize;
            let s_len = u64::from_le_bytes(data[off + 8..off + 16].try_into().unwrap()) as usize;
            if s_off + s_len > data.len() {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "orot/3 section out of bounds"));
            }
            secs[i] = (s_off, s_len);
        }

        // 1) META 섹션 디코딩
        let meta = &data[secs[SEC_META].0..secs[SEC_META].0 + secs[SEC_META].1];
        let mut cur = 0usize;
        let read_u32 = |c: &mut usize| -> io::Result<u32> {
            if *c + 4 > meta.len() {
                return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "meta eof"));
            }
            let v = u32::from_le_bytes(meta[*c..*c + 4].try_into().unwrap());
            *c += 4;
            Ok(v)
        };
        let read_f32 = |c: &mut usize| -> io::Result<f32> {
            Ok(f32::from_bits(read_u32(c)?))
        };
        let read_str = |c: &mut usize| -> io::Result<String> {
            let n = read_u32(c)? as usize;
            if *c + n > meta.len() {
                return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "meta str eof"));
            }
            let s = std::str::from_utf8(&meta[*c..*c + n])
                .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "meta utf8"))?
                .to_string();
            *c += n;
            Ok(s)
        };

        let model_name = read_str(&mut cur)?;
        let model_version = read_str(&mut cur)?;
        let tau_switch = read_f32(&mut cur)?;
        let tau_typo = read_f32(&mut cur)?;
        let beta = read_f32(&mut cur)?;
        let mode_bias = read_f32(&mut cur)?;
        let mut s2_weights = DEFAULT_S2_WEIGHTS;
        for w in &mut s2_weights {
            *w = read_f32(&mut cur)?;
        }

        let n_sufs = read_u32(&mut cur)? as usize;
        let mut ko_suffixes: FastSet<String> =
            FastSet::with_capacity_and_hasher(n_sufs.max(16), Default::default());
        for _ in 0..n_sufs {
            ko_suffixes.insert(read_str(&mut cur)?);
        }
        let n_slang = read_u32(&mut cur)? as usize;
        let mut slang_keys: FastMap<String, String> =
            FastMap::with_capacity_and_hasher(n_slang.max(16), Default::default());
        for _ in 0..n_slang {
            let k = read_str(&mut cur)?;
            let v = read_str(&mut cur)?;
            slang_keys.insert(k, v);
        }

        let read_key5_l1 = |c: &mut usize, g_sec: usize, c_sec: usize| -> io::Result<Key5Lm> {
            let ctx0 = (read_f32(c)?, read_f32(c)?);
            let vocab_size = read_f32(c)?;
            let mut uni = [0.0f32; SYM_CARD];
            for x in &mut uni {
                *x = read_f32(c)?;
            }
            let mut ctx1 = [(0.0f32, 0.0f32); SYM_CARD];
            for x in &mut ctx1 {
                *x = (read_f32(c)?, read_f32(c)?);
            }
            let mut bi = vec![0.0f32; SYM_CARD * SYM_CARD];
            for x in &mut bi {
                *x = read_f32(c)?;
            }
            let mut ctx2 = vec![(0.0f32, 0.0f32); SYM_CARD * SYM_CARD];
            for x in &mut ctx2 {
                *x = (read_f32(c)?, read_f32(c)?);
            }
            let grams35 = Grams35Store::Mapped(StaticU32F32Table::from_mapped(
                Arc::clone(&buf),
                secs[g_sec].0,
                secs[g_sec].1,
            )?);
            let ctx34 = Ctx34Store::Mapped(StaticCtx34Table::from_mapped(
                Arc::clone(&buf),
                secs[c_sec].0,
                secs[c_sec].1,
            )?);
            Ok(Key5Lm {
                ctx0,
                uni,
                ctx1,
                bi,
                ctx2,
                grams35,
                ctx34,
                vocab_size,
            })
        };

        let ko_lm = read_key5_l1(&mut cur, SEC_KO_GRAMS35, SEC_KO_CTX34)?;
        let en_lm = read_key5_l1(&mut cur, SEC_EN_GRAMS35, SEC_EN_CTX34)?;
        // v7 이전 파일에는 없으므로 기본값으로 둔다
        let mut word_weights = word::DEFAULT_WEIGHTS;
        if read_u32(&mut cur).is_ok_and(|n| n as usize == word::NF) {
            for v in &mut word_weights {
                *v = read_f32(&mut cur)?;
            }
        }

        // 2) Zero-copy 정적 어휘 테이블
        let ko_vocab = CompactVocab::Mapped(StaticVocabTable::from_mapped(
            Arc::clone(&buf),
            secs[SEC_KO_VOCAB].0,
            secs[SEC_KO_VOCAB].1,
        )?);
        let en_vocab = CompactVocab::Mapped(StaticVocabTable::from_mapped(
            Arc::clone(&buf),
            secs[SEC_EN_VOCAB].0,
            secs[SEC_EN_VOCAB].1,
        )?);

        // 3) 음절 통계 바이너리 디코딩 (u16 문자 + u16 mini-f32, 텍스트 파싱 0)
        let sdata = &data[secs[SEC_SYLL].0..secs[SEC_SYLL].0 + secs[SEC_SYLL].1];
        let mut sc = 0usize;
        let su32 = |c: &mut usize| -> io::Result<u32> {
            if *c + 4 > sdata.len() {
                return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "syll eof"));
            }
            let v = u32::from_le_bytes(sdata[*c..*c + 4].try_into().unwrap());
            *c += 4;
            Ok(v)
        };
        let su16 = |c: &mut usize| -> io::Result<u16> {
            if *c + 2 > sdata.len() {
                return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "syll u16 eof"));
            }
            let v = u16::from_le_bytes(sdata[*c..*c + 2].try_into().unwrap());
            *c += 2;
            Ok(v)
        };

        let n_uni = su32(&mut sc)? as usize;
        let mut syll_uni: FastMap<char, f32> =
            FastMap::with_capacity_and_hasher(n_uni, Default::default());
        for _ in 0..n_uni {
            let c1 = char::from_u32(su16(&mut sc)? as u32);
            let v = unpack_pos_f32(su16(&mut sc)? as u32, 11);
            if let Some(ch) = c1 {
                syll_uni.insert(ch, v);
            }
        }
        let n_bi = su32(&mut sc)? as usize;
        let mut syll_bi: FastMap<(char, char), f32> =
            FastMap::with_capacity_and_hasher(n_bi, Default::default());
        let mut syll_ctx: FastMap<char, f32> =
            FastMap::with_capacity_and_hasher(n_uni, Default::default());
        for _ in 0..n_bi {
            let c1 = char::from_u32(su16(&mut sc)? as u32);
            let c2 = char::from_u32(su16(&mut sc)? as u32);
            let v = unpack_pos_f32(su16(&mut sc)? as u32, 11);
            if let (Some(a), Some(b)) = (c1, c2) {
                *syll_ctx.entry(a).or_insert(0.0) += v;
                syll_bi.insert((a, b), v);
            }
        }
        let n_tri = su32(&mut sc)? as usize;
        let mut syll_tri: FastMap<(char, char, char), f32> =
            FastMap::with_capacity_and_hasher(n_tri, Default::default());
        let mut syll_tri_ctx: FastMap<(char, char), f32> =
            FastMap::with_capacity_and_hasher(n_bi / 2 + 16, Default::default());
        for _ in 0..n_tri {
            let c1 = char::from_u32(su16(&mut sc)? as u32);
            let c2 = char::from_u32(su16(&mut sc)? as u32);
            let c3 = char::from_u32(su16(&mut sc)? as u32);
            let v = unpack_pos_f32(su16(&mut sc)? as u32, 11);
            if let (Some(a), Some(b), Some(c)) = (c1, c2, c3) {
                *syll_tri_ctx.entry((a, b)).or_insert(0.0) += v;
                syll_tri.insert((a, b, c), v);
            }
        }

        let syll_lm = SyllableLm::build(syll_uni, syll_bi, syll_ctx, syll_tri, syll_tri_ctx);
        let suf_logp = -((ko_suffixes.len().max(1)) as f32).ln();

        Ok(Self {
            model_name,
            model_version,
            ko_lm,
            en_lm,
            syll_lm,
            ko_vocab,
            en_vocab,
            ko_suffixes,
            suf_logp,
            slang_keys,
            s2_weights,
            tau_switch,
            tau_typo,
            beta,
            mode_bias,
            word_weights,
            recent: Default::default(),
            user_guard: FastMap::default(),
            user: Default::default(),
        })
    }

    /// 현재 로드된 `orot/2` 모델을 `orot/3` 바이너리(Frequency-Ordered Static mmap 테이블)로 저장한다.
    pub fn save_orot3<P: AsRef<Path>>(&self, path: P) -> io::Result<()> {
        let mut meta: Vec<u8> = Vec::with_capacity(64 * 1024);
        let push_str = |buf: &mut Vec<u8>, s: &str| {
            buf.extend_from_slice(&(s.len() as u32).to_le_bytes());
            buf.extend_from_slice(s.as_bytes());
        };
        push_str(&mut meta, &self.model_name);
        push_str(&mut meta, &self.model_version);
        for &v in &[self.tau_switch, self.tau_typo, self.beta, self.mode_bias] {
            meta.extend_from_slice(&v.to_le_bytes());
        }
        for &w in &self.s2_weights {
            meta.extend_from_slice(&w.to_le_bytes());
        }
        meta.extend_from_slice(&(self.ko_suffixes.len() as u32).to_le_bytes());
        for s in &self.ko_suffixes {
            push_str(&mut meta, s);
        }
        meta.extend_from_slice(&(self.slang_keys.len() as u32).to_le_bytes());
        for (k, v) in &self.slang_keys {
            push_str(&mut meta, k);
            push_str(&mut meta, v);
        }
        let write_l1 = |buf: &mut Vec<u8>, lm: &Key5Lm| {
            buf.extend_from_slice(&lm.ctx0.0.to_le_bytes());
            buf.extend_from_slice(&lm.ctx0.1.to_le_bytes());
            buf.extend_from_slice(&lm.vocab_size.to_le_bytes());
            for &x in &lm.uni {
                buf.extend_from_slice(&x.to_le_bytes());
            }
            for &(a, b) in &lm.ctx1 {
                buf.extend_from_slice(&a.to_le_bytes());
                buf.extend_from_slice(&b.to_le_bytes());
            }
            for &x in &lm.bi {
                buf.extend_from_slice(&x.to_le_bytes());
            }
            for &(a, b) in &lm.ctx2 {
                buf.extend_from_slice(&a.to_le_bytes());
                buf.extend_from_slice(&b.to_le_bytes());
            }
        };
        write_l1(&mut meta, &self.ko_lm);
        write_l1(&mut meta, &self.en_lm);
        meta.extend_from_slice(&(word::NF as u32).to_le_bytes());
        for v in &self.word_weights {
            meta.extend_from_slice(&v.to_le_bytes());
        }

        let export_grams = |lm: &Key5Lm| -> Vec<u8> {
            let entries: Vec<(u32, f32)> = match &lm.grams35 {
                Grams35Store::Owned(m) => m.iter().map(|(&k, &v)| (k, v)).collect(),
                Grams35Store::Mapped(_) => Vec::new(),
            };
            StaticU32F32Table::build_bytes(&entries)
        };
        let export_ctx = |lm: &Key5Lm| -> Vec<u8> {
            let entries: Vec<(u32, (f32, f32))> = match &lm.ctx34 {
                Ctx34Store::Owned(m) => m.iter().map(|(&k, &v)| (k, v)).collect(),
                Ctx34Store::Mapped(_) => Vec::new(),
            };
            StaticCtx34Table::build_bytes(&entries)
        };

        let ko_g35 = export_grams(&self.ko_lm);
        let ko_c34 = export_ctx(&self.ko_lm);
        let en_g35 = export_grams(&self.en_lm);
        let en_c34 = export_ctx(&self.en_lm);
        let ko_voc = StaticVocabTable::build_bytes(&self.ko_vocab.export_entries());
        let en_voc = StaticVocabTable::build_bytes(&self.en_vocab.export_entries());

        let mut syll: Vec<u8> = Vec::with_capacity(1800 * 1024);
        let uni_items: Vec<(u16, u16)> = self
            .syll_lm
            .syll_uni
            .iter()
            .filter_map(|(&ch, &v)| {
                u16::try_from(ch as u32)
                    .ok()
                    .map(|c| (c, pack_pos_f32(v, 11) as u16))
            })
            .collect();
        syll.extend_from_slice(&(uni_items.len() as u32).to_le_bytes());
        for (c, v) in uni_items {
            syll.extend_from_slice(&c.to_le_bytes());
            syll.extend_from_slice(&v.to_le_bytes());
        }
        let bi_items: Vec<(u16, u16, u16)> = self
            .syll_lm
            .syll_bi
            .iter()
            .filter_map(|(&(c1, c2), &v)| {
                Some((
                    u16::try_from(c1 as u32).ok()?,
                    u16::try_from(c2 as u32).ok()?,
                    pack_pos_f32(v, 11) as u16,
                ))
            })
            .collect();
        syll.extend_from_slice(&(bi_items.len() as u32).to_le_bytes());
        for (a, b, v) in bi_items {
            syll.extend_from_slice(&a.to_le_bytes());
            syll.extend_from_slice(&b.to_le_bytes());
            syll.extend_from_slice(&v.to_le_bytes());
        }
        let tri_items: Vec<(u16, u16, u16, u16)> = self
            .syll_lm
            .syll_tri
            .iter()
            .filter_map(|(&(c1, c2, c3), &v)| {
                Some((
                    u16::try_from(c1 as u32).ok()?,
                    u16::try_from(c2 as u32).ok()?,
                    u16::try_from(c3 as u32).ok()?,
                    pack_pos_f32(v, 11) as u16,
                ))
            })
            .collect();
        syll.extend_from_slice(&(tri_items.len() as u32).to_le_bytes());
        for (a, b, c, v) in tri_items {
            syll.extend_from_slice(&a.to_le_bytes());
            syll.extend_from_slice(&b.to_le_bytes());
            syll.extend_from_slice(&c.to_le_bytes());
            syll.extend_from_slice(&v.to_le_bytes());
        }

        let payloads: [&[u8]; 8] = [
            &meta, &ko_g35, &ko_c34, &en_g35, &en_c34, &ko_voc, &en_voc, &syll,
        ];
        let mut header = vec![0u8; OROT3_HEADER_SIZE];
        header[0..8].copy_from_slice(OROT3_MAGIC);
        header[8..12].copy_from_slice(&OROT3_VERSION.to_le_bytes());

        let mut offset = OROT3_HEADER_SIZE;
        let mut paddings = [0usize; 8];
        for (i, p) in payloads.iter().enumerate() {
            let align_pad = (8 - (offset % 8)) % 8;
            offset += align_pad;
            paddings[i] = align_pad;
            let h_off = 16 + i * 16;
            header[h_off..h_off + 8].copy_from_slice(&(offset as u64).to_le_bytes());
            header[h_off + 8..h_off + 16].copy_from_slice(&(p.len() as u64).to_le_bytes());
            offset += p.len();
        }

        let mut f = File::create(path)?;
        f.write_all(&header)?;
        let zeros = [0u8; 8];
        for (i, p) in payloads.iter().enumerate() {
            if paddings[i] > 0 {
                f.write_all(&zeros[..paddings[i]])?;
            }
            f.write_all(p)?;
        }
        f.flush()?;
        Ok(())
    }

    pub fn load_from_reader<R: BufRead>(mut reader: R) -> io::Result<Self> {
        let mut model_name = String::from("orot");
        let mut model_version = String::from("v6.0");
        let mut s2_weights = DEFAULT_S2_WEIGHTS;
        let mut tau_switch = 0.70f32;
        let mut tau_typo = 0.80f32;
        let mut beta = -2.50f32;
        let mut mode_bias = 0.25f32;
        let mut word_weights = word::DEFAULT_WEIGHTS;

        let mut ko_lm = Key5Lm::with_capacity(340_000, 120_000);
        let mut en_lm = Key5Lm::with_capacity(165_000, 60_000);

        let mut syll_uni: FastMap<char, f32> =
            FastMap::with_capacity_and_hasher(2_200, Default::default());
        let mut syll_bi: FastMap<(char, char), f32> =
            FastMap::with_capacity_and_hasher(36_000, Default::default());
        let mut syll_ctx: FastMap<char, f32> =
            FastMap::with_capacity_and_hasher(2_200, Default::default());
        let mut syll_tri: FastMap<(char, char, char), f32> =
            FastMap::with_capacity_and_hasher(50_000, Default::default());
        let mut syll_tri_ctx: FastMap<(char, char), f32> =
            FastMap::with_capacity_and_hasher(25_000, Default::default());

        let mut ko_vocab = CompactVocab::with_capacity(175_000);
        let mut en_vocab = CompactVocab::with_capacity(48_000);
        let mut ko_suffixes: FastSet<String> =
            FastSet::with_capacity_and_hasher(128, Default::default());
        let mut slang_keys: FastMap<String, String> =
            FastMap::with_capacity_and_hasher(64, Default::default());

        let mut section = String::new();
        let mut loaded_w: Vec<f32> = Vec::with_capacity(NUM_S2_FEATURES);
        let mut line_buf = String::with_capacity(128);

        while reader.read_line(&mut line_buf)? > 0 {
            let line = line_buf.trim_end_matches(['\r', '\n']);
            if line.is_empty() {
                line_buf.clear();
                continue;
            }
            if line.starts_with('[') && line.ends_with(']') {
                section.clear();
                section.push_str(line);
                line_buf.clear();
                continue;
            }
            match section.as_str() {
                "[META]" => {
                    if let Some((k, v)) = line.split_once('\t') {
                        match k {
                            "name" => model_name = v.trim().to_string(),
                            "version" => model_version = v.trim().to_string(),
                            "tau_switch" => {
                                if let Ok(x) = v.parse::<f32>() {
                                    tau_switch = x;
                                }
                            }
                            "tau_typo" => {
                                if let Ok(x) = v.parse::<f32>() {
                                    tau_typo = x;
                                }
                            }
                            "beta" => {
                                if let Ok(x) = v.parse::<f32>() {
                                    beta = x;
                                }
                            }
                            "mode_bias" => {
                                if let Ok(x) = v.parse::<f32>() {
                                    mode_bias = x;
                                }
                            }
                            _ => {
                                let w = k.strip_prefix("w.").and_then(|n| word::FEATURE_NAMES.iter().position(|p| *p == n));
                                if let (Some(i), Ok(x)) = (w, v.parse::<f32>()) {
                                    word_weights[i] = x;
                                }
                            }
                        }
                    }
                }
                "[WEIGHTS_S2]" => {
                    if let Some((_, v)) = line.split_once('\t') {
                        if let Ok(x) = v.parse::<f32>() {
                            loaded_w.push(x);
                        }
                    }
                }
                "[KO_KEY5]" => {
                    if let Some((g, v)) = line.split_once('\t') {
                        if let Ok(val) = v.parse::<f32>() {
                            let gb = g.as_bytes();
                            if !gb.is_empty() && gb.len() <= KEY5_ORDER {
                                ko_lm.insert_gram(gb, val);
                            }
                        }
                    }
                }
                "[EN_KEY5]" => {
                    if let Some((g, v)) = line.split_once('\t') {
                        if let Ok(val) = v.parse::<f32>() {
                            let gb = g.as_bytes();
                            if !gb.is_empty() && gb.len() <= KEY5_ORDER {
                                en_lm.insert_gram(gb, val);
                            }
                        }
                    }
                }
                "[SYLL_UNI]" => {
                    if let Some((s, v)) = line.split_once('\t') {
                        if let (Some(ch), Ok(val)) = (s.chars().next(), v.parse::<f32>()) {
                            syll_uni.insert(ch, val);
                        }
                    }
                }
                "[SYLL_BI]" => {
                    if let Some((bg, v)) = line.split_once('\t') {
                        let mut it = bg.chars();
                        if let (Some(c1), Some(c2), Ok(val)) =
                            (it.next(), it.next(), v.parse::<f32>())
                        {
                            *syll_ctx.entry(c1).or_insert(0.0) += val;
                            syll_bi.insert((c1, c2), val);
                        }
                    }
                }
                "[SYLL_TRI]" => {
                    if let Some((tg, v)) = line.split_once('\t') {
                        let mut it = tg.chars();
                        if let (Some(c1), Some(c2), Some(c3), Ok(val)) =
                            (it.next(), it.next(), it.next(), v.parse::<f32>())
                        {
                            *syll_tri_ctx.entry((c1, c2)).or_insert(0.0) += val;
                            syll_tri.insert((c1, c2, c3), val);
                        }
                    }
                }
                "[KO_WORD]" => {
                    if let Some((w, v)) = line.split_once('\t') {
                        if let Ok(val) = v.parse::<f32>() {
                            if w.contains(' ') { ko_vocab.insert_pair(w, val) } else { ko_vocab.insert(w, val) }
                        }
                    }
                }
                "[EN_WORD]" => {
                    if let Some((w, v)) = line.split_once('\t') {
                        if let Ok(val) = v.parse::<f32>() {
                            if w.contains(' ') { en_vocab.insert_pair(w, val) } else { en_vocab.insert(w, val) }
                        }
                    }
                }
                "[KO_SUFFIX]" => {
                    ko_suffixes.insert(line.to_string());
                }
                "[CHOSEONG]" => {
                    let k = choseong_to_keys(line);
                    if !k.is_empty() {
                        slang_keys.insert(k, line.to_string());
                    }
                }
                _ => {}
            }
            line_buf.clear();
        }

        if loaded_w.len() == NUM_S2_FEATURES {
            s2_weights.copy_from_slice(&loaded_w);
        }
        if ko_lm.is_empty() || en_lm.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid orot/2 model: missing KO_KEY5 or EN_KEY5",
            ));
        }

        ko_lm.finish(38.0);
        en_lm.finish(30.0);
        let syll_lm = SyllableLm::build(syll_uni, syll_bi, syll_ctx, syll_tri, syll_tri_ctx);
        let suf_logp = -((ko_suffixes.len().max(1)) as f32).ln();

        Ok(Self {
            model_name,
            model_version,
            ko_lm,
            en_lm,
            syll_lm,
            ko_vocab,
            en_vocab,
            ko_suffixes,
            suf_logp,
            slang_keys,
            s2_weights,
            tau_switch,
            tau_typo,
            beta,
            mode_bias,
            word_weights,
            recent: Default::default(),
            user_guard: FastMap::default(),
            user: Default::default(),
        })
    }

    pub fn is_guarded(&self, keys: &str, mode: Mode) -> bool {
        let low = keys.to_ascii_lowercase();
        let Some(&(ko, en)) = self.user_guard.get(&low) else {
            return false;
        };
        match mode {
            Mode::Korean => ko > 0,
            Mode::English => en > 0,
        }
    }

    pub fn record_guard(&mut self, keys: &str, mode: Mode) {
        if keys.len() < 2 || keys.len() > 40 || !keys.bytes().all(|b| b.is_ascii_alphabetic()) {
            return;
        }
        let low = keys.to_ascii_lowercase();
        if !self.user_guard.contains_key(&low) && self.user_guard.len() >= MAX_USER_GUARD_ENTRIES {
            // 상한 초과 시 최소 카운트 항목 1개 정리
            if let Some(evict_k) = self
                .user_guard
                .iter()
                .min_by_key(|(_, &(k, e))| k.saturating_add(e))
                .map(|(k, _)| k.clone())
            {
                self.user_guard.remove(&evict_k);
            }
        }
        let entry = self.user_guard.entry(low).or_insert((0, 0));
        match mode {
            Mode::Korean => entry.0 = entry.0.saturating_add(1).min(100),
            Mode::English => entry.1 = entry.1.saturating_add(1).min(100),
        }
    }

    pub fn load_personal<P: AsRef<Path>>(&mut self, path: P) -> io::Result<usize> {
        let content = fs::read_to_string(path)?;
        self.clear_personal();
        for line in content.lines() {
            let parts: Vec<&str> = line.split('\t').collect();
            self.user.load_row(&parts);
            if let ["GUARD", k, ko, en] = parts.as_slice() {
                if k.len() >= 2
                    && k.len() <= 40
                    && k.bytes().all(|b| b.is_ascii_alphabetic())
                    && self.user_guard.len() < MAX_USER_GUARD_ENTRIES
                {
                    let ko_v = ko.parse::<f32>().unwrap_or(0.0).max(0.0).min(100.0).ceil() as u16;
                    let en_v = en.parse::<f32>().unwrap_or(0.0).max(0.0).min(100.0).ceil() as u16;
                    if ko_v > 0 || en_v > 0 {
                        self.user_guard
                            .insert(k.to_ascii_lowercase(), (ko_v, en_v));
                    }
                }
            }
        }
        Ok(self.personal_entry_count())
    }

    /// 모델 교체 때 배운 단어를 넘겨받는다.
    pub fn take_personal(&mut self, old: &mut Self) {
        self.user_guard = std::mem::take(&mut old.user_guard);
        self.user = std::mem::take(&mut old.user);
    }

    pub fn save_personal<P: AsRef<Path>>(&self, path: P) -> io::Result<()> {
        let path = path.as_ref();
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let tmp = path.with_extension("tsv.tmp");
        let mut f = private_file(&tmp)?;
        let mut items: Vec<(&String, &(u16, u16))> = self.user_guard.iter().collect();
        items.sort_by(|a, b| a.0.cmp(b.0));
        for (k, &(ko, en)) in items {
            writeln!(f, "GUARD\t{}\t{}\t{}", k, ko, en)?;
        }
        self.user.save(&mut f)?;
        f.flush()?;
        drop(f);
        fs::rename(&tmp, path)?;
        Ok(())
    }

    pub fn personal_entry_count(&self) -> usize {
        self.user_guard.len() + self.user.rows().len()
    }

    pub fn dump_personal_tsv(&self) -> String {
        let mut items: Vec<(&String, &(u16, u16))> = self.user_guard.iter().collect();
        items.sort_by(|a, b| {
            let ta = a.1 .0 + a.1 .1;
            let tb = b.1 .0 + b.1 .1;
            tb.cmp(&ta).then_with(|| a.0.cmp(b.0))
        });
        let mut out = String::new();
        for (k, &(ko, en)) in items {
            out.push_str(&format!("{}\t{}.00\t{}.00\n", k, ko, en));
        }
        for (w, n) in self.user.rows() {
            out.push_str(&format!("WORD\t{w}\t{n:.0}\n"));
        }
        out
    }

    pub fn remove_personal_word(&mut self, key: &str) -> bool {
        let low = key.to_ascii_lowercase();
        let guard = self.user_guard.remove(&low).is_some();
        self.forget_word(&low) || guard
    }

    pub fn clear_personal(&mut self) {
        self.user_guard.clear();
        self.user.clear();
        self.set_learning(self.user.on);
    }

    pub fn model_label(&self) -> String {
        format!("{} {}", self.model_name, self.model_version)
    }

    pub fn model_version(&self) -> &str {
        &self.model_version
    }

    pub fn morph_vocab_logp(&self, word: &str) -> f32 {
        if let Some(lp) = self.ko_vocab.get(word) {
            return lp;
        }
        let n = word.chars().count();
        if n >= 3 && !self.ko_suffixes.is_empty() {
            for sl in [3usize, 2, 1] {
                if n >= sl + 2 {
                    let split = word
                        .char_indices()
                        .nth(n - sl)
                        .map(|(i, _)| i)
                        .unwrap_or(word.len());
                    if self.ko_suffixes.contains(&word[split..]) {
                        if let Some(slp) = self.ko_vocab.get(&word[..split]) {
                            return slp + self.suf_logp;
                        }
                    }
                }
            }
        }
        f32::NEG_INFINITY
    }

    /// Stage 2: 순수 두벌식 타이밍 오타 3종 (`pure3`: Shift + 도치 + 중복삭제, SymSpell 0).
    fn one_step_pure3(k: &[u8]) -> Vec<(Vec<u8>, [f32; 4])> {
        let n = k.len();
        let mut out = Vec::with_capacity(n * 2);
        // 끝 2키 음절 반복 ('믿은게게' -> '믿은게')
        if n >= 6 && k[n - 2..] == k[n - 4..n - 2] {
            out.push((k[..n - 2].to_vec(), [0.0, 0.0, 0.0, 1.0]));
        }
        for i in 0..n {
            let c = k[i];
            // 1) 유효 Shift 토글
            if let Some(sp) = shift_pair(c) {
                let mut nk = k.to_vec();
                nk[i] = sp;
                out.push((nk, [1.0, 0.0, 0.0, 0.0]));
            }
            // 2) 중복키 삭제 (대소문자 무관, ㅋㅋ/ㅎㅎ/ㅠㅠ 보호)
            if n >= 3 {
                let cl = c.to_ascii_lowercase();
                let is_dtap = (i > 0 && k[i - 1].to_ascii_lowercase() == cl)
                    || (i + 1 < n && k[i + 1].to_ascii_lowercase() == cl);
                let is_slang_rep = matches!(cl, b'z' | b'g' | b'b') && is_dtap;
                if is_dtap && !is_slang_rep {
                    let mut nk = Vec::with_capacity(n - 1);
                    nk.extend_from_slice(&k[..i]);
                    nk.extend_from_slice(&k[i + 1..]);
                    out.push((nk, [0.0, 0.0, 0.0, 1.0]));
                }
            }
            // 3) 인접 순서 바뀜 (도치)
            if i + 1 < n && k[i] != k[i + 1] {
                let mut nk = k.to_vec();
                nk.swap(i, i + 1);
                let (_, _, cross) = key_geom(k[i], k[i + 1]);
                if cross {
                    out.push((nk, [0.0, 1.0, 0.0, 0.0]));
                } else {
                    out.push((nk, [0.0, 0.0, 1.0, 0.0]));
                }
            }
        }
        out
    }

    pub fn keys_string(keys: &[KeyStroke]) -> String {
        let mut s = String::with_capacity(keys.len());
        for k in keys {
            if k.shift {
                s.push(k.key.to_ascii_uppercase());
            } else {
                s.push(k.key.to_ascii_lowercase());
            }
        }
        s
    }
}

impl Advisor for V6Decoder {
    fn on_key(&mut self, _ctx: &AdvisorContext) -> Option<Suggestion> {
        None
    }

    fn on_word_end(&mut self, ctx: &AdvisorContext) -> Option<Suggestion> {
        if ctx.keys.is_empty() || ctx.keys.len() > 40 {
            return None;
        }
        let cur_keys = Self::keys_string(ctx.keys);
        if !cur_keys.bytes().all(|b| b.is_ascii_alphabetic() || matches!(b, b'-' | b'_')) {
            return None;
        }
        // 사용자가 이전에 되돌린 (keys, mode) 조합은 반복 오탐 방지를 위해 즉시 원문 유지
        if self.is_guarded(&cur_keys, ctx.mode) {
            return None;
        }

        self.decide(&[&cur_keys], ctx).pop()?
    }

    fn feedback(&mut self, signal: Feedback) {
        match signal {
            Feedback::Reverted {
                keys,
                intended_mode,
            } => self.record_guard(&keys, intended_mode),
            Feedback::ManualSwitch { keys, target_mode } => {
                self.record_guard(&keys, target_mode);
            }
            Feedback::Accepted { text, prev, .. } => self.learn(prev.as_deref(), &text),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::AppProfile;

    #[test]
    fn lone_shift_i_is_english() {
        let mut d = mini_v6();
        let mut run = |key, shift, mode, manual_switch| {
            d.on_word_end(&AdvisorContext {
                keys: &[KeyStroke::new(key, shift)],
                mode,
                manual_switch,
                prev_words: &[],
                app_profile: AppProfile::Normal,
            })
            .map(|s| s.text)
        };
        assert_eq!(run('i', true, Mode::Korean, false).as_deref(), Some("I"));
        assert_eq!(run('i', false, Mode::Korean, false), None); // ㅑ
        assert_eq!(run('a', false, Mode::Korean, false), None); // ㅁ
        assert_eq!(run('i', true, Mode::Korean, true), None);
        assert_eq!(run('i', true, Mode::English, false), None);
    }

    fn mini_v6() -> V6Decoder {
        let model = "\
[META]
format\torot/2
name\torot
version\tv6.1-test
tau_switch\t0.70
tau_typo\t0.80
beta\t-2.50
mode_bias\t0.25
[KO_KEY5]
d\t500
k\t500
s\t500
u\t500
^\t500
$\t500
^d\t300
dk\t300
ks\t300
ss\t300
su\t300
ud\t300
d$\t300
^^d\t200
^dk\t200
dks\t200
kss\t200
ssu\t200
sud\t200
ud$\t200
^^^^d\t100
^^^dk\t100
^^dks\t100
^dkss\t100
dkssu\t100
kssud\t100
ssud$\t100
[EN_KEY5]
h\t500
e\t500
l\t500
o\t500
^\t500
$\t500
^h\t300
he\t300
el\t300
ll\t300
lo\t300
o$\t300
[KO_WORD]
안녕\t-5.0
[EN_WORD]
hello\t-5.0
";
        V6Decoder::load_from_reader(std::io::Cursor::new(model.as_bytes())).unwrap()
    }

    #[test]
    fn user_guard_blocks_repeat_error_and_persists() {
        let mut dec = mini_v6();
        let keys: Vec<KeyStroke> = "dkssud"
            .chars()
            .map(|key| KeyStroke { key, shift: false })
            .collect();
        let ctx = AdvisorContext {
            keys: &keys,
            mode: Mode::English,
            manual_switch: false,
            prev_words: &[],
            app_profile: AppProfile::Normal,
        };
        // 초기에는 EN 모드의 "dkssud" -> "안녕"(KO)로 전환 제안
        let sug = dec.on_word_end(&ctx).expect("should switch dkssud -> 안녕");
        assert_eq!(sug.text, "안녕");

        // 사용자가 EN 모드로 되돌림 -> 반복 오탐 가드 등록
        dec.feedback(Feedback::Reverted {
            keys: "dkssud".to_string(),
            intended_mode: Mode::English,
        });
        assert_eq!(dec.personal_entry_count(), 1);
        assert!(dec.on_word_end(&ctx).is_none(), "guarded word must stay untouched");

        // 파일 저장/복원 후에도 동일하게 보호
        let tmp = std::env::temp_dir().join(format!("orot_v6_guard_{}.tsv", std::process::id()));
        dec.save_personal(&tmp).unwrap();
        let mut dec2 = mini_v6();
        let loaded = dec2.load_personal(&tmp).unwrap();
        let _ = fs::remove_file(&tmp);
        assert_eq!(loaded, 1);
        assert!(dec2.on_word_end(&ctx).is_none());
        assert!(dec2.remove_personal_word("dkssud"));
        assert!(dec2.on_word_end(&ctx).is_some());
    }

    #[test]
    fn packed_vocab_keeps_positive_pair_scores() {
        let mut v = CompactVocab::with_capacity(2);
        v.insert_pair("이렇게 됨", 3.7);
        v.insert_pair("~고 것", -5.8);
        let bytes = StaticVocabTable::build_bytes(&v.export_entries());
        let n = bytes.len();
        let packed = CompactVocab::Mapped(StaticVocabTable::from_mapped(Arc::new(MappedBuf::from_vec(bytes)), 0, n).unwrap());
        assert!((packed.pair("이렇게 됨").unwrap() - 3.7).abs() < 0.01);
        assert!((packed.pair("~고 것").unwrap() + 5.8).abs() < 0.01);
    }
}

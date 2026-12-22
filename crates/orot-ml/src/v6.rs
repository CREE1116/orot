//! 오롯(Orot) v6 — 2단 Stateless 창 디코더 (`pure3`, Zero SymSpell, Zero External Deps).
//!
//! 아키텍처 (docs/V6_SPEC.md):
//!   - 1단 (문제 A + 깨진 스페이스 병합):
//!       LangPack 독립 `<X>`(`#`) 공백 포함 키 5-gram (Witten-Bell, u32 30-bit 패킹)
//!       + 두벌식 조합 위반(broken_jamo) + 빈도 비례 어휘 보너스 + 초성 슬랭 + 1글자 EN 분리 차단.
//!   - 2단 (문제 B — 순수 두벌식 타이밍 오타 3종 `pure3`):
//!       Shift 토글 + 순서 바뀜(도치) + 중복키 삭제(더블탭/첫키반복/끝음절반복)만 허용.
//!       7피처 Softmax CRF + Bayes Risk 문턱으로 정상어 훼손(오탐)과 환각(삽입)을 원천 차단.

use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::Path;
use std::sync::Arc;

use crate::channel::key_geom;
use crate::hangul::{choseong_to_keys, keys_to_hangul, shift_pair, text_to_keys};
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

    #[inline]
    fn unigram_logp(&self, ch: u8) -> f32 {
        let mut p = 1.0f32 / self.vocab_size;
        if self.ctx0.0 > 0.0 {
            let c = sym_code(ch) as usize;
            let cnt = if c < SYM_CARD { self.uni[c] } else { 0.0 };
            p = (cnt + self.ctx0.1 * p) / (self.ctx0.0 + self.ctx0.1);
        }
        p.max(1e-12).ln()
    }

    fn seq_logp(&self, keys: &[u8]) -> f32 {
        let mut ctx = Ctx4::bos();
        let mut tot = 0.0f32;
        for &b in keys {
            tot += self.logp(b, ctx);
            ctx = ctx.push(b);
        }
        tot += self.logp(b'$', ctx);
        tot
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SegKind {
    Ko,
    En,
    Space,
}

#[derive(Debug, Clone)]
pub struct V6Result {
    pub text: String,
    pub final_mode: Mode,
    pub changed: bool,
    pub segments: Vec<(SegKind, String)>,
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
fn is_trailing_emo_jamo(ch: char) -> bool {
    matches!(ch, 'ㅠ' | 'ㅜ' | 'ㅋ' | 'ㅎ')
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

#[inline]
fn pack_sym(is_ko: bool, b: u8) -> u8 {
    if b == b' ' {
        b' '
    } else if is_ko {
        b
    } else {
        b.to_ascii_lowercase()
    }
}

/// DP 상태 키 (스택 값 타입, 힙 할당 0).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct BeamState {
    cur: u8,         // 0=None, 1=KO, 2=EN
    ko_ctx: Ctx4,
    en_ctx: Ctx4,
    ko_pend: u8,
    en_pend: u8,
    prev_key: u8,
    att_l: bool,
}

#[derive(Debug, Clone)]
struct BeamHyp {
    score: f32,
    cur: u8,
    ko_ctx: Ctx4,
    ko_used: bool,
    ko_pend: u8,
    en_ctx: Ctx4,
    en_used: bool,
    en_pend: u8,
    prev_key: u8,
    tok: String,
    att_l: bool,
    labels: Vec<u8>, // 1=KO, 2=EN
}

pub struct V6Decoder {
    model_name: String,
    model_version: String,
    ko_lm: Key5Lm,
    en_lm: Key5Lm,
    ko_foreign_uni_lp: f32,
    en_foreign_uni_lp: f32,
    syll_lm: SyllableLm,
    ko_vocab: CompactVocab,
    en_vocab: CompactVocab,
    ko_suffixes: FastSet<String>,
    suf_logp: f32,
    slang_keys: FastMap<String, String>,
    s2_weights: [f32; NUM_S2_FEATURES],
    tau_switch: f32,
    tau_typo: f32,
    beta: f32,
    mode_bias: f32,
    /// 반복 오탐 방지 1단 증분 가드: `keys_lower -> (ko_guard_cnt, en_guard_cnt)`.
    /// 가중치를 건드리지 않으므로 모델 드리프트가 전혀 발생하지 않는다.
    user_guard: FastMap<String, (u16, u16)>,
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

        let ko_foreign_uni_lp = ko_lm.unigram_logp(b'#');
        let en_foreign_uni_lp = en_lm.unigram_logp(b'#');
        let syll_lm = SyllableLm::build(syll_uni, syll_bi, syll_ctx, syll_tri, syll_tri_ctx);
        let suf_logp = -((ko_suffixes.len().max(1)) as f32).ln();

        Ok(Self {
            model_name,
            model_version,
            ko_lm,
            en_lm,
            ko_foreign_uni_lp,
            en_foreign_uni_lp,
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
            user_guard: FastMap::default(),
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
                            _ => {}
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
                            ko_vocab.insert(w, val);
                        }
                    }
                }
                "[EN_WORD]" => {
                    if let Some((w, v)) = line.split_once('\t') {
                        if let Ok(val) = v.parse::<f32>() {
                            en_vocab.insert(w, val);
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
        let ko_foreign_uni_lp = ko_lm.unigram_logp(b'#');
        let en_foreign_uni_lp = en_lm.unigram_logp(b'#');
        let syll_lm = SyllableLm::build(syll_uni, syll_bi, syll_ctx, syll_tri, syll_tri_ctx);
        let suf_logp = -((ko_suffixes.len().max(1)) as f32).ln();

        Ok(Self {
            model_name,
            model_version,
            ko_lm,
            en_lm,
            ko_foreign_uni_lp,
            en_foreign_uni_lp,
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
            user_guard: FastMap::default(),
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
        self.user_guard.clear();
        for line in content.lines() {
            let parts: Vec<&str> = line.split('\t').collect();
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
        Ok(self.user_guard.len())
    }

    /// 모델 교체 때 배운 단어를 넘겨받는다.
    pub fn take_personal(&mut self, old: &mut Self) {
        self.user_guard = std::mem::take(&mut old.user_guard);
    }

    pub fn save_personal<P: AsRef<Path>>(&self, path: P) -> io::Result<()> {
        let path = path.as_ref();
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let tmp = path.with_extension("tsv.tmp");
        let mut f = File::create(&tmp)?;
        let mut items: Vec<(&String, &(u16, u16))> = self.user_guard.iter().collect();
        items.sort_by(|a, b| a.0.cmp(b.0));
        for (k, &(ko, en)) in items {
            writeln!(f, "GUARD\t{}\t{}\t{}", k, ko, en)?;
        }
        f.flush()?;
        drop(f);
        fs::rename(&tmp, path)?;
        Ok(())
    }

    pub fn personal_entry_count(&self) -> usize {
        self.user_guard.len()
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
        out
    }

    pub fn remove_personal_word(&mut self, key: &str) -> bool {
        self.user_guard.remove(&key.to_ascii_lowercase()).is_some()
    }

    pub fn clear_personal(&mut self) {
        self.user_guard.clear();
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

    fn ko_lm_logp(&self, word: &str, tok_keys: &str, viols: usize) -> f32 {
        if viols > 0 {
            return self.ko_lm.seq_logp(tok_keys.as_bytes()) - LN_2;
        }
        let vlp = self.morph_vocab_logp(word);
        let slp = self.syll_lm.seq_logp(word);
        logaddexp(vlp, slp) - LN_2
    }

    #[inline]
    fn foreign_logp(&self, is_ko: bool, mut ctx: Ctx4, pend: u8) -> (f32, Ctx4) {
        let (lm, uni_lp) = if is_ko {
            (&self.ko_lm, self.ko_foreign_uni_lp)
        } else {
            (&self.en_lm, self.en_foreign_uni_lp)
        };
        let mut s = 0.0f32;
        if pend == 2 {
            s += lm.logp(b' ', ctx);
            ctx = ctx.push(b' ');
        }
        s += lm.logp(b'#', ctx) - uni_lp + self.beta;
        (s, ctx.push(b'#'))
    }

    fn token_boundary_score_a(&self, lab: u8, tok_keys: &str, attached: bool) -> f32 {
        if tok_keys.is_empty() {
            return 0.0;
        }
        if lab == 1 {
            // KO
            let low = tok_keys.to_ascii_lowercase();
            if self.slang_keys.contains_key(&low) {
                return 3.2;
            }
            let (text, viols) = keys_to_hangul(tok_keys);
            if !viols.is_empty() {
                return if is_slang_jamo(&text) {
                    0.5
                } else {
                    -5.5 * viols.len() as f32
                };
            }
            if let Some(vlp) = self.ko_vocab.get(&text) {
                return (5.6 + 0.22 * vlp).clamp(2.0, 3.6);
            }
            if self.morph_vocab_logp(&text) > f32::NEG_INFINITY {
                return 2.2;
            }
            if self.ko_suffixes.contains(&text) {
                return 2.0;
            }
            // 미등재 한글 토큰이 음절 언어모델(SyllableLm) 기준으로 비정상적으로 희귀하면
            // (예: '이거햣', '챠매', '댜야', '직둣미' 같은 영문 오해석) 완만한 페널티 부여
            let n_ch = text.chars().count();
            if n_ch >= 1 {
                let avg_syl = self.syll_lm.seq_logp(&text) / (n_ch as f32 + 1.0);
                if avg_syl < -7.5 {
                    return ((avg_syl + 7.5) * 1.4).max(-6.5);
                }
            }
            0.0
        } else {
            // EN
            let b = tok_keys.as_bytes();
            if b.len() == 1 {
                let low_b = b[0].to_ascii_lowercase();
                if attached || (low_b != b'a' && low_b != b'i') {
                    return -14.0;
                }
                return 1.2;
            }
            let is_upper = b.len() >= 2 && b.iter().all(|c| c.is_ascii_uppercase());
            if !is_clean_en_case(tok_keys) {
                return -3.5;
            }
            let low = tok_keys.to_ascii_lowercase();
            if let Some(elp) = self.en_vocab.get(&low) {
                if b.len() == 2 && b[0].is_ascii_uppercase() && b[1].is_ascii_lowercase() {
                    return 0.5;
                }
                let mut bonus = (5.6 + 0.25 * elp).clamp(2.0, 4.2);
                if attached && b.len() >= 3 {
                    bonus += 2.2;
                } else if attached && b.len() == 2 {
                    bonus -= 3.5;
                }
                return bonus;
            }
            if is_upper {
                return if attached { 3.6 } else { 2.8 };
            }
            if b.len() <= 2 {
                return -3.5;
            }
            0.0
        }
    }

    /// Stage 1: 창 위 언어 분할 + 깨진 스페이스 병합.
    pub fn segment_window(&self, raw_keys: &str, init_mode: Option<Mode>) -> Vec<(SegKind, String)> {
        self.segment_window_scored(raw_keys, init_mode, 40, true).0
    }

    fn segment_window_scored(
        &self,
        raw_keys: &str,
        init_mode: Option<Mode>,
        beam: usize,
        allow_space_merge: bool,
    ) -> (Vec<(SegKind, String)>, f32) {
        if raw_keys.is_empty() {
            return (Vec::new(), 0.0);
        }
        if raw_keys.len() < 2 {
            let k = match init_mode {
                Some(Mode::Korean) => SegKind::Ko,
                _ => SegKind::En,
            };
            return (vec![(k, raw_keys.to_string())], 0.0);
        }

        // 1-0) 깨진 스페이스 병합 ('하짐 ㅏㄴ' -> '하지만')
        // 주의: on_word_end(이미 앞 단어가 확정된 실시간 입력)에서는 앞 단어를 중복 출력하지 않도록 비활성화.
        let merged_storage: String;
        let keys: &str = if allow_space_merge && raw_keys.contains(' ') {
            let mut merged: Vec<String> = Vec::new();
            for part in raw_keys.split(' ') {
                if let Some(prev) = merged.last_mut() {
                    if !prev.is_empty()
                        && !part.is_empty()
                        && prev.bytes().all(|b| b.is_ascii_alphabetic())
                        && part.bytes().all(|b| b.is_ascii_alphabetic())
                    {
                        let (nt, v_nxt) = keys_to_hangul(part);
                        if !v_nxt.is_empty() && !is_slang_jamo(&nt) {
                            let mut comb = String::with_capacity(prev.len() + part.len());
                            comb.push_str(prev);
                            comb.push_str(part);
                            let (ct, vc) = keys_to_hangul(&comb);
                            if vc.is_empty() && self.morph_vocab_logp(&ct) > f32::NEG_INFINITY {
                                *prev = comb;
                                continue;
                            }
                        }
                    }
                }
                merged.push(part.to_string());
            }
            merged_storage = merged.join(" ");
            &merged_storage
        } else {
            raw_keys
        };

        let kb = keys.as_bytes();
        let n = kb.len();
        let init_lab: u8 = match init_mode {
            Some(Mode::Korean) => 1,
            Some(Mode::English) => 2,
            None => 0,
        };
        let beam_cap = beam.max(8);

        let mut cur_bucket: FastMap<BeamState, BeamHyp> =
            FastMap::with_capacity_and_hasher(64, Default::default());
        let start = BeamHyp {
            score: 0.0,
            cur: 0,
            ko_ctx: Ctx4::bos(),
            ko_used: false,
            ko_pend: 0,
            en_ctx: Ctx4::bos(),
            en_used: false,
            en_pend: 0,
            prev_key: b' ',
            tok: String::new(),
            att_l: false,
            labels: Vec::with_capacity(n),
        };
        cur_bucket.insert(
            BeamState {
                cur: 0,
                ko_ctx: Ctx4::bos(),
                en_ctx: Ctx4::bos(),
                ko_pend: 0,
                en_pend: 0,
                prev_key: b' ',
                att_l: false,
            },
            start,
        );

        let mut next_bucket: FastMap<BeamState, BeamHyp> =
            FastMap::with_capacity_and_hasher(128, Default::default());

        for &x in kb {
            let mut hyps: Vec<BeamHyp> = cur_bucket.drain().map(|(_, h)| h).collect();
            hyps.sort_by(|a, b| b.score.total_cmp(&a.score));
            hyps.truncate(beam_cap);

            next_bucket.clear();
            for h in &hyps {
                for lab in [1u8, 2u8] {
                    let is_ko = lab == 1;
                    let mut s = h.score;
                    let mut new_tok = String::new();
                    let new_att_l: bool;
                    if x == b' ' {
                        if h.cur != 0 && !h.tok.is_empty() {
                            s += self.token_boundary_score_a(h.cur, &h.tok, h.att_l);
                        }
                        new_att_l = false;
                    } else if h.cur != 0 && h.cur != lab {
                        if !h.tok.is_empty() {
                            s += self.token_boundary_score_a(h.cur, &h.tok, true);
                        }
                        new_tok.push(x as char);
                        new_att_l = h.prev_key != b' ';
                    } else {
                        new_tok.reserve(h.tok.len() + 1);
                        new_tok.push_str(&h.tok);
                        new_tok.push(x as char);
                        new_att_l = h.att_l;
                    }

                    let mut ko_ctx = h.ko_ctx;
                    let mut ko_used = h.ko_used;
                    let mut ko_pend = h.ko_pend;
                    let mut en_ctx = h.en_ctx;
                    let mut en_used = h.en_used;
                    let mut en_pend = h.en_pend;

                    if is_ko {
                        if ko_pend != 0 {
                            let (d, nc) = self.foreign_logp(true, ko_ctx, ko_pend);
                            s += d;
                            ko_ctx = nc;
                        }
                        let sym = pack_sym(true, x);
                        s += self.ko_lm.logp(sym, ko_ctx);
                        ko_ctx = ko_ctx.push(sym);
                        ko_used = true;
                        ko_pend = 0;
                        if en_pend == 0 {
                            en_pend = if h.cur == 2 && h.prev_key != b' ' && x != b' ' {
                                2
                            } else {
                                1
                            };
                        }
                    } else {
                        if en_pend != 0 {
                            let (d, nc) = self.foreign_logp(false, en_ctx, en_pend);
                            s += d;
                            en_ctx = nc;
                        }
                        let sym = pack_sym(false, x);
                        s += self.en_lm.logp(sym, en_ctx);
                        en_ctx = en_ctx.push(sym);
                        en_used = true;
                        en_pend = 0;
                        if ko_pend == 0 {
                            ko_pend = if h.cur == 1 && h.prev_key != b' ' && x != b' ' {
                                2
                            } else {
                                1
                            };
                        }
                    }

                    if init_lab != 0 && x != b' ' && lab == init_lab {
                        s += self.mode_bias;
                    }

                    let st = BeamState {
                        cur: lab,
                        ko_ctx,
                        en_ctx,
                        ko_pend,
                        en_pend,
                        prev_key: x,
                        att_l: new_att_l,
                    };
                    let replace = match next_bucket.get(&st) {
                        Some(prev) => s > prev.score,
                        None => true,
                    };
                    if replace {
                        let mut labels = Vec::with_capacity(h.labels.len() + 1);
                        labels.extend_from_slice(&h.labels);
                        labels.push(lab);
                        next_bucket.insert(
                            st,
                            BeamHyp {
                                score: s,
                                cur: lab,
                                ko_ctx,
                                ko_used,
                                ko_pend,
                                en_ctx,
                                en_used,
                                en_pend,
                                prev_key: x,
                                tok: new_tok,
                                att_l: new_att_l,
                                labels,
                            },
                        );
                    }
                }
            }
            std::mem::swap(&mut cur_bucket, &mut next_bucket);
        }

        let mut best_s = f32::NEG_INFINITY;
        let mut best_labs: Vec<u8> = Vec::new();
        let mut keep_s = f32::NEG_INFINITY;

        for (_, h) in cur_bucket {
            let mut s = h.score;
            if h.cur != 0 && !h.tok.is_empty() {
                s += self.token_boundary_score_a(h.cur, &h.tok, h.att_l);
            }
            if h.ko_used {
                let mut ctx = h.ko_ctx;
                if h.ko_pend != 0 {
                    let (d, nc) = self.foreign_logp(true, ctx, h.ko_pend);
                    s += d;
                    ctx = nc;
                }
                s += self.ko_lm.logp(b'$', ctx);
            }
            if h.en_used {
                let mut ctx = h.en_ctx;
                if h.en_pend != 0 {
                    let (d, nc) = self.foreign_logp(false, ctx, h.en_pend);
                    s += d;
                    ctx = nc;
                }
                s += self.en_lm.logp(b'$', ctx);
            }
            if init_lab != 0
                && h.labels
                    .iter()
                    .zip(kb.iter())
                    .all(|(&l, &k)| k == b' ' || l == init_lab)
                && s > keep_s
            {
                keep_s = s;
            }
            if s > best_s {
                best_s = s;
                best_labs = h.labels;
            }
        }

        if init_lab != 0 && keep_s > f32::NEG_INFINITY {
            let is_all_init = best_labs
                .iter()
                .zip(kb.iter())
                .all(|(&l, &k)| k == b' ' || l == init_lab);
            if !is_all_init {
                let p_vs_keep = 1.0 / (1.0 + (keep_s - best_s).clamp(-40.0, 40.0).exp());
                if p_vs_keep < self.tau_switch {
                    best_labs.fill(init_lab);
                    best_s = keep_s;
                }
            }
        }

        let mut segs: Vec<(SegKind, String)> = Vec::new();
        let mut i = 0usize;
        while i < n {
            if kb[i] == b' ' {
                segs.push((SegKind::Space, " ".to_string()));
                i += 1;
                continue;
            }
            // 공백 없는 단일 어절 전체가 en_vocab에 등재된 4자+ 정상 영단어(예: cargo, mango, logo)이면
            // car+해 처럼 EN+KO로 쪼개지 않고 영단어 원형 유지
            let mut tok_end = i;
            while tok_end < n && kb[tok_end] != b' ' {
                tok_end += 1;
            }
            let full_tok = &keys[i..tok_end];
            let has_en = best_labs[i..tok_end].contains(&2);
            let has_ko = best_labs[i..tok_end].contains(&1);
            if has_en && has_ko {
                if full_tok.len() >= 4
                    && is_clean_en_case(full_tok)
                    && self.en_vocab.contains_key(&full_tok.to_ascii_lowercase())
                {
                    segs.push((SegKind::En, full_tok.to_string()));
                    i = tok_end;
                    continue;
                }
                // 대칭 가드: 공백 없는 단일 어절 전체가 ko_vocab에 등재된 2음절+ 정상 한글 단어
                // (예: 양손=didths, 양말=didakf)이면 did+손 처럼 EN+KO로 쪼개지 않고 한글 원형 유지
                let (full_ko, full_viols) = keys_to_hangul(full_tok);
                if full_viols.is_empty()
                    && full_ko.chars().count() >= 2
                    && self.ko_vocab.contains_key(&full_ko)
                {
                    segs.push((SegKind::Ko, full_tok.to_string()));
                    i = tok_end;
                    continue;
                }
            }
            while i < tok_end {
                let lab = best_labs[i];
                let mut j = i + 1;
                while j < tok_end && best_labs[j] == lab {
                    j += 1;
                }
                let kind = if lab == 1 { SegKind::Ko } else { SegKind::En };
                segs.push((kind, keys[i..j].to_string()));
                i = j;
            }
        }
        (segs, best_s)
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

    #[inline]
    fn score_s2(&self, feats: &[f32; NUM_S2_FEATURES]) -> f32 {
        let mut s = 0.0f32;
        for i in 0..NUM_S2_FEATURES {
            s += self.s2_weights[i] * feats[i];
        }
        s
    }

    pub fn correct_ko_token(&self, tok_keys: &str) -> String {
        let low = tok_keys.to_ascii_lowercase();
        if let Some(sl) = self.slang_keys.get(&low) {
            return sl.clone();
        }
        let (raw_text, raw_viols) = keys_to_hangul(tok_keys);
        if raw_viols.is_empty() && (self.ko_vocab.contains_key(&raw_text) || is_slang_jamo(&raw_text))
        {
            return raw_text;
        }
        if !(2..=22).contains(&tok_keys.len()) {
            return raw_text;
        }
        if let Some(last_ch) = raw_text.chars().last() {
            if is_trailing_emo_jamo(last_ch) && raw_text.chars().count() >= 2 {
                let prefix = &raw_text[..raw_text.len() - last_ch.len_utf8()];
                if self.ko_vocab.contains_key(prefix)
                    || self.morph_vocab_logp(prefix) > f32::NEG_INFINITY
                {
                    return raw_text;
                }
            }
        }

        let mut by_text: FastMap<String, (f32, f32)> =
            FastMap::with_capacity_and_hasher(32, Default::default()); // text -> (score, ed_sum)

        let mut add = |cand_text: String, cand_keys: &str, viols: usize, ed: [f32; 4], is_keep: bool| -> f32 {
            if viols > 0 && !is_keep {
                return f32::NEG_INFINITY;
            }
            let feats = [
                self.ko_lm_logp(&cand_text, cand_keys, viols),
                viols as f32,
                ed[0],
                ed[1],
                ed[2],
                ed[3],
                if is_keep { 1.0 } else { 0.0 },
            ];
            let sc = self.score_s2(&feats);
            let ed_sum = ed[0] + ed[1] + ed[2] + ed[3];
            match by_text.get(&cand_text) {
                Some(&(prev_s, prev_ed)) if prev_ed < ed_sum || (prev_ed == ed_sum && prev_s >= sc) => {}
                _ => {
                    by_text.insert(cand_text, (sc, ed_sum));
                }
            }
            sc
        };

        let keep_s = add(raw_text.clone(), tok_keys, raw_viols.len(), [0.0; 4], true);

        let mut seen_k: FastSet<Vec<u8>> = FastSet::with_capacity_and_hasher(64, Default::default());
        seen_k.insert(tok_keys.as_bytes().to_vec());

        let mut step1_seeds: Vec<(Vec<u8>, [f32; 4])> = Vec::new();
        for (nk_b, ed) in Self::one_step_pure3(tok_keys.as_bytes()) {
            if !seen_k.insert(nk_b.clone()) {
                continue;
            }
            if let Ok(nk) = std::str::from_utf8(&nk_b) {
                let (t, v) = keys_to_hangul(nk);
                if v.is_empty() {
                    add(t, nk, 0, ed, false);
                }
                if ed[0] > 0.0 || ed[3] > 0.0 || v.len() < raw_viols.len() {
                    step1_seeds.push((nk_b, ed));
                }
            }
        }

        // 2-edit pure3 (최대 12개 시드, 사전/형태소 등재어만)
        for (k1, ed1) in step1_seeds.iter().take(12) {
            for (nk2_b, ed2) in Self::one_step_pure3(k1) {
                if !seen_k.insert(nk2_b.clone()) {
                    continue;
                }
                if let Ok(nk2) = std::str::from_utf8(&nk2_b) {
                    let (t2, v2) = keys_to_hangul(nk2);
                    if v2.is_empty() && self.morph_vocab_logp(&t2) > f32::NEG_INFINITY {
                        add(
                            t2,
                            nk2,
                            0,
                            [
                                ed1[0] + ed2[0],
                                ed1[1] + ed2[1],
                                ed1[2] + ed2[2],
                                ed1[3] + ed2[3],
                            ],
                            false,
                        );
                    }
                }
            }
        }

        if by_text.len() < 2 {
            return raw_text;
        }
        let mut ranked: Vec<(String, f32)> = by_text.into_iter().map(|(t, (s, _))| (t, s)).collect();
        ranked.sort_by(|a, b| b.1.total_cmp(&a.1));
        let (ref top_text, top_s) = ranked[0];
        if top_text == &raw_text {
            return raw_text;
        }
        let z: f32 = ranked
            .iter()
            .take(16)
            .map(|(_, s)| (s - top_s).max(-40.0).exp())
            .sum();
        let top_prob = 1.0 / z;
        let p_vs_keep = 1.0 / (1.0 + (keep_s - top_s).clamp(-40.0, 40.0).exp());
        if top_prob < 0.50 || p_vs_keep < self.tau_typo {
            return raw_text;
        }
        top_text.clone()
    }

    /// 완전 Stateless 창 디코딩 (Stage 1 + Joint pure3 재채점 + Stage 2).
    pub fn decode_window(
        &self,
        keys: &str,
        init_mode: Option<Mode>,
        enable_typo: bool,
    ) -> V6Result {
        self.decode_window_opts(keys, init_mode, enable_typo, true)
    }

    fn decode_window_opts(
        &self,
        keys: &str,
        init_mode: Option<Mode>,
        enable_typo: bool,
        allow_space_merge: bool,
    ) -> V6Result {
        let (mut segs, score0) =
            self.segment_window_scored(keys, init_mode, 40, allow_space_merge);
        let mut used_joint_edit = false;

        // Joint 재채점: 마지막 어절에 미등재 EN(3자+) 또는 깨진 자모 KO가 있으면
        // pure3 1-edit 후보를 Stage 1 점수로 동시 경쟁(한영 분할 + 오타 통합 판정).
        if enable_typo {
            let (prefix, last_tok) = match keys.rfind(' ') {
                Some(idx) => (&keys[..=idx], &keys[idx + 1..]),
                None => ("", keys),
            };
            if (3..=22).contains(&last_tok.len())
                && last_tok.bytes().all(|b| b.is_ascii_alphabetic())
            {
                let last_start = segs
                    .iter()
                    .rposition(|(k, _)| *k == SegKind::Space)
                    .map(|i| i + 1)
                    .unwrap_or(0);
                let mut needs_joint = false;
                for (kind, sk) in &segs[last_start..] {
                    match kind {
                        SegKind::En => {
                            let b = sk.as_bytes();
                            let is_upper =
                                b.len() >= 2 && b.iter().all(|c| c.is_ascii_uppercase());
                            if !is_upper
                                && !is_camel_or_pascal(sk)
                                && b.len() >= 3
                                && !self.en_vocab.contains_key(&sk.to_ascii_lowercase())
                            {
                                needs_joint = true;
                                break;
                            }
                        }
                        SegKind::Ko => {
                            let (t, v) = keys_to_hangul(sk);
                            if !v.is_empty() && !is_slang_jamo(&t) {
                                needs_joint = true;
                                break;
                            }
                        }
                        SegKind::Space => {}
                    }
                }

                if needs_joint {
                    const JOINT_EDIT_PENS: [f32; 4] = [-2.5, -4.5, -5.5, -4.5];
                    const JOINT_MARGIN: f32 = 4.5;
                    let mut best_joint_s = score0 + JOINT_MARGIN;
                    let mut seen: FastSet<Vec<u8>> =
                        FastSet::with_capacity_and_hasher(48, Default::default());
                    seen.insert(last_tok.as_bytes().to_vec());

                    for (nk_b, ed) in Self::one_step_pure3(last_tok.as_bytes()) {
                        if !seen.insert(nk_b.clone()) {
                            continue;
                        }
                        let Ok(nk) = std::str::from_utf8(&nk_b) else {
                            continue;
                        };
                        let cand_win = if prefix.is_empty() {
                            nk.to_string()
                        } else {
                            let mut s = String::with_capacity(prefix.len() + nk.len());
                            s.push_str(prefix);
                            s.push_str(nk);
                            s
                        };
                        let (c_segs, c_s1) = self.segment_window_scored(
                            &cand_win,
                            init_mode,
                            20,
                            allow_space_merge,
                        );
                        let c_last_start = c_segs
                            .iter()
                            .rposition(|(k, _)| *k == SegKind::Space)
                            .map(|i| i + 1)
                            .unwrap_or(0);
                        let mut has_broken = false;
                        let mut has_known = false;
                        for (kind, sk) in &c_segs[c_last_start..] {
                            match kind {
                                SegKind::Ko => {
                                    let (t, v) = keys_to_hangul(sk);
                                    if !v.is_empty() {
                                        has_broken = true;
                                        break;
                                    }
                                    if self.ko_vocab.contains_key(&t)
                                        || self.morph_vocab_logp(&t) > f32::NEG_INFINITY
                                        || self.ko_suffixes.contains(&t)
                                    {
                                        has_known = true;
                                    }
                                }
                                SegKind::En => {
                                    if !is_clean_en_case(sk) {
                                        has_broken = true;
                                        break;
                                    }
                                    if self.en_vocab.contains_key(&sk.to_ascii_lowercase()) {
                                        has_known = true;
                                    }
                                }
                                SegKind::Space => {}
                            }
                        }
                        if has_broken || !has_known {
                            continue;
                        }
                        let pen = JOINT_EDIT_PENS[0] * ed[0]
                            + JOINT_EDIT_PENS[1] * ed[1]
                            + JOINT_EDIT_PENS[2] * ed[2]
                            + JOINT_EDIT_PENS[3] * ed[3];
                        let js = c_s1 + pen;
                        if js > best_joint_s {
                            best_joint_s = js;
                            segs = c_segs;
                            used_joint_edit = true;
                        }
                    }
                }
            }
        }

        let last_word_start = segs
            .iter()
            .rposition(|(k, _)| *k == SegKind::Space)
            .map(|i| i + 1)
            .unwrap_or(0);
        let mut out = String::with_capacity(keys.len() * 2);
        let mut last_mode = init_mode.unwrap_or(Mode::Korean);
        for (idx, (kind, sk)) in segs.iter().enumerate() {
            match kind {
                SegKind::Space => out.push(' '),
                SegKind::En => {
                    out.push_str(sk);
                    last_mode = Mode::English;
                }
                SegKind::Ko => {
                    let skip_s2 = used_joint_edit && idx >= last_word_start;
                    if enable_typo && !skip_s2 {
                        out.push_str(&self.correct_ko_token(sk));
                    } else {
                        let low = sk.to_ascii_lowercase();
                        if let Some(sl) = self.slang_keys.get(&low) {
                            out.push_str(sl);
                        } else {
                            out.push_str(&keys_to_hangul(sk).0);
                        }
                    }
                    last_mode = Mode::Korean;
                }
            }
        }
        let keep_text = match init_mode {
            Some(Mode::Korean) => keys
                .split(' ')
                .map(|w| if w.is_empty() { String::new() } else { keys_to_hangul(w).0 })
                .collect::<Vec<_>>()
                .join(" "),
            Some(Mode::English) => keys.to_string(),
            None => String::new(),
        };
        let changed = init_mode.is_some() && out != keep_text;
        V6Result {
            text: out,
            final_mode: last_mode,
            changed,
            segments: segs,
        }
    }

    fn keys_string(keys: &[KeyStroke]) -> String {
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
        if ctx.keys.len() < 2 || ctx.keys.len() > 40 {
            return None;
        }
        let cur_keys = Self::keys_string(ctx.keys);
        // snake_case / kebab-case 식별자 처리 (예: user_id, orot_daemon, auto-switch)
        if cur_keys.contains('_') || cur_keys.contains('-') {
            if cur_keys
                .bytes()
                .all(|b| b.is_ascii_alphabetic() || b == b'_' || b == b'-')
            {
                let has_underscore = cur_keys.contains('_');
                let mut part_cnt = 0usize;
                let mut en_cnt = 0usize;
                for part in cur_keys.split(|c| c == '_' || c == '-') {
                    if part.len() < 2 {
                        continue;
                    }
                    part_cnt += 1;
                    let r = self.decode_window(part, Some(ctx.mode), false);
                    if r.final_mode == Mode::English {
                        en_cnt += 1;
                    }
                }
                let is_en_ident = (part_cnt > 0 && en_cnt == part_cnt)
                    || (has_underscore && en_cnt >= 1);
                if is_en_ident && ctx.mode == Mode::Korean && !self.is_guarded(&cur_keys, ctx.mode) {
                    return Some(Suggestion {
                        text: cur_keys,
                        mode: Mode::English,
                        reason: SuggestionReason::AutoLangSwitch,
                        score: 1.0,
                        breakdown: ScoreBreakdown {
                            detail: "OrotV6(ident)".to_string(),
                            ..Default::default()
                        },
                    });
                }
            }
            return None;
        }
        if !cur_keys.bytes().all(|b| b.is_ascii_alphabetic() || b == b' ') {
            return None;
        }
        // 사용자가 이전에 되돌린 (keys, mode) 조합은 반복 오탐 방지를 위해 즉시 원문 유지
        if self.is_guarded(&cur_keys, ctx.mode) {
            return None;
        }

        // 최근 확정 어절(최대 2개)을 왼쪽 창 문맥으로 합쳐 디코딩한 뒤 마지막 어절 결과만 추출
        let mut window = String::with_capacity(48);
        let mut prefix_tokens = 0usize;
        let start_pw = ctx.prev_words.len().saturating_sub(2);
        for pw in &ctx.prev_words[start_pw..] {
            let pk = match pw.mode {
                Mode::Korean => text_to_keys(&pw.text),
                Mode::English => pw.text.clone(),
            };
            if !pk.is_empty()
                && pk.bytes().all(|b| b.is_ascii_alphabetic())
                && window.len() + pk.len() + 1 + cur_keys.len() <= 44
            {
                if !window.is_empty() {
                    window.push(' ');
                }
                window.push_str(&pk);
                prefix_tokens += 1;
            }
        }
        if !window.is_empty() {
            window.push(' ');
        }
        window.push_str(&cur_keys);

        // 이미 확정된 앞 어절(prev_words)과 현재 어절을 병합하면 앞 어절이 중복 출력되므로
        // on_word_end에서는 깨진 스페이스 병합을 끄고(allow_space_merge = false) 어절 경계를 보존한다.
        let res = self.decode_window_opts(&window, Some(ctx.mode), true, false);
        if prefix_tokens > 0 && res.text.matches(' ').count() != prefix_tokens {
            return None;
        }
        let final_tok = if prefix_tokens > 0 {
            res.text.rsplit(' ').next().unwrap_or(&res.text).to_string()
        } else {
            res.text.clone()
        };

        let keep_tok = match ctx.mode {
            Mode::Korean => keys_to_hangul(&cur_keys).0,
            Mode::English => cur_keys.clone(),
        };
        if final_tok == keep_tok {
            return None;
        }
        // 마지막 어절의 구간 수 확인
        let mut last_word_segs = 0usize;
        for (k, _) in res.segments.iter().rev() {
            if *k == SegKind::Space {
                break;
            }
            last_word_segs += 1;
        }
        // 사용자가 직접 한영키를 누른 직후에는 단순 언어 뒤집기(1구간)만 금지
        // (섞어쓰기 'git에서'/'pr을' 및 오타 수정은 허용)
        if ctx.manual_switch && last_word_segs <= 1 && res.final_mode != ctx.mode {
            return None;
        }
        let reason = if last_word_segs > 1 {
            SuggestionReason::MixedLang
        } else if res.final_mode != ctx.mode {
            SuggestionReason::AutoLangSwitch
        } else {
            SuggestionReason::TypoCorrection
        };
        Some(Suggestion {
            text: final_tok,
            mode: res.final_mode,
            reason,
            score: 1.0,
            breakdown: ScoreBreakdown {
                detail: format!("OrotV6({} segs)", last_word_segs),
                ..Default::default()
            },
        })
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
            Feedback::Accepted { .. } => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::AppProfile;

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
}

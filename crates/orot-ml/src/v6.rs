//! 오롯(Orot) v6 — 모델 파일과 언어 모델 (키 5-gram, 음절, 어휘). 해석 탐색은 [`word`]에 있다.

pub mod bayes;
pub mod ds_lab;
pub mod pure_stream;
pub mod stream_beam;
mod user;
pub mod word;
pub use bayes::{DecodeMode, MbrConfig};

use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::Arc;

use crate::channel::{hand_code, key_geom};
use crate::context_lm::ContextLm;
use crate::hangul::{choseong_to_keys, keys_to_hangul, shift_pair, text_to_keys};
use crate::ja_pack::JaPack;
use crate::lang_pack::{logaddexp, FastMap, FastSet, LN_2};
use crate::zh_pack::ZhPack;
use crate::syllable::{SyllableLm, SyllableRows};
use crate::mmap_store::{
    checksum, GramTable, MappedBuf, VocabTable, OROT3_HEADER_SIZE, OROT3_MAGIC, OROT3_SECTIONS, OROT3_VERSION,
    SEC_BAYES, SEC_CTX_LM, SEC_EN_GRAMS, SEC_EN_VOCAB, SEC_KO_CLASS, SEC_KO_GRAMS, SEC_KO_VOCAB, SEC_META, SEC_SYLL,
};
use crate::opack::{
    decode_graph_bundle, encode_graph_bundle, OpackFile, PackDescriptor, OPACK_BAYES, OPACK_CLASS,
    OPACK_CTX_LM, OPACK_EXTRA, OPACK_GRAMS, OPACK_META, OPACK_SECTIONS, OPACK_SYLL, OPACK_VOCAB,
    TAG_BRIDGE, TAG_PCHAN, TAG_SWALPHA, TAG_UNITIG,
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
pub fn pack_key5_gram(bytes: &[u8]) -> u32 {
    pack_key5(bytes)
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

/// FNV-1a 64-bit 해시 기반 어휘 사전 (orot/2 Owned FastMap 또는 orot/3 Zero-Copy mmap 정렬 표).
enum CompactVocab {
    Owned(FastMap<u64, f32>),
    Mapped(VocabTable),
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

    fn remove_entries(&mut self, remove: &[u64]) -> io::Result<()> {
        if remove.is_empty() {
            return Ok(());
        }
        match self {
            Self::Owned(map) => {
                for h in remove {
                    map.remove(h);
                }
            }
            Self::Mapped(tbl) => {
                let bytes = tbl.filter_out_bytes(remove);
                let len = bytes.len();
                let buf = Arc::new(MappedBuf::from_vec(bytes));
                *tbl = VocabTable::from_mapped(buf, 0, len)?;
            }
        }
        Ok(())
    }

    fn merge_entries(&mut self, extra: &[(u64, f32)]) -> io::Result<()> {
        match self {
            Self::Owned(map) => {
                for &(h, lp) in extra {
                    let e = map.entry(h).or_insert(f32::NEG_INFINITY);
                    if lp > *e {
                        *e = lp;
                    }
                }
            }
            Self::Mapped(tbl) => {
                let bytes = tbl.merge_bytes(extra);
                let len = bytes.len();
                let buf = Arc::new(MappedBuf::from_vec(bytes));
                *tbl = VocabTable::from_mapped(buf, 0, len)?;
            }
        }
        Ok(())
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

    fn section_bytes(&self) -> std::borrow::Cow<'_, [u8]> {
        match self {
            Self::Owned(map) => {
                let entries: Vec<(u64, f32)> = map.iter().map(|(&k, &v)| (k, v)).collect();
                std::borrow::Cow::Owned(VocabTable::build_bytes(&entries))
            }
            Self::Mapped(vt) => std::borrow::Cow::Borrowed(vt.bytes()),
        }
    }
}

/// Witten-Bell 키 5-gram (L1 직렬 1~2-gram + 문맥끼리 묶은 3~5-gram 표).
pub struct Key5Lm {
    ctx0: (f32, f32),
    uni: [f32; SYM_CARD],
    ctx1: [(f32, f32); SYM_CARD],
    bi: Vec<f32>,          // SYM_CARD * SYM_CARD (6 KB, L1)
    grams: GramTable,
    vocab_size: f32,
    /// 방금 계산한 값: `5-gram 30비트 << 32 | f32`. 오타 후보들은 한두 글자만 달라 같은 5-gram을 되풀이해 묻는다
    memo: Box<[AtomicU64]>,
}

const MEMO_BITS: u32 = 12;

fn new_memo() -> Box<[AtomicU64]> {
    (0..1 << MEMO_BITS).map(|_| AtomicU64::new(0)).collect()
}

impl Key5Lm {
    /// `(pack_key5한 n-gram, 횟수)`를 모두 받아 만든다.
    pub fn build_public(counts: Vec<(u32, f32)>, min_vocab: f32) -> Self {
        Self::build(counts, min_vocab)
    }

    pub fn logp_with_ctx(&self, ch: u8, ctx: [u8; 4]) -> f32 {
        self.logp(ch, Ctx4(ctx))
    }

    pub fn word_end_with_ctx(&self, ctx: [u8; 4]) -> f32 {
        self.word_end_logp(Ctx4(ctx))
    }

    /// 문맥 단위(Context-level) Stolcke KL-Divergence 프루닝:
    /// - 3-gram은 100% 보존 (상위 계층 다리 보호)
    /// - 4~5-gram은 개별 글자를 솎아내지 않고 **문맥(context) 통째로** KL-Divergence
    ///   `KL(h) = Σ_w c(h,w) * |log P(w|h) - log P(w|h')|`가 낮은 문맥만 제거해
    ///   남은 문맥의 `total` 정규화를 100% 무손실 유지한다.
    pub fn prune_by_entropy(&self, keep_ratio: f32) -> (Self, usize, usize) {
        let mut lo: Vec<(u32, f32)> = Vec::new();
        for s in 1..SYM_CARD {
            if self.uni[s] > 0.0 {
                lo.push((s as u32, self.uni[s]));
            }
        }
        for p in 1..SYM_CARD {
            for s in 1..SYM_CARD {
                let c = self.bi[p * SYM_CARD + s];
                if c > 0.0 {
                    lo.push((((p as u32) << 6) | s as u32, c));
                }
            }
        }
        let orig_hi = self.grams.to_vec();
        let orig_n = orig_hi.len();
        let target_n = ((orig_n as f32 * keep_ratio).round() as usize).clamp(1, orig_n);

        let code_to_byte = |c: u32| -> u8 {
            match c {
                1..=26 => (c as u8 - 1) + b'a',
                27 => b'Q', 28 => b'W', 29 => b'E', 30 => b'R',
                31 => b'T', 32 => b'O', 33 => b'P',
                34 => b' ', 35 => b'#', 36 => b'^', 37 => b'$',
                _ => b'?',
            }
        };

        // 문맥 키(g >> 6)별로 그룹화: 3-gram(c1==0 && c0==0)은 무조건 보존, 4~5-gram만 문맥 단위 KL 계산
        let mut keep_3g: Vec<(u32, f32)> = Vec::new();
        let mut ctx_groups: FastMap<u32, Vec<(u32, f32)>> = FastMap::default();
        for (g, cnt) in orig_hi {
            let ctx_key = g >> 6;
            let far = g >> 18;
            if far == 0 {
                keep_3g.push((g, cnt));
            } else {
                ctx_groups.entry(ctx_key).or_default().push((g, cnt));
            }
        }

        // 각 4~5-gram 문맥의 평균 정보량(KL / 엔트리 수) 계산 — 4-gram은 5-gram의 부모이므로 약간의 우선순위
        let mut ranked_ctx: Vec<(f32, bool, Vec<(u32, f32)>)> = Vec::with_capacity(ctx_groups.len());
        for (ctx_key, items) in ctx_groups {
            let c3 = ctx_key & 0x3F;
            let c2 = (ctx_key >> 6) & 0x3F;
            let c1 = (ctx_key >> 12) & 0x3F;
            let c0 = (ctx_key >> 18) & 0x3F;
            let is_5g = c0 != 0;
            let full_ctx = Ctx4([code_to_byte(c0), code_to_byte(c1), code_to_byte(c2), code_to_byte(c3)]);
            let back_ctx = if is_5g {
                Ctx4([0, code_to_byte(c1), code_to_byte(c2), code_to_byte(c3)])
            } else {
                Ctx4([0, 0, code_to_byte(c2), code_to_byte(c3)])
            };
            let mut kl = 0.0f32;
            for &(g, cnt) in &items {
                let sym = g & 0x3F;
                kl += cnt * (self.count_logp(sym, full_ctx) - self.count_logp(sym, back_ctx)).abs();
            }
            let density = kl / (items.len() as f32 + 1.0);
            ranked_ctx.push((if is_5g { density } else { density * 1.5 }, is_5g, items));
        }
        ranked_ctx.sort_unstable_by(|a, b| b.0.total_cmp(&a.0));

        lo.extend(keep_3g.iter().copied());
        let mut cur_n = keep_3g.len();
        for (_, _, items) in ranked_ctx {
            if cur_n >= target_n {
                break;
            }
            cur_n += items.len();
            lo.extend(items);
        }
        let pruned = Self::build(lo, self.vocab_size);
        let new_bytes = pruned.grams.bytes().len();
        (pruned, orig_n, new_bytes)
    }

    fn build(counts: Vec<(u32, f32)>, min_vocab: f32) -> Self {
        let mut lm = Self {
            ctx0: (0.0, 0.0),
            uni: [0.0; SYM_CARD],
            ctx1: [(0.0, 0.0); SYM_CARD],
            bi: vec![0.0; SYM_CARD * SYM_CARD],
            grams: GramTable::build(counts.iter().copied().filter(|g| g.0 >> 12 != 0).collect()),
            vocab_size: 0.0,
            memo: new_memo(),
        };
        for (g, n) in counts.into_iter().filter(|g| g.0 >> 12 == 0) {
            let (prev, cur) = ((g >> 6) as usize, (g & 0x3F) as usize);
            let ctx = if prev == 0 { &mut lm.ctx0 } else { &mut lm.ctx1[prev] };
            ctx.0 += n;
            ctx.1 += 1.0;
            if prev == 0 { lm.uni[cur] = n } else { lm.bi[prev * SYM_CARD + cur] = n }
        }
        lm.vocab_size = if lm.ctx0.1 > 0.0 { lm.ctx0.1 + 1.0 } else { min_vocab }.max(30.0);
        lm
    }

    fn is_empty(&self) -> bool {
        self.ctx0.0 <= 0.0
    }

    #[inline]
    fn logp(&self, ch: u8, ctx: Ctx4) -> f32 {
        let key = pack_key5(&ctx.0) << 6 | sym_code(ch);
        let slot = &self.memo[(key.wrapping_mul(0x9E37_79B9) >> (32 - MEMO_BITS)) as usize];
        let seen = slot.load(Relaxed);
        if (seen >> 32) as u32 == key {
            return f32::from_bits(seen as u32);
        }
        let lp = self.count_logp(sym_code(ch), ctx);
        slot.store((key as u64) << 32 | lp.to_bits() as u64, Relaxed);
        lp
    }

    fn count_logp(&self, c4: u32, ctx: Ctx4) -> f32 {
        static USE_MKN: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        let use_mkn = *USE_MKN.get_or_init(|| std::env::var("OROT_MKN").map_or(true, |v| v != "0"));
        let mut p = 1.0f32 / self.vocab_size;
        // k = 0 (unigram, L1 직렬)
        if self.ctx0.0 <= 0.0 {
            return p.max(1e-12).ln();
        }
        p = (self.uni[c4 as usize] + self.ctx0.1 * p) / (self.ctx0.0 + self.ctx0.1);

        // k = 1 (bigram, L1 직렬)
        let c3 = sym_code(ctx.0[3]) as usize;
        let (tot1, ty1) = self.ctx1[c3];
        if tot1 <= 0.0 {
            return p.max(1e-12).ln();
        }
        p = (self.bi[c3 * SYM_CARD + c4 as usize] + ty1 * p) / (tot1 + ty1);

        // k = 2..4: 문맥을 한 글자씩 늘린다. 짧은 문맥이 없으면 긴 문맥도 없다
        let [c0, c1, c2] = [ctx.0[0], ctx.0[1], ctx.0[2]].map(sym_code);
        let near = self.grams.near(c2 << 6 | c3 as u32);
        if use_mkn {
            const D1: f32 = 0.75;
            const D2: f32 = 1.00;
            const D3: f32 = 1.25;
            for far in [0, c1, c0 << 6 | c1] {
                let Some((count, total, d_sum)) = self.grams.get_mkn(near, far, c4) else { break };
                if total <= 0.0 {
                    break;
                }
                let disc = if count <= 0.0 {
                    0.0
                } else if count < 1.5 {
                    (count - D1).max(0.0)
                } else if count < 2.5 {
                    (count - D2).max(0.0)
                } else {
                    (count - D3).max(0.0)
                };
                p = (disc + d_sum * p) / total;
            }
        } else {
            for far in [0, c1, c0 << 6 | c1] {
                let Some((count, total, types)) = self.grams.get(near, far, c4) else { break };
                p = (count + types * p) / (total + types);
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
    /// 선택적 256×256 단어 클래스 문맥 표 (model_v22.orot 등). 비어 있으면 짝/끝음절만 혼합한다.
    ko_class: Vec<i8>,
    ko_class_cols: usize,
    ko_left_map: FastMap<String, usize>,
    ko_right_map: FastMap<String, usize>,
    ko_form_map: FastMap<String, usize>,
    /// 실측 키보드 오타 채널 로그오즈 (`MISS LLL`, `EXTRA d`, `NEAR bn`).
    slip_logp: FastMap<String, f32>,
    /// 47×47 물리 키 치환·도치 실측 전이행렬 (언어팩별 독립 저장, 각 17.6 KB, O(1) 조회).
    pub ko_key_matrix: crate::key_channel::KeyChannelMatrix,
    pub en_key_matrix: crate::key_channel::KeyChannelMatrix,
    /// 선택적 순수 통계 다중 차수 문맥 모델 (`OROTCTX1`, zero-copy mmap).
    context_lm: Option<Arc<ContextLm>>,
    /// 아래 다섯은 여기서 쓰지 않는다. 0.6 이하 앱도 같은 모델 파일을 받아 쓰므로 그대로 옮겨 적는다.
    s2_weights: [f32; NUM_S2_FEATURES],
    tau_switch: f32,
    tau_typo: f32,
    beta: f32,
    mode_bias: f32,
    pub word_weights: word::Feats,
    pub bayes_weights: bayes::BFeats,
    pub decode_mode: DecodeMode,
    pub mbr: MbrConfig,
    /// 방금 읽은 어절들. 스페이스 한 번에 미룰지와 무엇인지를 이어서 묻는다
    recent: std::sync::Mutex<Vec<(String, Vec<word::Hyp>)>>,
    recent_unpen: std::sync::Mutex<Vec<(String, Vec<word::Hyp>)>>,
    recent_bayes: std::sync::Mutex<Vec<(String, Vec<bayes::BHyp>)>>,
    /// 반복 오탐 방지 1단 증분 가드: `keys_lower -> (ko_guard_cnt, en_guard_cnt)`.
    /// 가중치를 건드리지 않으므로 모델 드리프트가 전혀 발생하지 않는다.
    user_guard: FastMap<String, (u16, u16)>,
    /// 사용자가 쓴 말의 횟수. 코퍼스 횟수에 합쳐 읽는다
    user: user::UserCounts,
    /// 두벌식이 아닌 자판의 글쇠열을 한글로 읽는 함수. 한국어 모델은 두벌식 글쇠로 배웠으므로 읽은 글자를 거쳐 옮긴다
    reader: Option<Reader>,
    /// 선택적 일본어 언어팩 (`ja.opack`, 제로카피 `mmap`). 존재할 때만 로드된다.
    ja_pack: Option<JaPack>,
    /// 일본어 팩별 런타임 옵션: (팩 활성화, 로마자·문장 자동 변환, 영문+일본어 조사 혼합)
    ja_enabled: bool,
    ja_auto_convert: bool,
    ja_en_particle: bool,
    /// 선택적 중국어 언어팩 (`zh.opack`, 제로카피 `mmap`). 존재할 때만 로드된다.
    zh_pack: Option<ZhPack>,
    zh_enabled: bool,
    zh_auto_convert: bool,
    /// 현재 활성화된 언어팩 목록 (`ko`, `en`, 선택적 `ja`, `zh` 등)
    packs: Vec<PackDescriptor>,
    /// 차기 순수 3-계층 그래프 언어팩 테이블 (`OPACK_EXTRA` `GRPH1` 번들에서 자동 로드).
    pub(crate) ko_unitig: Option<Arc<ds_lab::UnitigGraph>>,
    pub(crate) en_unitig: Option<Arc<ds_lab::UnitigGraph>>,
    pub(crate) ko_bridge: Option<Arc<ds_lab::BridgeGraph>>,
    pub(crate) ko_pure_ch: Option<Arc<pure_stream::PureChannel>>,
    pub(crate) en_pure_ch: Option<Arc<pure_stream::PureChannel>>,
    pub(crate) ko_sw_alpha: Option<Arc<FastMap<String, f32>>>,
}

pub type Reader = fn(&str) -> String;

const MAX_USER_GUARD_ENTRIES: usize = 2_048;

impl V6Decoder {
    pub fn ko_key5(&self) -> &Key5Lm {
        &self.ko_lm
    }

    pub fn prune_key5_inplace(&mut self, keep_ratio: f32) -> (usize, usize) {
        let (ko_p, _, ko_b) = self.ko_lm.prune_by_entropy(keep_ratio);
        let (en_p, _, en_b) = self.en_lm.prune_by_entropy(keep_ratio);
        self.ko_lm = ko_p;
        self.en_lm = en_p;
        (ko_b, en_b)
    }

    /// 차기 순수 3-계층 그래프 테이블을 랭팩 저장용으로 장착한다.
    pub fn set_pure_graph_tables(
        &mut self,
        ko_unitig: Option<ds_lab::UnitigGraph>,
        en_unitig: Option<ds_lab::UnitigGraph>,
        ko_bridge: Option<ds_lab::BridgeGraph>,
        ko_pure_ch: Option<pure_stream::PureChannel>,
        en_pure_ch: Option<pure_stream::PureChannel>,
        ko_sw_alpha: Option<FastMap<String, f32>>,
    ) {
        self.ko_unitig = ko_unitig.map(Arc::new);
        self.en_unitig = en_unitig.map(Arc::new);
        self.ko_bridge = ko_bridge.map(Arc::new);
        self.ko_pure_ch = ko_pure_ch.map(Arc::new);
        self.en_pure_ch = en_pure_ch.map(Arc::new);
        self.ko_sw_alpha = ko_sw_alpha.map(Arc::new);
    }

    pub fn has_pure_graph_pack(&self) -> bool {
        self.ko_unitig.is_some() || self.ko_bridge.is_some()
    }

    pub fn load_from_path<P: AsRef<Path>>(path: P) -> io::Result<Self> {
        let p = path.as_ref();
        if p.is_dir() {
            return Self::from_pack_dir(p);
        }
        let mut probe = [0u8; 8];
        {
            let mut f = File::open(p)?;
            if f.read_exact(&mut probe).is_ok() && &probe == OROT3_MAGIC {
                let mapped = Arc::new(MappedBuf::map_file(p)?);
                return Self::from_mapped_orot3(mapped);
            }
        }
        let file = File::open(p)?;
        Self::load_from_reader(BufReader::new(file))
    }

    pub fn active_packs(&self) -> &[PackDescriptor] {
        &self.packs
    }

    /// 디렉토리에서 선택된 언어팩(`ko.opack`, `en.opack`, 선택적 `ja.opack`)을 독립 `mmap`으로 올려 디코더를 구성한다.
    pub fn from_pack_dir<P: AsRef<Path>>(dir: P) -> io::Result<Self> {
        let dir = dir.as_ref();
        let ko = dir.join("ko.opack");
        let en = dir.join("en.opack");
        if !ko.is_file() || !en.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!("missing ko.opack or en.opack in {}", dir.display()),
            ));
        }
        let mut paths = vec![ko, en];
        for extra in ["ja.opack", "zh.opack"] {
            let p = dir.join(extra);
            if p.is_file() {
                paths.push(p);
            }
        }
        Self::from_opacks(&paths)
    }

    pub fn ja_pack(&self) -> Option<&JaPack> {
        self.ja_enabled.then_some(self.ja_pack.as_ref()).flatten()
    }

    pub fn zh_pack(&self) -> Option<&ZhPack> {
        self.zh_enabled.then_some(self.zh_pack.as_ref()).flatten()
    }

    /// 일본어 언어팩별 런타임 옵션을 갱신한다 (재시작 없이 즉시 반영).
    pub fn set_ja_options(&mut self, enabled: bool, auto_convert: bool, en_particle: bool) {
        self.ja_enabled = enabled;
        self.ja_auto_convert = auto_convert;
        self.ja_en_particle = en_particle;
        if let Ok(mut c) = self.recent_bayes.lock() {
            c.clear();
        }
    }

    /// 중국어 언어팩별 런타임 옵션을 갱신한다 (재시작 없이 즉시 반영).
    pub fn set_zh_options(&mut self, enabled: bool, auto_convert: bool) {
        self.zh_enabled = enabled;
        self.zh_auto_convert = auto_convert;
        if let Ok(mut c) = self.recent_bayes.lock() {
            c.clear();
        }
    }

    /// 일본어 언어팩이 활성화되어 있을 때 히라가나 또는 로마자 입력의 한자/가타카나/히라가나 후보를 반환한다.
    pub fn ja_candidates(&self, input: &str) -> Vec<(String, &'static str)> {
        self.ja_pack().map_or_else(Vec::new, |ja| ja.candidates_for(input))
    }

    /// 중국어 언어팩이 활성화되어 있을 때 병음 입력의 간체자 후보를 반환한다.
    pub fn zh_candidates(&self, input: &str) -> Vec<(String, &'static str)> {
        self.zh_pack().map_or_else(Vec::new, |zh| zh.candidates_for(input))
    }

    /// 지정된 `.opack` 파일 목록을 각각 독립 `mmap`으로 올려 디코더를 구성한다.
    pub fn from_opacks<P: AsRef<Path>>(paths: &[P]) -> io::Result<Self> {
        let mut files = Vec::with_capacity(paths.len());
        for p in paths {
            files.push(OpackFile::map_file(p)?);
        }
        Self::from_opack_files(&files)
    }

    /// 이미 매핑된 `OpackFile` 슬라이스로부터 디코더를 제로카피로 구성한다.
    pub fn from_opack_files(files: &[OpackFile]) -> io::Result<Self> {
        let ko_pack = files
            .iter()
            .find(|f| f.lang_id() == "ko")
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "missing 'ko' opack"))?;
        let en_pack = files
            .iter()
            .find(|f| f.lang_id() == "en")
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "missing 'en' opack"))?;

        let read_u32 = |buf: &[u8], c: &mut usize| -> io::Result<u32> {
            if *c + 4 > buf.len() {
                return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "opack eof"));
            }
            let v = u32::from_le_bytes(buf[*c..*c + 4].try_into().unwrap());
            *c += 4;
            Ok(v)
        };
        let read_f32 = |buf: &[u8], c: &mut usize| -> io::Result<f32> { Ok(f32::from_bits(read_u32(buf, c)?)) };
        let read_str = |buf: &[u8], c: &mut usize| -> io::Result<String> {
            let n = read_u32(buf, c)? as usize;
            if *c + n > buf.len() {
                return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "opack str eof"));
            }
            let s = std::str::from_utf8(&buf[*c..*c + n])
                .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "opack utf8"))?
                .to_string();
            *c += n;
            Ok(s)
        };
        let read_key5 = |pack: &OpackFile, meta: &[u8], c: &mut usize| -> io::Result<Key5Lm> {
            let ctx0 = (read_f32(meta, c)?, read_f32(meta, c)?);
            let vocab_size = read_f32(meta, c)?;
            let mut uni = [0.0f32; SYM_CARD];
            for x in &mut uni {
                *x = read_f32(meta, c)?;
            }
            let mut ctx1 = [(0.0f32, 0.0f32); SYM_CARD];
            for x in &mut ctx1 {
                *x = (read_f32(meta, c)?, read_f32(meta, c)?);
            }
            let mut bi = vec![0.0f32; SYM_CARD * SYM_CARD];
            for x in &mut bi {
                *x = read_f32(meta, c)?;
            }
            let (off, len) = pack.section_range(OPACK_GRAMS);
            let grams = GramTable::from_mapped(Arc::clone(pack.buf()), off, len)?;
            Ok(Key5Lm { ctx0, uni, ctx1, bi, grams, vocab_size, memo: new_memo() })
        };

        // 1) KO 팩 디코딩
        let kmeta = ko_pack.section_bytes(OPACK_META);
        let mut kc = 0usize;
        let model_name = read_str(kmeta, &mut kc)?;
        let model_version = read_str(kmeta, &mut kc)?;
        let tau_switch = read_f32(kmeta, &mut kc)?;
        let tau_typo = read_f32(kmeta, &mut kc)?;
        let beta = read_f32(kmeta, &mut kc)?;
        let mode_bias = read_f32(kmeta, &mut kc)?;
        let mut s2_weights = DEFAULT_S2_WEIGHTS;
        for w in &mut s2_weights {
            *w = read_f32(kmeta, &mut kc)?;
        }
        let n_sufs = read_u32(kmeta, &mut kc)? as usize;
        let mut ko_suffixes: FastSet<String> =
            FastSet::with_capacity_and_hasher(n_sufs.max(16), Default::default());
        for _ in 0..n_sufs {
            ko_suffixes.insert(read_str(kmeta, &mut kc)?);
        }
        let n_slang = read_u32(kmeta, &mut kc)? as usize;
        let mut slang_keys: FastMap<String, String> =
            FastMap::with_capacity_and_hasher(n_slang.max(16), Default::default());
        for _ in 0..n_slang {
            let k = read_str(kmeta, &mut kc)?;
            let v = read_str(kmeta, &mut kc)?;
            slang_keys.insert(k, v);
        }
        let ko_lm = read_key5(ko_pack, kmeta, &mut kc)?;
        let mut word_weights = word::DEFAULT_WEIGHTS;
        if read_u32(kmeta, &mut kc).is_ok_and(|n| n as usize == word::NF) {
            for v in &mut word_weights {
                *v = read_f32(kmeta, &mut kc)?;
            }
        }

        // 2) EN 팩 디코딩
        let emeta = en_pack.section_bytes(OPACK_META);
        let mut ec = 0usize;
        let _en_name = read_str(emeta, &mut ec)?;
        let en_version = read_str(emeta, &mut ec)?;
        let en_lm = read_key5(en_pack, emeta, &mut ec)?;

        // 3) 선택적 OPACK_BAYES (ko.opack)
        let mut bayes_weights = bayes::DEFAULT_BWEIGHTS;
        let mut decode_mode = DecodeMode::Baseline;
        let mut mbr = MbrConfig::default();
        let mut slip_logp: FastMap<String, f32> = FastMap::default();
        let mut ko_key_matrix = crate::key_channel::KeyChannelMatrix::default();
        let mut en_key_matrix = crate::key_channel::KeyChannelMatrix::from_prior_en(&crate::key_channel::KeyProximityConfig::default());
        if ko_pack.has_section(OPACK_BAYES) {
            let bsec = ko_pack.section_bytes(OPACK_BAYES);
            let mut bc = 0usize;
            decode_mode = match read_u32(bsec, &mut bc)? {
                1 => DecodeMode::V6Mbr,
                2 => DecodeMode::BayesMbr,
                3 => DecodeMode::PureGraph,
                _ => DecodeMode::Baseline,
            };
            mbr.temp = read_f32(bsec, &mut bc)?;
            mbr.alpha = read_f32(bsec, &mut bc)?;
            mbr.alpha_typo = read_f32(bsec, &mut bc)?;
            mbr.alpha_typo_real = read_f32(bsec, &mut bc)?;
            mbr.beta = read_f32(bsec, &mut bc)?;
            mbr.beta_typo = read_f32(bsec, &mut bc)?;
            mbr.hold_delta = read_f32(bsec, &mut bc)?;
            mbr.hold_switch_delta = read_f32(bsec, &mut bc)?;
            mbr.hold_typo_delta = read_f32(bsec, &mut bc)?;
            mbr.ctx_lambda0 = read_f32(bsec, &mut bc)?;
            mbr.oov_ko = read_f32(bsec, &mut bc)?;
            mbr.oov_en = read_f32(bsec, &mut bc)?;
            let n_bw = read_u32(bsec, &mut bc)? as usize;
            for i in 0..n_bw {
                let v = read_f32(bsec, &mut bc)?;
                if i < bayes::BNF {
                    bayes_weights[i] = v;
                }
            }
            let n_slip = read_u32(bsec, &mut bc)? as usize;
            slip_logp = FastMap::with_capacity_and_hasher(n_slip.max(16), Default::default());
            for _ in 0..n_slip {
                let k = read_str(bsec, &mut bc)?;
                let v = read_f32(bsec, &mut bc)?;
                slip_logp.insert(k, v);
            }
            if bc + 4 <= bsec.len() && &bsec[bc..bc + 4] == crate::key_channel::KCM_MAGIC {
                if let Some(m) = crate::key_channel::KeyChannelMatrix::from_bytes(&bsec[bc..]) {
                    ko_key_matrix = m;
                }
            }
        }
        // en.opack 전용 키 전이행렬 (OPACK_BAYES 섹션에 KCM1으로 독립 저장)
        if en_pack.has_section(OPACK_BAYES) {
            let esec = en_pack.section_bytes(OPACK_BAYES);
            if let Some(m) = crate::key_channel::KeyChannelMatrix::from_bytes(esec) {
                en_key_matrix = m;
            }
        }

        // 4) 선택적 OPACK_CLASS (ko.opack)
        let mut ko_class: Vec<i8> = Vec::new();
        let mut ko_class_cols: usize = 0;
        let mut ko_left_map: FastMap<String, usize> = FastMap::default();
        let mut ko_right_map: FastMap<String, usize> = FastMap::default();
        let mut ko_form_map: FastMap<String, usize> = FastMap::default();
        if ko_pack.has_section(OPACK_CLASS) {
            let csec = ko_pack.section_bytes(OPACK_CLASS);
            let mut cc = 0usize;
            let rmap = |c: &mut usize| -> io::Result<FastMap<String, usize>> {
                let n = read_u32(csec, c)? as usize;
                let mut m = FastMap::with_capacity_and_hasher(n.max(16), Default::default());
                for _ in 0..n {
                    let s = read_str(csec, c)?;
                    let id = read_u32(csec, c)? as usize;
                    m.insert(s, id);
                }
                Ok(m)
            };
            ko_class_cols = read_u32(csec, &mut cc)? as usize;
            let n_cells = read_u32(csec, &mut cc)? as usize;
            if cc + n_cells > csec.len() {
                return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "opack class cells eof"));
            }
            ko_class = csec[cc..cc + n_cells].iter().map(|&b| b as i8).collect();
            cc += n_cells;
            ko_left_map = rmap(&mut cc)?;
            ko_right_map = rmap(&mut cc)?;
            ko_form_map = rmap(&mut cc)?;
        }

        // 5) 선택적 OPACK_CTX_LM (ko.opack zero-copy mmap)
        let context_lm = if ko_pack.has_section(OPACK_CTX_LM) {
            let (off, len) = ko_pack.section_range(OPACK_CTX_LM);
            Some(Arc::new(ContextLm::from_mapped_slice(Arc::clone(ko_pack.buf()), off, len)?))
        } else {
            None
        };

        // 6) Zero-copy 정적 어휘 + 음절 표 (각각 자기 .opack 버퍼를 직접 참조)
        let (kv_off, kv_len) = ko_pack.section_range(OPACK_VOCAB);
        let ko_vocab = CompactVocab::Mapped(VocabTable::from_mapped(
            Arc::clone(ko_pack.buf()),
            kv_off,
            kv_len,
        )?);
        let (ev_off, ev_len) = en_pack.section_range(OPACK_VOCAB);
        let en_vocab = CompactVocab::Mapped(VocabTable::from_mapped(
            Arc::clone(en_pack.buf()),
            ev_off,
            ev_len,
        )?);
        let (sy_off, sy_len) = ko_pack.section_range(OPACK_SYLL);
        let syll_lm = SyllableLm::from_mapped(Arc::clone(ko_pack.buf()), sy_off, sy_len)?;
        let suf_logp = -((ko_suffixes.len().max(1)) as f32).ln();

        // 8) OPACK_EXTRA (`GRPH1` 순수 3-계층 그래프 번들: ko/en 각 랭팩에서 독립 로드)
        let (mut ko_unitig, mut ko_bridge, mut ko_pure_ch, mut ko_sw_alpha) = (None, None, None, None);
        for (tag, payload) in decode_graph_bundle(ko_pack.section_bytes(OPACK_EXTRA))? {
            if &tag == TAG_UNITIG {
                ko_unitig = Some(Arc::new(ds_lab::UnitigGraph::from_bytes(payload)?));
            } else if &tag == TAG_BRIDGE {
                ko_bridge = Some(Arc::new(ds_lab::BridgeGraph::from_bytes(payload)?));
            } else if &tag == TAG_PCHAN {
                ko_pure_ch = Some(Arc::new(pure_stream::PureChannel::from_bytes(payload)?));
            } else if &tag == TAG_SWALPHA {
                ko_sw_alpha = Some(Arc::new(pure_stream::decode_sw_alpha(payload)?));
            }
        }
        let (mut en_unitig, mut en_pure_ch) = (None, None);
        for (tag, payload) in decode_graph_bundle(en_pack.section_bytes(OPACK_EXTRA))? {
            if &tag == TAG_UNITIG {
                en_unitig = Some(Arc::new(ds_lab::UnitigGraph::from_bytes(payload)?));
            } else if &tag == TAG_PCHAN {
                en_pure_ch = Some(Arc::new(pure_stream::PureChannel::from_bytes(payload)?));
            }
        }

        let ja_pack = match files.iter().find(|f| f.lang_id() == "ja") {
            Some(jf) => Some(JaPack::from_opack(jf)?),
            None => None,
        };
        let zh_pack = match files.iter().find(|f| f.lang_id() == "zh") {
            Some(zf) => Some(ZhPack::from_opack(zf)?),
            None => None,
        };

        let mut packs = vec![
            PackDescriptor {
                lang_id: "ko".into(),
                version: model_version.clone(),
                has_syll: !syll_lm.section_bytes().is_empty(),
                has_ctx: context_lm.is_some(),
            },
            PackDescriptor {
                lang_id: "en".into(),
                version: en_version,
                has_syll: false,
                has_ctx: false,
            },
        ];
        if let Some(ref ja) = ja_pack {
            use crate::opack::MmapLangPack;
            packs.push(PackDescriptor {
                lang_id: "ja".into(),
                version: ja.version().to_string(),
                has_syll: false,
                has_ctx: false,
            });
        }
        if let Some(ref zh) = zh_pack {
            use crate::opack::MmapLangPack;
            packs.push(PackDescriptor {
                lang_id: "zh".into(),
                version: zh.version().to_string(),
                has_syll: false,
                has_ctx: false,
            });
        }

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
            ko_class,
            ko_class_cols,
            ko_left_map,
            ko_right_map,
            ko_form_map,
            slip_logp,
            ko_key_matrix,
            en_key_matrix,
            context_lm,
            s2_weights,
            tau_switch,
            tau_typo,
            beta,
            mode_bias,
            word_weights,
            bayes_weights,
            decode_mode,
            mbr,
            recent: Default::default(),
            recent_unpen: Default::default(),
            recent_bayes: Default::default(),
            user_guard: FastMap::default(),
            user: Default::default(),
            reader: None,
            ja_pack,
            ja_enabled: true,
            ja_auto_convert: true,
            ja_en_particle: true,
            zh_pack,
            zh_enabled: true,
            zh_auto_convert: true,
            packs,
            ko_unitig,
            en_unitig,
            ko_bridge,
            ko_pure_ch,
            en_pure_ch,
            ko_sw_alpha,
        })
    }

    /// 현재 로드된 모델을 언어별 독립 `OPACK1` 파일(`ko.opack`, `en.opack`)로 분리 저장한다.
    pub fn save_opacks<P: AsRef<Path>>(&self, dir: P) -> io::Result<(std::path::PathBuf, std::path::PathBuf)> {
        let dir = dir.as_ref();
        fs::create_dir_all(dir)?;
        let push_str = |buf: &mut Vec<u8>, s: &str| {
            buf.extend_from_slice(&(s.len() as u32).to_le_bytes());
            buf.extend_from_slice(s.as_bytes());
        };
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
        };

        // 1) ko.opack
        let mut ko_meta: Vec<u8> = Vec::with_capacity(64 * 1024);
        push_str(&mut ko_meta, &self.model_name);
        push_str(&mut ko_meta, &self.model_version);
        for &v in &[self.tau_switch, self.tau_typo, self.beta, self.mode_bias] {
            ko_meta.extend_from_slice(&v.to_le_bytes());
        }
        for &w in &self.s2_weights {
            ko_meta.extend_from_slice(&w.to_le_bytes());
        }
        ko_meta.extend_from_slice(&(self.ko_suffixes.len() as u32).to_le_bytes());
        for s in &self.ko_suffixes {
            push_str(&mut ko_meta, s);
        }
        ko_meta.extend_from_slice(&(self.slang_keys.len() as u32).to_le_bytes());
        for (k, v) in &self.slang_keys {
            push_str(&mut ko_meta, k);
            push_str(&mut ko_meta, v);
        }
        write_l1(&mut ko_meta, &self.ko_lm);
        ko_meta.extend_from_slice(&(word::NF as u32).to_le_bytes());
        for v in &self.word_weights {
            ko_meta.extend_from_slice(&v.to_le_bytes());
        }
        let ko_voc = self.ko_vocab.section_bytes();

        let mut bayes_sec: Vec<u8> = Vec::new();
        if self.decode_mode != DecodeMode::Baseline || !self.slip_logp.is_empty() {
            let mode_id: u32 = match self.decode_mode {
                DecodeMode::Baseline => 0,
                DecodeMode::V6Mbr => 1,
                DecodeMode::BayesMbr => 2,
                DecodeMode::PureGraph => 3,
            };
            bayes_sec.extend_from_slice(&mode_id.to_le_bytes());
            for &v in &[
                self.mbr.temp,
                self.mbr.alpha,
                self.mbr.alpha_typo,
                self.mbr.alpha_typo_real,
                self.mbr.beta,
                self.mbr.beta_typo,
                self.mbr.hold_delta,
                self.mbr.hold_switch_delta,
                self.mbr.hold_typo_delta,
                self.mbr.ctx_lambda0,
                self.mbr.oov_ko,
                self.mbr.oov_en,
            ] {
                bayes_sec.extend_from_slice(&v.to_le_bytes());
            }
            bayes_sec.extend_from_slice(&(bayes::BNF as u32).to_le_bytes());
            for &w in &self.bayes_weights {
                bayes_sec.extend_from_slice(&w.to_le_bytes());
            }
            bayes_sec.extend_from_slice(&(self.slip_logp.len() as u32).to_le_bytes());
            for (k, &v) in &self.slip_logp {
                push_str(&mut bayes_sec, k);
                bayes_sec.extend_from_slice(&v.to_le_bytes());
            }
            if self.ko_key_matrix.empirical {
                bayes_sec.extend_from_slice(&self.ko_key_matrix.to_bytes());
            }
        }

        let mut class_sec: Vec<u8> = Vec::new();
        if !self.ko_class.is_empty() {
            let write_map = |buf: &mut Vec<u8>, m: &FastMap<String, usize>| {
                buf.extend_from_slice(&(m.len() as u32).to_le_bytes());
                for (k, &id) in m {
                    push_str(buf, k);
                    buf.extend_from_slice(&(id as u32).to_le_bytes());
                }
            };
            class_sec.extend_from_slice(&(self.ko_class_cols as u32).to_le_bytes());
            class_sec.extend_from_slice(&(self.ko_class.len() as u32).to_le_bytes());
            class_sec.extend(self.ko_class.iter().map(|&b| b as u8));
            write_map(&mut class_sec, &self.ko_left_map);
            write_map(&mut class_sec, &self.ko_right_map);
            write_map(&mut class_sec, &self.ko_form_map);
        }

        let ctx_bytes: &[u8] = self.context_lm.as_deref().map_or(&[], ContextLm::raw_bytes);
        let ko_u_b = self.ko_unitig.as_deref().map(ds_lab::UnitigGraph::to_bytes).unwrap_or_default();
        let ko_b_b = self.ko_bridge.as_deref().map(ds_lab::BridgeGraph::to_bytes).unwrap_or_default();
        let ko_p_b = self.ko_pure_ch.as_deref().map(pure_stream::PureChannel::to_bytes).unwrap_or_default();
        let ko_s_b = self.ko_sw_alpha.as_deref().map(pure_stream::encode_sw_alpha).unwrap_or_default();
        let ko_extra = encode_graph_bundle(&[
            (TAG_UNITIG, &ko_u_b),
            (TAG_BRIDGE, &ko_b_b),
            (TAG_PCHAN, &ko_p_b),
            (TAG_SWALPHA, &ko_s_b),
        ]);
        let ko_payloads: [&[u8]; OPACK_SECTIONS] = [
            &ko_meta,
            self.ko_lm.grams.bytes(),
            &ko_voc,
            self.syll_lm.section_bytes(),
            &bayes_sec,
            &class_sec,
            ctx_bytes,
            &ko_extra,
        ];
        let ko_path = dir.join("ko.opack");
        OpackFile::write_file(&ko_path, "ko", 0, &ko_payloads)?;

        // 2) en.opack
        let mut en_meta: Vec<u8> = Vec::with_capacity(32 * 1024);
        push_str(&mut en_meta, &self.model_name);
        push_str(&mut en_meta, &self.model_version);
        write_l1(&mut en_meta, &self.en_lm);
        let en_voc = self.en_vocab.section_bytes();
        let en_kcm = self.en_key_matrix.to_bytes();
        let en_u_b = self.en_unitig.as_deref().map(ds_lab::UnitigGraph::to_bytes).unwrap_or_default();
        let en_p_b = self.en_pure_ch.as_deref().map(pure_stream::PureChannel::to_bytes).unwrap_or_default();
        let en_extra = encode_graph_bundle(&[
            (TAG_UNITIG, &en_u_b),
            (TAG_PCHAN, &en_p_b),
        ]);
        let en_payloads: [&[u8]; OPACK_SECTIONS] = [
            &en_meta,
            self.en_lm.grams.bytes(),
            &en_voc,
            &[],
            &en_kcm,
            &[],
            &[],
            &en_extra,
        ];
        let en_path = dir.join("en.opack");
        OpackFile::write_file(&en_path, "en", 0, &en_payloads)?;

        Ok((ko_path, en_path))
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
        if data[12..16] != checksum(data).to_le_bytes() {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "orot/3 checksum mismatch"));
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

        let read_key5_l1 = |c: &mut usize, sec: usize| -> io::Result<Key5Lm> {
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
            let grams = GramTable::from_mapped(Arc::clone(&buf), secs[sec].0, secs[sec].1)?;
            Ok(Key5Lm { ctx0, uni, ctx1, bi, grams, vocab_size, memo: new_memo() })
        };

        let ko_lm = read_key5_l1(&mut cur, SEC_KO_GRAMS)?;
        let en_lm = read_key5_l1(&mut cur, SEC_EN_GRAMS)?;
        // v7 이전 파일에는 없으므로 기본값으로 둔다
        let mut word_weights = word::DEFAULT_WEIGHTS;
        if read_u32(&mut cur).is_ok_and(|n| n as usize == word::NF) {
            for v in &mut word_weights {
                *v = read_f32(&mut cur)?;
            }
        }
        let mut bayes_weights = bayes::DEFAULT_BWEIGHTS;
        let mut decode_mode = DecodeMode::Baseline;
        let mut mbr = MbrConfig::default();
        let mut slip_logp: FastMap<String, f32> = FastMap::default();
        let mut ko_key_matrix = crate::key_channel::KeyChannelMatrix::default();
        let en_key_matrix = crate::key_channel::KeyChannelMatrix::from_prior_en(&crate::key_channel::KeyProximityConfig::default());
        let mut ko_class: Vec<i8> = Vec::new();
        let mut ko_class_cols: usize = 0;
        let mut ko_left_map: FastMap<String, usize> = FastMap::default();
        let mut ko_right_map: FastMap<String, usize> = FastMap::default();
        let mut ko_form_map: FastMap<String, usize> = FastMap::default();

        // 1-b) 선택적 SEC_BAYES (DecodeMode + MbrConfig + bayes_weights + [SLIP])
        if secs[SEC_BAYES].1 > 0 {
            let bsec = &data[secs[SEC_BAYES].0..secs[SEC_BAYES].0 + secs[SEC_BAYES].1];
            let mut bc = 0usize;
            let ru32 = |c: &mut usize| -> io::Result<u32> {
                if *c + 4 > bsec.len() {
                    return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "bayes eof"));
                }
                let v = u32::from_le_bytes(bsec[*c..*c + 4].try_into().unwrap());
                *c += 4;
                Ok(v)
            };
            let rf32 = |c: &mut usize| -> io::Result<f32> { Ok(f32::from_bits(ru32(c)?)) };
            let rstr = |c: &mut usize| -> io::Result<String> {
                let n = ru32(c)? as usize;
                if *c + n > bsec.len() {
                    return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "bayes str eof"));
                }
                let s = std::str::from_utf8(&bsec[*c..*c + n])
                    .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "bayes utf8"))?
                    .to_string();
                *c += n;
                Ok(s)
            };
            decode_mode = match ru32(&mut bc)? {
                1 => DecodeMode::V6Mbr,
                2 => DecodeMode::BayesMbr,
                3 => DecodeMode::PureGraph,
                _ => DecodeMode::Baseline,
            };
            mbr.temp = rf32(&mut bc)?;
            mbr.alpha = rf32(&mut bc)?;
            mbr.alpha_typo = rf32(&mut bc)?;
            mbr.alpha_typo_real = rf32(&mut bc)?;
            mbr.beta = rf32(&mut bc)?;
            mbr.beta_typo = rf32(&mut bc)?;
            mbr.hold_delta = rf32(&mut bc)?;
            mbr.hold_switch_delta = rf32(&mut bc)?;
            mbr.hold_typo_delta = rf32(&mut bc)?;
            mbr.ctx_lambda0 = rf32(&mut bc)?;
            mbr.oov_ko = rf32(&mut bc)?;
            mbr.oov_en = rf32(&mut bc)?;
            let n_bw = ru32(&mut bc)? as usize;
            for i in 0..n_bw {
                let v = rf32(&mut bc)?;
                if i < bayes::BNF {
                    bayes_weights[i] = v;
                }
            }
            let n_slip = ru32(&mut bc)? as usize;
            slip_logp = FastMap::with_capacity_and_hasher(n_slip.max(16), Default::default());
            for _ in 0..n_slip {
                let k = rstr(&mut bc)?;
                let v = rf32(&mut bc)?;
                slip_logp.insert(k, v);
            }
            if bc + 4 <= bsec.len() && &bsec[bc..bc + 4] == crate::key_channel::KCM_MAGIC {
                if let Some(m) = crate::key_channel::KeyChannelMatrix::from_bytes(&bsec[bc..]) {
                    ko_key_matrix = m;
                }
            }
        }

        // 1-c) 선택적 SEC_KO_CLASS ([KO_CLASS] + [KO_LEFT]/[KO_RIGHT]/[KO_FORM])
        if secs[SEC_KO_CLASS].1 > 0 {
            let csec = &data[secs[SEC_KO_CLASS].0..secs[SEC_KO_CLASS].0 + secs[SEC_KO_CLASS].1];
            let mut cc = 0usize;
            let ru32 = |c: &mut usize| -> io::Result<u32> {
                if *c + 4 > csec.len() {
                    return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "class eof"));
                }
                let v = u32::from_le_bytes(csec[*c..*c + 4].try_into().unwrap());
                *c += 4;
                Ok(v)
            };
            let rmap = |c: &mut usize| -> io::Result<FastMap<String, usize>> {
                let n = ru32(c)? as usize;
                let mut m = FastMap::with_capacity_and_hasher(n.max(16), Default::default());
                for _ in 0..n {
                    let sl = ru32(c)? as usize;
                    if *c + sl + 4 > csec.len() {
                        return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "class map eof"));
                    }
                    let s = std::str::from_utf8(&csec[*c..*c + sl])
                        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "class utf8"))?
                        .to_string();
                    *c += sl;
                    let id = ru32(c)? as usize;
                    m.insert(s, id);
                }
                Ok(m)
            };
            ko_class_cols = ru32(&mut cc)? as usize;
            let n_cells = ru32(&mut cc)? as usize;
            if cc + n_cells > csec.len() {
                return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "class cells eof"));
            }
            ko_class = csec[cc..cc + n_cells].iter().map(|&b| b as i8).collect();
            cc += n_cells;
            ko_left_map = rmap(&mut cc)?;
            ko_right_map = rmap(&mut cc)?;
            ko_form_map = rmap(&mut cc)?;
        }

        // 1-d) 선택적 SEC_CTX_LM (OROTCTX1 zero-copy mmap)
        let context_lm = if secs[SEC_CTX_LM].1 > 0 {
            Some(Arc::new(ContextLm::from_mapped_slice(
                Arc::clone(&buf),
                secs[SEC_CTX_LM].0,
                secs[SEC_CTX_LM].1,
            )?))
        } else {
            None
        };

        // 2) Zero-copy 정적 어휘 테이블
        let ko_vocab = CompactVocab::Mapped(VocabTable::from_mapped(
            Arc::clone(&buf),
            secs[SEC_KO_VOCAB].0,
            secs[SEC_KO_VOCAB].1,
        )?);
        let en_vocab = CompactVocab::Mapped(VocabTable::from_mapped(
            Arc::clone(&buf),
            secs[SEC_EN_VOCAB].0,
            secs[SEC_EN_VOCAB].1,
        )?);

        // 3) 음절 표도 그 자리에서 찾는다
        let syll_lm = SyllableLm::from_mapped(Arc::clone(&buf), secs[SEC_SYLL].0, secs[SEC_SYLL].1)?;
        let suf_logp = -((ko_suffixes.len().max(1)) as f32).ln();
        let packs = vec![
            PackDescriptor {
                lang_id: "ko".into(),
                version: model_version.clone(),
                has_syll: !syll_lm.section_bytes().is_empty(),
                has_ctx: context_lm.is_some(),
            },
            PackDescriptor {
                lang_id: "en".into(),
                version: model_version.clone(),
                has_syll: false,
                has_ctx: false,
            },
        ];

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
            ko_class,
            ko_class_cols,
            ko_left_map,
            ko_right_map,
            ko_form_map,
            slip_logp,
            ko_key_matrix,
            en_key_matrix,
            context_lm,
            s2_weights,
            tau_switch,
            tau_typo,
            beta,
            mode_bias,
            word_weights,
            bayes_weights,
            decode_mode,
            mbr,
            recent: Default::default(),
            recent_unpen: Default::default(),
            recent_bayes: Default::default(),
            user_guard: FastMap::default(),
            user: Default::default(),
            reader: None,
            ja_pack: None,
            ja_enabled: true,
            ja_auto_convert: true,
            ja_en_particle: true,
            zh_pack: None,
            zh_enabled: true,
            zh_auto_convert: true,
            packs,
            ko_unitig: None,
            en_unitig: None,
            ko_bridge: None,
            ko_pure_ch: None,
            en_pure_ch: None,
            ko_sw_alpha: None,
        })
    }

    /// 현재 로드된 `orot/2` 모델을 `orot/3` 바이너리(정렬한 mmap 표)로 저장한다.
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
        };
        write_l1(&mut meta, &self.ko_lm);
        write_l1(&mut meta, &self.en_lm);
        meta.extend_from_slice(&(word::NF as u32).to_le_bytes());
        for v in &self.word_weights {
            meta.extend_from_slice(&v.to_le_bytes());
        }
        let ko_voc = self.ko_vocab.section_bytes();
        let en_voc = self.en_vocab.section_bytes();

        // 선택적 SEC_BAYES (DecodeMode != Baseline 이거나 slip_logp가 있을 때)
        let mut bayes_sec: Vec<u8> = Vec::new();
        if self.decode_mode != DecodeMode::Baseline || !self.slip_logp.is_empty() {
            let mode_id: u32 = match self.decode_mode {
                DecodeMode::Baseline => 0,
                DecodeMode::V6Mbr => 1,
                DecodeMode::BayesMbr => 2,
                DecodeMode::PureGraph => 3,
            };
            bayes_sec.extend_from_slice(&mode_id.to_le_bytes());
            for &v in &[
                self.mbr.temp,
                self.mbr.alpha,
                self.mbr.alpha_typo,
                self.mbr.alpha_typo_real,
                self.mbr.beta,
                self.mbr.beta_typo,
                self.mbr.hold_delta,
                self.mbr.hold_switch_delta,
                self.mbr.hold_typo_delta,
                self.mbr.ctx_lambda0,
                self.mbr.oov_ko,
                self.mbr.oov_en,
            ] {
                bayes_sec.extend_from_slice(&v.to_le_bytes());
            }
            bayes_sec.extend_from_slice(&(bayes::BNF as u32).to_le_bytes());
            for &w in &self.bayes_weights {
                bayes_sec.extend_from_slice(&w.to_le_bytes());
            }
            bayes_sec.extend_from_slice(&(self.slip_logp.len() as u32).to_le_bytes());
            for (k, &v) in &self.slip_logp {
                push_str(&mut bayes_sec, k);
                bayes_sec.extend_from_slice(&v.to_le_bytes());
            }
            if self.ko_key_matrix.empirical {
                bayes_sec.extend_from_slice(&self.ko_key_matrix.to_bytes());
            }
        }

        // 선택적 SEC_KO_CLASS
        let mut class_sec: Vec<u8> = Vec::new();
        if !self.ko_class.is_empty() {
            let write_map = |buf: &mut Vec<u8>, m: &FastMap<String, usize>| {
                buf.extend_from_slice(&(m.len() as u32).to_le_bytes());
                for (k, &id) in m {
                    push_str(buf, k);
                    buf.extend_from_slice(&(id as u32).to_le_bytes());
                }
            };
            class_sec.extend_from_slice(&(self.ko_class_cols as u32).to_le_bytes());
            class_sec.extend_from_slice(&(self.ko_class.len() as u32).to_le_bytes());
            class_sec.extend(self.ko_class.iter().map(|&b| b as u8));
            write_map(&mut class_sec, &self.ko_left_map);
            write_map(&mut class_sec, &self.ko_right_map);
            write_map(&mut class_sec, &self.ko_form_map);
        }

        // 선택적 SEC_CTX_LM (OROTCTX1 바이트 그대로)
        let ctx_bytes: &[u8] = self.context_lm.as_deref().map_or(&[], ContextLm::raw_bytes);

        let payloads: [&[u8]; 9] = [
            &meta,
            self.ko_lm.grams.bytes(),
            self.en_lm.grams.bytes(),
            &ko_voc,
            &en_voc,
            self.syll_lm.section_bytes(),
            &bayes_sec,
            &class_sec,
            ctx_bytes,
        ];
        let mut header = vec![0u8; OROT3_HEADER_SIZE];
        header[0..8].copy_from_slice(OROT3_MAGIC);
        header[8..12].copy_from_slice(&OROT3_VERSION.to_le_bytes());

        let mut offset = OROT3_HEADER_SIZE;
        let mut paddings = [0usize; 9];
        for (i, p) in payloads.iter().enumerate() {
            if p.is_empty() {
                continue;
            }
            let align_pad = (8 - (offset % 8)) % 8;
            offset += align_pad;
            paddings[i] = align_pad;
            let h_off = 16 + i * 16;
            header[h_off..h_off + 8].copy_from_slice(&(offset as u64).to_le_bytes());
            header[h_off + 8..h_off + 16].copy_from_slice(&(p.len() as u64).to_le_bytes());
            offset += p.len();
        }

        let mut file = header;
        for (pad, p) in paddings.into_iter().zip(payloads) {
            if p.is_empty() {
                continue;
            }
            file.resize(file.len() + pad, 0);
            file.extend_from_slice(p);
        }
        let sum = checksum(&file);
        file[12..16].copy_from_slice(&sum.to_le_bytes());
        fs::write(path, file)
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
        let mut bayes_weights = bayes::DEFAULT_BWEIGHTS;

        let mut ko_grams: Vec<(u32, f32)> = Vec::with_capacity(670_000);
        let mut en_grams: Vec<(u32, f32)> = Vec::with_capacity(205_000);

        let mut syll = SyllableRows::default();

        let mut ko_vocab = CompactVocab::with_capacity(375_000);
        let mut en_vocab = CompactVocab::with_capacity(65_000);
        let mut ko_suffixes: FastSet<String> =
            FastSet::with_capacity_and_hasher(128, Default::default());
        let mut slang_keys: FastMap<String, String> =
            FastMap::with_capacity_and_hasher(64, Default::default());
        let mut ko_class: Vec<i8> = Vec::new();
        let mut ko_class_cols: usize = 0;
        let mut ko_left_map: FastMap<String, usize> = FastMap::default();
        let mut ko_right_map: FastMap<String, usize> = FastMap::default();
        let mut ko_form_map: FastMap<String, usize> = FastMap::default();
        let mut slip_logp: FastMap<String, f32> = FastMap::default();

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
                                if let Some(i) = k.strip_prefix("w.").and_then(|n| word::FEATURE_NAMES.iter().position(|p| *p == n)) {
                                    if let Ok(x) = v.parse::<f32>() {
                                        word_weights[i] = x;
                                    }
                                } else if let Some(i) = k.strip_prefix("b.").and_then(|n| bayes::BFEATURE_NAMES.iter().position(|p| *p == n)) {
                                    if let Ok(x) = v.parse::<f32>() {
                                        bayes_weights[i] = x;
                                    }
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
                                ko_grams.push((pack_key5(gb), val));
                            }
                        }
                    }
                }
                "[EN_KEY5]" => {
                    if let Some((g, v)) = line.split_once('\t') {
                        if let Ok(val) = v.parse::<f32>() {
                            let gb = g.as_bytes();
                            if !gb.is_empty() && gb.len() <= KEY5_ORDER {
                                en_grams.push((pack_key5(gb), val));
                            }
                        }
                    }
                }
                "[SYLL_UNI]" | "[SYLL_BI]" | "[SYLL_TRI]" => {
                    if let Some((g, Ok(val))) = line.split_once('\t').map(|(g, v)| (g, v.parse::<f32>())) {
                        let n = match section.as_str() {
                            "[SYLL_UNI]" => 1,
                            "[SYLL_BI]" => 2,
                            _ => 3,
                        };
                        syll.push(n, g, val);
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
                "[KO_CLASS]" => {
                    let cols: Vec<i8> = line
                        .split('\t')
                        .filter_map(|x| x.parse::<f32>().ok())
                        .map(|v| (v * 16.0).round().clamp(-127.0, 127.0) as i8)
                        .collect();
                    if !cols.is_empty() {
                        if ko_class_cols == 0 {
                            ko_class_cols = cols.len();
                        }
                        ko_class.extend_from_slice(&cols);
                    }
                }
                "[KO_LEFT]" => {
                    if let Some((w, Ok(id))) = line.split_once('\t').map(|(w, v)| (w, v.parse::<usize>())) {
                        ko_left_map.insert(w.to_string(), id);
                    }
                }
                "[KO_RIGHT]" => {
                    if let Some((w, Ok(id))) = line.split_once('\t').map(|(w, v)| (w, v.parse::<usize>())) {
                        ko_right_map.insert(w.to_string(), id);
                    }
                }
                "[KO_FORM]" => {
                    if let Some((w, Ok(id))) = line.split_once('\t').map(|(w, v)| (w, v.parse::<usize>())) {
                        ko_form_map.insert(w.to_string(), id);
                    }
                }
                "[SLIP]" => {
                    if let Some((k, Ok(val))) = line.split_once('\t').map(|(k, v)| (k.trim(), v.trim().parse::<f32>())) {
                        if !k.is_empty() {
                            slip_logp.insert(k.to_string(), val);
                        }
                    }
                }
                _ => {}
            }
            line_buf.clear();
        }

        if loaded_w.len() == NUM_S2_FEATURES {
            s2_weights.copy_from_slice(&loaded_w);
        }
        let (ko_lm, en_lm) = (Key5Lm::build(ko_grams, 38.0), Key5Lm::build(en_grams, 30.0));
        if ko_lm.is_empty() || en_lm.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid orot/2 model: missing KO_KEY5 or EN_KEY5",
            ));
        }

        let syll_lm = syll.build();
        let suf_logp = -((ko_suffixes.len().max(1)) as f32).ln();
        let packs = vec![
            PackDescriptor {
                lang_id: "ko".into(),
                version: model_version.clone(),
                has_syll: true,
                has_ctx: false,
            },
            PackDescriptor {
                lang_id: "en".into(),
                version: model_version.clone(),
                has_syll: false,
                has_ctx: false,
            },
        ];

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
            ko_class,
            ko_class_cols,
            ko_left_map,
            ko_right_map,
            ko_form_map,
            slip_logp,
            ko_key_matrix: crate::key_channel::KeyChannelMatrix::default(),
            en_key_matrix: crate::key_channel::KeyChannelMatrix::from_prior_en(&crate::key_channel::KeyProximityConfig::default()),
            context_lm: None,
            s2_weights,
            tau_switch,
            tau_typo,
            beta,
            mode_bias,
            word_weights,
            bayes_weights,
            decode_mode: DecodeMode::Baseline,
            mbr: MbrConfig::default(),
            recent: Default::default(),
            recent_unpen: Default::default(),
            recent_bayes: Default::default(),
            user_guard: FastMap::default(),
            user: Default::default(),
            reader: None,
            ja_pack: None,
            ja_enabled: true,
            ja_auto_convert: true,
            ja_en_particle: true,
            zh_pack: None,
            zh_enabled: true,
            zh_auto_convert: true,
            packs,
            ko_unitig: None,
            en_unitig: None,
            ko_bridge: None,
            ko_pure_ch: None,
            en_pure_ch: None,
            ko_sw_alpha: None,
        })
    }

    /// 디코더 모드 전환 (Baseline / V6Mbr / BayesMbr / PureGraph).
    pub fn set_decode_mode(&mut self, mode: DecodeMode) {
        self.decode_mode = mode;
        self.forget_recent();
    }

    pub fn set_model_version(&mut self, version: impl Into<String>) {
        self.model_version = version.into();
    }

    /// MBR 결정·온도·혼합 하이퍼파라미터 설정.
    pub fn set_mbr_config(&mut self, cfg: MbrConfig) {
        self.mbr = cfg;
        self.forget_recent();
    }

    /// Bayes-MBR 특징 가중치 설정.
    pub fn set_bayes_weights(&mut self, w: bayes::BFeats) {
        self.bayes_weights = w;
        self.forget_recent();
    }

    /// `b.<NAME>\t<value>` TSV 파일에서 Bayes-MBR 가중치를 읽는다.
    pub fn load_bayes_weights_file<P: AsRef<Path>>(&mut self, path: P) -> io::Result<usize> {
        let txt = fs::read_to_string(path)?;
        let mut loaded = 0usize;
        for line in txt.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if let Some((k, v)) = line.split_once('\t') {
                let name = k.strip_prefix("b.").unwrap_or(k);
                if let (Some(i), Ok(x)) = (bayes::BFEATURE_NAMES.iter().position(|p| *p == name), v.trim().parse::<f32>()) {
                    self.bayes_weights[i] = x;
                    loaded += 1;
                }
            }
        }
        self.forget_recent();
        Ok(loaded)
    }

    #[inline]
    pub fn has_ko_class(&self) -> bool {
        !self.ko_class.is_empty()
    }

    #[inline]
    pub fn set_ko_key_matrix(&mut self, mat: crate::key_channel::KeyChannelMatrix) {
        self.ko_key_matrix = mat;
        self.forget_recent();
    }

    pub fn set_en_key_matrix(&mut self, mat: crate::key_channel::KeyChannelMatrix) {
        self.en_key_matrix = mat;
        self.forget_recent();
    }

    pub fn has_slip_logp(&self) -> bool {
        !self.slip_logp.is_empty()
    }

    pub fn set_context_lm(&mut self, lm: Option<Arc<ContextLm>>) {
        self.context_lm = lm;
        self.forget_recent();
    }

    pub fn load_context_lm<P: AsRef<Path>>(&mut self, path: P) -> io::Result<()> {
        let lm = ContextLm::load_from_path(path)?;
        self.set_context_lm(Some(Arc::new(lm)));
        Ok(())
    }

    #[inline]
    pub fn has_context_lm(&self) -> bool {
        self.context_lm.is_some()
    }

    #[inline]
    pub(super) fn slip_miss_logp(&self, prev: u8, cur: u8, next: u8) -> f32 {
        if self.slip_logp.is_empty() {
            return 0.0;
        }
        let key = [b'M', b'I', b'S', b'S', b' ', hand_code(prev), hand_code(cur), hand_code(next)];
        std::str::from_utf8(&key).ok().and_then(|s| self.slip_logp.get(s).copied()).unwrap_or(0.0)
    }

    #[inline]
    pub(super) fn slip_extra_logp(&self, ch: u8) -> f32 {
        if self.slip_logp.is_empty() {
            return 0.0;
        }
        let key = [b'E', b'X', b'T', b'R', b'A', b' ', ch.to_ascii_lowercase()];
        std::str::from_utf8(&key).ok().and_then(|s| self.slip_logp.get(s).copied()).unwrap_or(0.0)
    }

    /// 자판을 바꾼다. `None`이면 두벌식이다.
    pub fn set_reader(&mut self, reader: Option<Reader>) {
        // 데몬은 요청마다 지금 설정을 알린다. 그대로면 읽어 둔 어절을 버리지 않는다
        if self.reader.map(|f| f as usize) != reader.map(|f| f as usize) {
            self.reader = reader;
            self.forget_recent();
        }
    }

    /// 숫자와 기호 글쇠도 한글인 자판에서, 그것만으로는 숫자인지 한글인지 알 수 없는 어절
    fn is_bare_symbols(&self, keys: &str) -> bool {
        self.reader.is_some() && !keys.bytes().any(|b| b.is_ascii_alphabetic())
    }

    /// 한국어 전용 특수 부품(음절 4-gram, 품사 클래스, OROTCTX1 문맥 표)을 제거해
    /// 모든 언어팩이 동일한 공용 코어(VOCAB + Key5 + 물리 채널 + Bayes-MBR)만 쓰도록 경량화한다.
    pub fn strip_ko_special(&mut self) {
        self.syll_lm = SyllableLm::default();
        self.ko_class.clear();
        self.ko_class_cols = 0;
        self.ko_left_map.clear();
        self.ko_right_map.clear();
        self.ko_form_map.clear();
        self.context_lm = None;
        self.forget_recent();
    }

    /// 외부 TSV(`단어\t로그확률...`)를 `ko_vocab`에 병합한다. (웹·구어체 코퍼스 자모 어절 반영용)
    pub fn merge_ko_vocab_tsv(&mut self, path: impl AsRef<Path>) -> io::Result<usize> {
        let raw = fs::read_to_string(path)?;
        let mut extra = Vec::new();
        for line in raw.lines() {
            let mut it = line.split('\t');
            let Some(word) = it.next().filter(|w| !w.is_empty()) else { continue };
            let Some(lp) = it.next().and_then(|s| s.parse::<f32>().ok()).filter(|v| v.is_finite()) else { continue };
            let cur = self.ko_vocab.get(word).unwrap_or(f32::NEG_INFINITY);
            if lp > cur {
                extra.push((fnv1a_64(word.as_bytes()), lp));
            }
        }
        let added = extra.len();
        if !extra.is_empty() {
            self.ko_vocab.merge_entries(&extra)?;
            self.forget_recent();
        }
        Ok(added)
    }

    pub fn prune_key5_by_entropy(&mut self, keep_ratio: f32) -> (usize, usize, usize, usize) {
        let (ko_p, ko_orig, ko_b) = self.ko_lm.prune_by_entropy(keep_ratio);
        let (en_p, en_orig, en_b) = self.en_lm.prune_by_entropy(keep_ratio);
        self.ko_lm = ko_p;
        self.en_lm = en_p;
        self.forget_recent();
        (ko_orig, ko_b, en_orig, en_b)
    }

    /// 정제 코퍼스에서 새로 빌드한 KO/EN Key5Lm 및 VocabTable(유니그램 + 단어 짝 PMI)로 교체한다.
    /// `en_vocab`에 정제된 추가 영문 어휘를 병합한다 (기존 코퍼스 어휘·바이그램 100% 보존).
    pub fn merge_en_vocab_entries(&mut self, extra: &[(String, f32)]) -> io::Result<usize> {
        let mut to_add: Vec<(u64, f32)> = Vec::new();
        for (w, lp) in extra {
            if self.en_vocab.get(w).is_none() {
                to_add.push((fnv1a_64(w.as_bytes()), *lp));
            }
        }
        let n = to_add.len();
        if n > 0 {
            self.en_vocab.merge_entries(&to_add)?;
            self.forget_recent();
        }
        Ok(n)
    }

    /// `ko_vocab`에 정제된 추가 한국어 어휘를 병합한다 (기존 코퍼스 어휘·바이그램 100% 보존).
    pub fn merge_ko_vocab_entries(&mut self, extra: &[(String, f32)]) -> io::Result<usize> {
        let mut to_add: Vec<(u64, f32)> = Vec::new();
        for (w, lp) in extra {
            if self.ko_vocab.get(w).is_none() {
                to_add.push((fnv1a_64(w.as_bytes()), *lp));
            }
        }
        let n = to_add.len();
        if n > 0 {
            self.ko_vocab.merge_entries(&to_add)?;
            self.forget_recent();
        }
        Ok(n)
    }

    /// `ko_vocab`에서 오염된 오타 단어를 외과적으로 제거한다 (기존 어절 쌍·5-gram 100% 보존).
    pub fn remove_ko_vocab_words(&mut self, words: &[&str]) -> io::Result<usize> {
        let hashes: Vec<u64> = words
            .iter()
            .filter(|w| self.ko_vocab.get(w).is_some())
            .map(|w| fnv1a_64(w.as_bytes()))
            .collect();
        let n = hashes.len();
        if n > 0 {
            self.ko_vocab.remove_entries(&hashes)?;
            self.forget_recent();
        }
        Ok(n)
    }

    pub fn replace_curated_ko_en(
        &mut self,
        ko_grams: Vec<(u32, f32)>,
        en_grams: Vec<(u32, f32)>,
        ko_vocab_entries: Vec<(String, f32)>,
        ko_pairs: Vec<(String, f32)>,
        en_vocab_entries: Vec<(String, f32)>,
        en_pairs: Vec<(String, f32)>,
    ) {
        self.ko_lm = Key5Lm::build(ko_grams, 38.0);
        self.en_lm = Key5Lm::build(en_grams, 31.0);

        let mut kv = CompactVocab::with_capacity(ko_vocab_entries.len() + ko_pairs.len());
        for (w, lp) in ko_vocab_entries {
            kv.insert(&w, lp);
        }
        for (p, pmi) in ko_pairs {
            kv.insert_pair(&p, pmi);
        }
        let kv_bytes = kv.section_bytes().into_owned();
        let kv_len = kv_bytes.len();
        self.ko_vocab = CompactVocab::Mapped(
            VocabTable::from_mapped(Arc::new(MappedBuf::from_vec(kv_bytes)), 0, kv_len).expect("ko vocab"),
        );

        let mut ev = CompactVocab::with_capacity(en_vocab_entries.len() + en_pairs.len());
        for (w, lp) in en_vocab_entries {
            ev.insert(&w, lp);
        }
        for (p, pmi) in en_pairs {
            ev.insert_pair(&p, pmi);
        }
        let ev_bytes = ev.section_bytes().into_owned();
        let ev_len = ev_bytes.len();
        self.en_vocab = CompactVocab::Mapped(
            VocabTable::from_mapped(Arc::new(MappedBuf::from_vec(ev_bytes)), 0, ev_len).expect("en vocab"),
        );
        self.forget_recent();
    }

    pub fn is_guarded(&self, keys: &str, mode: Mode) -> bool {
        self.user_guard_count(keys, mode) > 0
    }

    /// 해당 키열·모드에 누적된 사용자 되돌림 횟수.
    #[inline]
    pub(super) fn user_guard_count(&self, keys: &str, mode: Mode) -> u16 {
        let low = keys.to_ascii_lowercase();
        let Some(&(ko, en)) = self.user_guard.get(&low) else {
            return 0;
        };
        match mode {
            Mode::Korean => ko,
            Mode::English => en,
        }
    }

    /// 자동 변환 결과를 사용자가 지우지 않고 수락했을 때, 반대 방향의 과거 되돌림 가드를 1 감쇠한다.
    pub(super) fn decay_guard(&mut self, keys: &str, accepted_mode: Mode) {
        let low = keys.to_ascii_lowercase();
        let remove = if let Some((ko, en)) = self.user_guard.get_mut(&low) {
            match accepted_mode {
                Mode::Korean => *en = en.saturating_sub(1),
                Mode::English => *ko = ko.saturating_sub(1),
            }
            *ko == 0 && *en == 0
        } else {
            false
        };
        if remove {
            self.user_guard.remove(&low);
        }
    }

    pub fn record_guard(&mut self, keys: &str, mode: Mode) {
        if keys.len() < 2 || keys.len() > 40 || !keys.bytes().all(|b| b.is_ascii_graphic()) {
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
        self.user.snippets.clear();
        Ok(self.merge_rows(&content))
    }

    /// 다른 컴퓨터에서 내보낸 파일을 합친다. 이미 있는 것은 그대로 둔다.
    pub fn merge_personal<P: AsRef<Path>>(&mut self, path: P) -> io::Result<usize> {
        let content = fs::read_to_string(path)?;
        self.forget_recent();
        Ok(self.merge_rows(&content))
    }

    pub fn add_snippet(&mut self, key: &str, text: &str) -> bool {
        self.user.add_snippet(key, text)
    }

    pub fn has_snippet_text(&self, text: &str) -> bool {
        self.user.snippets.values().any(|v| v == text)
    }

    pub fn snippet(&self, key: &str) -> Option<&str> {
        self.user.snippets.get(&key.to_lowercase()).map(String::as_str)
    }

    fn merge_rows(&mut self, content: &str) -> usize {
        for line in content.lines() {
            let parts: Vec<&str> = line.split('\t').collect();
            self.user.load_row(&parts);
            if let ["GUARD", k, ko, en] = parts.as_slice() {
                if k.len() >= 2
                    && k.len() <= 40
                    && k.bytes().all(|b| b.is_ascii_graphic())
                    && self.user_guard.len() < MAX_USER_GUARD_ENTRIES
                {
                    let ko_v = ko.parse::<f32>().unwrap_or(0.0).max(0.0).min(100.0).ceil() as u16;
                    let en_v = en.parse::<f32>().unwrap_or(0.0).max(0.0).min(100.0).ceil() as u16;
                    if ko_v > 0 || en_v > 0 {
                        self.user_guard.entry(k.to_ascii_lowercase()).or_insert((ko_v, en_v));
                    }
                }
            }
        }
        self.personal_entry_count()
    }

    /// 모델 교체 때 배운 단어를 넘겨받는다.
    pub fn take_personal(&mut self, old: &mut Self) {
        self.user_guard = std::mem::take(&mut old.user_guard);
        self.user = std::mem::take(&mut old.user);
    }

    pub fn save_personal<P: AsRef<Path>>(&self, path: P) -> io::Result<()> {
        crate::personal::write_file(path.as_ref(), &self.personal_file()?)
    }

    /// 배운 말 파일에 쓸 내용
    pub fn personal_file(&self) -> io::Result<Vec<u8>> {
        let mut f = Vec::new();
        let mut items: Vec<(&String, &(u16, u16))> = self.user_guard.iter().collect();
        items.sort_by(|a, b| a.0.cmp(b.0));
        for (k, &(ko, en)) in items {
            writeln!(f, "GUARD\t{}\t{}\t{}", k, ko, en)?;
        }
        self.user.save(&mut f)?;
        Ok(f)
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
        for (k, v) in &self.user.snippets {
            out.push_str(&format!("SNIP\t{k}\t{}\n", v.replace(['\n', '\t'], " ")));
        }
        out
    }

    pub fn remove_snippet(&mut self, key: &str) -> bool {
        self.user.snippets.remove(&key.to_lowercase()).is_some()
    }

    pub fn remove_personal_word(&mut self, key: &str) -> bool {
        let low = key.to_ascii_lowercase();
        let guard = self.user_guard.remove(&low).is_some();
        self.forget_word(&low) || guard
    }

    pub fn clear_personal(&mut self) {
        self.user_guard.clear();
        self.user.clear();
        self.forget_recent();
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
    fn on_key(&mut self, ctx: &AdvisorContext) -> Option<Suggestion> {
        if self.decode_mode != DecodeMode::PureGraph
            || self.reader.is_some()
            || ctx.manual_switch
            || ctx.app_profile == crate::AppProfile::Terminal
            || ctx.keys.len() < 4
            || ctx.keys.len() > 24
        {
            return None;
        }
        let cur_keys = Self::keys_string(ctx.keys);
        if !cur_keys.bytes().all(|b| b.is_ascii_alphabetic()) || self.is_guarded(&cur_keys, ctx.mode) {
            return None;
        }
        let p_opp = self.stream_prefix_opp_prob(&cur_keys, ctx.mode);
        if p_opp < 0.995 {
            return None;
        }
        let (text, mode) = if ctx.mode == Mode::Korean {
            (cur_keys, Mode::English)
        } else {
            (keys_to_hangul(&cur_keys).0, Mode::Korean)
        };
        Some(Suggestion {
            text,
            mode,
            reason: SuggestionReason::AutoLangSwitch,
            score: p_opp,
            breakdown: ScoreBreakdown { detail: "OrotPureGraph(live-prefix)".to_string(), ..Default::default() },
        })
    }

    fn on_word_end(&mut self, ctx: &AdvisorContext) -> Option<Suggestion> {
        if ctx.keys.is_empty() || ctx.keys.len() > 256 {
            return None;
        }
        let cur_keys = Self::keys_string(ctx.keys);
        if self.reader.is_none() && !cur_keys.bytes().all(|b| b.is_ascii_alphabetic() || matches!(b, b'-' | b'_')) {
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
            } => {
                self.record_guard(&keys, intended_mode);
                self.learn_from_revert(&keys, intended_mode);
            }
            Feedback::ManualSwitch { keys, target_mode } => {
                self.record_guard(&keys, target_mode);
                self.learn_from_revert(&keys, target_mode);
            }
            Feedback::Accepted {
                keys,
                mode,
                text,
                prev,
                was_auto_changed,
            } => {
                self.decay_guard(&keys, mode);
                // 자기 중독 방지: 모델이 자동으로 바꾼 결과는 WORD 자동 학습에서 제외한다.
                if !was_auto_changed {
                    self.learn(prev.as_deref(), &text);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::AppProfile;

    #[test]
    fn rejects_a_damaged_file() {
        let path = std::env::temp_dir().join(format!("orot_checksum_{}.orot", std::process::id()));
        mini_v6().save_orot3(&path).unwrap();
        let good = fs::read(&path).unwrap();
        let _ = fs::remove_file(&path);
        assert!(V6Decoder::from_orot3_bytes(good.clone()).is_ok());
        for at in (0..good.len()).step_by(good.len() / 200).chain([good.len() - 1]) {
            let mut bad = good.clone();
            bad[at] ^= 0x10;
            assert!(V6Decoder::from_orot3_bytes(bad).is_err(), "{at}");
        }
        assert!(V6Decoder::from_orot3_bytes(good[..good.len() - 1].to_vec()).is_err());
    }

    #[test]
    fn opacks_roundtrip_preserves_predictions_and_rejects_corruption() {
        let dir = std::env::temp_dir().join(format!("orot_opacks_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let orig = mini_v6();
        let (ko_p, en_p) = orig.save_opacks(&dir).unwrap();
        assert!(ko_p.is_file() && en_p.is_file());

        let loaded = V6Decoder::load_from_path(&dir).unwrap();
        assert_eq!(
            loaded.active_packs().iter().map(|p| p.lang_id.as_str()).collect::<Vec<_>>(),
            vec!["ko", "en"]
        );
        assert_eq!(loaded.model_label(), orig.model_label());

        let ks = |s: &str| s.chars().map(|c| KeyStroke::new(c, c.is_ascii_uppercase())).collect::<Vec<_>>();
        for (keys, mode) in [("dkssud", Mode::English), ("hello", Mode::Korean)] {
            let k = ks(keys);
            let ctx = AdvisorContext {
                keys: &k,
                mode,
                manual_switch: false,
                prev_words: &[],
                app_profile: AppProfile::Normal,
            };
            assert_eq!(
                orig.decide(&[keys], &ctx).pop().flatten().map(|s| s.text),
                loaded.decide(&[keys], &ctx).pop().flatten().map(|s| s.text),
            );
        }

        // 손상된 en.opack은 체크섬 검증에서 거부되어야 한다 (Windows mmap 잠금 해제 후 수정)
        drop(loaded);
        let mut bad = fs::read(&en_p).unwrap();
        let last = bad.len() - 1;
        bad[last] ^= 0x20;
        fs::write(&en_p, bad).unwrap();
        assert!(V6Decoder::from_pack_dir(&dir).is_err());
        let _ = fs::remove_dir_all(&dir);
    }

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
        assert!(dec.personal_entry_count() >= 1);
        assert!(dec.on_word_end(&ctx).is_none(), "guarded word must stay untouched");

        // 파일 저장/복원 후에도 동일하게 보호
        let tmp = std::env::temp_dir().join(format!("orot_v6_guard_{}.tsv", std::process::id()));
        dec.save_personal(&tmp).unwrap();
        let mut dec2 = mini_v6();
        let loaded = dec2.load_personal(&tmp).unwrap();
        let _ = fs::remove_file(&tmp);
        assert!(loaded >= 1);
        assert!(dec2.on_word_end(&ctx).is_none());
        assert!(dec2.remove_personal_word("dkssud"));
        assert!(dec2.on_word_end(&ctx).is_some());
    }

    #[test]
    fn packed_vocab_keeps_positive_pair_scores() {
        let mut v = CompactVocab::with_capacity(2);
        v.insert_pair("이렇게 됨", 3.7);
        v.insert_pair("~고 것", -5.8);
        let bytes = v.section_bytes().into_owned();
        let n = bytes.len();
        let packed = CompactVocab::Mapped(VocabTable::from_mapped(Arc::new(MappedBuf::from_vec(bytes)), 0, n).unwrap());
        assert!((packed.pair("이렇게 됨").unwrap() - 3.7).abs() < 0.01);
        assert!((packed.pair("~고 것").unwrap() + 5.8).abs() < 0.01);
    }
}

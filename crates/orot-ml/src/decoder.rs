//! 오롯(Orot) v4 — 단일 혼합 생성 확률 + 어휘-격자 통합 디코더 (Pure-std Rust `Advisor`).
//!
//! 핵심 원리 (32개 보정 피처 -> 14개 순수 직교 피처로 단순화):
//!   1. 한/영 단일 혼합 생성 언어모델 P_LM(Y):
//!        P_LM(Y) = logaddexp(log(λ) + log P_vocab/morph(Y),
//!                            log(1-λ) + log P_subword(Y))
//!      - 한글 P_subword: 음절 3-gram + 초성×중성×종성 분해 음운 백오프
//!      - 영어 P_subword: 약어 오염 정제된 문자 4-gram
//!   2. 후보 생성과 단일 확률 채점의 깔끔한 분리:
//!      - 1-Delete SymSpell 어휘 역색인 (긴 단어 오타·선행 낱자모 오입력 포착)
//!      - 로컬 물리 1-edit (깨진 OOV 한글 복구)
//!      - 최대 2구간(전환 <= 1) 혼합어 생성기 (EN+조사, 한글+EN)
//!   3. 계층적 온라인 개인화 (Exact -> 키 3-gram -> 최근 단어 캐시)

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::hash::{BuildHasherDefault, Hasher};
use std::io::{self, BufRead, BufReader};
use std::path::Path;

use crate::channel::ParametricChannel;
use crate::hangul::{
    adjacent_keys, choseong_to_keys, keys_to_hangul, shift_pair, text_to_keys,
};
use crate::personal::PersonalModel;
use crate::types::{
    Advisor, AdvisorContext, AppProfile, Feedback, KeyStroke, Mode, PrevWord, ScoreBreakdown,
    Suggestion, SuggestionReason,
};

/// Pure-std 고속 비암호학적 해셔 (FxHash).
#[derive(Default)]
struct FxHasher(u64);

impl Hasher for FxHasher {
    #[inline]
    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 = (self.0.rotate_left(5) ^ (b as u64)).wrapping_mul(0x517cc1b727220a95);
        }
    }
    #[inline]
    fn write_u32(&mut self, i: u32) {
        self.0 = (self.0.rotate_left(5) ^ (i as u64)).wrapping_mul(0x517cc1b727220a95);
    }
    #[inline]
    fn write_u64(&mut self, i: u64) {
        self.0 = (self.0.rotate_left(5) ^ i).wrapping_mul(0x517cc1b727220a95);
    }
    #[inline]
    fn finish(&self) -> u64 {
        self.0
    }
}

type FastMap<K, V> = HashMap<K, V, BuildHasherDefault<FxHasher>>;
type FastSet<K> = HashSet<K, BuildHasherDefault<FxHasher>>;

pub const NUM_FEATURES: usize = 14;

const LOG_LAM: f32 = -0.16251893; // ln(0.85)
const LOG_1_LAM: f32 = -1.89712;  // ln(0.15)

const DEFAULT_WEIGHTS: [f32; NUM_FEATURES] = [
    4.95,  // 0: lm_prob
    4.07,  // 1: ch_shift
    7.21,  // 2: ch_trans
    7.50,  // 3: ch_sub
    8.85,  // 4: ch_del
    4.17,  // 5: ch_ins
    2.41,  // 6: ch_dtap
    -4.95, // 7: num_edits
    -16.9, // 8: num_switches
    -11.7, // 9: broken_jamo
    3.30,  // 10: ctx_word_bi
    0.25,  // 11: ctx_mode
    21.3,  // 12: is_keep
    7.60,  // 13: keep_mode_match
];

#[inline]
fn logaddexp(a: f32, b: f32) -> f32 {
    if a == f32::NEG_INFINITY {
        return b;
    }
    if b == f32::NEG_INFINITY {
        return a;
    }
    let m = a.max(b);
    m + ((a - m).exp() + (b - m).exp()).ln()
}

#[inline]
fn hash_bytes(bytes: &[u8]) -> u64 {
    let mut h = 0xcbf29ce484222325u64;
    for &b in bytes {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

#[inline]
fn hash_del1(bytes: &[u8], skip: usize) -> u64 {
    let mut h = 0xcbf29ce484222325u64;
    for (idx, &b) in bytes.iter().enumerate() {
        if idx == skip {
            continue;
        }
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

#[inline]
fn norm_key_for_lang(b: u8, lang: u8) -> u8 {
    if lang == 0 && matches!(b, b'Q' | b'W' | b'E' | b'R' | b'T' | b'O' | b'P') {
        b
    } else {
        b.to_ascii_lowercase()
    }
}

#[inline]
fn char_code(b: u8) -> u32 {
    match b {
        b'a'..=b'z' => (b - b'a') as u32 + 1,
        b'Q' => 27,
        b'W' => 28,
        b'E' => 29,
        b'R' => 30,
        b'T' => 31,
        b'O' => 32,
        b'P' => 33,
        b'^' => 34,
        b'$' => 35,
        _ => 36,
    }
}

#[inline]
fn pack_gram(bytes: &[u8]) -> u32 {
    let mut acc = 0u32;
    for &b in bytes {
        acc = (acc << 6) | char_code(b);
    }
    acc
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
    all_lower || all_upper || title
}

#[derive(Debug, Clone)]
struct Hypothesis {
    text: String,
    mode: Mode,
    edits: u8,
    switches: u8,
    feats: [f32; NUM_FEATURES],
    score: f32,
}

/// 관측 키열 obs -> 정답 키열 cor 사이의 최소 물리 편집 정렬(OSA, 최대 max_edits).
fn align_physical_edits(
    obs: &[u8],
    cor: &[u8],
    channel: &ParametricChannel,
    max_edits: u8,
) -> Option<(u8, [f32; 6])> {
    let lo = obs.len();
    let lc = cor.len();
    if lo.abs_diff(lc) > max_edits as usize {
        return None;
    }
    if obs == cor {
        return Some((0, [0.0; 6]));
    }

    let sub_lp = |o: u8, c: u8| -> Option<f32> {
        let cl = c.to_ascii_lowercase();
        let ol = o.to_ascii_lowercase();
        if !adjacent_keys(cl).contains(&ol) {
            return None;
        }
        for &(k2, dlp) in channel.neighbors_of(ol) {
            if k2 == cl {
                return Some(channel.sub_cost(dlp));
            }
        }
        Some(channel.sub_cost(-3.5))
    };

    // 고속 경로: 길이 동일, 1~2자리 차이
    if lo == lc {
        let mut d0 = usize::MAX;
        let mut d1 = usize::MAX;
        let mut dcnt = 0usize;
        for i in 0..lo {
            if obs[i] != cor[i] {
                if dcnt == 0 {
                    d0 = i;
                } else if dcnt == 1 {
                    d1 = i;
                }
                dcnt += 1;
                if dcnt > 2 {
                    break;
                }
            }
        }
        if dcnt == 1 {
            let o = obs[d0];
            let c = cor[d0];
            let mut ch = [0.0f32; 6];
            if o.eq_ignore_ascii_case(&c) {
                ch[0] = channel.shift_cost(o, None);
                return Some((1, ch));
            }
            if let Some(lp) = sub_lp(o, c) {
                ch[2] = lp;
                return Some((1, ch));
            }
            return None;
        }
        if dcnt == 2 && d1 == d0 + 1 {
            if obs[d0] == cor[d1] && obs[d1] == cor[d0] {
                let mut ch = [0.0f32; 6];
                ch[1] = channel.transpose_cost(obs[d0], obs[d1], None);
                return Some((1, ch));
            }
            if obs[d0].eq_ignore_ascii_case(&cor[d0]) && obs[d1].eq_ignore_ascii_case(&cor[d1]) {
                let mut ch = [0.0f32; 6];
                ch[0] = channel.shift_cost(obs[d0], None) + channel.shift_cost(obs[d1], None) * 0.35;
                return Some((1, ch));
            }
        }
    }

    // 일반 대역폭 OSA DP (lo, lc <= 24)
    if lo > 24 || lc > 24 {
        return None;
    }
    const NEG: f32 = -1e9;
    let mut dp_cost = [[NEG; 25]; 25];
    let mut dp_ed = [[255u8; 25]; 25];
    let mut dp_ch = [[[0.0f32; 6]; 25]; 25];
    dp_cost[0][0] = 0.0;
    dp_ed[0][0] = 0;

    let me = max_edits as usize;
    for i in 0..=lo {
        let j_lo = i.saturating_sub(me);
        let j_hi = (i + me).min(lc);
        for j in j_lo..=j_hi {
            let cost = dp_cost[i][j];
            if cost <= NEG * 0.5 {
                continue;
            }
            let ed = dp_ed[i][j];
            let ch = dp_ch[i][j];

            // 1) 일치 / Shift / 인접 치환
            if i < lo && j < lc {
                let o = obs[i];
                let c = cor[j];
                if o == c {
                    if cost > dp_cost[i + 1][j + 1] {
                        dp_cost[i + 1][j + 1] = cost;
                        dp_ed[i + 1][j + 1] = ed;
                        dp_ch[i + 1][j + 1] = ch;
                    }
                } else if ed < max_edits {
                    if o.eq_ignore_ascii_case(&c) {
                        let lp = channel.shift_cost(o, None);
                        if cost + lp > dp_cost[i + 1][j + 1] {
                            let mut nch = ch;
                            nch[0] += lp;
                            dp_cost[i + 1][j + 1] = cost + lp;
                            dp_ed[i + 1][j + 1] = ed + 1;
                            dp_ch[i + 1][j + 1] = nch;
                        }
                    } else if let Some(lp) = sub_lp(o, c) {
                        if cost + lp > dp_cost[i + 1][j + 1] {
                            let mut nch = ch;
                            nch[2] += lp;
                            dp_cost[i + 1][j + 1] = cost + lp;
                            dp_ed[i + 1][j + 1] = ed + 1;
                            dp_ch[i + 1][j + 1] = nch;
                        }
                    }
                }
            }

            // 2) 도치
            if ed < max_edits
                && i + 1 < lo
                && j + 1 < lc
                && obs[i] == cor[j + 1]
                && obs[i + 1] == cor[j]
                && obs[i] != obs[i + 1]
            {
                let lp = channel.transpose_cost(obs[i], obs[i + 1], None);
                if cost + lp > dp_cost[i + 2][j + 2] {
                    let mut nch = ch;
                    nch[1] += lp;
                    dp_cost[i + 2][j + 2] = cost + lp;
                    dp_ed[i + 2][j + 2] = ed + 1;
                    dp_ch[i + 2][j + 2] = nch;
                }
            }

            // 3) 관측 삭제 / 중복 연타 제거
            if ed < max_edits && i < lo {
                let prev_c = if i > 0 { Some(obs[i - 1]) } else { None };
                let next_c = if i + 1 < lo { Some(obs[i + 1]) } else { None };
                let (is_dtap, lp) = channel.delete_cost(obs[i], prev_c, next_c, None);
                if cost + lp > dp_cost[i + 1][j] {
                    let mut nch = ch;
                    if is_dtap {
                        nch[5] += lp;
                    } else {
                        nch[3] += lp;
                    }
                    dp_cost[i + 1][j] = cost + lp;
                    dp_ed[i + 1][j] = ed + 1;
                    dp_ch[i + 1][j] = nch;
                }
            }

            // 4) 끝 2키 음절 반복 제거
            if ed < max_edits
                && i + 2 == lo
                && j == lc
                && i >= 2
                && obs[i] == obs[i - 2]
                && obs[i + 1] == obs[i - 1]
            {
                let (_, lp_base) = channel.delete_cost(obs[i], Some(obs[i]), None, None);
                let lp = lp_base * 1.15;
                if cost + lp > dp_cost[i + 2][j] {
                    let mut nch = ch;
                    nch[5] += lp;
                    dp_cost[i + 2][j] = cost + lp;
                    dp_ed[i + 2][j] = ed + 1;
                    dp_ch[i + 2][j] = nch;
                }
            }

            // 5) 누락 복원 (삽입)
            if ed < max_edits && j < lc {
                let lp = channel.insert_cost();
                if cost + lp > dp_cost[i][j + 1] {
                    let mut nch = ch;
                    nch[4] += lp;
                    dp_cost[i][j + 1] = cost + lp;
                    dp_ed[i][j + 1] = ed + 1;
                    dp_ch[i][j + 1] = nch;
                }
            }
        }
    }

    if dp_cost[lo][lc] <= NEG * 0.5 {
        None
    } else {
        Some((dp_ed[lo][lc], dp_ch[lo][lc]))
    }
}

pub struct OrotAdvisor {
    model_name: String,
    model_version: String,
    beta_key: f32,
    beta_syll: f32,
    beta_syll_tri: f32,
    weights: [f32; NUM_FEATURES],

    ko_grams: FastMap<u32, f32>,
    en_grams: FastMap<u32, f32>,
    ko_ctx: FastMap<u32, f32>,
    en_ctx: FastMap<u32, f32>,

    syll_uni: FastMap<char, f32>,
    syll_bi: FastMap<(char, char), f32>,
    syll_ctx: FastMap<char, f32>,
    syll_tri: FastMap<(char, char, char), f32>,
    syll_tri_ctx: FastMap<(char, char), f32>,
    syll_uni_total: f32,
    p_cho: [f32; 19],
    p_jung: [[f32; 21]; 19],
    p_jong: [f32; 28],

    word_bi: FastMap<String, f32>,
    ko_word_logp: FastMap<String, f32>,
    en_word_logp: FastMap<String, f32>,
    ko_suffixes: FastSet<String>,
    ko_suffix_keys: Vec<(String, String)>, // (suffix, keys)
    choseong_keys: FastMap<String, String>,

    // SymSpell 1-Delete 역색인 (로드 시 자동 구축, .orot 크기 증가 0)
    sym_words: Vec<(String, String, f32)>, // (word, keys, logp) 내림차순
    sym_exact: FastMap<u64, Vec<u32>>,
    sym_del1: FastMap<u64, Vec<u32>>,

    channel: ParametricChannel,
    personal: PersonalModel,
    mid_margin: f32,
}

impl OrotAdvisor {
    pub fn load_from_path<P: AsRef<Path>>(path: P) -> io::Result<Self> {
        let file = File::open(path)?;
        Self::load_from_reader(BufReader::new(file))
    }

    pub fn load_from_reader<R: BufRead>(reader: R) -> io::Result<Self> {
        let mut model_name = String::from("orot");
        let mut model_version = String::from("v4");
        let mut beta_key = 30.0f32;
        let mut beta_syll = 15.0f32;
        let mut beta_syll_tri = 10.0f32;
        let mut weights = DEFAULT_WEIGHTS;

        let mut ko_grams: FastMap<u32, f32> =
            FastMap::with_capacity_and_hasher(50_000, Default::default());
        let mut en_grams: FastMap<u32, f32> =
            FastMap::with_capacity_and_hasher(55_000, Default::default());
        let mut ko_ctx: FastMap<u32, f32> =
            FastMap::with_capacity_and_hasher(15_000, Default::default());
        let mut en_ctx: FastMap<u32, f32> =
            FastMap::with_capacity_and_hasher(18_000, Default::default());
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
        let mut word_bi: FastMap<String, f32> =
            FastMap::with_capacity_and_hasher(60_000, Default::default());
        let mut ko_word_logp: FastMap<String, f32> =
            FastMap::with_capacity_and_hasher(170_000, Default::default());
        let mut en_word_logp: FastMap<String, f32> =
            FastMap::with_capacity_and_hasher(80_000, Default::default());
        let mut ko_suffixes: FastSet<String> =
            FastSet::with_capacity_and_hasher(128, Default::default());
        let mut choseong_keys: FastMap<String, String> =
            FastMap::with_capacity_and_hasher(32, Default::default());
        let mut op_logp = HashMap::with_capacity(16);
        let mut adj_sub_logp = HashMap::with_capacity(256);

        let mut section = String::new();
        let mut w_idx = 0usize;

        for line_res in reader.lines() {
            let line = line_res?;
            if line.is_empty() {
                continue;
            }
            if line.starts_with('[') && line.ends_with(']') {
                section = line;
                continue;
            }
            match section.as_str() {
                "[META]" => {
                    if let Some((k, v)) = line.split_once('\t') {
                        match k {
                            "name" => {
                                let t = v.trim();
                                if !t.is_empty() {
                                    model_name = t.to_string();
                                }
                            }
                            "version" => {
                                let t = v.trim();
                                if !t.is_empty() {
                                    model_version = t.to_string();
                                }
                            }
                            "format" => {}
                            _ => {
                                if let Ok(val) = v.parse::<f32>() {
                                    match k {
                                        "beta_key" => beta_key = val,
                                        "beta_syll" => beta_syll = val,
                                        "beta_syll_tri" => beta_syll_tri = val,
                                        _ => {}
                                    }
                                }
                            }
                        }
                    }
                }
                "[WEIGHTS]" => {
                    if let Some((_, v)) = line.split_once('\t') {
                        if let Ok(val) = v.parse::<f32>() {
                            if w_idx < NUM_FEATURES {
                                weights[w_idx] = val;
                                w_idx += 1;
                            }
                        }
                    }
                }
                "[KO_GRAM]" => {
                    if let Some((g, v)) = line.split_once('\t') {
                        if let Ok(val) = v.parse::<f32>() {
                            let gb = g.as_bytes();
                            let ctx = pack_gram(&gb[..gb.len() - 1]);
                            *ko_ctx.entry(ctx).or_insert(0.0) += val;
                            ko_grams.insert(pack_gram(gb), val);
                        }
                    }
                }
                "[EN_GRAM]" => {
                    if let Some((g, v)) = line.split_once('\t') {
                        if let Ok(val) = v.parse::<f32>() {
                            let gb = g.as_bytes();
                            let ctx = pack_gram(&gb[..gb.len() - 1]);
                            *en_ctx.entry(ctx).or_insert(0.0) += val;
                            en_grams.insert(pack_gram(gb), val);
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
                "[WORD_BI]" => {
                    if let Some((k, v)) = line.split_once('\t') {
                        if let Ok(val) = v.parse::<f32>() {
                            word_bi.insert(k.to_string(), val);
                        }
                    }
                }
                "[KO_WORD]" => {
                    if let Some((w, v)) = line.split_once('\t') {
                        if let Ok(val) = v.parse::<f32>() {
                            ko_word_logp.insert(w.to_string(), val);
                        }
                    }
                }
                "[EN_WORD]" => {
                    if let Some((w, v)) = line.split_once('\t') {
                        if let Ok(val) = v.parse::<f32>() {
                            en_word_logp.insert(w.to_string(), val);
                        }
                    }
                }
                "[KO_SUFFIX]" => {
                    ko_suffixes.insert(line);
                }
                "[CHOSEONG]" => {
                    let k = choseong_to_keys(&line);
                    choseong_keys.insert(k, line);
                }
                "[OP_LOGP]" => {
                    if let Some((op, v)) = line.split_once('\t') {
                        if let Ok(val) = v.parse::<f32>() {
                            op_logp.insert(op.to_string(), val);
                        }
                    }
                }
                "[ADJ_SUB]" => {
                    if let Some((pair, v)) = line.split_once('\t') {
                        let b = pair.as_bytes();
                        if b.len() == 3 && b[1] == b'>' {
                            if let Ok(val) = v.parse::<f32>() {
                                adj_sub_logp.insert((b[0], b[2]), val);
                            }
                        }
                    }
                }
                _ => {}
            }
        }

        if ko_grams.is_empty() && en_grams.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid .orot model: empty n-gram tables",
            ));
        }

        let syll_uni_total: f32 = syll_uni.values().sum();

        // 한글 초성×중성×종성 분해 음운 확률 테이블 자동 구축
        let mut cho_c = [1.0f32; 19];
        let mut jung_c = [[1.0f32; 21]; 19];
        let mut jong_c = [1.0f32; 28];
        for (&s, &cnt) in &syll_uni {
            if ('가'..='힣').contains(&s) {
                let code = (s as u32) - 0xAC00;
                let ch = (code / 588) as usize;
                let ju = ((code % 588) / 28) as usize;
                let jo = (code % 28) as usize;
                cho_c[ch] += cnt;
                jung_c[ch][ju] += cnt;
                jong_c[jo] += cnt;
            }
        }
        let cho_tot: f32 = cho_c.iter().sum();
        let mut p_cho = [0.0f32; 19];
        for i in 0..19 {
            p_cho[i] = cho_c[i] / cho_tot;
        }
        let mut p_jung = [[0.0f32; 21]; 19];
        for i in 0..19 {
            let row_tot: f32 = jung_c[i].iter().sum();
            for j in 0..21 {
                p_jung[i][j] = jung_c[i][j] / row_tot;
            }
        }
        let jong_tot: f32 = jong_c.iter().sum();
        let mut p_jong = [0.0f32; 28];
        for j in 0..28 {
            p_jong[j] = jong_c[j] / jong_tot;
        }

        let ko_suffix_keys: Vec<(String, String)> = ko_suffixes
            .iter()
            .map(|s| (s.clone(), text_to_keys(s)))
            .collect();

        // SymSpell 1-Delete 역색인 구축 (빈도 내림차순)
        let mut items: Vec<(String, f32)> = ko_word_logp
            .iter()
            .filter_map(|(w, &lp)| {
                let clen = w.chars().count();
                if (2..=8).contains(&clen) {
                    Some((w.clone(), lp))
                } else {
                    None
                }
            })
            .collect();
        items.sort_by(|a, b| b.1.total_cmp(&a.1));

        let mut sym_words: Vec<(String, String, f32)> = Vec::with_capacity(items.len());
        let mut sym_exact: FastMap<u64, Vec<u32>> =
            FastMap::with_capacity_and_hasher(items.len(), Default::default());
        let mut sym_del1: FastMap<u64, Vec<u32>> =
            FastMap::with_capacity_and_hasher(items.len() * 4, Default::default());

        for (w, lp) in items {
            let k = text_to_keys(&w);
            let kb = k.as_bytes();
            if !(3..=22).contains(&kb.len()) || !kb.iter().all(|b| b.is_ascii_alphabetic()) {
                continue;
            }
            let wid = sym_words.len() as u32;
            let kl: Vec<u8> = kb.iter().map(|b| b.to_ascii_lowercase()).collect();
            let h0 = hash_bytes(&kl);
            sym_exact.entry(h0).or_default().push(wid);
            for i in 0..kl.len() {
                if i > 0 && kl[i] == kl[i - 1] {
                    continue;
                }
                let hd = hash_del1(&kl, i);
                let bucket = sym_del1.entry(hd).or_default();
                if bucket.len() < 24 {
                    bucket.push(wid);
                }
            }
            sym_words.push((w, k, lp));
        }

        let channel = ParametricChannel::new(&op_logp, &adj_sub_logp);

        Ok(Self {
            model_name,
            model_version,
            beta_key,
            beta_syll,
            beta_syll_tri,
            weights,
            ko_grams,
            en_grams,
            ko_ctx,
            en_ctx,
            syll_uni,
            syll_bi,
            syll_ctx,
            syll_tri,
            syll_tri_ctx,
            syll_uni_total,
            p_cho,
            p_jung,
            p_jong,
            word_bi,
            ko_word_logp,
            en_word_logp,
            ko_suffixes,
            ko_suffix_keys,
            choseong_keys,
            sym_words,
            sym_exact,
            sym_del1,
            channel,
            personal: PersonalModel::default(),
            mid_margin: 8.5,
        })
    }

    pub fn model_name(&self) -> &str {
        &self.model_name
    }

    pub fn model_version(&self) -> &str {
        &self.model_version
    }

    pub fn model_label(&self) -> String {
        if self.model_name.is_empty() {
            self.model_version.clone()
        } else if self.model_version.is_empty() {
            self.model_name.clone()
        } else {
            format!("{} {}", self.model_name, self.model_version)
        }
    }

    pub fn reload_from_path<P: AsRef<Path>>(&mut self, path: P) -> io::Result<()> {
        let mut next = Self::load_from_path(path)?;
        std::mem::swap(&mut next.personal, &mut self.personal);
        *self = next;
        Ok(())
    }

    pub fn set_weights(&mut self, w: [f32; NUM_FEATURES]) {
        self.weights = w;
    }

    pub fn load_personal<P: AsRef<Path>>(&mut self, path: P) -> io::Result<usize> {
        self.personal.load_from_path(path)
    }

    pub fn save_personal<P: AsRef<Path>>(&self, path: P) -> io::Result<()> {
        self.personal.save_to_path(path)
    }

    pub fn personal_entry_count(&self) -> usize {
        self.personal.entry_count()
    }

    pub fn dump_personal_tsv(&self) -> String {
        self.personal.dump_exact_tsv()
    }

    pub fn remove_personal_word(&mut self, key: &str) -> bool {
        self.personal.remove_exact(key)
    }

    pub fn clear_personal(&mut self) {
        self.personal.clear();
    }

    #[inline]
    fn dot(&self, feats: &[f32; NUM_FEATURES]) -> f32 {
        let mut s = 0.0f32;
        for i in 0..NUM_FEATURES {
            s += self.weights[i] * feats[i];
        }
        s
    }

    // ------------------------------------------------------------------
    // 단일 혼합 생성 언어모델 P_LM(Y)
    // ------------------------------------------------------------------
    #[inline]
    fn step_key_logp(&self, last3: &[u8; 3], last3_len: u8, next_b: u8, lang: u8) -> f32 {
        let mut buf = [0u8; 4];
        let l = last3_len as usize;
        buf[..l].copy_from_slice(&last3[..l]);
        buf[l] = norm_key_for_lang(next_b, lang);
        let total_len = l + 1;

        let (g_map, c_map) = if lang == 0 {
            (&self.ko_grams, &self.ko_ctx)
        } else {
            (&self.en_grams, &self.en_ctx)
        };
        let beta = self.beta_key;
        let mut p = 1.0f32 / if lang == 0 { 35.0 } else { 28.0 };
        for n in 1..=total_len {
            let start = total_len - n;
            let ctx = pack_gram(&buf[start..total_len - 1]);
            let Some(&c_c) = c_map.get(&ctx) else {
                break;
            };
            let gram = pack_gram(&buf[start..total_len]);
            let c_g = g_map.get(&gram).copied().unwrap_or(0.0);
            p = (c_g + beta * p) / (c_c + beta);
        }
        p.ln()
    }

    fn raw_key_logp(&self, keys: &[u8], lang: u8) -> f32 {
        let mut last3 = [b'^', 0, 0];
        let mut last3_len = 1u8;
        let mut tot = 0.0f32;
        for &b in keys {
            tot += self.step_key_logp(&last3, last3_len, b, lang);
            let nb = norm_key_for_lang(b, lang);
            if last3_len < 3 {
                last3[last3_len as usize] = nb;
                last3_len += 1;
            } else {
                last3[0] = last3[1];
                last3[1] = last3[2];
                last3[2] = nb;
            }
        }
        tot += self.step_key_logp(&last3, last3_len, b'$', lang);
        tot
    }

    #[inline]
    fn step_syll_logp(&self, prev2_s: char, prev_s: char, cur_s: char) -> f32 {
        let beta = self.beta_syll;
        let c_uni = self.syll_uni.get(&cur_s).copied().unwrap_or(0.0);
        let mut p = if ('가'..='힣').contains(&cur_s) {
            let code = (cur_s as u32) - 0xAC00;
            let ch = (code / 588) as usize;
            let ju = ((code % 588) / 28) as usize;
            let jo = (code % 28) as usize;
            let pf = self.p_cho[ch] * self.p_jung[ch][ju] * self.p_jong[jo];
            let alpha_f = 0.15 * self.syll_uni_total;
            (c_uni + alpha_f * pf) / (self.syll_uni_total + alpha_f)
        } else {
            (c_uni + 5.0) / (self.syll_uni_total + 12500.0)
        };
        if let Some(&c_ctx) = self.syll_ctx.get(&prev_s) {
            let c_bi = self.syll_bi.get(&(prev_s, cur_s)).copied().unwrap_or(0.0);
            let beta_eff = beta.max(0.05 * c_ctx);
            p = (c_bi + beta_eff * p) / (c_ctx + beta_eff);
        }
        if prev2_s != '\0' {
            if let Some(&tri_ctx) = self.syll_tri_ctx.get(&(prev2_s, prev_s)) {
                let c_tri = self
                    .syll_tri
                    .get(&(prev2_s, prev_s, cur_s))
                    .copied()
                    .unwrap_or(0.0);
                let bt = self.beta_syll_tri;
                let bt_eff = bt.max(0.05 * tri_ctx);
                p = (c_tri + bt_eff * p) / (tri_ctx + bt_eff);
            }
        }
        p.ln()
    }

    fn ko_syll_seq_logp(&self, word: &str) -> f32 {
        let mut p2 = '\0';
        let mut p1 = '^';
        let mut tot = 0.0f32;
        for ch in word.chars() {
            tot += self.step_syll_logp(p2, p1, ch);
            p2 = p1;
            p1 = ch;
        }
        tot += self.step_syll_logp(p2, p1, '$');
        tot
    }

    fn morph_ko_vocab_logp(&self, word: &str) -> f32 {
        if let Some(&wl) = self.ko_word_logp.get(word) {
            return wl;
        }
        let n = word.chars().count();
        if n >= 3 {
            for suf_len in [3usize, 2, 1] {
                if n >= suf_len + 2 {
                    let split_byte = word
                        .char_indices()
                        .nth(n - suf_len)
                        .map(|(idx, _)| idx)
                        .unwrap_or(word.len());
                    let stem = &word[..split_byte];
                    let suf = &word[split_byte..];
                    if self.ko_suffixes.contains(suf) {
                        if let Some(&sw) = self.ko_word_logp.get(stem) {
                            if sw > -13.5 {
                                return sw - 2.5;
                            }
                        }
                    }
                }
            }
        }
        f32::NEG_INFINITY
    }

    fn segment_lm_logp(
        &self,
        lang: u8,
        seg_keys: &str,
        rendered: &str,
        broken: usize,
        is_whole: bool,
        is_final: bool,
    ) -> f32 {
        if lang == 0 {
            if is_whole && self.choseong_keys.contains_key(&seg_keys.to_ascii_lowercase()) {
                return -7.5;
            }
            if broken > 0 {
                return LOG_1_LAM + self.raw_key_logp(seg_keys.as_bytes(), 0);
            }
            if !is_whole && is_final && self.ko_suffixes.contains(rendered) {
                return -2.5;
            }
            let v_lp = self.morph_ko_vocab_logp(rendered);
            let s_lp = self.ko_syll_seq_logp(rendered);
            logaddexp(LOG_LAM + v_lp, LOG_1_LAM + s_lp)
        } else {
            let low = seg_keys.to_ascii_lowercase();
            let is_upper = seg_keys.len() >= 2 && seg_keys.bytes().all(|b| b.is_ascii_uppercase());
            let v_lp = if let Some(&wl) = self.en_word_logp.get(&low) {
                wl
            } else if is_upper {
                -9.5
            } else {
                f32::NEG_INFINITY
            };
            let s_lp = self.raw_key_logp(seg_keys.as_bytes(), 1);
            logaddexp(LOG_LAM + v_lp, LOG_1_LAM + s_lp)
        }
    }

    fn context_bias(&self, prev_words: &[PrevWord], app_profile: AppProfile) -> f32 {
        let mut bias = 0.0f32;
        if !prev_words.is_empty() {
            let mut decay = 1.0f32;
            let mut w_sum = 0.0f32;
            let start = prev_words.len().saturating_sub(4);
            for pw in prev_words[start..].iter().rev() {
                bias += match pw.mode {
                    Mode::Korean => decay,
                    Mode::English => -decay,
                };
                w_sum += decay;
                decay *= 0.55;
            }
            bias = (bias / w_sum.max(1e-6)) * 2.0;
        }
        if app_profile == AppProfile::Terminal {
            bias -= 1.2;
        }
        bias
    }

    #[allow(clippy::too_many_arguments)]
    fn score_candidate(
        &self,
        segs: &[(u8, &str, &str)], // (lang, seg_keys, rendered)
        edits: u8,
        ch_vec: [f32; 6],
        obs_keys: &str,
        mode: Mode,
        keep_text: &str,
        ctx_bias: f32,
        prev_ko: &str,
        pers_ko: f32,
    ) -> Hypothesis {
        let n_segs = segs.len();
        let is_whole = n_segs == 1;
        let mut lm = 0.0f32;
        let mut broken = 0usize;
        let mut text = String::new();

        for (idx, &(lang, sk, rend)) in segs.iter().enumerate() {
            let is_final = idx + 1 == n_segs;
            let mut b = 0usize;
            if lang == 0
                && !(is_whole && self.choseong_keys.contains_key(&sk.to_ascii_lowercase()))
            {
                let (_, viol) = keys_to_hangul(sk);
                b = viol.len();
                broken += b;
            }
            lm += self.segment_lm_logp(lang, sk, rend, b, is_whole, is_final);
            text.push_str(rend);
        }

        let out_mode = if segs[n_segs - 1].0 == 0 {
            Mode::Korean
        } else {
            Mode::English
        };
        let switches = (n_segs - 1) as u8;

        let mut feats = [0.0f32; NUM_FEATURES];
        feats[0] = lm;
        for k in 0..6 {
            feats[1 + k] = ch_vec[k];
        }
        feats[7] = edits as f32;
        feats[8] = switches as f32;
        feats[9] = broken as f32;
        if out_mode == Mode::Korean && !prev_ko.is_empty() && !text.is_empty() {
            let mut wb_key = String::with_capacity(prev_ko.len() + 1 + text.len());
            wb_key.push_str(prev_ko);
            wb_key.push(' ');
            wb_key.push_str(&text);
            feats[10] = self.word_bi.get(&wb_key).copied().unwrap_or(0.0);
        }
        feats[11] = if out_mode == Mode::Korean {
            ctx_bias
        } else {
            -ctx_bias
        };
        if text == keep_text && edits == 0 {
            feats[12] = 1.0;
        }
        if out_mode == mode {
            feats[13] = 1.0;
        }

        let mut score = self.dot(&feats);
        // 온라인 개인화 점수 반영 (0-edit 단일 구간)
        if edits == 0 && switches == 0 && obs_keys.len() >= 2 {
            score += if out_mode == Mode::Korean {
                pers_ko * 4.0
            } else {
                -pers_ko * 4.0
            };
        }

        Hypothesis {
            text,
            mode: out_mode,
            edits,
            switches,
            feats,
            score,
        }
    }

    fn decode_kbest(
        &self,
        keys: &str,
        mode: Mode,
        prev_words: &[PrevWord],
        app_profile: AppProfile,
        k: usize,
    ) -> Vec<Hypothesis> {
        let kb = keys.as_bytes();
        if kb.is_empty() || !kb.iter().all(|b| b.is_ascii_alphabetic()) {
            return Vec::new();
        }

        let (raw_ko, raw_viol) = keys_to_hangul(keys);
        let keep_text: &str = if mode == Mode::Korean { &raw_ko } else { keys };
        let ctx_bias = self.context_bias(prev_words, app_profile);
        let prev_ko = prev_words
            .iter()
            .rev()
            .find(|pw| pw.mode == Mode::Korean)
            .map(|pw| pw.text.as_str())
            .unwrap_or("");
        let pers_ko = self.personal.word_bias(keys);

        let mut best_by_text: FastMap<String, Hypothesis> =
            FastMap::with_capacity_and_hasher(64, Default::default());

        let mut add_hyp = |h: Hypothesis| {
            let replace = match best_by_text.get(&h.text) {
                Some(prev) => h.score > prev.score,
                None => true,
            };
            if replace {
                best_by_text.insert(h.text.clone(), h);
            }
        };

        // 1) 0-edit 단일 KO / 단일 EN (초성 채팅체 포함)
        let low = keys.to_ascii_lowercase();
        if let Some(slang) = self.choseong_keys.get(&low) {
            add_hyp(self.score_candidate(
                &[(0, keys, slang.as_str())],
                0,
                [0.0; 6],
                keys,
                mode,
                keep_text,
                ctx_bias,
                prev_ko,
                pers_ko,
            ));
        }
        add_hyp(self.score_candidate(
            &[(0, keys, &raw_ko)],
            0,
            [0.0; 6],
            keys,
            mode,
            keep_text,
            ctx_bias,
            prev_ko,
            pers_ko,
        ));
        add_hyp(self.score_candidate(
            &[(1, keys, keys)],
            0,
            [0.0; 6],
            keys,
            mode,
            keep_text,
            ctx_bias,
            prev_ko,
            pers_ko,
        ));

        // 2) SymSpell 1-Delete 어휘 역색인 후보 (긴 단어 오타 + 선행 낱자모 + 형태소 1-edit)
        let kl = low.as_bytes();
        let mut cand_ids: FastSet<u32> = FastSet::with_capacity_and_hasher(128, Default::default());
        let h0 = hash_bytes(kl);
        if let Some(v) = self.sym_exact.get(&h0) {
            cand_ids.extend(v.iter().copied());
        }
        if let Some(v) = self.sym_del1.get(&h0) {
            cand_ids.extend(v.iter().copied());
        }
        for i in 0..kl.len() {
            if i > 0 && kl[i] == kl[i - 1] {
                continue;
            }
            let hd = hash_del1(kl, i);
            if let Some(v) = self.sym_exact.get(&hd) {
                cand_ids.extend(v.iter().copied());
            }
            if let Some(v) = self.sym_del1.get(&hd) {
                cand_ids.extend(v.iter().copied());
            }
        }
        let mut sorted_ids: Vec<u32> = cand_ids.into_iter().collect();
        // sym_words는 이미 빈도(logp) 내림차순이므로 wid 오름차순 == 빈도 내림차순!
        sorted_ids.sort_unstable();
        sorted_ids.truncate(60);

        for wid in sorted_ids {
            let (w, wk, _) = &self.sym_words[wid as usize];
            if wk == keys {
                continue;
            }
            if let Some((ed, ch_vec)) = align_physical_edits(kb, wk.as_bytes(), &self.channel, 2) {
                add_hyp(self.score_candidate(
                    &[(0, wk.as_str(), w.as_str())],
                    ed,
                    ch_vec,
                    keys,
                    mode,
                    keep_text,
                    ctx_bias,
                    prev_ko,
                    pers_ko,
                ));
            }
        }

        // 끝 2키 음절 반복 제거 (믿은게게 -> 믿은게, 형태소 포함 O(1))
        if kb.len() >= 6 && kb[kb.len() - 2..] == kb[kb.len() - 4..kb.len() - 2] {
            let nk = &keys[..kb.len() - 2];
            let (rk, rv) = keys_to_hangul(nk);
            if rv.is_empty() {
                let (_, lp_base) =
                    self.channel
                        .delete_cost(kb[kb.len() - 2], Some(kb[kb.len() - 2]), None, None);
                let mut ch_vec = [0.0f32; 6];
                ch_vec[5] = lp_base * 1.15;
                add_hyp(self.score_candidate(
                    &[(0, nk, &rk)],
                    1,
                    ch_vec,
                    keys,
                    mode,
                    keep_text,
                    ctx_bias,
                    prev_ko,
                    pers_ko,
                ));
            }
        }

        // 형태소(사전 어간 + 조사/어미 1-edit, 예: 업데이트도미 -> 업데이트됨)
        let raw_chars = raw_ko.chars().count();
        if raw_chars >= 3 {
            for suf_len in [2usize, 1] {
                let split_byte = raw_ko
                    .char_indices()
                    .nth(raw_chars - suf_len)
                    .map(|(idx, _)| idx)
                    .unwrap_or(raw_ko.len());
                let stem = &raw_ko[..split_byte];
                if self.ko_word_logp.contains_key(stem) {
                    let stem_k = text_to_keys(stem);
                    if keys.starts_with(&stem_k) {
                        let tail_obs = &kb[stem_k.len()..];
                        for (suf, suf_k) in &self.ko_suffix_keys {
                            let sb = suf_k.as_bytes();
                            if tail_obs.len().abs_diff(sb.len()) <= 2 && tail_obs != sb {
                                if let Some((ed, ch_vec)) =
                                    align_physical_edits(tail_obs, sb, &self.channel, 1)
                                {
                                    let full_k = format!("{stem_k}{suf_k}");
                                    let full_w = format!("{stem}{suf}");
                                    add_hyp(self.score_candidate(
                                        &[(0, &full_k, &full_w)],
                                        ed,
                                        ch_vec,
                                        keys,
                                        mode,
                                        keep_text,
                                        ctx_bias,
                                        prev_ko,
                                        pers_ko,
                                    ));
                                }
                            }
                        }
                    }
                }
            }
        }

        // 3) 로컬 물리 1-edit (깨진 OOV 한글 복구)
        if !raw_viol.is_empty() || kb.len() <= 8 {
            let n = kb.len();
            let mut positions: Vec<usize> = if n <= 8 {
                (0..n).collect()
            } else {
                let mut ps = Vec::new();
                for &v in &raw_viol {
                    for d in [-1isize, 0, 1] {
                        let idx = (v as isize + d).clamp(0, (n - 1) as isize) as usize;
                        if !ps.contains(&idx) {
                            ps.push(idx);
                        }
                    }
                }
                ps
            };
            positions.sort_unstable();

            let mut seen_local: FastSet<String> = FastSet::default();
            seen_local.insert(keys.to_string());

            for i in positions {
                let c = kb[i];
                // Shift 토글
                if let Some(sp) = shift_pair(c) {
                    let mut nb = kb.to_vec();
                    nb[i] = sp;
                    if let Ok(nk) = String::from_utf8(nb) {
                        if seen_local.insert(nk.clone()) {
                            let (rk, rv) = keys_to_hangul(&nk);
                            if rv.is_empty() {
                                let mut ch = [0.0f32; 6];
                                ch[0] = self.channel.shift_cost(c, None);
                                add_hyp(self.score_candidate(
                                    &[(0, &nk, &rk)],
                                    1,
                                    ch,
                                    keys,
                                    mode,
                                    keep_text,
                                    ctx_bias,
                                    prev_ko,
                                    pers_ko,
                                ));
                            }
                        }
                    }
                }
                // 인접 키 치환
                for &(nbr, dlp) in self.channel.neighbors_of(c) {
                    let mut nb = kb.to_vec();
                    nb[i] = nbr;
                    if let Ok(nk) = String::from_utf8(nb) {
                        if seen_local.insert(nk.clone()) {
                            let (rk, rv) = keys_to_hangul(&nk);
                            if rv.is_empty() {
                                let mut ch = [0.0f32; 6];
                                ch[2] = self.channel.sub_cost(dlp);
                                add_hyp(self.score_candidate(
                                    &[(0, &nk, &rk)],
                                    1,
                                    ch,
                                    keys,
                                    mode,
                                    keep_text,
                                    ctx_bias,
                                    prev_ko,
                                    pers_ko,
                                ));
                            }
                        }
                    }
                }
                // 삭제 / 중복 연타
                if n >= 3 {
                    let mut nb = Vec::with_capacity(n - 1);
                    nb.extend_from_slice(&kb[..i]);
                    nb.extend_from_slice(&kb[i + 1..]);
                    if let Ok(nk) = String::from_utf8(nb) {
                        if seen_local.insert(nk.clone()) {
                            let (rk, rv) = keys_to_hangul(&nk);
                            if rv.is_empty() {
                                let prev_c = if i > 0 { Some(kb[i - 1]) } else { None };
                                let next_c = if i + 1 < n { Some(kb[i + 1]) } else { None };
                                let (is_dtap, lp) =
                                    self.channel.delete_cost(c, prev_c, next_c, None);
                                let mut ch = [0.0f32; 6];
                                if is_dtap {
                                    ch[5] = lp;
                                } else {
                                    ch[3] = lp;
                                }
                                add_hyp(self.score_candidate(
                                    &[(0, &nk, &rk)],
                                    1,
                                    ch,
                                    keys,
                                    mode,
                                    keep_text,
                                    ctx_bias,
                                    prev_ko,
                                    pers_ko,
                                ));
                            }
                        }
                    }
                }
                // 도치
                if i + 1 < n && kb[i] != kb[i + 1] {
                    let mut nb = kb.to_vec();
                    nb.swap(i, i + 1);
                    if let Ok(nk) = String::from_utf8(nb) {
                        if seen_local.insert(nk.clone()) {
                            let (rk, rv) = keys_to_hangul(&nk);
                            if rv.is_empty() {
                                let mut ch = [0.0f32; 6];
                                ch[1] = self.channel.transpose_cost(kb[i], kb[i + 1], None);
                                add_hyp(self.score_candidate(
                                    &[(0, &nk, &rk)],
                                    1,
                                    ch,
                                    keys,
                                    mode,
                                    keep_text,
                                    ctx_bias,
                                    prev_ko,
                                    pers_ko,
                                ));
                            }
                        }
                    }
                }
            }
        }

        // 4) 2구간 혼합어 (EN+KO, KO+EN — 최대 1회 전환으로 3구간 기형 오분절 원천 차단)
        let n = kb.len();
        if (3..=24).contains(&n) {
            for split in 2..(n - 1) {
                let left = &keys[..split];
                let right = &keys[split..];

                // 4-a) EN + KO
                if is_clean_en_case(left) {
                    let l_low = left.to_ascii_lowercase();
                    let l_upper =
                        left.len() >= 2 && left.bytes().all(|b| b.is_ascii_uppercase());
                    let l_known_en = self.en_word_logp.contains_key(&l_low) || l_upper;
                    let l_ko_broken = !keys_to_hangul(left).1.is_empty();
                    let l_has_vowel = l_low
                        .bytes()
                        .any(|b| matches!(b, b'a' | b'e' | b'i' | b'o' | b'u' | b'y'));
                    if l_known_en || (left.len() >= 3 && l_ko_broken && l_has_vowel) {
                        let (r_ko, r_viol) = keys_to_hangul(right);
                        if r_viol.is_empty()
                            && (self.ko_suffixes.contains(&r_ko)
                                || (r_ko.chars().count() >= 2
                                    && self.morph_ko_vocab_logp(&r_ko) > -14.5))
                        {
                            add_hyp(self.score_candidate(
                                &[(1, left, left), (0, right, &r_ko)],
                                0,
                                [0.0; 6],
                                keys,
                                mode,
                                keep_text,
                                ctx_bias,
                                prev_ko,
                                pers_ko,
                            ));
                        }
                        // EN + 조사 1-edit (commit햇다 -> commit했다, git으ㅗㄹ -> git으로)
                        let rb = right.as_bytes();
                        for (suf, suf_k) in &self.ko_suffix_keys {
                            let sb = suf_k.as_bytes();
                            if rb.len().abs_diff(sb.len()) <= 1 && rb != sb {
                                if let Some((ed, ch_vec)) =
                                    align_physical_edits(rb, sb, &self.channel, 1)
                                {
                                    add_hyp(self.score_candidate(
                                        &[(1, left, left), (0, suf_k.as_str(), suf.as_str())],
                                        ed,
                                        ch_vec,
                                        keys,
                                        mode,
                                        keep_text,
                                        ctx_bias,
                                        prev_ko,
                                        pers_ko,
                                    ));
                                }
                            }
                        }
                    }
                }

                // 4-b) KO + EN (이거git, 대대대댄dance)
                if right.len() >= 3 && is_clean_en_case(right) {
                    let r_low = right.to_ascii_lowercase();
                    let r_upper = right.bytes().all(|b| b.is_ascii_uppercase());
                    if self.en_word_logp.contains_key(&r_low) || r_upper {
                        let (l_ko, l_viol) = keys_to_hangul(left);
                        if l_viol.is_empty() && l_ko.chars().count() >= 2 {
                            add_hyp(self.score_candidate(
                                &[(0, left, &l_ko), (1, right, right)],
                                0,
                                [0.0; 6],
                                keys,
                                mode,
                                keep_text,
                                ctx_bias,
                                prev_ko,
                                pers_ko,
                            ));
                        }
                    }
                }
            }
        }

        let mut hyps: Vec<Hypothesis> = best_by_text.into_values().collect();
        hyps.sort_by(|a, b| b.score.total_cmp(&a.score));
        hyps.truncate(k);
        hyps
    }

    fn keys_string(ks: &[KeyStroke]) -> String {
        ks.iter().map(|k| k.to_char()).collect()
    }
}

impl Advisor for OrotAdvisor {
    fn on_key(&mut self, ctx: &AdvisorContext) -> Option<Suggestion> {
        if ctx.manual_switch || ctx.keys.len() < 4 || ctx.keys.len() > 24 {
            return None;
        }
        let keys = Self::keys_string(ctx.keys);
        if !keys.bytes().all(|b| b.is_ascii_alphabetic()) {
            return None;
        }
        let (raw_ko, raw_viol) = keys_to_hangul(&keys);
        let low = keys.to_ascii_lowercase();

        // KO 모드에서 4키 이상 한글 조합이 깨지고 영어 LM이 압도적이면 즉시 전환
        if ctx.mode == Mode::Korean && !raw_viol.is_empty() {
            let ko_lp = self.raw_key_logp(keys.as_bytes(), 0);
            let en_lp = self.raw_key_logp(keys.as_bytes(), 1);
            let pers = self.personal.word_bias(&keys);
            if en_lp - ko_lp - pers > self.mid_margin && !self.choseong_keys.contains_key(&low) {
                return Some(Suggestion {
                    text: keys,
                    mode: Mode::English,
                    reason: SuggestionReason::AutoLangSwitch,
                    score: en_lp - ko_lp,
                    breakdown: ScoreBreakdown {
                        lm_score: en_lp - ko_lp,
                        personal_score: -pers,
                        detail: "MidWord(KO->EN)".to_string(),
                        ..Default::default()
                    },
                });
            }
        }
        // EN 모드에서 4키 이상 한글 완성형 + 사전 단어이고 영어 OOV이면 즉시 전환
        if ctx.mode == Mode::English
            && raw_viol.is_empty()
            && !self.en_word_logp.contains_key(&low)
            && self.ko_word_logp.contains_key(&raw_ko)
        {
            let ko_lp = self.ko_syll_seq_logp(&raw_ko);
            let en_lp = self.raw_key_logp(keys.as_bytes(), 1);
            let pers = self.personal.word_bias(&keys);
            if ko_lp - en_lp + pers > self.mid_margin {
                return Some(Suggestion {
                    text: raw_ko,
                    mode: Mode::Korean,
                    reason: SuggestionReason::AutoLangSwitch,
                    score: ko_lp - en_lp,
                    breakdown: ScoreBreakdown {
                        lm_score: ko_lp - en_lp,
                        personal_score: pers,
                        detail: "MidWord(EN->KO)".to_string(),
                        ..Default::default()
                    },
                });
            }
        }
        None
    }

    fn on_word_end(&mut self, ctx: &AdvisorContext) -> Option<Suggestion> {
        if ctx.keys.len() < 2 || ctx.keys.len() > 24 {
            return None;
        }
        let keys = Self::keys_string(ctx.keys);
        if !keys.bytes().all(|b| b.is_ascii_alphabetic()) {
            return None;
        }

        let (raw_ko, raw_viol) = keys_to_hangul(&keys);
        let low = keys.to_ascii_lowercase();
        let pers_ko = self.personal.word_bias(&keys);

        // Fast Path: 이미 사전에 등록된 깨짐 없는 정상 단어이고 개인화 반대 신호가 없으면 즉시 Keep
        if !ctx.manual_switch && pers_ko.abs() < 0.5 {
            if ctx.mode == Mode::Korean
                && raw_viol.is_empty()
                && self.ko_word_logp.contains_key(&raw_ko)
            {
                return None;
            }
            if ctx.mode == Mode::English
                && (self.en_word_logp.contains_key(&low)
                    || (keys.len() >= 2 && keys.bytes().all(|b| b.is_ascii_uppercase())))
                && !self.choseong_keys.contains_key(&low)
            {
                return None;
            }
        }

        let keep_text: &str = if ctx.mode == Mode::Korean {
            &raw_ko
        } else {
            &keys
        };

        let hyps = self.decode_kbest(&keys, ctx.mode, ctx.prev_words, ctx.app_profile, 5);
        let top = hyps.first()?;
        if top.text == keep_text {
            return None;
        }

        // 신뢰도 마진 게이트 (오탐 방지)
        if top.edits > 0 {
            if raw_viol.is_empty() {
                if let Some(keep_h) = hyps.iter().find(|h| h.text == keep_text) {
                    if top.score - keep_h.score < 7.0 {
                        return None;
                    }
                }
            } else if hyps.len() >= 2
                && hyps[1].text != keep_text
                && (top.score - hyps[1].score) < 2.0
            {
                return None;
            }
        }

        let reason = if top.edits > 0 && top.switches == 0 {
            SuggestionReason::TypoCorrection
        } else if top.switches > 0 {
            SuggestionReason::MixedLang
        } else if self.choseong_keys.contains_key(&low) && top.mode == Mode::Korean {
            SuggestionReason::Choseong
        } else {
            SuggestionReason::AutoLangSwitch
        };

        let lm_score = self.weights[0] * top.feats[0];
        let ch_score = (1..=6).map(|i| self.weights[i] * top.feats[i]).sum::<f32>()
            + self.weights[7] * top.feats[7];
        let ctx_score = self.weights[10] * top.feats[10] + self.weights[11] * top.feats[11];

        Some(Suggestion {
            text: top.text.clone(),
            mode: top.mode,
            reason,
            score: top.score,
            breakdown: ScoreBreakdown {
                lm_score,
                channel_score: ch_score,
                context_score: ctx_score,
                lexical_score: 0.0,
                personal_score: if top.mode == Mode::Korean {
                    pers_ko * 4.0
                } else {
                    -pers_ko * 4.0
                },
                detail: format!("OrotV4(edits={},segs={})", top.edits, top.switches + 1),
            },
        })
    }

    fn feedback(&mut self, signal: Feedback) {
        self.personal.observe(signal);
    }
}

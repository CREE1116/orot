//! 오롯(Orot) v2 통합 빔 격자 디코더 (Rust `Advisor` 구현체).
//!
//! - 단일 빔 격자 안에서 한/영 분절 + 두벌식 물리 오타 6종 + 편집거리 2 + 오타 낀 혼합어 통합 탐색
//! - 파라메트릭 물리 오타 채널 (거리·손가락·행·손 패턴 + Δt 버킷)
//! - Cost-Augmented Structured Perceptron으로 학습된 로그선형 판별 가중치
//! - 계층적 온라인 개인화 (Exact -> 키 3-gram -> 최근 단어 캐시)

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::hash::{BuildHasherDefault, Hasher};
use std::io::{self, BufRead, BufReader};
use std::path::Path;

/// Pure-std 고속 비암호학적 해셔 (FxHash) — SipHash 대비 정수/짧은 키 조회 4~5배 빠름.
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

use crate::channel::{
    ParametricChannel, KO_COMMON_JONG_KEYS, KO_CONSONANT_KEYS, KO_VOWEL_KEYS,
};
use crate::hangul::{
    choseong_to_keys, flush_hangul_stage, keys_to_hangul, shift_pair, step_hangul_stage,
    HangulStage,
};
use crate::personal::PersonalModel;
use crate::types::{
    Advisor, AdvisorContext, AppProfile, Feedback, KeyStroke, Mode, PrevWord, ScoreBreakdown,
    Suggestion, SuggestionReason,
};

pub const NUM_FEATURES: usize = 32;
const SYLL_CENTER: f32 = -5.5;

const DEFAULT_WEIGHTS: [f32; NUM_FEATURES] = [
    1.0, 0.85, 1.0, 1.0, 1.0, 1.0,
    0.85, 0.85, 0.95, 0.95, 1.0, 0.80,
    -1.2, -3.8, -0.6, -6.0, 1.0, 2.2,
    1.8, 0.4, -2.5, -2.0, -3.5,
    -1.5, 1.5, 0.8,
    1.2, 0.5, -3.0, -4.0, -3.0, -4.0,
];

#[derive(Debug, Clone)]
struct BeamState {
    lang: u8, // 0=KO, 1=EN
    seg_keys: [u8; 32],
    seg_len: u8,
    last3: [u8; 3],
    last3_len: u8,
    prev_syll: char,
    last_syll: char,
    hst: HangulStage,
    edits: u8,
    inserts: u8,
    switches: u8,
    segments: Vec<(u8, String)>, // (lang, rendered_text)
    feats: [f32; NUM_FEATURES],
    score: f32,
}

#[inline]
fn norm_key_for_lang(b: u8, lang: u8) -> u8 {
    if lang == 0 && matches!(b, b'Q' | b'W' | b'E' | b'R' | b'T' | b'O' | b'P') {
        b
    } else {
        b.to_ascii_lowercase()
    }
}

/// 6비트 문자 코드 (1..=36) -> 4키를 u32(24비트)에 무충돌 패킹!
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
        b'A'..=b'Z' => (b - b'A') as u32 + 1,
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

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct RecombKey {
    lang: u8,
    hst: HangulStage,
    last2: [u8; 2],
    last_syll: char,
    edits: u8,
    switches: u8,
    seg_cnt: u8,
    en_tail: [u8; 2],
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
    bound_syll_bi: FastMap<(char, char), f32>,
    bound_syll_ctx: FastMap<char, f32>,

    ko_word_logp: FastMap<String, f32>,
    en_word_logp: FastMap<String, f32>,
    en_valid_onsets: FastSet<String>,
    en_valid_codas: FastSet<String>,
    ko_suffixes: FastSet<String>,
    choseong_keys: FastMap<String, String>,

    channel: ParametricChannel,
    personal: PersonalModel,

    mid_margin: f32,
    beam_slots: [usize; 3],
}

impl OrotAdvisor {
    pub fn load_from_path<P: AsRef<Path>>(path: P) -> io::Result<Self> {
        let file = File::open(path)?;
        Self::load_from_reader(BufReader::new(file))
    }

    pub fn load_from_reader<R: BufRead>(reader: R) -> io::Result<Self> {
        let mut model_name = String::from("orot");
        let mut model_version = String::from("v2");
        let mut beta_key = 30.0f32;
        let mut beta_syll = 15.0f32;
        let mut beta_syll_tri = 10.0f32;
        let mut weights = DEFAULT_WEIGHTS;
        let mut ko_grams: FastMap<u32, f32> = FastMap::with_capacity_and_hasher(50_000, Default::default());
        let mut en_grams: FastMap<u32, f32> = FastMap::with_capacity_and_hasher(55_000, Default::default());
        let mut ko_ctx: FastMap<u32, f32> = FastMap::with_capacity_and_hasher(15_000, Default::default());
        let mut en_ctx: FastMap<u32, f32> = FastMap::with_capacity_and_hasher(18_000, Default::default());
        let mut syll_uni: FastMap<char, f32> = FastMap::with_capacity_and_hasher(2_000, Default::default());
        let mut syll_bi: FastMap<(char, char), f32> = FastMap::with_capacity_and_hasher(36_000, Default::default());
        let mut syll_ctx: FastMap<char, f32> = FastMap::with_capacity_and_hasher(2_000, Default::default());
        let mut syll_tri: FastMap<(char, char, char), f32> = FastMap::with_capacity_and_hasher(50_000, Default::default());
        let mut syll_tri_ctx: FastMap<(char, char), f32> = FastMap::with_capacity_and_hasher(25_000, Default::default());
        let mut word_bi: FastMap<String, f32> = FastMap::with_capacity_and_hasher(32_000, Default::default());
        let mut bound_syll_bi: FastMap<(char, char), f32> = FastMap::with_capacity_and_hasher(24_000, Default::default());
        let mut bound_syll_ctx: FastMap<char, f32> = FastMap::with_capacity_and_hasher(2_000, Default::default());
        let mut ko_word_logp: FastMap<String, f32> = FastMap::with_capacity_and_hasher(48_000, Default::default());
        let mut en_word_logp: FastMap<String, f32> = FastMap::with_capacity_and_hasher(48_000, Default::default());
        let mut ko_suffixes: FastSet<String> = FastSet::with_capacity_and_hasher(128, Default::default());
        let mut choseong_keys: FastMap<String, String> = FastMap::with_capacity_and_hasher(32, Default::default());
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
                                let trimmed = v.trim();
                                if !trimmed.is_empty() {
                                    model_name = trimmed.to_string();
                                }
                            }
                            "version" => {
                                let trimmed = v.trim();
                                if !trimmed.is_empty() {
                                    model_version = trimmed.to_string();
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
                        if let (Some(c1), Some(c2), Ok(val)) = (it.next(), it.next(), v.parse::<f32>()) {
                            syll_bi.insert((c1, c2), val);
                            *syll_ctx.entry(c1).or_insert(0.0) += val;
                        }
                    }
                }
                "[SYLL_TRI]" => {
                    if let Some((tg, v)) = line.split_once('\t') {
                        let mut it = tg.chars();
                        if let (Some(c1), Some(c2), Some(c3), Ok(val)) =
                            (it.next(), it.next(), it.next(), v.parse::<f32>())
                        {
                            syll_tri.insert((c1, c2, c3), val);
                            *syll_tri_ctx.entry((c1, c2)).or_insert(0.0) += val;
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
                "[BOUND_BI]" => {
                    if let Some((bg, v)) = line.split_once('\t') {
                        let mut it = bg.chars();
                        if let (Some(c1), Some(c2), Ok(val)) = (it.next(), it.next(), v.parse::<f32>()) {
                            bound_syll_bi.insert((c1, c2), val);
                            *bound_syll_ctx.entry(c1).or_insert(0.0) += val;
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

        // 영어 유효 시작/끝 자음군(onset/coda) 자동 추출
        let mut onset_cnt: FastMap<String, u32> = FastMap::default();
        let mut coda_cnt: FastMap<String, u32> = FastMap::default();
        for (w, &lp) in &en_word_logp {
            let b = w.as_bytes();
            if lp > -11.0
                && b.len() >= 3
                && b.iter().any(|&c| matches!(c, b'a' | b'e' | b'i' | b'o' | b'u' | b'y'))
            {
                let mut i = 0usize;
                while i < b.len() && !matches!(b[i], b'a' | b'e' | b'i' | b'o' | b'u' | b'y') {
                    i += 1;
                }
                if i >= 2 {
                    *onset_cnt.entry(w[..i].to_string()).or_insert(0) += 1;
                }
                let mut j = b.len();
                while j > 0 && !matches!(b[j - 1], b'a' | b'e' | b'i' | b'o' | b'u' | b'y') {
                    j -= 1;
                }
                if b.len() - j >= 2 {
                    *coda_cnt.entry(w[j..].to_string()).or_insert(0) += 1;
                }
            }
        }
        let en_valid_onsets: FastSet<String> = onset_cnt
            .into_iter()
            .filter(|&(_, v)| v >= 3)
            .map(|(k, _)| k)
            .collect();
        let en_valid_codas: FastSet<String> = coda_cnt
            .into_iter()
            .filter(|&(_, v)| v >= 3)
            .map(|(k, _)| k)
            .collect();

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
            bound_syll_bi,
            bound_syll_ctx,
            ko_word_logp,
            en_word_logp,
            en_valid_onsets,
            en_valid_codas,
            ko_suffixes,
            choseong_keys,
            channel,
            personal: PersonalModel::default(),
            mid_margin: 8.5,
            beam_slots: [12, 16, 8],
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

    /// 새 모델(.orot / 구형 .dat)을 검증 후 개인화 데이터를 보존하며 원자적으로 교체한다.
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

    fn raw_key_logp(&self, keys: &[u8], lang: u8, at_start: bool, at_end: bool) -> f32 {
        let mut last3 = [0u8; 3];
        let mut last3_len = 0u8;
        if at_start {
            last3[0] = b'^';
            last3_len = 1;
        }
        let mut tot = 0.0f32;
        for &b in keys {
            tot += self.step_key_logp(&last3, last3_len, b, lang);
            Self::push_last3(&mut last3, &mut last3_len, norm_key_for_lang(b, lang));
        }
        if at_end {
            tot += self.step_key_logp(&last3, last3_len, b'$', lang);
        }
        tot
    }

    #[inline]
    fn push_last3(last3: &mut [u8; 3], len: &mut u8, b: u8) {
        if *len < 3 {
            last3[*len as usize] = b;
            *len += 1;
        } else {
            last3[0] = last3[1];
            last3[1] = last3[2];
            last3[2] = b;
        }
    }

    fn is_bad_en_cluster(&self, low: &str) -> bool {
        let b = low.as_bytes();
        let n = b.len();
        let mut i = 0usize;
        while i < n && !matches!(b[i], b'a' | b'e' | b'i' | b'o' | b'u' | b'y') {
            i += 1;
        }
        if i >= 2 && !self.en_valid_onsets.contains(&low[..i]) {
            return true;
        }
        let mut j = n;
        while j > 0 && !matches!(b[j - 1], b'a' | b'e' | b'i' | b'o' | b'u' | b'y') {
            j -= 1;
        }
        if n - j >= 2 && !self.en_valid_codas.contains(&low[j..]) {
            return true;
        }
        let mut run = 0usize;
        for &c in b {
            if matches!(c, b'a' | b'e' | b'i' | b'o' | b'u' | b'y') {
                run = 0;
            } else {
                run += 1;
                if run >= 4 {
                    return true;
                }
            }
        }
        false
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
                let c_tri = self.syll_tri.get(&(prev2_s, prev_s, cur_s)).copied().unwrap_or(0.0);
                let bt = self.beta_syll_tri;
                let bt_eff = bt.max(0.05 * tri_ctx);
                p = (c_tri + bt_eff * p) / (tri_ctx + bt_eff);
            }
        }
        p.ln() - SYLL_CENTER
    }

    fn morph_ko_vocab_logp(&self, word: &str) -> (Option<f32>, bool) {
        if let Some(&wl) = self.ko_word_logp.get(word) {
            return (Some(wl), false);
        }
        let chars: Vec<char> = word.chars().collect();
        let n = chars.len();
        if n >= 2 {
            for suf_len in [3usize, 2, 1] {
                if n > suf_len {
                    let split_byte = word
                        .char_indices()
                        .nth(n - suf_len)
                        .map(|(idx, _)| idx)
                        .unwrap_or(word.len());
                    let stem = &word[..split_byte];
                    let suf = &word[split_byte..];
                    if self.ko_suffixes.contains(suf) {
                        if let Some(&sw) = self.ko_word_logp.get(stem) {
                            if sw > -12.5 {
                                return (Some(sw), true);
                            }
                        }
                    }
                }
            }
        }
        (None, false)
    }

    fn word_context_scores(&self, prev_ko: &str, cand_text: &str, cand_mode: Mode) -> (f32, f32) {
        if cand_mode != Mode::Korean || prev_ko.is_empty() || cand_text.is_empty() {
            return (0.0, 0.0);
        }
        let mut key = String::with_capacity(prev_ko.len() + 1 + cand_text.len());
        key.push_str(prev_ko);
        key.push(' ');
        key.push_str(cand_text);
        let wb = self.word_bi.get(&key).copied().unwrap_or(0.0);

        let last_p = prev_ko.chars().last().unwrap_or('\0');
        let first_c = cand_text.chars().next().unwrap_or('\0');
        let bs = if ('가'..='힣').contains(&last_p) && ('가'..='힣').contains(&first_c) {
            let uni_tot = self.syll_uni_total + 2500.0;
            let p_uni = (self.syll_uni.get(&first_c).copied().unwrap_or(0.0) + 0.5) / uni_tot;
            let c_bi = self.bound_syll_bi.get(&(last_p, first_c)).copied().unwrap_or(0.0);
            let c_ctx = self.bound_syll_ctx.get(&last_p).copied().unwrap_or(0.0);
            ((c_bi + 20.0 * p_uni) / (c_ctx + 20.0)).ln() - p_uni.ln()
        } else {
            0.0
        };
        (wb, bs)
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

    fn emit_key(
        &self,
        st: &BeamState,
        emit_b: u8,
        feat_idx: Option<usize>,
        feat_val: f32,
        add_edit: u8,
        add_ins: u8,
    ) -> BeamState {
        let mut feats = st.feats;
        feats[0] += self.step_key_logp(&st.last3, st.last3_len, emit_b, st.lang);
        if let Some(fi) = feat_idx {
            feats[fi] += feat_val;
        }
        if add_edit > 0 {
            feats[12] += add_edit as f32;
        }

        let mut new_last3 = st.last3;
        let mut new_last3_len = st.last3_len;
        Self::push_last3(&mut new_last3, &mut new_last3_len, norm_key_for_lang(emit_b, st.lang));

        let mut new_prev_syll = st.prev_syll;
        let mut new_last_syll = st.last_syll;
        let new_hst = if st.lang == 0 {
            let (nh, closed_s) = step_hangul_stage(st.hst, emit_b);
            if let Some(cs) = closed_s {
                feats[1] += self.step_syll_logp(new_prev_syll, new_last_syll, cs);
                new_prev_syll = new_last_syll;
                new_last_syll = cs;
            }
            nh
        } else {
            st.hst
        };

        let mut seg_keys = st.seg_keys;
        let mut seg_len = st.seg_len;
        if (seg_len as usize) < 32 {
            seg_keys[seg_len as usize] = emit_b;
            seg_len += 1;
        }

        BeamState {
            lang: st.lang,
            seg_keys,
            seg_len,
            last3: new_last3,
            last3_len: new_last3_len,
            prev_syll: new_prev_syll,
            last_syll: new_last_syll,
            hst: new_hst,
            edits: st.edits + add_edit,
            inserts: st.inserts + add_ins,
            switches: st.switches,
            segments: st.segments.clone(),
            feats,
            score: self.dot(&feats),
        }
    }

    fn close_segment(&self, st: &BeamState, is_final: bool) -> Option<BeamState> {
        if st.seg_len == 0 {
            return None;
        }
        let mut feats = st.feats;
        let is_whole = st.segments.is_empty() && is_final;
        let seg_slice = &st.seg_keys[..st.seg_len as usize];
        let seg_str = std::str::from_utf8(seg_slice).ok()?;

        if is_final {
            feats[0] += self.step_key_logp(&st.last3, st.last3_len, b'$', st.lang);
        }

        if st.lang == 0 {
            let low = seg_str.to_ascii_lowercase();
            if is_whole {
                if let Some(slang) = self.choseong_keys.get(&low) {
                    feats[5] += 4.2;
                    feats[15] = 0.0;
                    feats[14] += 1.0;
                    let mut segs = st.segments.clone();
                    segs.push((0, slang.clone()));
                    return Some(BeamState {
                        lang: 0,
                        seg_keys: [0; 32],
                        seg_len: 0,
                        last3: [0; 3],
                        last3_len: 0,
                        prev_syll: '\0',
                        last_syll: '^',
                        hst: HangulStage::default(),
                        edits: st.edits,
                        inserts: st.inserts,
                        switches: st.switches,
                        segments: segs,
                        feats,
                        score: self.dot(&feats),
                    });
                }
            }

            let (flushed, extra_broken) = flush_hangul_stage(st.hst);
            let total_broken = st.hst.broken.saturating_add(extra_broken);
            let mut prev2_s = st.prev_syll;
            let mut last_s = st.last_syll;
            if let Some(fs) = flushed {
                feats[1] += self.step_syll_logp(prev2_s, last_s, fs);
                prev2_s = last_s;
                last_s = fs;
            }
            if is_final && last_s != '^' {
                feats[1] += self.step_syll_logp(prev2_s, last_s, '$');
            }

            let (rendered, viol) = keys_to_hangul(seg_str);
            if !is_whole && (!viol.is_empty() || total_broken > 0) {
                return None;
            }

            feats[15] += viol.len() as f32;
            if viol.is_empty() {
                let (w_lp, is_morph) = self.morph_ko_vocab_logp(&rendered);
                let scale = if is_morph { 0.85 } else { 1.0 };
                if is_whole {
                    if let Some(wl) = w_lp {
                        feats[2] += (3.2 + 0.22 * wl).max(0.3) * scale;
                    } else if st.edits > 0 {
                        feats[20] += 1.0;
                    }
                } else if is_final && self.ko_suffixes.contains(&rendered) {
                    feats[4] += 3.8;
                } else if let Some(wl) = w_lp {
                    if rendered.chars().count() >= 2 && wl > -12.0 {
                        feats[2] += (2.8 + 0.20 * wl).max(0.5) * scale;
                    } else if rendered.chars().count() < 2 {
                        return None;
                    }
                } else if rendered.chars().count() < 2 {
                    return None;
                }
            }

            feats[14] += 1.0;
            let mut segs = st.segments.clone();
            segs.push((0, rendered));
            Some(BeamState {
                lang: 0,
                seg_keys: [0; 32],
                seg_len: 0,
                last3: [0; 3],
                last3_len: 0,
                prev_syll: '\0',
                last_syll: '^',
                hst: HangulStage::default(),
                edits: st.edits,
                inserts: st.inserts,
                switches: st.switches,
                segments: segs,
                feats,
                score: self.dot(&feats),
            })
        } else {
            // EN 분절 닫기 (하드코딩 땜질 제거 -> 순수 구조적 특징으로 표현)
            let low = seg_str.to_ascii_lowercase();
            let is_upper = seg_str.len() >= 2 && seg_str.bytes().all(|b| b.is_ascii_uppercase());
            if seg_str.len() >= 3
                && !is_upper
                && !low.bytes().any(|b| matches!(b, b'a' | b'e' | b'i' | b'o' | b'u' | b'y'))
            {
                feats[29] += 1.0;
            }
            let ko_broken = !keys_to_hangul(seg_str).1.is_empty();
            if !is_whole {
                if seg_str.len() < 2 {
                    return None;
                }
                if seg_str.len() == 2 && !is_upper && !(st.segments.is_empty() && !is_final) {
                    return None;
                }
                let ko_c = self.raw_key_logp(seg_slice, 0, st.segments.is_empty(), is_final);
                let en_c = self.raw_key_logp(seg_slice, 1, st.segments.is_empty(), is_final);
                feats[25] += (en_c - ko_c) / seg_str.len() as f32;
                if seg_str.len() == 2 && !is_upper {
                    feats[23] += 1.0;
                }
                if ko_broken {
                    feats[24] += 1.0;
                }
            }

            let en_known = self
                .en_word_logp
                .get(&low)
                .copied()
                .filter(|&wl| wl > -11.5);
            if let Some(wl) = en_known {
                feats[3] += (3.5 + 0.25 * wl).max(0.5);
            } else if is_upper {
                feats[3] += 3.2;
            } else if !is_whole {
                feats[28] += 1.0;
                let has_v = low.bytes().any(|b| matches!(b, b'a' | b'e' | b'i' | b'o' | b'u'));
                if seg_str.len() >= 3 && !has_v && !ko_broken {
                    return None;
                }
            } else {
                if seg_str.len() >= 3 && !ko_broken {
                    feats[30] += 1.0;
                    if self.is_bad_en_cluster(&low) {
                        feats[31] += 1.0;
                    }
                }
                if st.edits > 0 {
                    feats[20] += 1.0;
                }
            }

            feats[14] += 1.0;
            let mut segs = st.segments.clone();
            segs.push((1, seg_str.to_string()));
            Some(BeamState {
                lang: 1,
                seg_keys: [0; 32],
                seg_len: 0,
                last3: [0; 3],
                last3_len: 0,
                prev_syll: '\0',
                last_syll: '^',
                hst: HangulStage::default(),
                edits: st.edits,
                inserts: st.inserts,
                switches: st.switches,
                segments: segs,
                feats,
                score: self.dot(&feats),
            })
        }
    }

    fn prune_beam(&self, states: Vec<BeamState>) -> Vec<BeamState> {
        let mut best_by_key: FastMap<RecombKey, BeamState> =
            FastMap::with_capacity_and_hasher(states.len(), Default::default());
        for st in states {
            let l = st.last3_len as usize;
            let last2 = match l {
                0 => [0, 0],
                1 => [0, st.last3[0]],
                2 => [st.last3[0], st.last3[1]],
                _ => [st.last3[1], st.last3[2]],
            };
            let en_tail = if st.lang == 1 {
                let n = st.seg_len as usize;
                match n {
                    0 => [0, 0],
                    1 => [0, st.seg_keys[0]],
                    _ => [st.seg_keys[n - 2], st.seg_keys[n - 1]],
                }
            } else {
                [0, 0]
            };
            let rkey = RecombKey {
                lang: st.lang,
                hst: st.hst,
                last2,
                last_syll: st.last_syll,
                edits: st.edits,
                switches: st.switches,
                seg_cnt: st.segments.len() as u8,
                en_tail,
            };
            match best_by_key.get_mut(&rkey) {
                Some(prev) => {
                    if st.score > prev.score {
                        *prev = st;
                    }
                }
                None => {
                    best_by_key.insert(rkey, st);
                }
            }
        }

        let mut buckets: [Vec<BeamState>; 3] = [Vec::new(), Vec::new(), Vec::new()];
        for st in best_by_key.into_values() {
            let idx = (st.edits as usize).min(2);
            buckets[idx].push(st);
        }

        let mut out = Vec::with_capacity(64);
        for (idx, mut b) in buckets.into_iter().enumerate() {
            let lim = self.beam_slots[idx];
            if b.len() > lim {
                b.sort_by(|x, y| y.score.total_cmp(&x.score));
                b.truncate(lim);
            }
            out.extend(b);
        }
        out
    }

    fn keys_to_bytes(keys: &[KeyStroke]) -> Option<Vec<u8>> {
        if keys.is_empty() {
            return None;
        }
        let mut out = Vec::with_capacity(keys.len());
        for &ks in keys {
            let ch = ks.to_char();
            if !ch.is_ascii_alphabetic() {
                return None;
            }
            out.push(ch as u8);
        }
        Some(out)
    }
}

impl Advisor for OrotAdvisor {
    fn on_key(&mut self, ctx: &AdvisorContext) -> Option<Suggestion> {
        if ctx.keys.len() < 3 || ctx.manual_switch {
            return None;
        }
        let kb = Self::keys_to_bytes(ctx.keys)?;
        let keys_str = std::str::from_utf8(&kb).ok()?;
        let ko_lp = self.raw_key_logp(&kb, 0, true, false);
        let en_lp = self.raw_key_logp(&kb, 1, true, false);
        let ctx_b = self.context_bias(ctx.prev_words, ctx.app_profile);
        let p_bias = self.personal.word_bias(keys_str);
        let diff = (ko_lp - en_lp) + ctx_b + p_bias;

        match ctx.mode {
            Mode::Korean if diff < -self.mid_margin => Some(Suggestion {
                text: keys_str.to_string(),
                mode: Mode::English,
                reason: SuggestionReason::AutoLangSwitch,
                score: -diff,
                breakdown: ScoreBreakdown {
                    lm_score: en_lp - ko_lp,
                    context_score: -ctx_b,
                    personal_score: -p_bias,
                    detail: "on_key(KO->EN)".to_string(),
                    ..Default::default()
                },
            }),
            Mode::English if diff > self.mid_margin => {
                let (ko_text, viol) = keys_to_hangul(keys_str);
                if viol.is_empty() {
                    return Some(Suggestion {
                        text: ko_text,
                        mode: Mode::Korean,
                        reason: SuggestionReason::AutoLangSwitch,
                        score: diff,
                        breakdown: ScoreBreakdown {
                            lm_score: ko_lp - en_lp,
                            context_score: ctx_b,
                            personal_score: p_bias,
                            detail: "on_key(EN->KO)".to_string(),
                            ..Default::default()
                        },
                    });
                }
                None
            }
            _ => None,
        }
    }

    fn on_word_end(&mut self, ctx: &AdvisorContext) -> Option<Suggestion> {
        let kb = Self::keys_to_bytes(ctx.keys)?;
        let n = kb.len();
        let keys_str = std::str::from_utf8(&kb).ok()?;
        let (ko_default, ko_viol) = keys_to_hangul(keys_str);
        let default_text = match ctx.mode {
            Mode::Korean => ko_default.clone(),
            Mode::English => keys_str.to_string(),
        };
        let orig_syll_len = default_text.chars().count();

        let ctx_b = self.context_bias(ctx.prev_words, ctx.app_profile);
        let p_bias = self.personal.word_bias(keys_str);

        // 수동 한영 전환 직후에는 극보수적으로 Keep
        if ctx.manual_switch {
            let ko_lp = self.raw_key_logp(&kb, 0, true, true);
            let en_lp = self.raw_key_logp(&kb, 1, true, true);
            if (ko_lp - en_lp).abs() < 15.0 {
                return None;
            }
        }

        // 원본 한글이 깨짐 없이 모든 음절 전이가 자연스러운지 체크
        let mut orig_is_clean_ko = false;
        if ctx.mode == Mode::Korean && ko_viol.is_empty() && !ko_default.is_empty() {
            let mut min_s = 0.0f32;
            let mut prev2_s = '\0';
            let mut prev_s = '^';
            for ch in ko_default.chars() {
                let lp = self.step_syll_logp(prev2_s, prev_s, ch);
                if lp < min_s {
                    min_s = lp;
                }
                prev2_s = prev_s;
                prev_s = ch;
            }
            orig_is_clean_ko = min_s > (-7.2 - SYLL_CENTER);
        }

        // Fast Path: 이미 사전에 등재된 정상 고빈도 단어이고 깨짐이 없으면 오타 전이 스킵!
        let is_known_clean_keep = match ctx.mode {
            Mode::Korean => {
                ko_viol.is_empty()
                    && self.ko_word_logp.get(&ko_default).copied().map_or(false, |v| v > -12.5)
            }
            Mode::English => self
                .en_word_logp
                .get(&keys_str.to_ascii_lowercase())
                .copied()
                .map_or(false, |v| v > -11.5),
        };
        let max_edits: u8 = if is_known_clean_keep || n <= 2 {
            0
        } else if n <= 4 {
            1
        } else {
            2
        };

        let mut beams: Vec<Vec<BeamState>> = vec![Vec::new(); n + 1];
        for init_lang in [0u8, 1u8] {
            beams[0].push(BeamState {
                lang: init_lang,
                seg_keys: [0; 32],
                seg_len: 0,
                last3: [b'^', 0, 0],
                last3_len: 1,
                prev_syll: '\0',
                last_syll: '^',
                hst: HangulStage::default(),
                edits: 0,
                inserts: 0,
                switches: 0,
                segments: Vec::new(),
                feats: [0.0; NUM_FEATURES],
                score: 0.0,
            });
        }

        for i in 0..n {
            if beams[i].is_empty() {
                continue;
            }
            let raw_beam = std::mem::take(&mut beams[i]);
            let cur_beam = if i > 0 { self.prune_beam(raw_beam) } else { raw_beam };

            let obs_b = kb[i];
            let prev_obs = if i > 0 { Some(kb[i - 1]) } else { None };
            let next_obs = if i + 1 < n { Some(kb[i + 1]) } else { None };
            let dt_ms: Option<u32> = None;

            let mut expanded = Vec::with_capacity(cur_beam.len() * 2);
            if i >= 2 && n >= 4 {
                for st in &cur_beam {
                    if st.switches < 2 && st.seg_len >= 2 {
                        if let Some(closed) = self.close_segment(st, false) {
                            let mut feats = closed.feats;
                            feats[13] += 1.0;
                            expanded.push(BeamState {
                                lang: 1 - st.lang,
                                seg_keys: [0; 32],
                                seg_len: 0,
                                last3: [0; 3],
                                last3_len: 0,
                                prev_syll: '\0',
                                last_syll: '^',
                                hst: HangulStage::default(),
                                edits: closed.edits,
                                inserts: closed.inserts,
                                switches: closed.switches + 1,
                                segments: closed.segments,
                                feats,
                                score: self.dot(&feats),
                            });
                        }
                    }
                }
            }
            expanded.extend(cur_beam);

            for st in &expanded {
                // 1) 동일 (Identity)
                beams[i + 1].push(self.emit_key(st, obs_b, None, 0.0, 0, 0));

                if st.lang != 0 || st.edits >= max_edits {
                    continue;
                }

                // 2) Shift 토글
                if let Some(sp) = shift_pair(obs_b) {
                    let sc = self.channel.shift_cost(obs_b, dt_ms);
                    beams[i + 1].push(self.emit_key(st, sp, Some(6), sc, 1, 0));
                }

                // 3) 인접 키 치환
                for &(nbr, delta_lp) in self.channel.neighbors_of(obs_b) {
                    let sc = self.channel.sub_cost(delta_lp);
                    beams[i + 1].push(self.emit_key(st, nbr, Some(8), sc, 1, 0));
                }

                // 4) 삭제 (관측 키 건너뜀)
                let (is_dtap, dc) = self.channel.delete_cost(obs_b, prev_obs, next_obs, dt_ms);
                let mut feats_del = st.feats;
                feats_del[if is_dtap { 11 } else { 9 }] += dc;
                feats_del[12] += 1.0;
                beams[i + 1].push(BeamState {
                    lang: st.lang,
                    seg_keys: st.seg_keys,
                    seg_len: st.seg_len,
                    last3: st.last3,
                    last3_len: st.last3_len,
                    prev_syll: st.prev_syll,
                    last_syll: st.last_syll,
                    hst: st.hst,
                    edits: st.edits + 1,
                    inserts: st.inserts,
                    switches: st.switches,
                    segments: st.segments.clone(),
                    feats: feats_del,
                    score: self.dot(&feats_del),
                });

                // 4-b) 2키/음절 반복 삭제 (예: 믿은게게 -> 믿은게, rprp -> rp)
                let sl = st.seg_len as usize;
                if i + 2 <= n
                    && sl >= 4
                    && st.seg_keys[sl - 2] == kb[i]
                    && st.seg_keys[sl - 1] == kb[i + 1]
                {
                    let mut feats_dup = st.feats;
                    feats_dup[11] += -7.0;
                    feats_dup[12] += 1.0;
                    beams[i + 2].push(BeamState {
                        lang: st.lang,
                        seg_keys: st.seg_keys,
                        seg_len: st.seg_len,
                        last3: st.last3,
                        last3_len: st.last3_len,
                        prev_syll: st.prev_syll,
                        last_syll: st.last_syll,
                        hst: st.hst,
                        edits: st.edits + 1,
                        inserts: st.inserts,
                        switches: st.switches,
                        segments: st.segments.clone(),
                        feats: feats_dup,
                        score: self.dot(&feats_dup),
                    });
                }

                // 5) 도치 (키 2개 소비, 순서 교환) + Shift 지연 (rK -> Rk)
                if let Some(nb) = next_obs {
                    if obs_b != nb {
                        let tc = self.channel.transpose_cost(obs_b, nb, dt_ms);
                        let s1 = self.emit_key(st, nb, Some(7), tc, 1, 0);
                        let s2 = self.emit_key(&s1, obs_b, None, 0.0, 0, 0);
                        beams[i + 2].push(s2);

                        if obs_b.is_ascii_uppercase() != nb.is_ascii_uppercase() {
                            if let (Some(sp1), Some(sp2)) = (shift_pair(obs_b), shift_pair(nb)) {
                                let sdc = self.channel.shift_cost(obs_b, dt_ms) - 0.8;
                                let sd1 = self.emit_key(st, sp1, Some(6), sdc, 1, 0);
                                let sd2 = self.emit_key(&sd1, sp2, None, 0.0, 0, 0);
                                beams[i + 2].push(sd2);
                            }
                        }
                    }
                }

                // 6) 삽입 (누락 복원: 1차 편집에서만 자모 조합 상태별 제한 탐색)
                if st.inserts == 0 && st.edits == 0 && n >= 4 {
                    let pool = match st.hst.stage {
                        1 => KO_VOWEL_KEYS,
                        0 => KO_CONSONANT_KEYS,
                        _ => KO_COMMON_JONG_KEYS,
                    };
                    let ic = self.channel.insert_cost();
                    for &ch in pool {
                        let s_ins = self.emit_key(st, ch, Some(10), ic, 1, 1);
                        beams[i + 1].push(self.emit_key(&s_ins, obs_b, None, 0.0, 0, 0));
                    }
                }
            }
        }

        // 종료: 모든 분절 닫기 + 최종 문맥/Keep/개인화 특징 합산
        // 서로 다른 최종 텍스트 기준 최고 점수 후보 맵 -> Top1-Top2 확신도 마진(Lever 3) 계산
        let prev_ko_text = ctx
            .prev_words
            .last()
            .filter(|pw| pw.mode == Mode::Korean)
            .map(|pw| pw.text.as_str())
            .unwrap_or("");
        let mut by_text: FastMap<String, (f32, Mode, SuggestionReason, [f32; NUM_FEATURES], bool)> =
            FastMap::with_capacity_and_hasher(32, Default::default());

        let final_states = std::mem::take(&mut beams[n]);
        for st in final_states {
            let Some(closed) = self.close_segment(&st, true) else { continue };
            if closed.segments.is_empty() {
                continue;
            }
            let rendered: String = closed.segments.iter().map(|(_, t)| t.as_str()).collect();
            let last_lang = closed.segments.last().unwrap().0;
            let out_mode = if last_lang == 0 { Mode::Korean } else { Mode::English };

            let mut feats = closed.feats;
            feats[16] = if out_mode == Mode::Korean { ctx_b } else { -ctx_b };
            let (wb_s, bs_s) = self.word_context_scores(prev_ko_text, &rendered, out_mode);
            feats[26] = wb_s;
            feats[27] = bs_s;
            let is_keep = rendered == default_text && out_mode == ctx.mode;
            if is_keep {
                feats[17] = 1.0;
                if n <= 3 {
                    feats[18] = 1.0;
                }
            }
            if out_mode == ctx.mode {
                feats[19] = 1.0;
            }
            // 음절 축소 페널티는 실제 키 삭제(ch_del/ch_dtap)에만 적용 (도치 '업데이트도미->업데이트됨' 제외)
            let has_key_del = feats[9] < 0.0 || feats[11] < 0.0;
            if has_key_del && rendered.chars().count() < orig_syll_len {
                let shrink = (orig_syll_len - rendered.chars().count()) as f32;
                feats[21] = shrink;
            }
            if closed.edits > 0 && orig_is_clean_ko {
                feats[22] = 1.0;
            }

            let p_add = if out_mode == Mode::Korean { p_bias } else { -p_bias };
            let score = self.dot(&feats) + p_add;
            let reason = if is_keep {
                SuggestionReason::AutoLangSwitch
            } else if closed.segments.len() > 1 {
                SuggestionReason::MixedLang
            } else if closed.edits > 0 {
                SuggestionReason::TypoCorrection
            } else if feats[5] > 0.0 {
                SuggestionReason::Choseong
            } else {
                SuggestionReason::AutoLangSwitch
            };

            match by_text.get_mut(&rendered) {
                Some(prev) => {
                    if score > prev.0 {
                        *prev = (score, out_mode, reason, feats, is_keep);
                    }
                }
                None => {
                    by_text.insert(rendered, (score, out_mode, reason, feats, is_keep));
                }
            }
        }

        // Keep 기준선이 격자에서 빠졌을 경우 명시 추가
        if !by_text.contains_key(&default_text) {
            let mut kf = [0.0f32; NUM_FEATURES];
            let lid = if ctx.mode == Mode::Korean { 0 } else { 1 };
            kf[0] = self.raw_key_logp(&kb, lid, true, true);
            if ctx.mode == Mode::Korean {
                kf[15] = ko_viol.len() as f32;
                if ko_viol.is_empty() {
                    let mut p2 = '\0';
                    let mut ps = '^';
                    for ch in ko_default.chars() {
                        kf[1] += self.step_syll_logp(p2, ps, ch);
                        p2 = ps;
                        ps = ch;
                    }
                    kf[1] += self.step_syll_logp(p2, ps, '$');
                    let (w_lp, is_m) = self.morph_ko_vocab_logp(&ko_default);
                    if let Some(wl) = w_lp {
                        kf[2] = (3.2 + 0.22 * wl).max(0.3) * if is_m { 0.85 } else { 1.0 };
                    }
                }
            } else {
                let low_k = keys_str.to_ascii_lowercase();
                let is_up_k = keys_str.len() >= 2 && keys_str.bytes().all(|b| b.is_ascii_uppercase());
                if n >= 3
                    && !is_up_k
                    && !low_k.bytes().any(|b| matches!(b, b'a' | b'e' | b'i' | b'o' | b'u' | b'y'))
                {
                    kf[29] = 1.0;
                }
                if let Some(&wl) = self.en_word_logp.get(&low_k) {
                    if wl > -11.5 {
                        kf[3] = (3.5 + 0.25 * wl).max(0.5);
                    }
                }
            }
            kf[14] = 1.0;
            kf[16] = if ctx.mode == Mode::Korean { ctx_b } else { -ctx_b };
            let (wb_k, bs_k) = self.word_context_scores(prev_ko_text, &default_text, ctx.mode);
            kf[26] = wb_k;
            kf[27] = bs_k;
            kf[17] = 1.0;
            if n <= 3 {
                kf[18] = 1.0;
            }
            kf[19] = 1.0;
            let p_add = if ctx.mode == Mode::Korean { p_bias } else { -p_bias };
            let k_score = self.dot(&kf) + p_add;
            by_text.insert(
                default_text.clone(),
                (k_score, ctx.mode, SuggestionReason::AutoLangSwitch, kf, true),
            );
        }

        // 상위 2개 후보 추출 (Top1, Top2)
        let mut top1: Option<(String, f32, Mode, SuggestionReason, [f32; NUM_FEATURES], bool)> = None;
        let mut top2_score = f32::NEG_INFINITY;
        let mut top2_is_keep = false;
        for (txt, (sc, md, rsn, ft, is_k)) in by_text {
            if top1.as_ref().map_or(true, |t| sc > t.1) {
                if let Some(prev_t1) = top1 {
                    top2_score = prev_t1.1;
                    top2_is_keep = prev_t1.5;
                }
                top1 = Some((txt, sc, md, rsn, ft, is_k));
            } else if sc > top2_score {
                top2_score = sc;
                top2_is_keep = is_k;
            }
        }

        let (text, score, mode, reason, feats, is_keep_flag) = top1?;
        if is_keep_flag || (text == default_text && mode == ctx.mode) {
            return None;
        }

        // Lever 3: Top1-Top2 확신도 마진 게이트 (오타 교정이 애매한 50:50 추측이면 Keep 유지)
        if reason == SuggestionReason::TypoCorrection && top2_score.is_finite() {
            let gap = score - top2_score;
            let min_gap = if top2_is_keep { 2.5 } else { 4.0 };
            if gap < min_gap {
                return None;
            }
        }

        Some(Suggestion {
            text,
            mode,
            reason,
            score,
            breakdown: ScoreBreakdown {
                lm_score: feats[0] * self.weights[0] + feats[1] * self.weights[1],
                channel_score: feats[6] * self.weights[6]
                    + feats[7] * self.weights[7]
                    + feats[8] * self.weights[8]
                    + feats[9] * self.weights[9]
                    + feats[10] * self.weights[10]
                    + feats[11] * self.weights[11],
                context_score: feats[16] * self.weights[16],
                lexical_score: feats[2] * self.weights[2] + feats[3] * self.weights[3],
                personal_score: if mode == Mode::Korean { p_bias } else { -p_bias },
                detail: format!("BeamLattice(edits={},segs={})", feats[12] as i32, feats[14] as i32),
            },
        })
    }

    fn feedback(&mut self, signal: Feedback) {
        self.personal.observe(signal);
    }
}

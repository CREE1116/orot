//! 오롯 원형 엔진 (Orot Pure Core v3 — 엄격 정규화 Σ=1 · 전역 온도 T · 커넥터 · 무차별 경계 Hold).
//!
//! 1. 전역 온도 T 단일화: log P̃ = (1/T) * (log P_lang + λ_LM * log P_LM + log P_chan)
//! 2. 엄격 정규화(Σ=1):
//!    - 2단 분기 키 채널: (1 - P_trans) * (P_stay + ΣP_sub + P_dup) + P_trans = 1
//!    - 정규 키열 제약: 비표준 대문자 포함 키열은 P_known = 0
//!    - 32칸 Shift HMM: 가시 키(shift_changes_char) 분모 제한 추정
//! 3. 커넥터 토큰화 (., /, _, :, -) + 공백 경계 마르코프 전이 + 무차별 경계 중심 Hold + 다중 후보 MBR

use super::{shift_pair, Ctx4, Key5Lm, V6Decoder};
use crate::hangul::keys_to_hangul;
use crate::key_channel::{key_idx, Hand, KeyProximityConfig, ANSI_KEYS, NUM_KEYS};
use crate::lang_pack::FastMap;
use crate::types::Mode;

/// 한국어 두벌식에서 Shift 유무가 실제 출력 글자를 바꾸는 가시 키 여부.
#[inline]
pub fn shift_changes_char_ko(b: u8) -> bool {
    matches!(b.to_ascii_lowercase(), b'q' | b'w' | b'e' | b'r' | b't' | b'o' | b'p')
}

/// 공백 경계 마르코프 언어 전이 로그확률비 `(KO->EN, EN->KO)`.
/// 한국어 위키백과(`wiki_ko`, 440만 전이) + 영문 코퍼스(`en_clean`, 320만 전이) 실측값:
///   ln P(EN|KO)/P(KO|KO) = -4.40 (1.22%), ln P(KO|EN)/P(EN|EN) = -3.54 (2.82%).
#[inline]
const fn space_transition_penalties() -> (f32, f32) {
    (-4.40, -3.54)
}

/// 엄격 정규화(Σ=1) 물리 키 채널 + 32칸(128B) Shift 상태 전이 HMM.
#[derive(Clone, Debug)]
pub struct PureChannel {
    pub stay_lp: [f32; NUM_KEYS],
    pub sub_lp: Vec<f32>,
    pub trans_lp: Vec<f32>,
    /// 2단 분기 여확률 log(1 - P_trans(a, b))
    pub no_trans_lp: Vec<f32>,
    pub dup_lp: [f32; NUM_KEYS],
    /// 단일 키 누락(Deletion, 1→0) 로그확률: p_stay + Σ p_sub + p_dup + p_del = 1
    pub del_lp: f32,
    /// 32칸 Shift HMM: idx = (po<<4) | (pt<<3) | (ct<<2) | (nt<<1) | co
    pub shift_lp: [f32; 32],
    top_sub: Vec<Vec<(usize, f32)>>,
}

impl PureChannel {
    #[inline]
    pub fn shift_idx(po: bool, pt: bool, ct: bool, nt: bool, co: bool) -> usize {
        ((po as usize) << 4)
            | ((pt as usize) << 3)
            | ((ct as usize) << 2)
            | ((nt as usize) << 1)
            | (co as usize)
    }

    #[inline]
    pub fn log_shift(&self, po: bool, pt: bool, ct: bool, nt: bool, co: bool) -> f32 {
        self.shift_lp[Self::shift_idx(po, pt, ct, nt, co)]
    }

    pub fn from_counts(
        key_cnt: &[f64; NUM_KEYS],
        sub_cnt: &[f64],
        bigram_cnt: &[f64],
        trans_cnt: &[f64],
        dup_cnt: &[f64; NUM_KEYS],
        shift_cnt: &[f64; 32],
        b_hand: Hand,
        err_scale: f64,
    ) -> Self {
        let cfg = KeyProximityConfig::default();
        let inv_2s2 = 1.0 / (2.0 * cfg.sigma * cfg.sigma);
        let eff_hand = |idx: usize| -> Hand {
            let h = ANSI_KEYS[idx].4;
            if h == Hand::Ambi { b_hand } else { h }
        };

        let total_keys = key_cnt.iter().sum::<f64>().max(1.0);
        // 5개 물리 채널 기저 발생률을 PureChannel 한 곳에서 단일화 (외부 lane_bias 0줄!)
        let target_sub_rate = 0.0020f64;
        let target_dup_rate = 0.0040f64;
        let target_del_rate = 0.0020f64;
        let del_lp = target_del_rate.ln() as f32;
        let raw_sub_rate = (sub_cnt.iter().sum::<f64>() / total_keys).max(1e-7);
        let raw_dup_rate = (dup_cnt.iter().sum::<f64>() / total_keys).max(1e-7);
        let sub_scale = (target_sub_rate / raw_sub_rate).min(1.0);
        let dup_scale = (target_dup_rate / raw_dup_rate).min(1.0);
        let kappa_sub = 2000.0f64;

        let mut stay_lp = [0.0f32; NUM_KEYS];
        let mut sub_lp = vec![-20.0f32; NUM_KEYS * NUM_KEYS];
        let mut dup_lp = [-10.0f32; NUM_KEYS];

        for a in 0..NUM_KEYS {
            let (_, _, ax, ay, _, _) = ANSI_KEYS[a];
            let ah = eff_hand(a);
            let mut raw_w = [0.0f64; NUM_KEYS];
            let mut sum_w = 0.0f64;
            for b in 0..NUM_KEYS {
                if a == b {
                    continue;
                }
                let (_, _, bx, by, _, _) = ANSI_KEYS[b];
                let bh = eff_hand(b);
                let d2 = ((ax - bx) * (ax - bx) + (ay - by) * (ay - by)) as f64;
                let diff_hand = matches!((ah, bh), (Hand::Left, Hand::Right) | (Hand::Right, Hand::Left));
                let w = (-d2 * inv_2s2 as f64 - if diff_hand { cfg.diff_hand_sub_penalty as f64 } else { 0.0 }).exp();
                raw_w[b] = w;
                sum_w += w;
            }
            let denom = key_cnt[a] + kappa_sub;
            let mut sub_mass = 0.0f64;
            for b in 0..NUM_KEYS {
                if a == b {
                    continue;
                }
                let p0 = target_sub_rate * (raw_w[b] / sum_w.max(1e-12));
                let p = ((sub_cnt[a * NUM_KEYS + b] * sub_scale + kappa_sub * p0) / denom).clamp(1e-9, 0.10);
                sub_lp[a * NUM_KEYS + b] = p.ln() as f32;
                sub_mass += p;
            }
            let p_dup = ((dup_cnt[a] * dup_scale + kappa_sub * target_dup_rate) / denom).clamp(1e-8, 0.05);
            dup_lp[a] = p_dup.ln() as f32;
            let p_stay = (1.0 - sub_mass - p_dup - target_del_rate).clamp(0.7, 0.99999);
            stay_lp[a] = p_stay.ln() as f32;
            sub_lp[a * NUM_KEYS + a] = stay_lp[a];
        }

        // 1단 분기: P_trans(ab -> ba | ab) — 코퍼스에서는 상대 분포만 취하고 기저 도치율은 실사용 기준(0.0020)으로 정규화
        let mut cross_bg = 0.0f64;
        let mut cross_tr = 0.0f64;
        for a in 0..NUM_KEYS {
            let ah = eff_hand(a);
            for b in 0..NUM_KEYS {
                if a == b {
                    continue;
                }
                let bh = eff_hand(b);
                if matches!((ah, bh), (Hand::Left, Hand::Right) | (Hand::Right, Hand::Left)) {
                    cross_bg += bigram_cnt[a * NUM_KEYS + b];
                    cross_tr += trans_cnt[a * NUM_KEYS + b];
                }
            }
        }
        let target_cross_rate = 0.0045f64;
        let raw_cross_rate = (cross_tr / cross_bg.max(1.0)).max(1e-7);
        let trans_scale = (target_cross_rate / raw_cross_rate).clamp(0.05, 5.0);
        let kappa_trans = 500.0f64;
        let mut trans_lp = vec![-14.0f32; NUM_KEYS * NUM_KEYS];
        let mut no_trans_lp = vec![0.0f32; NUM_KEYS * NUM_KEYS];
        for a in 0..NUM_KEYS {
            let ah = eff_hand(a);
            let af = ANSI_KEYS[a].5;
            for b in 0..NUM_KEYS {
                if a == b {
                    continue;
                }
                let bh = eff_hand(b);
                let bf = ANSI_KEYS[b].5;
                let diff_hand = matches!((ah, bh), (Hand::Left, Hand::Right) | (Hand::Right, Hand::Left));
                let same_f = af == bf && !diff_hand;
                let p0 = target_cross_rate * if diff_hand { 1.0 } else if same_f { 0.05 } else { 0.25 };
                let idx = a * NUM_KEYS + b;
                let p = ((trans_cnt[idx] * trans_scale + kappa_trans * p0) / (bigram_cnt[idx] + kappa_trans))
                    .clamp(1e-9, 0.10);
                trans_lp[idx] = p.ln() as f32;
                no_trans_lp[idx] = (1.0 - p).ln() as f32;
            }
        }

        // 32칸 Shift HMM — 한국어 실타자 Shift 누락률(~10%) 및 늦은 눌림(Delayed Press) 반영 (Stray는 0.02% 엄격 유지)
        let drop_scale = err_scale * 10.0;
        let mut shift_lp = [0.0f32; 32];
        let kappa_sh = 50.0f64;
        for po in [false, true] {
            for pt in [false, true] {
                for ct in [false, true] {
                    for nt in [false, true] {
                        let i0 = Self::shift_idx(po, pt, ct, nt, false);
                        let i1 = Self::shift_idx(po, pt, ct, nt, true);
                        let p0_one = match (po, pt, ct, nt) {
                            (_, _, true, _) => 0.9000,        // 정상 Shift 유지 (실타자 누락 ~10%)
                            (true, true, false, _) => 0.005,  // 늦은 뗌 Release Lag (0.5%)
                            (false, true, false, _) => 0.005, // 늦은 눌림 Delayed Press (0.5%)
                            (_, _, false, true) => 0.003,     // 조기 눌림 Early Press (0.3%)
                            _ => 0.0002,                      // 우발 눌림 Stray (0.02%)
                        };
                        let s0 = if ct { drop_scale } else { 1.0 };
                        let s1 = if ct { 1.0 } else { err_scale };
                        let c0 = shift_cnt[i0] * s0 + kappa_sh * (1.0 - p0_one);
                        let c1 = shift_cnt[i1] * s1 + kappa_sh * p0_one;
                        let tot = (c0 + c1).max(1e-12);
                        shift_lp[i0] = (c0 / tot).clamp(1e-8, 1.0 - 1e-8).ln() as f32;
                        shift_lp[i1] = (c1 / tot).clamp(1e-8, 1.0 - 1e-8).ln() as f32;
                    }
                }
            }
        }

        let top_sub = (0..NUM_KEYS)
            .map(|obs| {
                let mut v: Vec<(usize, f32)> = (0..NUM_KEYS)
                    .filter(|&intended| intended != obs)
                    .map(|intended| (intended, sub_lp[intended * NUM_KEYS + obs]))
                    .filter(|&(_, lp)| lp >= -12.0)
                    .collect();
                v.sort_by(|x, y| y.1.total_cmp(&x.1));
                v.truncate(4);
                v
            })
            .collect();

        Self { stay_lp, sub_lp, trans_lp, no_trans_lp, dup_lp, del_lp, shift_lp, top_sub }
    }

    pub fn english_prior() -> Self {
        let z = [0.0f64; NUM_KEYS];
        let zm = vec![0.0f64; NUM_KEYS * NUM_KEYS];
        let zs = [0.0f64; 32];
        Self::from_counts(&z, &zm, &zm, &zm, &z, &zs, Hand::Left, 0.05)
    }

    pub fn korean_prior() -> Self {
        let z = [0.0f64; NUM_KEYS];
        let zm = vec![0.0f64; NUM_KEYS * NUM_KEYS];
        let zs = [0.0f64; 32];
        Self::from_counts(&z, &zm, &zm, &zm, &z, &zs, Hand::Ambi, 0.05)
    }

    /// `OPACK_EXTRA` (`PCHN`) 저장용 바이너리 직렬화 (~27 KB).
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity((NUM_KEYS * 2 + NUM_KEYS * NUM_KEYS * 3 + 32) * 4 + 4);
        out.extend_from_slice(&(NUM_KEYS as u32).to_le_bytes());
        for &v in &self.stay_lp { out.extend_from_slice(&v.to_le_bytes()); }
        for &v in &self.sub_lp { out.extend_from_slice(&v.to_le_bytes()); }
        for &v in &self.trans_lp { out.extend_from_slice(&v.to_le_bytes()); }
        for &v in &self.no_trans_lp { out.extend_from_slice(&v.to_le_bytes()); }
        for &v in &self.dup_lp { out.extend_from_slice(&v.to_le_bytes()); }
        for &v in &self.shift_lp { out.extend_from_slice(&v.to_le_bytes()); }
        out.extend_from_slice(&self.del_lp.to_le_bytes());
        out
    }

    pub fn from_bytes(data: &[u8]) -> std::io::Result<Self> {
        if data.len() < 4 {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "pchan header"));
        }
        let nk = u32::from_le_bytes(data[0..4].try_into().unwrap()) as usize;
        let mut cur = 4usize;
        let rf32 = |c: &mut usize| -> std::io::Result<f32> {
            if *c + 4 > data.len() {
                return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "pchan eof"));
            }
            let v = f32::from_le_bytes(data[*c..*c + 4].try_into().unwrap());
            *c += 4;
            Ok(v)
        };
        if nk != NUM_KEYS {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "pchan NUM_KEYS mismatch"));
        }
        let mut stay_lp = [0.0f32; NUM_KEYS];
        for x in &mut stay_lp { *x = rf32(&mut cur)?; }
        let mut sub_lp = vec![0.0f32; NUM_KEYS * NUM_KEYS];
        for x in &mut sub_lp { *x = rf32(&mut cur)?; }
        let mut trans_lp = vec![0.0f32; NUM_KEYS * NUM_KEYS];
        for x in &mut trans_lp { *x = rf32(&mut cur)?; }
        let mut no_trans_lp = vec![0.0f32; NUM_KEYS * NUM_KEYS];
        for x in &mut no_trans_lp { *x = rf32(&mut cur)?; }
        let mut dup_lp = [0.0f32; NUM_KEYS];
        for x in &mut dup_lp { *x = rf32(&mut cur)?; }
        let mut shift_lp = [0.0f32; 32];
        for x in &mut shift_lp { *x = rf32(&mut cur)?; }
        let del_lp = if cur + 4 <= data.len() {
            rf32(&mut cur)?
        } else {
            (0.0020f64).ln() as f32
        };
        let top_sub = (0..NUM_KEYS)
            .map(|obs| {
                let mut v: Vec<(usize, f32)> = (0..NUM_KEYS)
                    .filter(|&intended| intended != obs)
                    .map(|intended| (intended, sub_lp[intended * NUM_KEYS + obs]))
                    .filter(|&(_, lp)| lp >= -12.0)
                    .collect();
                v.sort_by(|x, y| y.1.total_cmp(&x.1));
                v.truncate(4);
                v
            })
            .collect();
        Ok(Self { stay_lp, sub_lp, trans_lp, no_trans_lp, dup_lp, del_lp, shift_lp, top_sub })
    }
}

pub fn encode_sw_alpha(m: &FastMap<String, f32>) -> Vec<u8> {
    let mut out = Vec::with_capacity(m.len() * 12 + 4);
    out.extend_from_slice(&(m.len() as u32).to_le_bytes());
    for (k, &v) in m {
        let kb = k.as_bytes();
        out.push(kb.len().min(255) as u8);
        out.extend_from_slice(&kb[..kb.len().min(255)]);
        out.extend_from_slice(&v.to_le_bytes());
    }
    out
}

pub fn decode_sw_alpha(data: &[u8]) -> std::io::Result<FastMap<String, f32>> {
    if data.len() < 4 {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "swalpha header"));
    }
    let n = u32::from_le_bytes(data[0..4].try_into().unwrap()) as usize;
    let mut cur = 4usize;
    let mut out: FastMap<String, f32> = FastMap::with_capacity_and_hasher(n, Default::default());
    for _ in 0..n {
        if cur >= data.len() { return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "swalpha eof")); }
        let len = data[cur] as usize;
        cur += 1;
        if cur + len + 4 > data.len() { return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "swalpha eof")); }
        let s = std::str::from_utf8(&data[cur..cur + len])
            .map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidData, "swalpha utf8"))?
            .to_string();
        cur += len;
        let v = f32::from_le_bytes(data[cur..cur + 4].try_into().unwrap());
        cur += 4;
        out.insert(s, v);
    }
    Ok(out)
}

#[inline]
fn logaddexp_f32(a: f32, b: f32) -> f32 {
    if a == f32::NEG_INFINITY {
        return b;
    }
    if b == f32::NEG_INFINITY {
        return a;
    }
    let m = a.max(b);
    m + ((a - m).exp() + (b - m).exp()).ln()
}

fn ko_unitig_weight() -> f32 {
    static W: std::sync::OnceLock<f32> = std::sync::OnceLock::new();
    *W.get_or_init(|| {
        std::env::var("OROT_KO_UNITIG_W")
            .ok()
            .and_then(|v| v.parse::<f32>().ok())
            .unwrap_or(0.0)
    })
}

fn ko_unitig() -> Option<&'static super::ds_lab::UnitigGraph> {
    if ko_unitig_weight() <= 0.0 {
        return None;
    }
    static UG: std::sync::OnceLock<Option<super::ds_lab::UnitigGraph>> = std::sync::OnceLock::new();
    UG.get_or_init(|| {
        super::ds_lab::UnitigGraph::build_from_corpus(
            std::path::Path::new("ml/data/curated/ko_clean.txt"),
            250_000,
            512,
            120_000,
        )
        .ok()
    })
    .as_ref()
}

fn ko_bridge_weight() -> f32 {
    static W: std::sync::OnceLock<f32> = std::sync::OnceLock::new();
    *W.get_or_init(|| {
        std::env::var("OROT_KO_BRIDGE_W")
            .ok()
            .and_then(|v| v.parse::<f32>().ok())
            .unwrap_or(0.0)
    })
}

fn ko_bridge() -> Option<&'static super::ds_lab::BridgeGraph> {
    if ko_bridge_weight() <= 0.0 {
        return None;
    }
    static BG: std::sync::OnceLock<Option<super::ds_lab::BridgeGraph>> = std::sync::OnceLock::new();
    BG.get_or_init(|| {
        super::ds_lab::BridgeGraph::build_from_corpus(
            std::path::Path::new("ml/data/curated/ko_clean.txt"),
            350_000,
        )
        .ok()
    })
    .as_ref()
}

fn en_unitig() -> Option<&'static super::ds_lab::UnitigGraph> {
    if ko_unitig_weight() <= 0.0 {
        return None;
    }
    static UG: std::sync::OnceLock<Option<super::ds_lab::UnitigGraph>> = std::sync::OnceLock::new();
    UG.get_or_init(|| {
        super::ds_lab::UnitigGraph::build_from_en_corpus(
            std::path::Path::new("ml/data/curated/en_clean.txt"),
            1_000_000,
            512,
            100_000,
        )
        .ok()
    })
    .as_ref()
}

/// 엄격 정규화 볼록 혼합 LM (Σ = 1: IV = (1 - oov) * P_vocab, OOV = oov * P_graph).
#[inline]
fn mix_lp(known: f32, key_lp: f32, oov: f32) -> f32 {
    if known > f32::NEG_INFINITY {
        (1.0 - oov).ln() + known
    } else {
        oov.ln() + key_lp
    }
}

/// 구간 길이 분포 P_dur(d | EN, intra): 1~2키 소문자 OOV 영문 과분할만 억제 (대문자 약어·사전 등재 2글자 id/lg/ui/go 등은 보호).
#[inline]
fn en_prefix_dur_lp(dec: &V6Decoder, left: &str) -> f32 {
    let b = left.as_bytes();
    if b.iter().all(|c| c.is_ascii_digit()) || b.iter().all(|c| c.is_ascii_uppercase()) {
        return 0.0;
    }
    match b.len() {
        1 => -2.5,
        2 => {
            if dec.en_known_logp(&left.to_ascii_lowercase()).is_some() {
                0.0
            } else {
                -1.5
            }
        }
        _ => 0.0,
    }
}

#[inline]
fn ctx_after_keys(keys: &[u8]) -> Ctx4 {
    let mut ctx = Ctx4::bos();
    let start = keys.len().saturating_sub(3);
    for &b in &keys[start..] {
        ctx = ctx.push(b);
    }
    ctx.push(b' ')
}

#[inline]
fn key5_seg_lp(lm: &Key5Lm, bytes: &[u8], init_ctx: Ctx4, foreign_left: bool, foreign_right: bool) -> f32 {
    let mut ctx = if foreign_left { Ctx4::bos().push(b'#') } else { init_ctx };
    let mut s = 0.0f32;
    for &b in bytes {
        s += lm.logp(b, ctx);
        ctx = ctx.push(b);
    }
    s + if foreign_right { lm.logp(b'#', ctx) } else { lm.word_end_logp(ctx) }
}

/// 1층: 단일 한글 구간 로그확률 (조사 목록 0줄 — 332MB 코퍼스 실측 P(w|#a) 정규화 분포 + 공백 연속 Key5Lm).
fn score_ko_seg(
    dec: &V6Decoder,
    sw_alpha: &FastMap<String, f32>,
    slice: &str,
    init_ctx: Ctx4,
    foreign_left: bool,
    foreign_right: bool,
) -> (String, f32, usize) {
    let (text, broken, low_for_key, non_canon_caps, has_digit) = if let Some(read) = dec.reader {
        let t = read(slice);
        let b = t.chars().filter(|&c| ('ㄱ'..='ㅣ').contains(&c)).count();
        let k = crate::hangul::text_to_keys(&t);
        let has_d = t.chars().any(|c| c.is_ascii_digit());
        (t, b, k, 0usize, has_d)
    } else {
        let non_canon = slice.bytes().filter(|b| b.is_ascii_uppercase() && !b"QWERTOP".contains(b)).count();
        let has_d = slice.bytes().any(|b| b.is_ascii_digit());
        let low: String = slice
            .chars()
            .map(|c| if c.is_ascii_uppercase() && !"QWERTOP".contains(c) { c.to_ascii_lowercase() } else { c })
            .collect();
        let (t, viols) = keys_to_hangul(&low);
        (t, viols.len(), low, non_canon, has_d)
    };
    let mut key_lp = key5_seg_lp(&dec.ko_lm, low_for_key.as_bytes(), init_ctx, foreign_left, foreign_right);
    if let Some(ug) = dec.ko_unitig.as_deref() {
        let ulp = ug.score_word(low_for_key.as_bytes());
        key_lp = logaddexp_f32(0.5f32.ln() + key_lp, 0.5f32.ln() + ulp);
    } else {
        let uw = ko_unitig_weight();
        if uw > 0.0 {
            if let Some(ug) = ko_unitig() {
                let ulp = ug.score_word(low_for_key.as_bytes());
                key_lp = if uw >= 0.999 {
                    ulp
                } else {
                    logaddexp_f32((1.0 - uw).ln() + key_lp, uw.ln() + ulp)
                };
            }
        }
    }
    if non_canon_caps > 0 || has_digit {
        return (
            text,
            key_lp - 11.0 * broken as f32 - 16.0 * non_canon_caps as f32 - if has_digit { 15.0 } else { 0.0 },
            broken.max(1),
        );
    }
    let known = dec.ko_known_logp(&text).unwrap_or(f32::NEG_INFINITY);
    let seq_ctx_delta = if !foreign_left && init_ctx != Ctx4::bos() {
        let bos_lp = key5_seg_lp(&dec.ko_lm, low_for_key.as_bytes(), Ctx4::bos(), false, foreign_right);
        (key_lp - bos_lp).clamp(-4.0, 4.0)
    } else {
        0.0
    };
    let mut lm_lp = mix_lp(known + seq_ctx_delta, key_lp, 0.16);
    if foreign_left && broken == 0 {
        let n_syll = text.chars().count();
        let eta = if known > f32::NEG_INFINITY {
            if n_syll >= 2 { 0.15f32 } else { 0.02f32 }
        } else {
            0.02f32
        };
        if let Some(&sw_lp) = sw_alpha.get(&text) {
            let p_sw = (1.0 - eta).ln() + sw_lp;
            let p_base = eta.ln() + lm_lp;
            lm_lp = logaddexp_f32(p_sw, p_base);
        } else {
            lm_lp += eta.ln();
        }
    }
    let broken_pen = if broken > 0 && known == f32::NEG_INFINITY {
        -11.0 * broken as f32
    } else {
        0.0
    };
    (text, lm_lp + broken_pen, broken)
}

/// 카멜케이스 내부 조각 분리 (예: NSFetchedResultsController -> NS | Fetched | Results | Controller).
fn split_camel_pieces(s: &str) -> Vec<&str> {
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut start = 0usize;
    for i in 1..b.len() {
        let lower_to_upper = b[i - 1].is_ascii_lowercase() && b[i].is_ascii_uppercase();
        let acro_to_word = i + 1 < b.len()
            && b[i - 1].is_ascii_uppercase()
            && b[i].is_ascii_uppercase()
            && b[i + 1].is_ascii_lowercase();
        if lower_to_upper || acro_to_word {
            out.push(&s[start..i]);
            start = i;
        }
    }
    out.push(&s[start..]);
    out
}

/// 1층: 단일 영문 구간 로그확률 (카멜케이스 내부 단어 조각 생성 채점 + 공백 연속 Key5Lm).
fn score_en_seg(dec: &V6Decoder, slice: &str, init_ctx: Ctx4, _foreign_left: bool, _foreign_right: bool) -> f32 {
    let b = slice.as_bytes();
    if b.iter().all(|c| c.is_ascii_digit()) {
        return -1.5;
    }
    // 내부 커넥터(_, ., /, -, :)가 있으면 각 식별자 조각을 자연 채점 (수동 +4.0 보너스 제거)
    if b.iter().any(|&c| is_connector(c)) {
        let mut sum = 0.0f32;
        let mut pieces = 0usize;
        for part in slice.split(|c: char| is_connector(c as u8)) {
            if part.is_empty() {
                sum -= 0.5;
                continue;
            }
            if pieces > 0 {
                sum -= 0.8;
            }
            sum += score_en_seg(dec, part, if pieces == 0 { init_ctx } else { Ctx4::bos() }, false, false);
            pieces += 1;
        }
        return sum;
    }
    let low = slice.to_ascii_lowercase();
    let mut key_lp = key5_seg_lp(&dec.en_lm, low.as_bytes(), init_ctx, false, false);
    if let Some(ug) = dec.en_unitig.as_deref() {
        let ulp = ug.score_word(low.as_bytes());
        key_lp = logaddexp_f32(0.5f32.ln() + key_lp, 0.5f32.ln() + ulp);
    } else {
        let uw = ko_unitig_weight();
        if uw > 0.0 {
            if let Some(ug) = en_unitig() {
                let ulp = ug.score_word(low.as_bytes());
                key_lp = if uw >= 0.999 {
                    ulp
                } else {
                    logaddexp_f32((1.0 - uw).ln() + key_lp, uw.ln() + ulp)
                };
            }
        }
    }
    let known = dec.en_known_logp(&low).unwrap_or(f32::NEG_INFINITY);
    let seq_ctx_delta = if init_ctx != Ctx4::bos() {
        let bos_lp = key5_seg_lp(&dec.en_lm, low.as_bytes(), Ctx4::bos(), false, false);
        (key_lp - bos_lp).clamp(-4.0, 4.0)
    } else {
        0.0
    };
    let mut whole_lp = mix_lp(known + seq_ctx_delta, key_lp, 0.50);
    if b.len() >= 4
        && b.iter().all(|c| c.is_ascii_alphabetic())
        && b.windows(2).any(|w| w[0].is_ascii_lowercase() && w[1].is_ascii_uppercase())
    {
        let pieces = split_camel_pieces(slice);
        if pieces.len() >= 2 {
            let mut sum = -0.8 * (pieces.len() - 1) as f32;
            for p in pieces {
                let pl = p.to_ascii_lowercase();
                let pk = key5_seg_lp(&dec.en_lm, pl.as_bytes(), Ctx4::bos(), false, false);
                let pv = dec.en_known_logp(&pl).unwrap_or(f32::NEG_INFINITY);
                sum += mix_lp(pv, pk, 0.50);
            }
            if sum > whole_lp {
                whole_lp = sum;
            }
        }
    }
    whole_lp
}

#[derive(Clone)]
struct PureState {
    keys: Vec<u8>,
    ctx: Ctx4,
    prev_ctx: Ctx4,
    last_lm: f32,
    /// 직전 Match 스텝의 채널 비용(no_trans_lp + stay_lp) — 도치 시 정확히 되돌리기용.
    last_chan_step: f32,
    prev_obs_raw: u8,
    sh_po: bool,
    sh_pt: bool,
    pend_obs: bool,
    pend_true: bool,
    has_pend: bool,
    lm_lp: f32,
    chan_lp: f32,
    edits: u8,
    last_was_trans: bool,
}

impl PureState {
    #[inline]
    fn score(&self, lam_lm: f32) -> f32 {
        lam_lm * self.lm_lp + self.chan_lp
    }

    #[inline]
    fn step_shift(&mut self, ch: &PureChannel, cur_true: bool, cur_obs: bool) {
        if self.has_pend {
            self.chan_lp += ch.log_shift(self.sh_po, self.sh_pt, self.pend_true, cur_true, self.pend_obs);
            self.sh_po = self.pend_obs;
            self.sh_pt = self.pend_true;
        }
        self.pend_obs = cur_obs;
        self.pend_true = cur_true;
        self.has_pend = true;
    }

    #[inline]
    fn finish_shift(&mut self, ch: &PureChannel) {
        if self.has_pend {
            self.chan_lp += ch.log_shift(self.sh_po, self.sh_pt, self.pend_true, false, self.pend_obs);
            self.has_pend = false;
        }
    }
}

fn run_pure_lang_beam(
    raw: &str,
    lm: &Key5Lm,
    init_ctx: Ctx4,
    ch: &PureChannel,
    lam_lm: f32,
    allow_shift_flip: bool,
    allow_sub: bool,
    beam_width: usize,
) -> Vec<(Vec<u8>, f32, f32, u8)> {
    let bytes = raw.as_bytes();
    if bytes.is_empty() {
        return Vec::new();
    }
    let mut beam = vec![PureState {
        keys: Vec::with_capacity(bytes.len() + 2),
        ctx: init_ctx,
        prev_ctx: init_ctx,
        last_lm: 0.0,
        last_chan_step: 0.0,
        prev_obs_raw: 0,
        sh_po: false,
        sh_pt: false,
        pend_obs: false,
        pend_true: false,
        has_pend: false,
        lm_lp: 0.0,
        chan_lp: 0.0,
        edits: 0,
        last_was_trans: false,
    }];

    for (pos, &obs) in bytes.iter().enumerate() {
        let obs_ch = obs as char;
        let obs_idx = key_idx(obs_ch);
        let obs_sh = obs.is_ascii_uppercase();
        let mut next: FastMap<Vec<u8>, PureState> =
            FastMap::with_capacity_and_hasher(beam.len() * 4, Default::default());

        let mut push_best = |s: PureState| {
            let sc = s.score(lam_lm);
            match next.get_mut(&s.keys) {
                Some(cur) => {
                    if s.edits == 0 || (cur.edits > 0 && sc > cur.score(lam_lm)) {
                        *cur = s;
                    }
                }
                None => {
                    next.insert(s.keys.clone(), s);
                }
            }
        };

        for st in &beam {
            // 1) Match (2단 분기: (1 - P_trans) * P_stay)
            {
                let mut m = st.clone();
                let l = lm.logp(obs, m.ctx);
                let stay = obs_idx.map_or(0.0, |i| ch.stay_lp[i]);
                let no_tr = match (st.keys.last().and_then(|&p| key_idx(p as char)), obs_idx) {
                    (Some(a), Some(b)) if a != b => ch.no_trans_lp[a * NUM_KEYS + b],
                    _ => 0.0,
                };
                m.prev_ctx = m.ctx;
                m.ctx = m.ctx.push(obs);
                m.last_lm = l;
                m.last_chan_step = no_tr + stay;
                m.lm_lp += l;
                m.chan_lp += no_tr + stay;
                m.step_shift(ch, obs_sh, obs_sh);
                m.keys.push(obs);
                m.prev_obs_raw = obs;
                m.last_was_trans = false;
                push_best(m);
            }

            if st.edits >= 2 {
                continue;
            }

            // 2) Shift 상태 전이 (32칸 HMM)
            if allow_shift_flip {
                if let Some(sp) = shift_pair(obs) {
                    let true_sh = sp.is_ascii_uppercase();
                    let mut m = st.clone();
                    let l = lm.logp(sp, m.ctx);
                    let stay = obs_idx.map_or(0.0, |i| ch.stay_lp[i]);
                    m.prev_ctx = m.ctx;
                    m.ctx = m.ctx.push(sp);
                    m.last_lm = l;
                    m.last_chan_step = stay;
                    m.lm_lp += l;
                    m.chan_lp += stay;
                    m.step_shift(ch, true_sh, obs_sh);
                    m.keys.push(sp);
                    m.prev_obs_raw = obs;
                    m.edits += 1;
                    m.last_was_trans = false;
                    push_best(m);
                }
            }

            // 3) 인접 도치 (1단 분기: 직전 키의 last_lm + last_chan_step 정확히 복구 후 P_trans 적용)
            if !st.last_was_trans && !st.keys.is_empty() {
                let last = *st.keys.last().unwrap();
                if last != obs {
                    if let (Some(a), Some(b)) = (obs_idx, key_idx(last as char)) {
                        let mut m = st.clone();
                        m.lm_lp -= m.last_lm;
                        m.chan_lp -= m.last_chan_step;
                        let l1 = lm.logp(obs, m.prev_ctx);
                        let c1 = m.prev_ctx.push(obs);
                        let l2 = lm.logp(last, c1);
                        let c2 = c1.push(last);
                        m.prev_ctx = c1;
                        m.ctx = c2;
                        m.last_lm = l2;
                        m.last_chan_step = 0.0;
                        m.lm_lp += l1 + l2;
                        m.chan_lp += ch.trans_lp[a * NUM_KEYS + b];
                        // 도치된 두 키의 의도 Shift를 키에 귀속시켜 정산 (pend_true <-> obs_sh)
                        let prev_true_swapped = m.pend_true;
                        m.pend_true = obs_sh;
                        m.step_shift(ch, prev_true_swapped, obs_sh);
                        let len = m.keys.len();
                        m.keys[len - 1] = obs;
                        m.keys.push(last);
                        m.prev_obs_raw = obs;
                        m.edits += 1;
                        m.last_was_trans = true;
                        push_best(m);
                    }
                }
            }

            // 4) 중복 연타 삭제 (바운스: 알파벳 키만, 한글 ㅋㅋ/ㅎㅎ/ㅠㅠ 자모 연타 보호)
            if pos >= 1 && obs.is_ascii_alphabetic() && st.prev_obs_raw.eq_ignore_ascii_case(&obs) {
                let is_ko_slang = allow_shift_flip && matches!(obs.to_ascii_lowercase(), b'z' | b'g' | b'b');
                if !is_ko_slang {
                    if let Some(i) = obs_idx {
                        let mut m = st.clone();
                        m.chan_lp += ch.dup_lp[i];
                        m.prev_obs_raw = obs;
                        m.edits += 1;
                        m.last_was_trans = false;
                        push_best(m);
                    }
                }
            }

            // 5) 물리 치환
            if allow_sub && st.edits == 0 {
                if let Some(oi) = obs_idx {
                    for &(ni, slp) in &ch.top_sub[oi] {
                        let nb_ch = if obs_sh { ANSI_KEYS[ni].1 } else { ANSI_KEYS[ni].0 };
                        if !nb_ch.is_ascii_alphabetic() {
                            continue;
                        }
                        let nb = nb_ch as u8;
                        let mut m = st.clone();
                        let l = lm.logp(nb, m.ctx);
                        m.prev_ctx = m.ctx;
                        m.ctx = m.ctx.push(nb);
                        m.last_lm = l;
                        m.lm_lp += l;
                        m.chan_lp += slp;
                        m.step_shift(ch, obs_sh, obs_sh);
                        m.keys.push(nb);
                        m.prev_obs_raw = obs;
                        m.edits += 1;
                        m.last_was_trans = false;
                        push_best(m);
                    }
                }
            }
        }

        let mut lit = None;
        let mut rest = Vec::with_capacity(next.len());
        for (_, s) in next {
            if s.edits == 0 {
                lit = Some(s);
            } else {
                rest.push(s);
            }
        }
        rest.sort_by(|a, b| b.score(lam_lm).total_cmp(&a.score(lam_lm)));
        rest.truncate(beam_width);
        beam.clear();
        if let Some(l) = lit {
            beam.push(l);
        }
        beam.extend(rest);
    }

    beam.into_iter()
        .map(|mut s| {
            s.finish_shift(ch);
            s.lm_lp += lm.word_end_logp(s.ctx);
            (s.keys, s.lm_lp, s.chan_lp, s.edits)
        })
        .collect()
}

/// 원형 코어 후보 1개 (다중 어절 공백 마르코프 보류용).
#[derive(Clone, Debug)]
pub struct PureHyp {
    pub text: String,
    pub score: f32, // (1/T) 적용 전 원시 생성 로그확률
    pub start_lang: Mode,
    pub end_lang: Mode,
    pub is_lit: bool,
    pub is_typo: bool,
    pub is_trans: bool,
    pub lit_broken: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PureAction {
    Keep,
    Switch,
    TypoBroken,
    TypoReal,
}

/// 커넥터 기호 포함 여부 (코드/URL/식별자 토큰화).
#[inline]
fn is_connector(b: u8) -> bool {
    matches!(b, b'.' | b'/' | b'_' | b':' | b'-' | b'@' | b'#' | b'$' | b'~')
}

/// 앞뒤 문장부호 분리 (`.` `,` `!` `?` `;` `)` `]` `"` `'` 등 — 문장 끝 마침표가 코드 커넥터로 오인되는 버그 방지).
fn strip_edge_punct(raw: &str) -> (&str, &str, &str) {
    let is_edge = |c: char| matches!(c, '.' | ',' | '!' | '?' | ';' | ')' | ']' | '}' | '"' | '\'' | '(' | '[' | '{');
    let start = raw.find(|c: char| !is_edge(c)).unwrap_or(raw.len());
    let end = raw
        .rfind(|c: char| !is_edge(c))
        .map_or(start, |i| i + raw[i..].chars().next().map_or(0, char::len_utf8));
    (&raw[..start], &raw[start..end], &raw[end..])
}

/// 조건부 바이그램 로그비 보정: log(P_known(w_t | w_{t-1}) / P_known(w_t))
/// = ln(μ + (1 - μ) * exp(PMI(w_{t-1}, w_t))). 별도 피처·가중치 없이 3.② P_known을 조건부로 승격!
fn conditional_bigram_delta(dec: &V6Decoder, lang: Mode, prev: Option<(&str, Mode)>, cur: &str) -> f32 {
    let Some((pt, pm)) = prev else { return 0.0 };
    if pm != lang {
        return 0.0;
    }
    let mu = 0.08f32;
    if lang == Mode::English {
        let (l, r) = (pt.to_ascii_lowercase(), cur.to_ascii_lowercase());
        let pmi = dec.merged_pair(dec.en_vocab.pair(&format!("{l} {r}")), &l, &r);
        let counted = pmi.is_some() || dec.en_vocab.contains_key(&format!("{l} "));
        if !counted {
            return 0.0;
        }
        let ratio = pmi.map_or(0.0, |v| v.clamp(-12.0, 12.0).exp());
        (mu + (1.0 - mu) * ratio).max(1e-5).ln()
    } else {
        let bridge_bonus = if let Some(bg) = dec.ko_bridge.as_deref() {
            bg.delta(pt, cur)
        } else {
            let bw = ko_bridge_weight();
            if bw > 0.0 {
                ko_bridge().map_or(0.0, |bg| bw * bg.delta(pt, cur))
            } else {
                0.0
            }
        };
        let keys = dec.ko_pair_keys(pt, cur);
        let counted = dec.ko_vocab.contains_key(&format!("{} ", keys[0].1));
        let mut bi_ratio = 0.0f32;
        let mut any = counted;
        for ((l, stem), wt) in keys.iter().zip([0.35f32, 0.65f32]) {
            let corpus = if counted { dec.ko_vocab.pair(&format!("{l} {stem}")) } else { None };
            let pmi = dec.merged_pair(corpus, l, stem);
            if pmi.is_some() {
                any = true;
            }
            bi_ratio += wt * pmi.map_or(0.0, |v| v.clamp(-12.0, 12.0).exp());
        }
        if !any {
            return bridge_bonus;
        }
        (mu + (1.0 - mu) * bi_ratio).max(1e-5).ln() + bridge_bonus
    }
}

/// 단일 어절의 후보 분포 생성 (문장부호 분리 + 내부 커넥터 + 2계층 Viterbi + 32칸 Shift HMM + 47×47 전이행렬).
pub fn pure_word_hyps(
    dec: &V6Decoder,
    ko_ch: &PureChannel,
    en_ch: &PureChannel,
    sw_alpha: &FastMap<String, f32>,
    raw_full: &str,
    mode: Mode,
    lam_lm: f32,
) -> Vec<PureHyp> {
    pure_word_hyps_ctx(dec, ko_ch, en_ch, sw_alpha, raw_full, mode, lam_lm, Ctx4::bos(), Ctx4::bos(), true)
}

fn pure_word_hyps_ctx(
    dec: &V6Decoder,
    ko_ch: &PureChannel,
    en_ch: &PureChannel,
    sw_alpha: &FastMap<String, f32>,
    raw_full: &str,
    mode: Mode,
    lam_lm: f32,
    ko_ctx: Ctx4,
    en_ctx: Ctx4,
    with_typo_beam: bool,
) -> Vec<PureHyp> {
    let (pre_p, raw, post_p) = strip_edge_punct(raw_full);
    let wrap = |t: String| -> String {
        if pre_p.is_empty() && post_p.is_empty() {
            t
        } else {
            format!("{pre_p}{t}{post_p}")
        }
    };
    let lit_text = |m: Mode| -> String {
        wrap(if m == Mode::Korean {
            keys_to_hangul(raw).0
        } else {
            raw.to_string()
        })
    };
    let n = raw.len();
    if n == 0 || n > 64 || !raw.bytes().all(|b| b.is_ascii_graphic()) {
        return vec![PureHyp {
            text: lit_text(mode),
            score: 0.0,
            start_lang: mode,
            end_lang: mode,
            is_lit: true,
            is_typo: false,
            is_trans: false,
            lit_broken: false,
        }];
    }

    // 내부 커넥터 기호 포함 어절: 코드/경로/식별자 구조 보호 (예: std::vec, foo.bar, a/b, k_v, --flag)
    if raw.bytes().any(is_connector) {
        let mut out = vec![PureHyp {
            text: wrap(raw.to_string()),
            score: lam_lm * score_en_seg(dec, raw, en_ctx, false, false),
            start_lang: Mode::English,
            end_lang: Mode::English,
            is_lit: mode == Mode::English,
            is_typo: false,
            is_trans: false,
            lit_broken: false,
        }];
        let (ko_t, ko_s, ko_b) = score_ko_seg(dec, sw_alpha, raw, ko_ctx, false, false);
        out.push(PureHyp {
            text: wrap(ko_t),
            score: lam_lm * ko_s,
            start_lang: Mode::Korean,
            end_lang: Mode::Korean,
            is_lit: mode == Mode::Korean,
            is_typo: false,
            is_trans: false,
            lit_broken: ko_b > 0,
        });
        if let Some(last_conn) = raw.bytes().rposition(is_connector) {
            if last_conn + 1 < n {
                for cut in (last_conn + 1)..n {
                    let left = &raw[..cut];
                    let right = &raw[cut..];
                    if right.len() < 2 {
                        continue;
                    }
                    let (rt, rs, rb) = score_ko_seg(dec, sw_alpha, right, Ctx4::bos(), true, false);
                    // 조사 목록·임의 할인(-2.0) 모두 삭제 — 동일한 cut_en_ko(-3.5) + 재정규화 P(w|#) 하나로 판정!
                    if rb == 0 && dec.ko_known_logp(&rt).is_some() {
                        let ls = score_en_seg(dec, left, en_ctx, false, true);
                        let pen = if left.bytes().last().is_some_and(|b| b.is_ascii_digit()) {
                            -1.0
                        } else {
                            -3.5
                        };
                        out.push(PureHyp {
                            text: wrap(format!("{left}{rt}")),
                            score: lam_lm * (ls + rs) + pen,
                            start_lang: Mode::English,
                            end_lang: Mode::Korean,
                            is_lit: false,
                            is_typo: false,
                            is_trans: false,
                            lit_broken: false,
                        });
                    }
                }
            }
        }
        return out;
    }

    // 1글자 어절은 단독 전환/오타 금지 (보류 대상)
    if n == 1 {
        let (kt, ks, kb) = score_ko_seg(dec, sw_alpha, raw, ko_ctx, false, false);
        let es = score_en_seg(dec, raw, en_ctx, false, false);
        return vec![
            PureHyp {
                text: wrap(kt),
                score: lam_lm * ks,
                start_lang: Mode::Korean,
                end_lang: Mode::Korean,
                is_lit: mode == Mode::Korean,
                is_typo: false,
                is_trans: false,
                lit_broken: kb > 0,
            },
            PureHyp {
                text: wrap(raw.to_string()),
                score: lam_lm * es,
                start_lang: Mode::English,
                end_lang: Mode::English,
                is_lit: mode == Mode::English,
                is_typo: false,
                is_trans: false,
                lit_broken: false,
            },
        ];
    }

    let cut_en_ko = -3.5f32;
    let cut_ko_en = -14.0f32;

    // 2층: 단일 Viterbi DP — V[t][lang] (0=KO, 1=EN)
    let mut v = vec![[f32::NEG_INFINITY; 2]; n + 1];
    let mut back: Vec<[(usize, usize, String); 2]> =
        vec![[(0, 0, String::new()), (0, 0, String::new())]; n + 1];
    v[0][0] = 0.0;
    v[0][1] = 0.0;

    for t in 1..=n {
        for s in 0..t {
            let slice = &raw[s..t];
            let c_ko = if s == 0 { ko_ctx } else { Ctx4::bos() };
            let (ko_txt, ko_sc, ko_b) = score_ko_seg(dec, sw_alpha, slice, c_ko, s > 0, t < n);
            let ko_l = lam_lm * ko_sc;
            if s == 0 {
                if ko_l > v[t][0] {
                    v[t][0] = ko_l;
                    back[t][0] = (0, 0, ko_txt.clone());
                }
            } else if v[s][1] > f32::NEG_INFINITY && ko_b == 0 {
                // 조사 목록 휴리스틱 삭제: 재정규화 P(w | #)가 ko_l 안에 이미 들어 있으므로 단일 전이 비용만 적용!
                let prev_all_digits = raw[..s].bytes().all(|b| b.is_ascii_digit());
                let pen = if prev_all_digits { -1.0 } else { cut_en_ko };
                let cand = v[s][1] + pen + ko_l;
                if cand > v[t][0] {
                    v[t][0] = cand;
                    back[t][0] = (s, 1, ko_txt);
                }
            }

            // 1음절 왕복 차단 휴리스틱 삭제: 카멜케이스 내부 조각 채점으로 자연 해결!
            let sb = slice.as_bytes();
            let en_ok_piece = s == 0
                || sb.iter().all(|b| b.is_ascii_digit())
                || (sb.len() >= 3
                    && (sb.iter().all(|b| b.is_ascii_uppercase())
                        || dec.en_known_logp(&slice.to_ascii_lowercase()).is_some()));
            if en_ok_piece {
                let c_en = if s == 0 { en_ctx } else { Ctx4::bos() };
                let en_l = lam_lm * score_en_seg(dec, slice, c_en, s > 0, t < n);
                if s == 0 {
                    if en_l > v[t][1] {
                        v[t][1] = en_l;
                        back[t][1] = (0, 1, slice.to_string());
                    }
                } else if v[s][0] > f32::NEG_INFINITY {
                    let cand = v[s][0] + cut_ko_en + en_l;
                    if cand > v[t][1] {
                        v[t][1] = cand;
                        back[t][1] = (s, 0, slice.to_string());
                    }
                }
            }
        }
    }

    let trace = |end_l: usize| -> (String, Mode, Mode, bool) {
        let mut parts = Vec::new();
        let (mut cur_t, mut cur_l) = (n, end_l);
        let mut cuts = 0usize;
        let mut first_l = end_l;
        while cur_t > 0 {
            let (ps, pl, ref txt) = back[cur_t][cur_l];
            parts.push(txt.clone());
            first_l = cur_l;
            if ps > 0 {
                cuts += 1;
            }
            cur_t = ps;
            cur_l = pl;
        }
        parts.reverse();
        let to_m = |l: usize| if l == 0 { Mode::Korean } else { Mode::English };
        (parts.concat(), to_m(first_l), to_m(end_l), cuts > 0)
    };

    let (lit_ko_txt, lit_ko_sc, lit_ko_broken) = score_ko_seg(dec, sw_alpha, raw, ko_ctx, false, false);
    let lit_en_sc = score_en_seg(dec, raw, en_ctx, false, false);

    let mut dedup: FastMap<String, PureHyp> = FastMap::with_capacity_and_hasher(24, Default::default());
    let mut add = |h: PureHyp| {
        match dedup.get_mut(&h.text) {
            Some(cur) => {
                if h.is_lit {
                    cur.is_lit = true;
                }
                if h.score > cur.score {
                    let was_lit = cur.is_lit;
                    *cur = h;
                    cur.is_lit = was_lit;
                }
            }
            None => {
                dedup.insert(h.text.clone(), h);
            }
        }
    };

    add(PureHyp {
        text: lit_ko_txt.clone(),
        score: lam_lm * lit_ko_sc,
        start_lang: Mode::Korean,
        end_lang: Mode::Korean,
        is_lit: mode == Mode::Korean,
        is_typo: false,
        is_trans: false,
        lit_broken: lit_ko_broken > 0,
    });
    add(PureHyp {
        text: raw.to_string(),
        score: lam_lm * lit_en_sc,
        start_lang: Mode::English,
        end_lang: Mode::English,
        is_lit: mode == Mode::English,
        is_typo: false,
        is_trans: false,
        lit_broken: false,
    });

    for end_l in [0usize, 1] {
        let (txt, sl, el, has_cut) = trace(end_l);
        if has_cut && v[n][end_l] > f32::NEG_INFINITY {
            add(PureHyp {
                text: txt,
                score: v[n][end_l],
                start_lang: sl,
                end_lang: el,
                is_lit: false,
                is_typo: false,
                is_trans: false,
                lit_broken: lit_ko_broken > 0,
            });
        }
    }

    // 1층 스트리밍 빔 오타 후보 (KO & EN) — KeyStreamDecoder 사용 시 4개 독립 레인이 대체
    if with_typo_beam {
        let ko_beam = run_pure_lang_beam(raw, &dec.ko_lm, ko_ctx, ko_ch, lam_lm, true, lit_ko_broken > 0, 20);
        for (k, _lm, chan_lp, edits) in ko_beam {
            if edits == 0 {
                continue;
            }
            let Ok(ks) = std::str::from_utf8(&k) else { continue };
            let (txt, sc, broken) = score_ko_seg(dec, sw_alpha, ks, ko_ctx, false, false);
            if broken > 0 || txt == lit_ko_txt {
                continue;
            }
            add(PureHyp {
                text: txt,
                score: lam_lm * sc + chan_lp,
                start_lang: Mode::Korean,
                end_lang: Mode::Korean,
                is_lit: false,
                is_typo: true,
                is_trans: false,
                lit_broken: lit_ko_broken > 0,
            });
        }

        if n >= 5 && raw.bytes().all(|b| b.is_ascii_lowercase()) && dec.en_known_logp(raw).is_none() {
            let en_beam = run_pure_lang_beam(raw, &dec.en_lm, en_ctx, en_ch, lam_lm, false, false, 12);
            for (k, _lm, chan_lp, edits) in en_beam {
                if edits == 0 {
                    continue;
                }
                let Ok(ks) = std::str::from_utf8(&k) else { continue };
                if ks == raw || dec.en_known_logp(ks).is_none() {
                    continue;
                }
                add(PureHyp {
                    text: ks.to_string(),
                    score: lam_lm * score_en_seg(dec, ks, en_ctx, false, false) + chan_lp,
                    start_lang: Mode::English,
                    end_lang: Mode::English,
                    is_lit: false,
                    is_typo: true,
                    is_trans: false,
                    lit_broken: false,
                });
            }
        }
    }

    let mut out: Vec<PureHyp> = dedup
        .into_values()
        .map(|mut h| {
            h.text = wrap(h.text);
            h
        })
        .collect();
    out.sort_by(|a, b| b.score.total_cmp(&a.score));
    out.truncate(16);
    out
}

/// 다중 어절 문장 디코딩 (전역 온도 T · 공백 마르코프 전이 · 무차별 경계 중심 Hold · 다중 후보 MBR).
pub fn pure_decide_sentence(
    dec: &V6Decoder,
    ko_ch: &PureChannel,
    en_ch: &PureChannel,
    sw_alpha: &FastMap<String, f32>,
    words: &[&str],
    init_mode: Mode,
    temp: f32,
    lam_lm: f32,
    alpha_sw: f32,
    alpha_ty: f32,
    alpha_real: f32,
) -> (String, PureAction) {
    if words.is_empty() {
        return (String::new(), PureAction::Keep);
    }
    let inv_t = 1.0 / temp.max(0.1);
    let (sw_space_ko, sw_space_en) = space_transition_penalties();
    let beta_err = 0.5f32;
    let beta_typo = 1.2f32;

    let mut cur_mode = init_mode;
    let mut prev_word: Option<(String, Mode)> = None;
    let mut ko_ctx = Ctx4::bos();
    let mut en_ctx = Ctx4::bos();
    let mut out_words: Vec<String> = Vec::with_capacity(words.len());
    let mut last_act = PureAction::Keep;

    let next_ctxs = |txt: &str, end_lang: Mode| -> (Ctx4, Ctx4) {
        let (_, core, post_p) = strip_edge_punct(txt);
        // 문장 종결 부호(. ! ?) 뒤에서는 새 문장 시작(BOS)
        if post_p.bytes().any(|b| matches!(b, b'.' | b'!' | b'?')) || core.is_empty() {
            return (Ctx4::bos(), Ctx4::bos());
        }
        let foreign_ctx = Ctx4::bos().push(b'#').push(b' ');
        if end_lang == Mode::Korean {
            let k = crate::hangul::text_to_keys(core);
            if k.is_empty() || !k.is_ascii() {
                (Ctx4::bos(), foreign_ctx)
            } else {
                (ctx_after_keys(k.as_bytes()), foreign_ctx)
            }
        } else {
            let low = core.to_ascii_lowercase();
            (foreign_ctx, ctx_after_keys(low.as_bytes()))
        }
    };

    for i in 0..words.len() {
        let hyps = pure_word_hyps_ctx(dec, ko_ch, en_ch, sw_alpha, words[i], cur_mode, lam_lm, ko_ctx, en_ctx, true);
        let mode_pen = |start_l: Mode, end_l: Mode, m: Mode| -> f32 {
            if start_l == m {
                0.0
            } else if m == Mode::Korean && start_l == Mode::English && end_l == Mode::Korean {
                // EN+KO 혼용 어절은 이미 내부 다리 비용(-3.5)을 지불했으므로 공백 이중 과금(-3.4) 방지
                -1.0
            } else if m == Mode::Korean {
                sw_space_ko
            } else {
                sw_space_en
            }
        };
        let prev_ref = prev_word.as_ref().map(|(t, m)| (t.as_str(), *m));

        // 1어절 점수: 조건부 바이그램 P_known(w_t | w_{t-1}) 자연 반영 + 전역 온도 1/T
        let scores1: Vec<f32> = hyps
            .iter()
            .map(|h| {
                let (_, core_txt, _) = strip_edge_punct(&h.text);
                let bi = if h.start_lang == h.end_lang {
                    lam_lm * conditional_bigram_delta(dec, h.start_lang, prev_ref, core_txt)
                } else {
                    0.0
                };
                (h.score + bi + mode_pen(h.start_lang, h.end_lang, cur_mode)) * inv_t
            })
            .collect();

        let (pre_p, core_raw, post_p) = strip_edge_punct(words[i]);
        let lit_cur = if cur_mode == Mode::Korean {
            format!("{pre_p}{}{post_p}", keys_to_hangul(core_raw).0)
        } else {
            words[i].to_string()
        };

        let eval_probs = |scs: &[f32]| -> (usize, f32, f32, f32) {
            let max_s = scs.iter().copied().fold(f32::NEG_INFINITY, f32::max);
            let z: f32 = scs.iter().map(|&s| (s - max_s).exp()).sum();
            let mut p_lit = 0.0f32;
            let mut best_idx = 0usize;
            let mut best_p = -1.0f32;
            for (idx, (&s, h)) in scs.iter().zip(&hyps).enumerate() {
                let p = (s - max_s).exp() / z.max(1e-12);
                let is_l = h.start_lang == cur_mode && h.end_lang == cur_mode && !h.is_typo && h.text == lit_cur;
                if is_l {
                    p_lit += p;
                } else if p > best_p {
                    best_p = p;
                    best_idx = idx;
                }
            }
            let p_other = (1.0 - p_lit - best_p.max(0.0)).max(0.0);
            (best_idx, best_p.max(0.0), p_lit, p_other)
        };

        let (mut b_idx, mut p_best, mut p_lit, mut p_other) = eval_probs(&scores1);
        let h_cand = &hyps[b_idx];
        let (a_c, b_c) = if !h_cand.is_typo {
            (alpha_sw, beta_err)
        } else if h_cand.lit_broken {
            (alpha_ty, beta_typo)
        } else {
            (alpha_real, beta_typo)
        };
        let denom = (a_c * p_lit + b_c * p_other).max(1e-12);
        let margin = (p_best.max(1e-12) / denom).ln();

        // 5.3절: 무차별 경계 중심 VoI 보류 (-2.0 < M <= 0.4) -> 다음 어절과의 공백 전이 + 바이그램 결합
        if i + 1 < words.len() && margin > -2.0 && margin <= 0.4 {
            let next_hyps = pure_word_hyps_ctx(
                dec,
                ko_ch,
                en_ch,
                sw_alpha,
                words[i + 1],
                cur_mode,
                lam_lm,
                ko_ctx,
                en_ctx,
                true,
            );
            let mut scores2 = vec![f32::NEG_INFINITY; hyps.len()];
            for (j, h1) in hyps.iter().enumerate() {
                let (_, c1, _) = strip_edge_punct(&h1.text);
                let bi1 = if h1.start_lang == h1.end_lang {
                    lam_lm * conditional_bigram_delta(dec, h1.start_lang, prev_ref, c1)
                } else {
                    0.0
                };
                let mut best_next = f32::NEG_INFINITY;
                for h2 in &next_hyps {
                    let tr = mode_pen(h2.start_lang, h2.end_lang, h1.end_lang);
                    let (_, c2, _) = strip_edge_punct(&h2.text);
                    let bi2 = if h2.start_lang == h2.end_lang {
                        lam_lm * conditional_bigram_delta(dec, h2.start_lang, Some((c1, h1.end_lang)), c2)
                    } else {
                        0.0
                    };
                    let sc = (h1.score + bi1 + mode_pen(h1.start_lang, h1.end_lang, cur_mode) + tr + h2.score + bi2) * inv_t;
                    if sc > best_next {
                        best_next = sc;
                    }
                }
                scores2[j] = best_next;
            }
            let res2 = eval_probs(&scores2);
            b_idx = res2.0;
            p_best = res2.1;
            p_lit = res2.2;
            p_other = res2.3;
        }

        let chosen = &hyps[b_idx];
        let (alpha, b_err, act) = if !chosen.is_typo {
            (alpha_sw, beta_err, PureAction::Switch)
        } else if chosen.lit_broken {
            (alpha_ty, beta_typo, PureAction::TypoBroken)
        } else {
            (alpha_real, beta_typo, PureAction::TypoReal)
        };

        if p_best > alpha * p_lit + b_err * p_other {
            let (_, c_txt, _) = strip_edge_punct(&chosen.text);
            let (nk, ne) = next_ctxs(&chosen.text, chosen.end_lang);
            ko_ctx = nk;
            en_ctx = ne;
            out_words.push(chosen.text.clone());
            cur_mode = chosen.end_lang;
            prev_word = Some((c_txt.to_string(), cur_mode));
            last_act = act;
        } else {
            let (nk, ne) = next_ctxs(&lit_cur, cur_mode);
            ko_ctx = nk;
            en_ctx = ne;
            let c_owned = strip_edge_punct(&lit_cur).1.to_string();
            out_words.push(lit_cur);
            prev_word = Some((c_owned, cur_mode));
        }
    }

    (out_words.join(" "), last_act)
}

// ============================================================================
// 키 입력 단위 4-레인 독립 스트리밍 상태머신 (Keystroke-by-Keystroke 4-Lane Stream)
// ============================================================================
// 어절 분할(split(' ')) 없이 키 1타씩 `push_key(obs)`로 흘려보내며,
// 5개 독립 레인(원문 / Shift / 도치 / 중복 / 치환)이 서로 빔을 잠식하지 않고
// 1스텝씩 전진한다. 공백(' ')도 리셋 없이 연속 키 문맥(Ctx4)으로 그대로 통과한다.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LaneKind {
    Stay = 0,
    Shift = 1,
    Trans = 2,
    Dup = 3,
    Sub = 4,
}

fn lane_init(ctx: Ctx4) -> Vec<PureState> {
    vec![PureState {
        keys: Vec::with_capacity(16),
        ctx,
        prev_ctx: ctx,
        last_lm: 0.0,
        last_chan_step: 0.0,
        prev_obs_raw: 0,
        sh_po: false,
        sh_pt: false,
        pend_obs: false,
        pend_true: false,
        has_pend: false,
        lm_lp: 0.0,
        chan_lp: 0.0,
        edits: 0,
        last_was_trans: false,
    }]
}

/// 단일 레인을 관측 키 `obs` 1타만큼 전진시킨다 (HashMap 힙 할당 0회 — 소형 Vec 선형 병합).
fn step_single_lane(
    states: &mut Vec<PureState>,
    lane: LaneKind,
    pos: usize,
    obs: u8,
    lm: &Key5Lm,
    ch: &PureChannel,
    lam_lm: f32,
    is_ko: bool,
    width: usize,
) {
    let obs_ch = obs as char;
    let obs_idx = key_idx(obs_ch);
    let obs_sh = obs.is_ascii_uppercase();
    let max_edits: u8 = if lane == LaneKind::Shift { 2 } else { 1 };
    let mut next: Vec<PureState> = Vec::with_capacity(states.len() * 2 + 2);

    let mut push_best = |s: PureState| {
        let sc = s.score(lam_lm);
        if let Some(cur) = next.iter_mut().find(|x| x.keys == s.keys) {
            if s.edits == 0 || (cur.edits > 0 && sc > cur.score(lam_lm)) {
                *cur = s;
            }
        } else {
            next.push(s);
        }
    };

    for st in states.iter() {
        // 모든 레인은 기본 전진(Match) 경로를 유지한다.
        {
            let mut m = st.clone();
            let l = lm.logp(obs, m.ctx);
            m.prev_ctx = m.ctx;
            m.ctx = m.ctx.push(obs);
            m.last_lm = l;
            m.lm_lp += l;
            let mut step_c = 0.0f32;
            if let Some(i) = obs_idx {
                if pos >= 1 {
                    if let Some(pi) = key_idx(st.prev_obs_raw as char) {
                        step_c += ch.no_trans_lp[pi * NUM_KEYS + i];
                    }
                }
                step_c += ch.stay_lp[i];
            }
            m.chan_lp += step_c;
            m.last_chan_step = step_c;
            m.step_shift(ch, obs_sh, obs_sh);
            m.keys.push(obs);
            m.prev_obs_raw = obs;
            m.last_was_trans = false;
            push_best(m);
        }

        if st.edits >= max_edits || lane == LaneKind::Stay {
            continue;
        }

        if lane == LaneKind::Shift {
            if is_ko {
                let flipped_opt = crate::hangul::shift_pair(obs).or_else(|| {
                    // 비가시 대문자(예: 밀린 Shift로 눌린 'K')는 직전 키가 쌍자음 키(qwertop)일 때만 소문자 전이 허용
                    // (끝자리 영문 대문자 "갤럭시S", "아이폰X" 오교정 방지)
                    (obs.is_ascii_uppercase()
                        && matches!(st.prev_obs_raw.to_ascii_lowercase(), b'q' | b'w' | b'e' | b'r' | b't' | b'o' | b'p'))
                        .then(|| obs.to_ascii_lowercase())
                });
                if let Some(flipped) = flipped_opt {
                    let mut m = st.clone();
                    let l = lm.logp(flipped, m.ctx);
                    m.prev_ctx = m.ctx;
                    m.ctx = m.ctx.push(flipped);
                    m.last_lm = l;
                    m.lm_lp += l;
                    let mut step_c = 0.0f32;
                    if let Some(i) = obs_idx {
                        if pos >= 1 {
                            if let Some(pi) = key_idx(st.prev_obs_raw as char) {
                                step_c += ch.no_trans_lp[pi * NUM_KEYS + i];
                            }
                        }
                        step_c += ch.stay_lp[i];
                    }
                    m.chan_lp += step_c;
                    m.last_chan_step = step_c;
                    m.step_shift(ch, flipped.is_ascii_uppercase(), obs_sh);
                    m.keys.push(flipped);
                    m.prev_obs_raw = obs;
                    m.edits += 1;
                    m.last_was_trans = false;
                    push_best(m);
                }
            }
        }
        if lane == LaneKind::Trans {
            if pos >= 1 && !st.last_was_trans && !st.keys.is_empty() {
                let last = *st.keys.last().unwrap();
                if last != obs {
                    if let (Some(ai), Some(bi)) = (obs_idx, key_idx(last as char)) {
                        let mut m = st.clone();
                        m.lm_lp -= m.last_lm;
                        m.chan_lp -= m.last_chan_step;
                        let l1 = lm.logp(obs, m.prev_ctx);
                        let c1 = m.prev_ctx.push(obs);
                        let l2 = lm.logp(last, c1);
                        m.prev_ctx = c1;
                        m.ctx = c1.push(last);
                        m.last_lm = l2;
                        m.lm_lp += l1 + l2;
                        m.chan_lp += ch.trans_lp[ai * NUM_KEYS + bi];
                        m.last_chan_step = 0.0;
                        let prev_true = m.pend_true;
                        m.pend_true = obs_sh;
                        m.step_shift(ch, prev_true, obs_sh);
                        let len = m.keys.len();
                        m.keys[len - 1] = obs;
                        m.keys.push(last);
                        m.prev_obs_raw = obs;
                        m.edits += 1;
                        m.last_was_trans = true;
                        push_best(m);
                    }
                }
            }
        }
        if lane == LaneKind::Dup {
            if pos >= 1 && obs.is_ascii_alphabetic() && st.prev_obs_raw.eq_ignore_ascii_case(&obs) {
                let is_ko_slang = is_ko && matches!(obs.to_ascii_lowercase(), b'z' | b'g' | b'b');
                if !is_ko_slang {
                    if let Some(i) = obs_idx {
                        let mut m = st.clone();
                        m.chan_lp += ch.dup_lp[i];
                        m.prev_obs_raw = obs;
                        m.edits += 1;
                        m.last_was_trans = false;
                        push_best(m);
                    }
                }
            }
        }
        if lane == LaneKind::Sub {
                if let Some(oi) = obs_idx {
                    for &(ni, slp) in &ch.top_sub[oi] {
                        let nb_ch = if obs_sh { ANSI_KEYS[ni].1 } else { ANSI_KEYS[ni].0 };
                        if !nb_ch.is_ascii_alphabetic() {
                            continue;
                        }
                        let nb = nb_ch as u8;
                        let mut m = st.clone();
                        let l = lm.logp(nb, m.ctx);
                        m.prev_ctx = m.ctx;
                        m.ctx = m.ctx.push(nb);
                        m.last_lm = l;
                        m.lm_lp += l;
                        m.chan_lp += slp;
                        m.last_chan_step = slp;
                        m.step_shift(ch, obs_sh, obs_sh);
                        m.keys.push(nb);
                        m.prev_obs_raw = obs;
                        m.edits += 1;
                        m.last_was_trans = false;
                        push_best(m);
                    }
                }
            }
        }

    let mut lit = None;
    let mut rest = Vec::with_capacity(next.len());
    for s in next {
        if s.edits == 0 {
            lit = Some(s);
        } else {
            rest.push(s);
        }
    }
    rest.sort_by(|a, b| b.score(lam_lm).total_cmp(&a.score(lam_lm)));
    rest.truncate(width);
    states.clear();
    if let Some(l) = lit {
        states.push(l);
    }
    states.extend(rest);
}

/// 키 입력 단위 4-레인 독립 스트리밍 디코더 설정 (외부 lane_bias 제거 — PureChannel 단일화).
/// 키 입력 단위 4-레인 순수 3-계층 그래프 디코더 설정:
/// 모든 그래프 계층 가중치 = 1.0 (튜닝 상수 없음), 전역 보정 온도 `temp` 1개 + 사용자 손실 비율 `alpha_*`만 유지.
#[derive(Clone, Copy)]
pub struct KeyStreamConfig {
    pub temp: f32,
    pub alpha_sw: f32,
    pub alpha_ty: f32,
    pub alpha_real: f32,
}

impl Default for KeyStreamConfig {
    fn default() -> Self {
        Self {
            temp: 1.5,
            alpha_sw: 7.0,
            alpha_ty: 4.5,
            alpha_real: 14.0,
        }
    }
}

struct PendingWord {
    hyps: Vec<PureHyp>,
    lit_cur: String,
    trailing_space: bool,
}

pub struct KeyStreamDecoder<'a> {
    dec: &'a V6Decoder,
    ko_ch: &'a PureChannel,
    en_ch: &'a PureChannel,
    sw_alpha: &'a FastMap<String, f32>,
    cfg: KeyStreamConfig,
    cur_mode: Mode,
    ko_ctx: Ctx4,
    en_ctx: Ctx4,
    prev_word: Option<(String, Mode)>,
    pending: Option<PendingWord>,
    raw_buf: Vec<u8>,
    ko_lanes: [Vec<PureState>; 5],
    en_lanes: [Vec<PureState>; 3],
    committed: String,
    last_act: PureAction,
    word_acts: Vec<PureAction>,
}

impl<'a> KeyStreamDecoder<'a> {
    pub fn new(
        dec: &'a V6Decoder,
        ko_ch: &'a PureChannel,
        en_ch: &'a PureChannel,
        sw_alpha: &'a FastMap<String, f32>,
        init_mode: Mode,
        cfg: KeyStreamConfig,
    ) -> Self {
        let bos = Ctx4::bos();
        Self {
            dec,
            ko_ch,
            en_ch,
            sw_alpha,
            cfg,
            cur_mode: init_mode,
            ko_ctx: bos,
            en_ctx: bos,
            prev_word: None,
            pending: None,
            raw_buf: Vec::with_capacity(32),
            ko_lanes: [lane_init(bos), lane_init(bos), lane_init(bos), lane_init(bos), lane_init(bos)],
            en_lanes: [lane_init(bos), lane_init(bos), lane_init(bos)],
            committed: String::with_capacity(128),
            last_act: PureAction::Keep,
            word_acts: Vec::with_capacity(8),
        }
    }

    /// 키 1타를 3개 상시 오타 레인(Shift/Trans/Dup)에만 밀어 넣는다.
    /// Sub 레인과 EN 오타 레인은 공회전하지 않고 필요 조건(깨진 자모 / 영문 OOV)에서만 지연 실행한다.
    pub fn push_key(&mut self, obs: u8) {
        if obs == b' ' {
            if !self.raw_buf.is_empty() {
                self.settle_boundary(true);
            } else {
                self.committed.push(' ');
            }
            return;
        }
        let pos = self.raw_buf.len();
        self.raw_buf.push(obs);
        if self.dec.reader.is_some() || pos >= 48 || !obs.is_ascii_alphabetic() {
            return;
        }
        step_single_lane(&mut self.ko_lanes[1], LaneKind::Shift, pos, obs, &self.dec.ko_lm, self.ko_ch, 1.0, true, 5);
        step_single_lane(&mut self.ko_lanes[2], LaneKind::Trans, pos, obs, &self.dec.ko_lm, self.ko_ch, 1.0, true, 5);
        step_single_lane(&mut self.ko_lanes[3], LaneKind::Dup, pos, obs, &self.dec.ko_lm, self.ko_ch, 1.0, true, 3);
    }

    fn settle_boundary(&mut self, trailing_space: bool) {
        let raw_full = String::from_utf8_lossy(&self.raw_buf).into_owned();
        let (pre_p, raw, post_p) = strip_edge_punct(&raw_full);
        let wrap = |t: String| -> String {
            if pre_p.is_empty() && post_p.is_empty() {
                t
            } else {
                format!("{pre_p}{t}{post_p}")
            }
        };
        let lam = 1.0f32;
        let lit_cur = if self.cur_mode == Mode::Korean {
            wrap(self.dec.reader.map_or_else(|| keys_to_hangul(raw).0, |r| r(raw)))
        } else {
            raw_full.clone()
        };

        // 1) Viterbi O(n²) 제거 -> O(n) 선형 1-전환 경계 스캔 (통짜 KO / 통짜 EN / EN+KO 1-전환)
        let n = raw.len();
        let mut hyps: Vec<PureHyp> = Vec::with_capacity(12);
        let (lit_ko_txt, lit_ko_sc, lit_ko_broken) = if n > 0 && n <= 64 {
            score_ko_seg(self.dec, self.sw_alpha, raw, self.ko_ctx, false, false)
        } else {
            (lit_cur.clone(), 0.0, 0)
        };

        if n == 0 || n > 64 || !raw.bytes().all(|b| b.is_ascii_graphic()) || raw.bytes().all(|b| b.is_ascii_digit()) {
            hyps.push(PureHyp {
                text: lit_cur.clone(),
                score: 0.0,
                start_lang: self.cur_mode,
                end_lang: self.cur_mode,
                is_lit: true,
                is_typo: false,
                is_trans: false,
                lit_broken: false,
            });
        } else if raw.bytes().any(is_connector) {
            let en_sc = score_en_seg(self.dec, raw, self.en_ctx, false, false);
            hyps.push(PureHyp {
                text: wrap(raw.to_string()),
                score: lam * en_sc,
                start_lang: Mode::English,
                end_lang: Mode::English,
                is_lit: self.cur_mode == Mode::English,
                is_typo: false,
                is_trans: false,
                lit_broken: false,
            });
            hyps.push(PureHyp {
                text: wrap(lit_ko_txt.clone()),
                score: lam * lit_ko_sc,
                start_lang: Mode::Korean,
                end_lang: Mode::Korean,
                is_lit: self.cur_mode == Mode::Korean,
                is_typo: false,
                is_trans: false,
                lit_broken: lit_ko_broken > 0,
            });
            if let Some(last_conn) = raw.bytes().rposition(is_connector) {
                if last_conn + 1 < n {
                    for cut in (last_conn + 1)..n {
                        let right = &raw[cut..];
                        if right.len() < 2 {
                            continue;
                        }
                        let (rt, rs, rb) = score_ko_seg(self.dec, self.sw_alpha, right, Ctx4::bos(), true, false);
                        let left = &raw[..cut];
                        let prev_digit = left.bytes().last().is_some_and(|b| b.is_ascii_digit());
                        if rb == 0 && (prev_digit || self.dec.ko_known_logp(&rt).is_some()) {
                            let ls = score_en_seg(self.dec, left, self.en_ctx, false, true);
                            let pen = if prev_digit { -1.0 } else { -3.5 };
                            hyps.push(PureHyp {
                                text: wrap(format!("{left}{rt}")),
                                score: lam * (ls + rs) + pen,
                                start_lang: if prev_digit { self.cur_mode } else { Mode::English },
                                end_lang: Mode::Korean,
                                is_lit: false,
                                is_typo: false,
                                is_trans: false,
                                lit_broken: false,
                            });
                        }
                    }
                }
            }
        } else {
            let lit_en_sc = score_en_seg(self.dec, raw, self.en_ctx, false, false);
            hyps.push(PureHyp {
                text: wrap(lit_ko_txt.clone()),
                score: lam * lit_ko_sc,
                start_lang: Mode::Korean,
                end_lang: Mode::Korean,
                is_lit: self.cur_mode == Mode::Korean,
                is_typo: false,
                is_trans: false,
                lit_broken: lit_ko_broken > 0,
            });
            hyps.push(PureHyp {
                text: wrap(raw.to_string()),
                score: lam * lit_en_sc,
                start_lang: Mode::English,
                end_lang: Mode::English,
                is_lit: self.cur_mode == Mode::English,
                is_typo: false,
                is_trans: false,
                lit_broken: false,
            });

            // 숫자 구간 선형 분리 (예: 코로나19와 -> 코로나 | 19 | 와, 36.34도 -> 36.34 | 도) — O(n) 1회전!
            if raw.bytes().any(|b| b.is_ascii_digit()) && raw.bytes().any(|b| b.is_ascii_alphabetic()) {
                let bytes = raw.as_bytes();
                let mut parts: Vec<String> = Vec::new();
                let mut tot_sc = 0.0f32;
                let mut first_l = Mode::English;
                let mut end_l = Mode::English;
                let ok_seg = true;
                let mut idx = 0usize;
                let mut seg_i = 0usize;
                while idx < n {
                    let is_d = bytes[idx].is_ascii_digit();
                    let start = idx;
                    while idx < n && bytes[idx].is_ascii_digit() == is_d {
                        idx += 1;
                    }
                    let slice = &raw[start..idx];
                    if is_d {
                        parts.push(slice.to_string());
                        tot_sc += lam * (-1.5);
                        if seg_i == 0 {
                            first_l = Mode::English;
                        }
                        end_l = Mode::English;
                    } else {
                        let c_ko = if start == 0 { self.ko_ctx } else { Ctx4::bos() };
                        let (kt, ks, kb) = score_ko_seg(self.dec, self.sw_alpha, slice, c_ko, start > 0, idx < n);
                        let es = score_en_seg(self.dec, slice, if start == 0 { self.en_ctx } else { Ctx4::bos() }, start > 0, idx < n);
                        let mode_bias = if self.cur_mode == Mode::Korean { 3.5 } else { -3.5 };
                        if kb == 0 && ks + mode_bias >= es {
                            parts.push(kt);
                            tot_sc += lam * ks + if seg_i > 0 { -1.0 } else { 0.0 };
                            if seg_i == 0 {
                                first_l = Mode::Korean;
                            }
                            end_l = Mode::Korean;
                        } else {
                            parts.push(slice.to_string());
                            tot_sc += lam * es + if seg_i > 0 { -1.0 } else { 0.0 };
                            if seg_i == 0 {
                                first_l = Mode::English;
                            }
                            end_l = Mode::English;
                        }
                    }
                    seg_i += 1;
                }
                if ok_seg && seg_i >= 2 {
                    let wtxt = wrap(parts.concat());
                    if let Some(cur) = hyps.iter_mut().find(|h| h.text == wtxt) {
                        if tot_sc > cur.score {
                            cur.score = tot_sc;
                            cur.start_lang = first_l;
                            cur.end_lang = end_l;
                            cur.lit_broken = false;
                        }
                    } else {
                        hyps.push(PureHyp {
                            text: wtxt,
                            score: tot_sc,
                            start_lang: first_l,
                            end_lang: end_l,
                            is_lit: false,
                            is_typo: false,
                            is_trans: false,
                            lit_broken: false,
                        });
                    }
                }
            }

            // O(n) 선형 1-전환 경계 스캔 (EN -> KO 및 KO -> EN): 최상위 1개씩 채택
            if n >= 3 {
                let mut best_en_ko: Option<(String, f32)> = None;
                let mut best_ko_en: Option<(String, f32)> = None;
                for cut in 1..n {
                    let left = &raw[..cut];
                    let right = &raw[cut..];
                    // 1) EN -> KO (사전 하드 필터 제거 — 순수 2-계층 그래프 + P(w|#) 재정규화로 경쟁!)
                    if right.len() >= 2 && !right.bytes().any(|b| b.is_ascii_digit()) {
                        let (rt, rs, rb) = score_ko_seg(self.dec, self.sw_alpha, right, Ctx4::bos(), true, false);
                        if rb == 0 {
                            let prev_all_digits = left.bytes().all(|b| b.is_ascii_digit());
                            let ls = score_en_seg(self.dec, left, self.en_ctx, false, true);
                            let pen = if prev_all_digits { -1.0 } else { -3.5 + en_prefix_dur_lp(self.dec, left) };
                            let sc = lam * (ls + rs) + pen;
                            if best_en_ko.as_ref().map_or(true, |b| sc > b.1) {
                                best_en_ko = Some((format!("{left}{rt}"), sc));
                            }
                        }
                    }
                    // 2) KO -> EN (일반 영문 3글자↑는 -10.5, 두벌식 불가 대문자 접미사 "갤럭시S"/"아이폰X"는 1글자↑ -3.5)
                    let upper_non_ko_suffix = right.bytes().next().is_some_and(|b| b.is_ascii_uppercase() && !b"QWERTOP".contains(&b));
                    if left.len() >= 2
                        && (right.len() >= 3 || upper_non_ko_suffix)
                        && !left.bytes().any(|b| b.is_ascii_digit())
                    {
                        let (lt, ls, lb) = score_ko_seg(self.dec, self.sw_alpha, left, self.ko_ctx, false, true);
                        if lb == 0 {
                            let rs = score_en_seg(self.dec, right, Ctx4::bos(), true, false);
                            let pen = if upper_non_ko_suffix { 0.0 } else { -10.5 };
                            let sc = lam * (ls + rs) + pen;
                            if best_ko_en.as_ref().map_or(true, |b| sc > b.1) {
                                best_ko_en = Some((format!("{lt}{right}"), sc));
                            }
                        }
                    }
                }
                if let Some((mtxt, msc)) = best_en_ko {
                    let wtxt = wrap(mtxt);
                    if !hyps.iter().any(|h| h.text == wtxt) {
                        hyps.push(PureHyp {
                            text: wtxt,
                            score: msc,
                            start_lang: Mode::English,
                            end_lang: Mode::Korean,
                            is_lit: false,
                            is_typo: false,
                            is_trans: false,
                            lit_broken: lit_ko_broken > 0,
                        });
                    }
                }
                if let Some((mtxt, msc)) = best_ko_en {
                    let wtxt = wrap(mtxt);
                    if !hyps.iter().any(|h| h.text == wtxt) {
                        hyps.push(PureHyp {
                            text: wtxt,
                            score: msc,
                            start_lang: Mode::Korean,
                            end_lang: Mode::English,
                            is_lit: false,
                            is_typo: false,
                            is_trans: false,
                            lit_broken: lit_ko_broken > 0,
                        });
                    }
                }

                // 3) EN -> KO(2~8키) -> EN: 사전 하드 필터 제거, 순수 그래프 확률로 O(n) 선형 스캔
                if n >= 7 {
                    let mut best_eke: Option<(String, f32)> = None;
                    for cut1 in 2..(n - 4) {
                        for jlen in 2..=8usize {
                            let cut2 = cut1 + jlen;
                            if cut2 + 3 > n {
                                break;
                            }
                            let mid = &raw[cut1..cut2];
                            let right = &raw[cut2..];
                            if mid.bytes().any(|b| b.is_ascii_digit()) {
                                continue;
                            }
                            let (mt, ms, mb) = score_ko_seg(self.dec, self.sw_alpha, mid, Ctx4::bos(), true, true);
                            if mb > 0 {
                                continue;
                            }
                            let left = &raw[..cut1];
                            let ls = score_en_seg(self.dec, left, self.en_ctx, false, true);
                            let rs = score_en_seg(self.dec, right, Ctx4::bos(), true, false);
                            let sc = lam * (ls + ms + rs) - 3.5 - 6.5;
                            if best_eke.as_ref().map_or(true, |b| sc > b.1) {
                                best_eke = Some((format!("{left}{mt}{right}"), sc));
                            }
                        }
                    }
                    if let Some((mtxt, msc)) = best_eke {
                        let wtxt = wrap(mtxt);
                        if !hyps.iter().any(|h| h.text == wtxt) {
                            hyps.push(PureHyp {
                                text: wtxt,
                                score: msc,
                                start_lang: Mode::English,
                                end_lang: Mode::English,
                                is_lit: false,
                                is_typo: false,
                                is_trans: false,
                                lit_broken: lit_ko_broken > 0,
                            });
                        }
                    }
                }
            }
        }

        // push_key가 48타에서 오타 레인을 멈추므로, 49~64타 어절에서 잘린 48타 후보가 원문을 이기는 버그 차단!
        // 세벌식(`reader.is_some()`)에서는 두벌식 오타 레인을 끄고 언어 전환·혼용만 수행한다.
        let pure_alpha_word = self.dec.reader.is_none()
            && pre_p.is_empty()
            && post_p.is_empty()
            && !raw.is_empty()
            && raw.len() <= 48
            && raw.bytes().all(|b| b.is_ascii_alphabetic());

        if pure_alpha_word {
            // 3개 상시 KO 독립 레인(Shift, Trans, Dup) 합류 — 외부 bias 0, 순수 PureChannel 확률만 사용
            for li in [1usize, 2, 3] {
                for st in &self.ko_lanes[li] {
                    if st.edits == 0 {
                        continue;
                    }
                    let mut fin = st.clone();
                    fin.finish_shift(self.ko_ch);
                    let Ok(ks) = std::str::from_utf8(&fin.keys) else { continue };
                    let (txt, sc, broken) = score_ko_seg(self.dec, self.sw_alpha, ks, self.ko_ctx, false, false);
                    if broken > 0 || txt == lit_ko_txt {
                        continue;
                    }
                    let cand_sc = lam * sc + fin.chan_lp;
                    let wtxt = wrap(txt);
                    if let Some(cur) = hyps.iter_mut().find(|h| h.text == wtxt) {
                        cur.score = logaddexp_f32(cur.score, cand_sc);
                        cur.is_trans &= li == 2;
                    } else {
                        hyps.push(PureHyp {
                            text: wtxt,
                            score: cand_sc,
                            start_lang: Mode::Korean,
                            end_lang: Mode::Korean,
                            is_lit: false,
                            is_typo: true,
                            is_trans: li == 2,
                            lit_broken: lit_ko_broken > 0,
                        });
                    }
                }
            }

            // 이종 2-edit (Dup + Shift / Dup + Trans / Trans + Shift)
            if let Some(tr_best) = self.ko_lanes[2].iter().find(|s| s.edits == 1) {
                let t_chan = tr_best.chan_lp;
                let t_keys = tr_best.keys.clone();
                let mut sub2 = lane_init(self.ko_ctx);
                for (p, &ob) in t_keys.iter().enumerate() {
                    step_single_lane(&mut sub2, LaneKind::Shift, p, ob, &self.dec.ko_lm, self.ko_ch, lam, true, 3);
                }
                for st in &sub2 {
                    if st.edits != 1 {
                        continue;
                    }
                    let mut fin = st.clone();
                    fin.finish_shift(self.ko_ch);
                    let Ok(ks) = std::str::from_utf8(&fin.keys) else { continue };
                    let (txt, sc, broken) = score_ko_seg(self.dec, self.sw_alpha, ks, self.ko_ctx, false, false);
                    if broken > 0 || txt == lit_ko_txt {
                        continue;
                    }
                    let cand_sc = lam * sc + t_chan + fin.chan_lp;
                    let wtxt = wrap(txt);
                    if let Some(cur) = hyps.iter_mut().find(|h| h.text == wtxt) {
                        cur.score = logaddexp_f32(cur.score, cand_sc);
                    } else {
                        hyps.push(PureHyp {
                            text: wtxt,
                            score: cand_sc,
                            start_lang: Mode::Korean,
                            end_lang: Mode::Korean,
                            is_lit: false,
                            is_typo: true,
                            is_trans: true,
                            lit_broken: lit_ko_broken > 0,
                        });
                    }
                }
            }
            if let Some(dup_best) = self.ko_lanes[3].iter().find(|s| s.edits == 1) {
                let d_chan = dup_best.chan_lp;
                let d_keys = dup_best.keys.clone();
                for kind in [LaneKind::Shift, LaneKind::Trans] {
                    let mut sub2 = lane_init(self.ko_ctx);
                    for (p, &ob) in d_keys.iter().enumerate() {
                        step_single_lane(&mut sub2, kind, p, ob, &self.dec.ko_lm, self.ko_ch, lam, true, 3);
                    }
                    for st in &sub2 {
                        if st.edits != 1 {
                            continue;
                        }
                        let mut fin = st.clone();
                        fin.finish_shift(self.ko_ch);
                        let Ok(ks) = std::str::from_utf8(&fin.keys) else { continue };
                        let (txt, sc, broken) = score_ko_seg(self.dec, self.sw_alpha, ks, self.ko_ctx, false, false);
                        if broken > 0 || txt == lit_ko_txt {
                            continue;
                        }
                        let cand_sc = lam * sc + d_chan + fin.chan_lp;
                        let wtxt = wrap(txt);
                        if let Some(cur) = hyps.iter_mut().find(|h| h.text == wtxt) {
                            cur.score = logaddexp_f32(cur.score, cand_sc);
                        } else {
                            hyps.push(PureHyp {
                                text: wtxt,
                                score: cand_sc,
                                start_lang: Mode::Korean,
                                end_lang: Mode::Korean,
                                is_lit: false,
                                is_typo: true,
                                is_trans: false,
                                lit_broken: lit_ko_broken > 0,
                            });
                        }
                    }
                }
            }

            // Sub 레인(47×47 치환) + ε-치환(48번째 열): 깨진 자모(~5%)에서만 지연 실행 (정상 어절 0us!)
            if lit_ko_broken > 0 && raw.len() >= 2 && raw.len() <= 20 {
                let mut sub_lane = lane_init(self.ko_ctx);
                for (p, &ob) in raw.as_bytes().iter().enumerate() {
                    step_single_lane(&mut sub_lane, LaneKind::Sub, p, ob, &self.dec.ko_lm, self.ko_ch, lam, true, 6);
                }
                for st in &sub_lane {
                    if st.edits == 0 {
                        continue;
                    }
                    let mut fin = st.clone();
                    fin.finish_shift(self.ko_ch);
                    let Ok(ks) = std::str::from_utf8(&fin.keys) else { continue };
                    let (txt, sc, broken) = score_ko_seg(self.dec, self.sw_alpha, ks, self.ko_ctx, false, false);
                    if broken > 0 || txt == lit_ko_txt {
                        continue;
                    }
                    let cand_sc = lam * sc + fin.chan_lp;
                    let wtxt = wrap(txt);
                    if let Some(cur) = hyps.iter_mut().find(|h| h.text == wtxt) {
                        cur.score = logaddexp_f32(cur.score, cand_sc);
                    } else {
                        hyps.push(PureHyp {
                            text: wtxt,
                            score: cand_sc,
                            start_lang: Mode::Korean,
                            end_lang: Mode::Korean,
                            is_lit: false,
                            is_typo: true,
                            is_trans: false,
                            lit_broken: true,
                        });
                    }
                }

                // 깨진 자모 자리의 1키 누락 복원 (PureChannel::del_lp, Σ=1 정규화)
                let (_, viols) = keys_to_hangul(raw);
                if raw.len() >= 6 {
                if let Some(&vpos) = viols.first() {
                    const KO_KEYS: &[u8] = b"abcdefghijklmnopqrstuvwxyzQWERTOP";
                    let lo = vpos.saturating_sub(1);
                    let hi = (vpos + 1).min(raw.len());
                    let rb = raw.as_bytes();
                    let mut buf = Vec::with_capacity(rb.len() + 1);
                    let base_chan = self.ko_lanes[0].first().map_or(0.0, |s| s.chan_lp);
                    let del_chan = base_chan + self.ko_ch.del_lp - 1.0;
                    for ins_pos in lo..=hi {
                        for &kc in KO_KEYS {
                            buf.clear();
                            buf.extend_from_slice(&rb[..ins_pos]);
                            buf.push(kc);
                            buf.extend_from_slice(&rb[ins_pos..]);
                            let Ok(ks) = std::str::from_utf8(&buf) else { continue };
                            let (txt, sc, broken) = score_ko_seg(self.dec, self.sw_alpha, ks, self.ko_ctx, false, false);
                            if broken > 0 || txt == lit_ko_txt || self.dec.ko_known_logp(&txt).is_none() {
                                continue;
                            }
                            let cand_sc = lam * sc + del_chan;
                            let wtxt = wrap(txt);
                            if let Some(cur) = hyps.iter_mut().find(|h| h.text == wtxt) {
                                cur.score = logaddexp_f32(cur.score, cand_sc);
                            } else {
                                hyps.push(PureHyp {
                                    text: wtxt,
                                    score: cand_sc,
                                    start_lang: Mode::Korean,
                                    end_lang: Mode::Korean,
                                    is_lit: false,
                                    is_typo: true,
                                    is_trans: false,
                                    lit_broken: true,
                                });
                            }
                        }
                    }
                }
                }
            } else if self.cur_mode == Mode::Korean
                && raw.len() >= 7
                && raw.len() <= 20
                && raw.bytes().all(|b| b.is_ascii_alphabetic())
                && self.dec.ko_known_logp(&lit_ko_txt).is_none()
            {
                // OOV 비파손 어절(예: "안녀하세요" → "안녕하세요"): Key5Lm 이상 지점 Top-3 × 예측 키 Top-4 1키 누락 복원
                const KO_KEYS: &[u8] = b"abcdefghijklmnopqrstuvwxyzQWERTOP";
                let rb = raw.as_bytes();
                let mut pos_scores: Vec<(usize, f32, Ctx4)> = Vec::with_capacity(rb.len());
                let mut c = self.ko_ctx;
                for (i, &b) in rb.iter().enumerate() {
                    let lp = self.dec.ko_lm.logp(b, c);
                    if i >= 1 {
                        pos_scores.push((i, lp, c));
                    }
                    c = c.push(b);
                }
                pos_scores.push((rb.len(), self.dec.ko_lm.logp(0, c), c));
                pos_scores.sort_by(|a, b| a.1.total_cmp(&b.1));
                pos_scores.truncate(3);

                let base_chan = self.ko_lanes[0].first().map_or(0.0, |s| s.chan_lp);
                let del_chan = base_chan + self.ko_ch.del_lp - 3.5;
                let mut buf = Vec::with_capacity(rb.len() + 1);
                for &(ins_pos, _, ctx_at) in &pos_scores {
                    let mut topk: [(u8, f32); 4] = [(0, f32::NEG_INFINITY); 4];
                    for &kc in KO_KEYS {
                        let lp = self.dec.ko_lm.logp(kc, ctx_at);
                        if lp > topk[3].1 {
                            topk[3] = (kc, lp);
                            let mut j = 3;
                            while j > 0 && topk[j].1 > topk[j - 1].1 {
                                topk.swap(j, j - 1);
                                j -= 1;
                            }
                        }
                    }
                    for &(kc, _) in &topk {
                        if kc == 0 {
                            continue;
                        }
                        buf.clear();
                        buf.extend_from_slice(&rb[..ins_pos]);
                        buf.push(kc);
                        buf.extend_from_slice(&rb[ins_pos..]);
                        let Ok(ks) = std::str::from_utf8(&buf) else { continue };
                        let (txt, sc, broken) = score_ko_seg(self.dec, self.sw_alpha, ks, self.ko_ctx, false, false);
                        if broken > 0 || txt == lit_ko_txt || self.dec.ko_known_logp(&txt).is_none() {
                            continue;
                        }
                        let cand_sc = lam * sc + del_chan;
                        let wtxt = wrap(txt);
                        if let Some(cur) = hyps.iter_mut().find(|h| h.text == wtxt) {
                            cur.score = logaddexp_f32(cur.score, cand_sc);
                        } else {
                            hyps.push(PureHyp {
                                text: wtxt,
                                score: cand_sc,
                                start_lang: Mode::Korean,
                                end_lang: Mode::Korean,
                                is_lit: false,
                                is_typo: true,
                                is_trans: true, // 비파손 OOV는 alpha_real(14.0)로 엄격 보호
                                lit_broken: false,
                            });
                        }
                    }
                }
            }

            // EN 독립 레인(Trans, Dup) — OOV 소문자 5글자 이상 영문에서만 지연 실행 (한국어 칠 때 0us!)
            if raw.len() >= 5 && raw.bytes().all(|b| b.is_ascii_lowercase()) && self.dec.en_known_logp(raw).is_none() {
                for &(kind, w) in &[(LaneKind::Trans, 4usize), (LaneKind::Dup, 3usize)] {
                    let mut elane = lane_init(self.en_ctx);
                    for (p, &ob) in raw.as_bytes().iter().enumerate() {
                        step_single_lane(&mut elane, kind, p, ob, &self.dec.en_lm, self.en_ch, lam, false, w);
                    }
                    for st in &elane {
                        if st.edits == 0 {
                            continue;
                        }
                        let mut fin = st.clone();
                        fin.finish_shift(self.en_ch);
                        let Ok(ks) = std::str::from_utf8(&fin.keys) else { continue };
                        if ks == raw || self.dec.en_known_logp(ks).is_none() {
                            continue;
                        }
                        let cand_sc = lam * score_en_seg(self.dec, ks, self.en_ctx, false, false) + fin.chan_lp;
                        let wtxt = wrap(ks.to_string());
                        if let Some(cur) = hyps.iter_mut().find(|h| h.text == wtxt) {
                            cur.score = logaddexp_f32(cur.score, cand_sc);
                        } else {
                            hyps.push(PureHyp {
                                text: wtxt,
                                score: cand_sc,
                                start_lang: Mode::English,
                                end_lang: Mode::English,
                                is_lit: false,
                                is_typo: true,
                                is_trans: false,
                                lit_broken: false,
                            });
                        }
                    }
                }
            }
        }

        // 다국어 팩 (ja.opack / zh.opack): 영문 모드 또는 사전에 없는 한글(OOV/깨진 자모)일 때만 활성화해 정상 한국어 지연 0us 유지
        if (self.cur_mode == Mode::English || lit_ko_broken > 0 || self.dec.ko_known_logp(&lit_ko_txt).is_none())
            && pure_alpha_word
            && raw.len() >= 3
            && raw.len() <= 32
            && self.dec.en_known_logp(&raw.to_ascii_lowercase()).is_none()
        {
            if let Some(ja) = self.dec.ja_pack() {
                if self.dec.ja_auto_convert {
                    if let Some((ja_text, is_exact, q)) = ja.suggest_romaji_scored(raw) {
                        let sc = -15.5 + (q - 5.0) * 1.35 - (n as f32) * 0.30 - if is_exact { 0.0 } else { 3.0 };
                        hyps.push(PureHyp {
                            text: wrap(ja_text),
                            score: sc,
                            start_lang: Mode::English,
                            end_lang: Mode::English,
                            is_lit: false,
                            is_typo: false,
                            is_trans: false,
                            lit_broken: false,
                        });
                    }
                }
                if self.dec.ja_en_particle {
                    if let Some(mixed) = ja.suggest_en_particle(raw, |w| self.dec.en_known_logp(&w.to_ascii_lowercase()).is_some()) {
                        let sc = -12.0 - (n as f32) * 0.35;
                        hyps.push(PureHyp {
                            text: wrap(mixed),
                            score: sc,
                            start_lang: Mode::English,
                            end_lang: Mode::English,
                            is_lit: false,
                            is_typo: false,
                            is_trans: false,
                            lit_broken: false,
                        });
                    }
                }
            }
            if let Some(zh) = self.dec.zh_pack() {
                if self.dec.zh_auto_convert {
                    let cand = zh
                        .suggest_pinyin_scored(raw)
                        .or_else(|| zh.suggest_pinyin_proximity(raw));
                    if let Some((zh_text, is_exact, zsc)) = cand {
                        let sc = -14.5 + (zsc - 4.5) * 1.80 - (n as f32) * 0.30 - if is_exact { 0.0 } else { 3.0 };
                        hyps.push(PureHyp {
                            text: wrap(zh_text),
                            score: sc,
                            start_lang: Mode::English,
                            end_lang: Mode::English,
                            is_lit: false,
                            is_typo: false,
                            is_trans: false,
                            lit_broken: false,
                        });
                    }
                }
            }
        }

        // 2) 직전 보류(Hold)된 어절이 있으면 현재 후보 `hyps`와의 공백 전이 + 바이그램 결합으로 먼저 확정!
        if let Some(pend) = self.pending.take() {
            self.commit_word(&pend.hyps, &pend.lit_cur, Some(&hyps), pend.trailing_space);
        }

        // 3) 현재 어절 결정 (무차별 경계 주변이면 다음 어절 BridgeGraph/Ctx4까지 1칸 보류!)
        //    반대 언어 사전에 등재된 순수 전환 후보(예: KO모드 did/do/them)는 공백 전환 비용(sw_space/T)만큼
        //    단독 마진이 눌려 있으므로, 다음 어절 전이로 뒤집힐 수 있는 폭만큼 보류 창을 연다.
        let (margin, best_idx, _, _, _) = self.eval_word_decision(&hyps, &lit_cur, None);
        let chosen = &hyps[best_idx];
        let is_dual_iv_switch = !chosen.is_typo
            && chosen.start_lang == chosen.end_lang
            && chosen.start_lang != self.cur_mode
            && {
                let (_, c_txt, _) = strip_edge_punct(&chosen.text);
                if chosen.start_lang == Mode::English {
                    self.dec.en_known_logp(&c_txt.to_ascii_lowercase()).is_some()
                } else {
                    self.dec.ko_known_logp(c_txt).is_some()
                }
            };
        let (sw_ko, sw_en) = space_transition_penalties();
        let sw_pen = if self.cur_mode == Mode::Korean { sw_ko } else { sw_en };
        let hold_lo = if is_dual_iv_switch {
            (-2.4 + (sw_pen / self.cfg.temp.max(0.1)).min(0.0)).max(-4.5)
        } else {
            -2.4
        };
        if trailing_space && margin > hold_lo && margin <= 0.7 {
            self.pending = Some(PendingWord { hyps, lit_cur, trailing_space });
            self.raw_buf.clear();
            for lane in &mut self.ko_lanes {
                *lane = lane_init(self.ko_ctx);
            }
            for lane in &mut self.en_lanes {
                *lane = lane_init(self.en_ctx);
            }
            return;
        }

        self.commit_word(&hyps, &lit_cur, None, trailing_space);
        self.raw_buf.clear();
        for lane in &mut self.ko_lanes {
            *lane = lane_init(self.ko_ctx);
        }
        for lane in &mut self.en_lanes {
            *lane = lane_init(self.en_ctx);
        }
    }

    fn eval_word_decision(
        &self,
        hyps: &[PureHyp],
        lit_cur: &str,
        next_hyps: Option<&[PureHyp]>,
    ) -> (f32, usize, f32, f32, f32) {
        let lam = 1.0f32;
        let inv_t = 1.0 / self.cfg.temp.max(0.1);
        let (sw_space_ko, sw_space_en) = space_transition_penalties();
        let mode_pen = |start_l: Mode, end_l: Mode, m: Mode| -> f32 {
            if start_l == m {
                0.0
            } else if m == Mode::Korean && start_l == Mode::English && end_l == Mode::Korean {
                // EN+KO 혼용 어절은 이미 내부 다리 비용(-3.5)을 지불했으므로 공백 이중 과금(-3.4) 방지
                -1.0
            } else if m == Mode::Korean {
                sw_space_ko
            } else {
                sw_space_en
            }
        };
        let prev_ref = self.prev_word.as_ref().map(|(t, m)| (t.as_str(), *m));
        let scores: Vec<f32> = if let Some(nh) = next_hyps {
            hyps.iter()
                .map(|h1| {
                    let (_, c1, _) = strip_edge_punct(&h1.text);
                    let bi1 = if h1.start_lang == h1.end_lang {
                        conditional_bigram_delta(self.dec, h1.start_lang, prev_ref, c1)
                    } else {
                        0.0
                    };
                    // 보류 해제 시: h1의 끝 3키 + ' '가 다음 어절 h2의 첫 3키를 예측하는 정방향 5-gram 연결!
                    let k1_keys = if h1.end_lang == Mode::Korean {
                        crate::hangul::text_to_keys(c1)
                    } else {
                        c1.to_ascii_lowercase()
                    };
                    let mut marg_next = f32::NEG_INFINITY;
                    for h2 in nh {
                        let tr = mode_pen(h2.start_lang, h2.end_lang, h1.end_lang);
                        let (_, c2, _) = strip_edge_punct(&h2.text);
                        let bi2 = if h2.start_lang == h2.end_lang {
                            conditional_bigram_delta(self.dec, h2.start_lang, Some((c1, h1.end_lang)), c2)
                        } else {
                            0.0
                        };
                        let mut cont_k5 = 0.0f32;
                        if h1.end_lang == h2.start_lang && !k1_keys.is_empty() && k1_keys.is_ascii() {
                            let (lm, k2_keys) = if h2.start_lang == Mode::Korean {
                                (&self.dec.ko_lm, crate::hangul::text_to_keys(c2))
                            } else {
                                (&self.dec.en_lm, c2.to_ascii_lowercase())
                            };
                            if !k2_keys.is_empty() && k2_keys.is_ascii() {
                                let mut c_cont = ctx_after_keys(k1_keys.as_bytes());
                                let mut c_bos = Ctx4::bos();
                                let mut d = 0.0f32;
                                for &b in k2_keys.as_bytes().iter().take(3) {
                                    d += lm.logp(b, c_cont) - lm.logp(b, c_bos);
                                    c_cont = c_cont.push(b);
                                    c_bos = c_bos.push(b);
                                }
                                let uw = ko_unitig_weight();
                                if uw > 0.0 {
                                    let ug_opt = if h2.start_lang == Mode::Korean { ko_unitig() } else { en_unitig() };
                                    if let Some(ug) = ug_opt {
                                        let ud = ug.cross_space_delta(k1_keys.as_bytes(), k2_keys.as_bytes());
                                        d = (1.0 - uw) * d + uw * ud;
                                    }
                                }
                                cont_k5 = lam * d.clamp(-4.0, 4.0);
                            }
                        }
                        let sc = (h1.score + bi1 + mode_pen(h1.start_lang, h1.end_lang, self.cur_mode) + tr + h2.score + bi2 + cont_k5) * inv_t;
                        marg_next = logaddexp_f32(marg_next, sc);
                    }
                    marg_next
                })
                .collect()
        } else {
            hyps.iter()
                .map(|h| {
                    let (_, c_txt, _) = strip_edge_punct(&h.text);
                    let bi = if h.start_lang == h.end_lang {
                        conditional_bigram_delta(self.dec, h.start_lang, prev_ref, c_txt)
                    } else {
                        0.0
                    };
                    (h.score + bi + mode_pen(h.start_lang, h.end_lang, self.cur_mode)) * inv_t
                })
                .collect()
        };

        let max_s = scores.iter().copied().fold(f32::NEG_INFINITY, f32::max);
        let z: f32 = scores.iter().map(|&s| (s - max_s).exp()).sum();
        let mut p_lit = 0.0f32;
        let mut best_idx = 0usize;
        let mut best_p = -1.0f32;
        for (idx, (&s, h)) in scores.iter().zip(hyps).enumerate() {
            let p = (s - max_s).exp() / z.max(1e-12);
            let is_l = h.start_lang == self.cur_mode && h.end_lang == self.cur_mode && !h.is_typo && h.text == lit_cur;
            if is_l {
                p_lit += p;
            } else if p > best_p {
                best_p = p;
                best_idx = idx;
            }
        }
        let best_p = best_p.max(0.0);
        let p_other = (1.0 - p_lit - best_p).max(0.0);
        let chosen = &hyps[best_idx];
        let lit_clean = !chosen.lit_broken
            && if self.cur_mode == Mode::Korean {
                self.dec.ko_known_logp(strip_edge_punct(lit_cur).1).is_some()
            } else {
                self.dec.en_known_logp(&strip_edge_punct(lit_cur).1.to_ascii_lowercase()).is_some()
            };
        let (alpha, b_err) = if !chosen.is_typo {
            (self.cfg.alpha_sw, 0.5f32)
        } else if !lit_clean && (chosen.lit_broken || !chosen.is_trans) {
            (self.cfg.alpha_ty, 1.2f32)
        } else {
            (self.cfg.alpha_real, 1.2f32)
        };
        let denom = (alpha * p_lit + b_err * p_other).max(1e-12);
        let margin = (best_p.max(1e-12) / denom).ln();
        (margin, best_idx, best_p, p_lit, p_other)
    }

    fn commit_word(&mut self, hyps: &[PureHyp], lit_cur: &str, next_hyps: Option<&[PureHyp]>, trailing_space: bool) {
        let (_, best_idx, best_p, p_lit, p_other) = self.eval_word_decision(hyps, lit_cur, next_hyps);
        let chosen = &hyps[best_idx];
        let lit_clean = !chosen.lit_broken
            && if self.cur_mode == Mode::Korean {
                self.dec.ko_known_logp(strip_edge_punct(lit_cur).1).is_some()
            } else {
                self.dec.en_known_logp(&strip_edge_punct(lit_cur).1.to_ascii_lowercase()).is_some()
            };
        let (alpha, b_err, act) = if !chosen.is_typo {
            (self.cfg.alpha_sw, 0.5f32, PureAction::Switch)
        } else if !lit_clean && (chosen.lit_broken || !chosen.is_trans) {
            (self.cfg.alpha_ty, 1.2f32, PureAction::TypoBroken)
        } else {
            (self.cfg.alpha_real, 1.2f32, PureAction::TypoReal)
        };

        let (final_txt, end_lang, word_act) = if best_p > alpha * p_lit + b_err * p_other {
            self.last_act = act;
            (chosen.text.clone(), chosen.end_lang, act)
        } else {
            (lit_cur.to_string(), self.cur_mode, PureAction::Keep)
        };
        self.word_acts.push(word_act);

        // 출력 확정 + 공백 연속 문맥(Ctx4) 동기화 (리셋 없음!)
        self.committed.push_str(&final_txt);
        if trailing_space {
            self.committed.push(' ');
        }
        self.cur_mode = end_lang;
        let (_, c_txt, post_c) = strip_edge_punct(&final_txt);
        self.prev_word = Some((c_txt.to_string(), end_lang));

        if post_c.bytes().any(|b| matches!(b, b'.' | b'!' | b'?')) || c_txt.is_empty() {
            self.ko_ctx = Ctx4::bos();
            self.en_ctx = Ctx4::bos();
        } else {
            let f_ctx = Ctx4::bos().push(b'#').push(b' ');
            if end_lang == Mode::Korean {
                let k = crate::hangul::text_to_keys(c_txt);
                self.ko_ctx = if k.is_empty() || !k.is_ascii() { Ctx4::bos() } else { ctx_after_keys(k.as_bytes()) };
                self.en_ctx = f_ctx;
            } else {
                self.ko_ctx = f_ctx;
                self.en_ctx = ctx_after_keys(c_txt.to_ascii_lowercase().as_bytes());
            }
        }
    }

    pub fn finish_with_acts(mut self) -> (String, PureAction, Vec<PureAction>) {
        if !self.raw_buf.is_empty() {
            self.settle_boundary(false);
        }
        if let Some(pend) = self.pending.take() {
            self.commit_word(&pend.hyps, &pend.lit_cur, None, pend.trailing_space);
        }
        (self.committed, self.last_act, self.word_acts)
    }

    pub fn finish(self) -> (String, PureAction) {
        let (s, a, _) = self.finish_with_acts();
        (s, a)
    }
}

/// 키 시퀀스 문자열을 어절 분할 없이 `push_key`로 1바이트씩 흘려보내는 엔트리포인트.
pub fn pure_decode_key_stream(
    dec: &V6Decoder,
    ko_ch: &PureChannel,
    en_ch: &PureChannel,
    sw_alpha: &FastMap<String, f32>,
    raw_keys: &str,
    init_mode: Mode,
    cfg: KeyStreamConfig,
) -> (String, PureAction) {
    let mut eng = KeyStreamDecoder::new(dec, ko_ch, en_ch, sw_alpha, init_mode, cfg);
    for &b in raw_keys.as_bytes() {
        eng.push_key(b);
    }
    eng.finish()
}

impl V6Decoder {
    fn sync_prev_context(&self, eng: &mut KeyStreamDecoder<'_>, ctx: &crate::AdvisorContext) {
        if let Some(pw) = ctx.prev_words.last() {
            let (_, c_txt, post_c) = strip_edge_punct(&pw.text);
            eng.prev_word = Some((c_txt.to_string(), pw.mode));
            if !post_c.bytes().any(|b| matches!(b, b'.' | b'!' | b'?')) && !c_txt.is_empty() {
                if pw.mode == Mode::Korean {
                    let k = crate::hangul::text_to_keys(c_txt);
                    if !k.is_empty() && k.is_ascii() {
                        eng.ko_ctx = ctx_after_keys(k.as_bytes());
                    }
                    eng.en_ctx = Ctx4::bos().push(b'#').push(b' ');
                } else {
                    eng.ko_ctx = Ctx4::bos().push(b'#').push(b' ');
                    eng.en_ctx = ctx_after_keys(c_txt.to_ascii_lowercase().as_bytes());
                }
            }
        }
    }

    /// 랭팩에 내장된 `ko_pure_ch` / `en_pure_ch` / `ko_sw_alpha`를 사용해 `DecodeMode::PureGraph`로
    /// `OrotEngine`의 `decide` 인터페이스를 직접 처리한다 (`BayesMbr`와 1:1 스왑 가능!).
    pub fn pure_graph_decide(&self, words: &[&str], ctx: &crate::AdvisorContext) -> Vec<Option<crate::Suggestion>> {
        use crate::{ScoreBreakdown, Suggestion, SuggestionReason};
        if words.is_empty() {
            return Vec::new();
        }
        // 한 글자 단독 어절 보호 (현행 BayesMbr과 동일: 두벌식에 없는 대문자 'I'만 예외)
        if words.len() == 1 && words[0].len() == 1 && (words[0] != "I" || self.reader.is_some()) {
            return vec![None];
        }
        let default_ko_ch;
        let ko_ch = match self.ko_pure_ch.as_deref() {
            Some(c) => c,
            None => {
                default_ko_ch = PureChannel::korean_prior();
                &default_ko_ch
            }
        };
        let default_en_ch;
        let en_ch = match self.en_pure_ch.as_deref() {
            Some(c) => c,
            None => {
                default_en_ch = PureChannel::english_prior();
                &default_en_ch
            }
        };
        let empty_sw = FastMap::default();
        let sw_alpha = self.ko_sw_alpha.as_deref().unwrap_or(&empty_sw);
        let cfg = KeyStreamConfig::default();

        let mut eng = KeyStreamDecoder::new(self, ko_ch, en_ch, sw_alpha, ctx.mode, cfg);
        self.sync_prev_context(&mut eng, ctx);

        let joined = words.join(" ");
        for &b in joined.as_bytes() {
            eng.push_key(b);
        }
        let (decoded, _, word_acts) = eng.finish_with_acts();
        let out_ws: Vec<&str> = decoded.split(' ').collect();
        if out_ws.len() != words.len() {
            return vec![None; words.len()];
        }

        words
            .iter()
            .zip(out_ws.iter())
            .enumerate()
            .map(|(i, (&raw, &pred))| {
                let lit = if ctx.mode == Mode::Korean {
                    self.reader.map_or_else(|| keys_to_hangul(raw).0, |r| r(raw))
                } else {
                    raw.to_string()
                };
                if pred == lit || self.is_bare_symbols(raw) || self.is_guarded(raw, ctx.mode) {
                    return None;
                }
                let has_ko = pred.chars().any(|c| ('가'..='힣').contains(&c));
                let has_en = pred.chars().any(|c| c.is_ascii_alphabetic());
                let has_cjk_non_ko = pred.chars().any(|c| {
                    ('\u{3040}'..='\u{30FF}').contains(&c) || ('\u{4E00}'..='\u{9FFF}').contains(&c)
                });
                let end_mode = if has_cjk_non_ko && !has_ko {
                    Mode::English
                } else if has_ko && !has_en {
                    Mode::Korean
                } else if !has_ko && has_en {
                    Mode::English
                } else {
                    pred.chars()
                        .rev()
                        .find(|c| ('가'..='힣').contains(c) || c.is_ascii_alphabetic())
                        .map_or(ctx.mode, |c| if ('가'..='힣').contains(&c) { Mode::Korean } else { Mode::English })
                };
                if ctx.manual_switch && i == 0 && !(has_ko && has_en) && end_mode != ctx.mode {
                    return None;
                }
                let wact = word_acts.get(i).copied().unwrap_or(PureAction::Keep);
                let reason = if has_ko && has_en {
                    SuggestionReason::MixedLang
                } else if matches!(wact, PureAction::TypoBroken | PureAction::TypoReal) && end_mode == ctx.mode {
                    SuggestionReason::TypoCorrection
                } else {
                    SuggestionReason::AutoLangSwitch
                };
                Some(Suggestion {
                    text: pred.to_string(),
                    mode: end_mode,
                    reason,
                    score: 1.0,
                    breakdown: ScoreBreakdown { detail: "OrotPureGraph(3-layer)".to_string(), ..Default::default() },
                })
            })
            .collect()
    }

    pub fn pure_graph_is_ambiguous(&self, words: &[&str], ctx: &crate::AdvisorContext) -> bool {
        let Some(&last) = words.last() else { return false };
        if self.is_guarded(last, ctx.mode) || self.is_bare_symbols(last) || last.len() > 48 {
            return false;
        }
        // 1글자 영문 알파벳(예: "a", "A")은 단독으로 언어 판정이 불가하므로 다음 어절을 보고 결정하도록 보류
        if last.len() == 1 && last.as_bytes()[0].is_ascii_alphabetic() {
            return true;
        }
        // 빠른 조기 탈출: 4키 이상이고 현재 모드 사전에만 등재된 명확한 정상 어절은 보류 불필요
        // (반대 언어 사전에도 등재된 중의어 예: them/소드 는 보류 판정으로 넘김)
        if last.len() >= 4 && last.bytes().all(|b| b.is_ascii_alphabetic()) {
            let en_iv = self.en_known_logp(&last.to_ascii_lowercase()).is_some();
            let ko_iv = {
                let (ko, ok) = if let Some(read) = self.reader {
                    let t = read(last);
                    let broken = t.chars().any(|c| ('ㄱ'..='ㅣ').contains(&c));
                    (t, !broken)
                } else {
                    let (t, viols) = keys_to_hangul(last);
                    (t, viols.is_empty())
                };
                ok && self.ko_known_logp(&ko).is_some()
            };
            if ctx.mode == Mode::Korean {
                if ko_iv && !en_iv {
                    return false;
                }
            } else if en_iv && !ko_iv {
                return false;
            }
        }
        let default_ko_ch;
        let ko_ch = match self.ko_pure_ch.as_deref() {
            Some(c) => c,
            None => {
                default_ko_ch = PureChannel::korean_prior();
                &default_ko_ch
            }
        };
        let default_en_ch;
        let en_ch = match self.en_pure_ch.as_deref() {
            Some(c) => c,
            None => {
                default_en_ch = PureChannel::english_prior();
                &default_en_ch
            }
        };
        let empty_sw = FastMap::default();
        let sw_alpha = self.ko_sw_alpha.as_deref().unwrap_or(&empty_sw);
        let mut eng = KeyStreamDecoder::new(self, ko_ch, en_ch, sw_alpha, ctx.mode, KeyStreamConfig::default());
        self.sync_prev_context(&mut eng, ctx);
        for &b in last.as_bytes() {
            eng.push_key(b);
        }
        eng.push_key(b' ');
        eng.pending.is_some()
    }

    /// 타건 중(EOS 없음, 끝자리 미완성 자모 1개 허용) 순수 누적 키 로그우도로
    /// 현재 모드 반대 언어일 사후확률 `P(opp | x_1..t)`를 계산한다 (O(t), 힙 할당 0).
    pub fn stream_prefix_opp_prob(&self, prefix: &str, cur_mode: Mode) -> f32 {
        let b = prefix.as_bytes();
        if b.is_empty() {
            return 0.0;
        }
        let mut ko_ctx = Ctx4::bos();
        let mut ko_lp = 0.0f32;
        let mut non_canon_caps = 0usize;
        for &c in b {
            let low = if c.is_ascii_uppercase() && !b"QWERTOP".contains(&c) {
                non_canon_caps += 1;
                c.to_ascii_lowercase()
            } else {
                c
            };
            ko_lp += self.ko_lm.logp(low, ko_ctx);
            ko_ctx = ko_ctx.push(low);
        }
        // 마지막 1키는 아직 조합 중인 초성/받침일 수 있으므로, 그 이전의 내부 깨진 자모만 페널티
        let (_, viols) = keys_to_hangul(prefix);
        let inner_broken = viols.iter().filter(|&&pos| pos + 1 < b.len()).count();
        ko_lp -= 10.0 * inner_broken as f32 + 12.0 * non_canon_caps as f32;

        let mut en_ctx = Ctx4::bos();
        let mut en_lp = 0.0f32;
        for &c in b {
            let low = c.to_ascii_lowercase();
            en_lp += self.en_lm.logp(low, en_ctx);
            en_ctx = en_ctx.push(low);
        }

        let (stay_lp, opp_lp) = if cur_mode == Mode::Korean {
            (ko_lp, en_lp - 3.4)
        } else {
            (en_lp, ko_lp - 3.4)
        };
        let diff = (opp_lp - stay_lp) / 1.5;
        1.0 / (1.0 + (-diff).exp())
    }

    /// 두 한글 어절 사이 잘못 들어간 스페이스(`감 사합니다` → `감사합니다`)를
    /// 3-계층 사전 확률 비교로 안전하게 병합 판정한다 (둘 중 하나가 OOV/깨진 자모이고 합본이 압도적 IV일 때만).
    pub fn pure_graph_merge_stray_space(&self, w0: &str, w1: &str) -> Option<String> {
        if self.decode_mode != super::DecodeMode::PureGraph || self.reader.is_some() {
            return None;
        }
        if w0.is_empty() || w1.is_empty() || w0.len() + w1.len() > 32 {
            return None;
        }
        if !w0.bytes().all(|b| b.is_ascii_alphabetic()) || !w1.bytes().all(|b| b.is_ascii_alphabetic()) {
            return None;
        }
        let (t0, v0) = keys_to_hangul(w0);
        let (t1, v1) = keys_to_hangul(w1);
        let merged_keys = format!("{w0}{w1}");
        let (tm, vm) = keys_to_hangul(&merged_keys);
        if !vm.is_empty() {
            return None;
        }
        let m_lp = self.ko_known_logp(&tm)?;
        let lp0 = if v0.is_empty() { self.ko_known_logp(&t0) } else { None };
        let lp1 = if v1.is_empty() { self.ko_known_logp(&t1) } else { None };
        if lp0.is_none() || lp1.is_none() {
            let sep_sc = lp0.unwrap_or(-16.0) + lp1.unwrap_or(-16.0);
            if m_lp > sep_sc + 8.0 {
                return Some(tm);
            }
        }
        None
    }
}

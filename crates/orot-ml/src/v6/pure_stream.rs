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

/// 엄격 정규화(Σ=1) 물리 키 채널 + 32칸(128B) Shift 상태 전이 HMM.
#[derive(Clone, Debug)]
pub struct PureChannel {
    pub stay_lp: [f32; NUM_KEYS],
    pub sub_lp: Vec<f32>,
    pub trans_lp: Vec<f32>,
    /// 2단 분기 여확률 log(1 - P_trans(a, b))
    pub no_trans_lp: Vec<f32>,
    pub dup_lp: [f32; NUM_KEYS],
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
        let target_sub_rate = 0.0015f64;
        let target_dup_rate = 0.0018f64;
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
            let p_stay = (1.0 - sub_mass - p_dup).clamp(0.7, 0.99999);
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
        let target_cross_rate = 0.0020f64;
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

        // 32칸 Shift HMM — 가시 키 상대 분포 유지 + Shift drop 기저율을 실사용 기준(0.0012, ln≈-6.7)으로 정규화
        let drop_scale = err_scale * 0.15; // 코퍼스 15.4% -> 실사용 ~0.12% (Shift vs Trans 4.8 nat 왜곡 해소!)
        let mut shift_lp = [0.0f32; 32];
        let kappa_sh = 50.0f64;
        for po in [false, true] {
            for pt in [false, true] {
                for ct in [false, true] {
                    for nt in [false, true] {
                        let i0 = Self::shift_idx(po, pt, ct, nt, false);
                        let i1 = Self::shift_idx(po, pt, ct, nt, true);
                        let p0_one = match (po, pt, ct, nt) {
                            (_, _, true, _) => 0.9988,       // 정상 Shift 유지 (누락 0.12%)
                            (true, true, false, _) => 0.003, // 늦은 뗌 Release Lag (0.3%)
                            (_, _, false, true) => 0.002,    // 조기 눌림 Early Press (0.2%)
                            _ => 0.0002,                     // 우발 눌림 Stray (0.02%)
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

        Self { stay_lp, sub_lp, trans_lp, no_trans_lp, dup_lp, shift_lp, top_sub }
    }

    pub fn english_prior() -> Self {
        let z = [0.0f64; NUM_KEYS];
        let zm = vec![0.0f64; NUM_KEYS * NUM_KEYS];
        let zs = [0.0f64; 32];
        Self::from_counts(&z, &zm, &zm, &zm, &z, &zs, Hand::Left, 0.05)
    }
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

#[inline]
fn mix_lp(known: f32, key_lp: f32, oov: f32) -> f32 {
    // 분할 정규화: Z_OOV 실측 균형점 (ln(λ/Z) ≈ -1.5 for KO, -0.7 for EN)
    if known == f32::NEG_INFINITY {
        (oov * 5.0).min(0.6).ln() + key_lp
    } else {
        (1.0 - oov).ln() + known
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
    let non_canon_caps = slice.bytes().filter(|b| b.is_ascii_uppercase() && !b"QWERTOP".contains(b)).count();
    let has_digit = slice.bytes().any(|b| b.is_ascii_digit());
    let low_for_key: String = slice
        .chars()
        .map(|c| if c.is_ascii_uppercase() && !"QWERTOP".contains(c) { c.to_ascii_lowercase() } else { c })
        .collect();
    let (text, viols) = keys_to_hangul(&low_for_key);
    let broken = viols.len();
    let key_lp = key5_seg_lp(&dec.ko_lm, low_for_key.as_bytes(), init_ctx, foreign_left, foreign_right);
    if non_canon_caps > 0 || has_digit {
        return (
            text,
            key_lp - 11.0 * broken as f32 - 12.0 * non_canon_caps as f32 - if has_digit { 15.0 } else { 0.0 },
            broken.max(1),
        );
    }
    let known = dec.ko_known_logp(&text).unwrap_or(f32::NEG_INFINITY);
    // 공백 연속 시퀀스 우도비: init_ctx != BOS 일 때 앞 어절 꼬리 3키 + 공백이 다음 어절 시작 3키에 주는 연속 신호
    let seq_ctx_delta = if !foreign_left && init_ctx != Ctx4::bos() {
        let bos_lp = key5_seg_lp(&dec.ko_lm, low_for_key.as_bytes(), Ctx4::bos(), false, foreign_right);
        (key_lp - bos_lp).clamp(-4.0, 4.0)
    } else {
        0.0
    };
    let mut lm_lp = mix_lp(known + seq_ctx_delta, key_lp, 0.04);
    // 재정규화 P(w | #_alpha) = (1 - η) P_sw_alpha(w) + η P_known(w) (Σ = 1 엄격 보존, 조사 목록 0줄!)
    // sw_alpha 외의 사전에 있는 정상 복합명사(소화가스, 번째인지에)는 η=0.25로 살리고, OOV 조각은 η=0.04로 차단
    if foreign_left && broken == 0 {
        let eta = if known > f32::NEG_INFINITY { 0.25f32 } else { 0.04f32 };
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
    let low = slice.to_ascii_lowercase();
    let key_lp = key5_seg_lp(&dec.en_lm, low.as_bytes(), init_ctx, false, false);
    let known = dec.en_known_logp(&low).unwrap_or(f32::NEG_INFINITY);
    let seq_ctx_delta = if init_ctx != Ctx4::bos() {
        let bos_lp = key5_seg_lp(&dec.en_lm, low.as_bytes(), Ctx4::bos(), false, false);
        (key_lp - bos_lp).clamp(-4.0, 4.0)
    } else {
        0.0
    };
    let mut whole_lp = mix_lp(known + seq_ctx_delta, key_lp, 0.50);
    let is_acro = b.len() >= 2 && b.len() <= 8 && b.iter().all(|c| c.is_ascii_uppercase());
    if is_acro {
        whole_lp += 4.5;
    }
    // 영문 생성 모델 내부 카멜케이스 경계 분할 (doPost, compileSdkVersion, NSFetchedResultsController)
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
                let mut ps = mix_lp(pv, pk, 0.50);
                if p.len() >= 2 && p.bytes().all(|c| c.is_ascii_uppercase()) {
                    ps += 2.5;
                }
                sum += ps;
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
        let pmi = dec.en_vocab.pair(&format!("{l} {r}"));
        let counted = pmi.is_some() || dec.en_vocab.contains_key(&format!("{l} "));
        if !counted {
            return 0.0;
        }
        let ratio = pmi.map_or(0.0, |v| v.clamp(-12.0, 12.0).exp());
        (mu + (1.0 - mu) * ratio).max(1e-5).ln()
    } else {
        let keys = dec.ko_pair_keys(pt, cur);
        let counted = dec.ko_vocab.contains_key(&format!("{} ", keys[0].1));
        if !counted {
            return 0.0;
        }
        let mut bi_ratio = 0.0f32;
        for ((l, stem), wt) in keys.iter().zip([0.35f32, 0.65f32]) {
            let pmi = dec.ko_vocab.pair(&format!("{l} {stem}"));
            bi_ratio += wt * pmi.map_or(0.0, |v| v.clamp(-12.0, 12.0).exp());
        }
        (mu + (1.0 - mu) * bi_ratio).max(1e-5).ln()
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
            lit_broken: false,
        }];
    }

    // 내부 커넥터 기호 포함 어절: 코드/경로/식별자 구조 보호 (예: std::vec, foo.bar, a/b, k_v, --flag)
    if raw.bytes().any(is_connector) {
        let mut out = vec![PureHyp {
            text: wrap(raw.to_string()),
            score: lam_lm * score_en_seg(dec, raw, en_ctx, false, false) + 4.0,
            start_lang: Mode::English,
            end_lang: Mode::English,
            is_lit: mode == Mode::English,
            is_typo: false,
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
                lit_broken: kb > 0,
            },
            PureHyp {
                text: wrap(raw.to_string()),
                score: lam_lm * es,
                start_lang: Mode::English,
                end_lang: Mode::English,
                is_lit: mode == Mode::English,
                is_typo: false,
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
        lit_broken: lit_ko_broken > 0,
    });
    add(PureHyp {
        text: raw.to_string(),
        score: lam_lm * lit_en_sc,
        start_lang: Mode::English,
        end_lang: Mode::English,
        is_lit: mode == Mode::English,
        is_typo: false,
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
    let sw_space_ko = -4.2f32; // 공백 경계 KO -> EN 전이 비용
    let sw_space_en = -3.2f32; // 공백 경계 EN -> KO 전이 비용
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
        let mode_pen = |start_l: Mode, m: Mode| -> f32 {
            if start_l == m {
                0.0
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
                (h.score + bi + mode_pen(h.start_lang, cur_mode)) * inv_t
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
                    let tr = mode_pen(h2.start_lang, h1.end_lang);
                    let (_, c2, _) = strip_edge_punct(&h2.text);
                    let bi2 = if h2.start_lang == h2.end_lang {
                        lam_lm * conditional_bigram_delta(dec, h2.start_lang, Some((c1, h1.end_lang)), c2)
                    } else {
                        0.0
                    };
                    let sc = (h1.score + bi1 + mode_pen(h1.start_lang, cur_mode) + tr + h2.score + bi2) * inv_t;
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

        match lane {
            LaneKind::Stay => {}
            LaneKind::Shift => {
                if is_ko {
                    if let Some(flipped) = crate::hangul::shift_pair(obs) {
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
            LaneKind::Trans => {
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
            LaneKind::Dup => {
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
            LaneKind::Sub => {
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

/// 키 입력 단위 4-레인 독립 스트리밍 디코더.
pub struct KeyStreamConfig {
    pub temp: f32,
    pub lam_lm: f32,
    pub alpha_sw: f32,
    pub alpha_ty: f32,
    pub alpha_real: f32,
    /// 4개 채널 독립 기저 로그보정: [Stay=0, Shift, Trans, Dup, Sub]
    pub lane_bias: [f32; 5],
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
        if pos >= 48 || !obs.is_ascii_alphabetic() {
            return;
        }
        let lam = self.cfg.lam_lm;
        step_single_lane(&mut self.ko_lanes[1], LaneKind::Shift, pos, obs, &self.dec.ko_lm, self.ko_ch, lam, true, 5);
        step_single_lane(&mut self.ko_lanes[2], LaneKind::Trans, pos, obs, &self.dec.ko_lm, self.ko_ch, lam, true, 5);
        step_single_lane(&mut self.ko_lanes[3], LaneKind::Dup, pos, obs, &self.dec.ko_lm, self.ko_ch, lam, true, 3);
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
        let lam = self.cfg.lam_lm;
        let lit_cur = if self.cur_mode == Mode::Korean {
            wrap(keys_to_hangul(raw).0)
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

        if n == 0 || n > 64 || !raw.bytes().all(|b| b.is_ascii_graphic()) {
            hyps.push(PureHyp {
                text: lit_cur.clone(),
                score: 0.0,
                start_lang: self.cur_mode,
                end_lang: self.cur_mode,
                is_lit: true,
                is_typo: false,
                lit_broken: false,
            });
        } else if raw.bytes().any(is_connector) {
            let en_sc = score_en_seg(self.dec, raw, self.en_ctx, false, false);
            hyps.push(PureHyp {
                text: wrap(raw.to_string()),
                score: lam * en_sc + 4.0,
                start_lang: Mode::English,
                end_lang: Mode::English,
                is_lit: self.cur_mode == Mode::English,
                is_typo: false,
                lit_broken: false,
            });
            hyps.push(PureHyp {
                text: wrap(lit_ko_txt.clone()),
                score: lam * lit_ko_sc,
                start_lang: Mode::Korean,
                end_lang: Mode::Korean,
                is_lit: self.cur_mode == Mode::Korean,
                is_typo: false,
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
                        if rb == 0 && self.dec.ko_known_logp(&rt).is_some() {
                            let left = &raw[..cut];
                            let ls = score_en_seg(self.dec, left, self.en_ctx, false, true);
                            let pen = if left.bytes().last().is_some_and(|b| b.is_ascii_digit()) { -1.0 } else { -3.5 };
                            hyps.push(PureHyp {
                                text: wrap(format!("{left}{rt}")),
                                score: lam * (ls + rs) + pen,
                                start_lang: Mode::English,
                                end_lang: Mode::Korean,
                                is_lit: false,
                                is_typo: false,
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
                lit_broken: lit_ko_broken > 0,
            });
            hyps.push(PureHyp {
                text: wrap(raw.to_string()),
                score: lam * lit_en_sc,
                start_lang: Mode::English,
                end_lang: Mode::English,
                is_lit: self.cur_mode == Mode::English,
                is_typo: false,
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
                        if kb == 0 && ks >= es {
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
                    // 1) EN -> KO
                    if right.len() >= 2 && !right.bytes().any(|b| b.is_ascii_digit()) {
                        let (rt, rs, rb) = score_ko_seg(self.dec, self.sw_alpha, right, Ctx4::bos(), true, false);
                        if rb == 0 {
                            let prev_all_digits = left.bytes().all(|b| b.is_ascii_digit());
                            if prev_all_digits || self.sw_alpha.contains_key(&rt) || self.dec.ko_known_logp(&rt).is_some() {
                                let ls = score_en_seg(self.dec, left, self.en_ctx, false, true);
                                let pen = if prev_all_digits { -1.0 } else { -3.5 };
                                let sc = lam * (ls + rs) + pen;
                                if best_en_ko.as_ref().map_or(true, |b| sc > b.1) {
                                    best_en_ko = Some((format!("{left}{rt}"), sc));
                                }
                            }
                        }
                    }
                    // 2) KO -> EN (뒤 조각이 3글자+ 대문자 약어 또는 영어 사전 단어)
                    if left.len() >= 2 && right.len() >= 3 && !left.bytes().any(|b| b.is_ascii_digit()) {
                        let rb_en = right.as_bytes();
                        let en_ok = rb_en.iter().all(|b| b.is_ascii_uppercase())
                            || self.dec.en_known_logp(&right.to_ascii_lowercase()).is_some();
                        if en_ok {
                            let (lt, ls, lb) = score_ko_seg(self.dec, self.sw_alpha, left, self.ko_ctx, false, true);
                            if lb == 0 && self.dec.ko_known_logp(&lt).is_some() {
                                let rs = score_en_seg(self.dec, right, Ctx4::bos(), true, false);
                                let sc = lam * (ls + rs) - 6.5;
                                if best_ko_en.as_ref().map_or(true, |b| sc > b.1) {
                                    best_ko_en = Some((format!("{lt}{right}"), sc));
                                }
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
                            lit_broken: lit_ko_broken > 0,
                        });
                    }
                }

                // 3) EN -> KO(2~8키 조사/어미: 에서, 에서는, 합니다, 이라고 등) -> EN: O(n) 선형 스캔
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
                            let rb_en = right.as_bytes();
                            let en_ok = rb_en.iter().all(|b| b.is_ascii_uppercase())
                                || self.dec.en_known_logp(&right.to_ascii_lowercase()).is_some();
                            if !en_ok || mid.bytes().any(|b| b.is_ascii_digit()) {
                                continue;
                            }
                            let (mt, ms, mb) = score_ko_seg(self.dec, self.sw_alpha, mid, Ctx4::bos(), true, true);
                            if mb > 0 || (!self.sw_alpha.contains_key(&mt) && self.dec.ko_known_logp(&mt).is_none()) {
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
                                lit_broken: lit_ko_broken > 0,
                            });
                        }
                    }
                }
            }
        }

        let pure_alpha_word = pre_p.is_empty()
            && post_p.is_empty()
            && !raw.is_empty()
            && raw.bytes().all(|b| b.is_ascii_alphabetic());

        if pure_alpha_word {
            // 3개 상시 KO 독립 레인(Shift, Trans, Dup) 합류
            for &(li, bias) in &[
                (1usize, self.cfg.lane_bias[1]),
                (2usize, self.cfg.lane_bias[2]),
                (3usize, self.cfg.lane_bias[3]),
            ] {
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
                    let cand_sc = lam * sc + fin.chan_lp + (fin.edits as f32) * bias;
                    let wtxt = wrap(txt);
                    if let Some(cur) = hyps.iter_mut().find(|h| h.text == wtxt) {
                        if cand_sc > cur.score {
                            cur.score = cand_sc;
                        }
                    } else {
                        hyps.push(PureHyp {
                            text: wtxt,
                            score: cand_sc,
                            start_lang: Mode::Korean,
                            end_lang: Mode::Korean,
                            is_lit: false,
                            is_typo: true,
                            lit_broken: lit_ko_broken > 0,
                        });
                    }
                }
            }

            // 이종 2-edit (Dup + Shift / Dup + Trans): 중복 키가 실제로 있었던 경우(<3%)에만 1단 연쇄!
            if let Some(dup_best) = self.ko_lanes[3].iter().find(|s| s.edits == 1) {
                let d_chan = dup_best.chan_lp + self.cfg.lane_bias[3];
                let d_keys = dup_best.keys.clone();
                for &(kind, bias) in &[
                    (LaneKind::Shift, self.cfg.lane_bias[1]),
                    (LaneKind::Trans, self.cfg.lane_bias[2]),
                ] {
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
                        let cand_sc = lam * sc + d_chan + fin.chan_lp + bias;
                        let wtxt = wrap(txt);
                        if let Some(cur) = hyps.iter_mut().find(|h| h.text == wtxt) {
                            if cand_sc > cur.score {
                                cur.score = cand_sc;
                            }
                        } else {
                            hyps.push(PureHyp {
                                text: wtxt,
                                score: cand_sc,
                                start_lang: Mode::Korean,
                                end_lang: Mode::Korean,
                                is_lit: false,
                                is_typo: true,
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
                    let cand_sc = lam * sc + fin.chan_lp + self.cfg.lane_bias[4];
                    let wtxt = wrap(txt);
                    if let Some(cur) = hyps.iter_mut().find(|h| h.text == wtxt) {
                        if cand_sc > cur.score {
                            cur.score = cand_sc;
                        }
                    } else {
                        hyps.push(PureHyp {
                            text: wtxt,
                            score: cand_sc,
                            start_lang: Mode::Korean,
                            end_lang: Mode::Korean,
                            is_lit: false,
                            is_typo: true,
                            lit_broken: true,
                        });
                    }
                }

                // 깨진 자모 자리의 국소 ε-치환 (47×48 치환 행렬의 48번째 열: 1키 누락 복원)
                let (_, viols) = keys_to_hangul(raw);
                if let Some(&vpos) = viols.first() {
                    const KO_KEYS: &[u8] = b"abcdefghijklmnopqrstuvwxyzQWERTOP";
                    let lo = vpos.saturating_sub(1);
                    let hi = (vpos + 1).min(raw.len());
                    let rb = raw.as_bytes();
                    let mut buf = Vec::with_capacity(rb.len() + 1);
                    let eps_lp = -7.2f32 + self.cfg.lane_bias[4];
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
                            let cand_sc = lam * sc + eps_lp;
                            let wtxt = wrap(txt);
                            if let Some(cur) = hyps.iter_mut().find(|h| h.text == wtxt) {
                                if cand_sc > cur.score {
                                    cur.score = cand_sc;
                                }
                            } else {
                                hyps.push(PureHyp {
                                    text: wtxt,
                                    score: cand_sc,
                                    start_lang: Mode::Korean,
                                    end_lang: Mode::Korean,
                                    is_lit: false,
                                    is_typo: true,
                                    lit_broken: true,
                                });
                            }
                        }
                    }
                }
            }

            // EN 독립 레인(Trans, Dup) — OOV 소문자 5글자 이상 영문에서만 지연 실행 (한국어 칠 때 0us!)
            if raw.len() >= 5 && raw.bytes().all(|b| b.is_ascii_lowercase()) && self.dec.en_known_logp(raw).is_none() {
                for &(kind, bias, w) in &[
                    (LaneKind::Trans, self.cfg.lane_bias[2], 4usize),
                    (LaneKind::Dup, self.cfg.lane_bias[3], 3usize),
                ] {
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
                        let cand_sc = lam * score_en_seg(self.dec, ks, self.en_ctx, false, false) + fin.chan_lp + bias;
                        let wtxt = wrap(ks.to_string());
                        if let Some(cur) = hyps.iter_mut().find(|h| h.text == wtxt) {
                            if cand_sc > cur.score {
                                cur.score = cand_sc;
                            }
                        } else {
                            hyps.push(PureHyp {
                                text: wtxt,
                                score: cand_sc,
                                start_lang: Mode::English,
                                end_lang: Mode::English,
                                is_lit: false,
                                is_typo: true,
                                lit_broken: false,
                            });
                        }
                    }
                }
            }
        }

        // 2) 직전 보류(Hold)된 어절이 있으면 현재 후보 `hyps`와의 공백 전이 + 바이그램 결합으로 먼저 확정!
        if let Some(pend) = self.pending.take() {
            self.commit_word(&pend.hyps, &pend.lit_cur, Some(&hyps), pend.trailing_space);
        }

        // 3) 현재 어절 결정 (무차별 경계 주변이면 다음 키까지 1칸 보류!)
        let (margin, _, _, _, _) = self.eval_word_decision(&hyps, &lit_cur, None);
        if trailing_space && margin > -2.0 && margin <= 0.4 {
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
        let lam = self.cfg.lam_lm;
        let inv_t = 1.0 / self.cfg.temp.max(0.1);
        let sw_space_ko = -4.2f32;
        let sw_space_en = -3.2f32;
        let mode_pen = |start_l: Mode, m: Mode| -> f32 {
            if start_l == m {
                0.0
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
                        lam * conditional_bigram_delta(self.dec, h1.start_lang, prev_ref, c1)
                    } else {
                        0.0
                    };
                    let mut best_next = f32::NEG_INFINITY;
                    for h2 in nh {
                        let tr = mode_pen(h2.start_lang, h1.end_lang);
                        let (_, c2, _) = strip_edge_punct(&h2.text);
                        let bi2 = if h2.start_lang == h2.end_lang {
                            lam * conditional_bigram_delta(self.dec, h2.start_lang, Some((c1, h1.end_lang)), c2)
                        } else {
                            0.0
                        };
                        let sc = (h1.score + bi1 + mode_pen(h1.start_lang, self.cur_mode) + tr + h2.score + bi2) * inv_t;
                        if sc > best_next {
                            best_next = sc;
                        }
                    }
                    best_next
                })
                .collect()
        } else {
            hyps.iter()
                .map(|h| {
                    let (_, c_txt, _) = strip_edge_punct(&h.text);
                    let bi = if h.start_lang == h.end_lang {
                        lam * conditional_bigram_delta(self.dec, h.start_lang, prev_ref, c_txt)
                    } else {
                        0.0
                    };
                    (h.score + bi + mode_pen(h.start_lang, self.cur_mode)) * inv_t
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
        let (alpha, b_err) = if !chosen.is_typo {
            (self.cfg.alpha_sw, 0.5f32)
        } else if chosen.lit_broken {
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
        let (alpha, b_err, act) = if !chosen.is_typo {
            (self.cfg.alpha_sw, 0.5f32, PureAction::Switch)
        } else if chosen.lit_broken {
            (self.cfg.alpha_ty, 1.2f32, PureAction::TypoBroken)
        } else {
            (self.cfg.alpha_real, 1.2f32, PureAction::TypoReal)
        };

        let (final_txt, end_lang) = if best_p > alpha * p_lit + b_err * p_other {
            self.last_act = act;
            (chosen.text.clone(), chosen.end_lang)
        } else {
            (lit_cur.to_string(), self.cur_mode)
        };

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

    pub fn finish(mut self) -> (String, PureAction) {
        if !self.raw_buf.is_empty() {
            self.settle_boundary(false);
        }
        if let Some(pend) = self.pending.take() {
            self.commit_word(&pend.hyps, &pend.lit_cur, None, pend.trailing_space);
        }
        (self.committed, self.last_act)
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

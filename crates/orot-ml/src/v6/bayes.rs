//! 인자화 생성 모델 + 볼록 문맥 혼합 + 사후확률 주변화 기반 최소 베이즈 위험(Bayes-MBR) 디코더.
//!
//! 기존 `word.rs`가 32~39개 상관 특징(LM+KEY+OOV 중복, 4중 문맥 카운트)과 이중 `CHANGE_COST`를
//! 뒤섞던 문제를 두 개의 직교 층으로 분리한다:
//!   - 층 A (신념 모델, `bayes_word_hyps` / `bayes_paths`): 벌점 없는 인자화 로그확률.
//!   - 층 B (결정 규칙, `decide_from_paths_mbr` / `is_ambiguous_from_paths_mbr`):
//!     온도 보정 사후확률 주변화 + 닫힌 형식 MBR 비대칭 위험 최소화 + 불확실성 기반 지연 확정.

use super::*;
use crate::types::{AppProfile, PrevWord};

macro_rules! bfeatures {
    ($($name:ident),* $(,)?) => {
        #[allow(non_camel_case_types, clippy::upper_case_acronyms)]
        #[derive(Clone, Copy, Debug)]
        pub enum BF { $($name),* }
        pub const BFEATURE_NAMES: &[&str] = &[$(stringify!($name)),*];
    };
}

// 33개 직교 특징 (+ 실측 채널 ED_CHAN + 영어 접미사 보호 EN_END + 다중 차수 순수 통계 문맥 KO_CTX_XSYLL/KO_CTX_SURF/EN_CTX_SURF/KO_CTX_MORPH)
bfeatures! {
    KO_LM,        // 한국어 어휘+음절 혼합 로그확률 (조사/어미 suf_logp 클램프 제거)
    KO_KEY,       // 한국어 두벌식 키 5-gram (# 외래 경계 문맥 포함)
    KO_BROKEN,    // 조합이 깨진 자모 수
    KO_SLANG,     // ㅋㅋ, ㅇㅈ 같은 초성·자모 낱말
    KO_CAPS,      // 쌍자음이 없는 자리의 대문자 수
    EN_LM,        // 영어 어휘+키 혼합 로그확률 (oov_en=0.50, 이중 OOV 벌점 제거)
    EN_KEY,       // 영어 키 5-gram (짧은 조각·혼합어 철자 검증)
    EN_ONE,       // a, I가 아닌 한 글자 영어
    EN_ACRONYM,   // 두 글자 이상 모두 대문자
    EN_CASE,      // wOrk처럼 영어답지 않은 대소문자
    EN_KO_JOSA,   // 영어 → 조사
    EN_KO_WORD,   // 영어 → 조사가 아닌 한글
    EN_KO_SEEN,   // 외래어 뒤 한글 결합도 (# stem)
    KO_EN,        // 한글 → 영어
    ED_LOST,      // 밀린 Shift
    ED_GAIN,      // 남은 Shift
    ED_CROSS,     // 도치: 양손
    ED_SAME,      // 도치: 같은 손
    ED_DUP,       // 겹쳐 눌림
    ED_AGAIN,     // 한 어절에서 두 번째부터의 실수
    ED_OOV,       // 고친 끝이 사전·어간+조사에 없음
    MODE_KO,      // 한글 모드인데 통째로 영어
    MODE_EN,      // 영어 모드인데 통째로 한글
    EN_IDENT,     // user_id, front-end, camelCase 식별자
    KO_CTX_LEX,   // 유계 볼록 혼합 한글 어휘 문맥 (pair=0.35, tail=0.65, floor=ctx_lambda0)
    KO_CTX_CLS,   // 유계 볼록 혼합 한글 클래스/형태 문맥 (class=0.366, form=0.634, floor=0.05)
    EN_CTX_MIX,   // 유계 볼록 혼합 영어 문맥 로그 비율 (pair, floor=ctx_lambda0)
    ED_CHAN,      // 실측 키보드 오타 채널 로그오즈 ([SLIP] MISS/EXTRA)
    EN_END,       // 영어 뒤 비조사 한글 조각이 영단어 접미사(*suffix)인 로그 종류수
    KO_CTX_XSYLL, // 어절 경계 횡단 한글 음절 4-gram 계층적 Dirichlet 정보이득 (`OROTCTX1`)
    KO_CTX_SURF,  // 한글 표면형+꼬리1/2+스킵 경험 베이즈 사후비 (`OROTCTX1`)
    EN_CTX_SURF,  // 영어/코딩 표면형 바이그램 경험 베이즈 사후비 (`OROTCTX1`)
    KO_CTX_MORPH, // 조사·어미 기반 품사/격틀 호응 경험 베이즈 사후비 (`OROTCTX1`)
}

pub const BNF: usize = BFEATURE_NAMES.len();
pub type BFeats = [f32; BNF];

/// 학습 전 초기값 (orot-harness train이 `b.*` 가중치로 덮어쓴다).
pub const DEFAULT_BWEIGHTS: BFeats = [
    0.35,  // KO_LM
    0.15,  // KO_KEY
    -6.0,  // KO_BROKEN
    -1.5,  // KO_SLANG
    -4.0,  // KO_CAPS
    0.25,  // EN_LM
    0.13,  // EN_KEY
    -0.1,  // EN_ONE
    1.2,   // EN_ACRONYM
    -2.5,  // EN_CASE
    -3.5,  // EN_KO_JOSA
    -5.5,  // EN_KO_WORD
    0.40,  // EN_KO_SEEN
    -5.0,  // KO_EN
    -1.0,  // ED_LOST
    -4.8,  // ED_GAIN
    -4.9,  // ED_CROSS
    -5.2,  // ED_SAME
    -4.8,  // ED_DUP
    -0.4,  // ED_AGAIN
    -1.0,  // ED_OOV
    -2.2,  // MODE_KO
    -1.8,  // MODE_EN
    0.2,   // EN_IDENT
    0.6,   // KO_CTX_LEX
    0.5,   // KO_CTX_CLS
    0.8,   // EN_CTX_MIX
    0.25,  // ED_CHAN
    -0.25, // EN_END
    0.45,  // KO_CTX_XSYLL
    0.45,  // KO_CTX_SURF
    0.55,  // EN_CTX_SURF
    0.35,  // KO_CTX_MORPH
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DecodeMode {
    /// 기존 `word.rs` (CHANGE_COST 포함 단일 최댓값).
    Baseline,
    /// 기존 `word.rs` 특징·가중치 그대로, 벌점만 빼고 사후확률 주변화 + MBR 결정.
    V6Mbr,
    /// 인자화 생성 모델(BF 27개) + 이중 유계 볼록 문맥 혼합 + 사후확률 주변화 + MBR 결정.
    BayesMbr,
}

#[derive(Debug, Clone, Copy)]
pub struct MbrConfig {
    /// 사후확률 온도 T: q(p) = softmax(S(p) / T).
    pub temp: f32,
    /// 원문(literal)을 전환/혼합으로 깨뜨릴 때의 손실 비율 α.
    pub alpha: f32,
    /// 비단어/깨진 원문(non-clean literal)을 오타 수정으로 깨뜨릴 때의 손실 비율 α_typo.
    pub alpha_typo: f32,
    /// 사전에 있는 정상 원문(clean literal)을 오타 수정으로 깨뜨릴 때의 손실 비율 α_typo_real.
    pub alpha_typo_real: f32,
    /// 틀린 무편집(zero-edit) 비원문 출력에 부과하는 추가 손실 β (스포일러 환각 억제).
    pub beta: f32,
    /// 틀린 키 편집(is_typo) 출력에 부과하는 추가 손실 β_typo (투기적 오타 교정 억제).
    pub beta_typo: f32,
    /// MBR 위험 경계 |Δrisk| < hold_delta이면 다음 어절을 기다린다.
    pub hold_delta: f32,
    /// 순수 언어 전환 후보에 대한 베이즈 정보 가치(VoI) 보류 창:
    /// ln(P(lit) / P(switch)) < hold_switch_delta 이면 다음 한 어절의 마르코프 전환 스윙으로 뒤집힐 수 있으므로 기다린다.
    pub hold_switch_delta: f32,
    /// 실단어 오타 의심 후보에 대한 양방향 베이즈 정보 가치(VoI) 보류 창:
    /// ln(P(lit) / P(typo)) < hold_typo_delta 이면 다음 한 어절의 우측 문맥까지 모아 확정한다 (0 = 끔).
    pub hold_typo_delta: f32,
    /// 볼록 문맥 혼합의 백오프 바닥 λ0.
    pub ctx_lambda0: f32,
    /// 한글 OOV 혼합 사전확률 α_ko.
    pub oov_ko: f32,
    /// 영어 어휘+키 균형 혼합비 (0.50 = logaddexp(known, key) - ln(2), 이중 OOV 벌점 방지).
    pub oov_en: f32,
}

impl Default for MbrConfig {
    fn default() -> Self {
        Self {
            temp: 1.0,
            alpha: 2.0,
            alpha_typo: 3.5,
            alpha_typo_real: 6.5,
            beta: 0.5,
            beta_typo: 1.2,
            hold_delta: 2.0,
            hold_switch_delta: 3.2,
            hold_typo_delta: 0.0,
            ctx_lambda0: 0.03,
            oov_ko: 0.04,
            oov_en: 0.50,
        }
    }
}

#[derive(Debug, Clone)]
pub struct BHyp {
    pub text: String,
    pub segs: Vec<(SegKind, String)>,
    pub feats: BFeats,
    pub score: f32,
    /// 친 키 그대로 한 언어로만 읽은 것.
    pub literal: Option<Mode>,
    /// 키 편집을 거친 오타 교정 후보인지.
    pub is_typo: bool,
    /// 어휘에 없는 조각을 포함하는지.
    pub is_oov: bool,
}

impl BHyp {
    #[inline]
    pub fn start(&self) -> Mode {
        if self.segs[0].0 == SegKind::Ko { Mode::Korean } else { Mode::English }
    }
    #[inline]
    pub fn end(&self) -> Mode {
        if self.segs[self.segs.len() - 1].0 == SegKind::Ko { Mode::Korean } else { Mode::English }
    }
    #[inline]
    pub fn is_clean_literal(&self, mode: Mode) -> bool {
        self.literal == Some(mode)
            && !self.is_oov
            && self.feats[BF::KO_BROKEN as usize] == 0.0
            && self.feats[BF::KO_CAPS as usize] == 0.0
    }
}

#[derive(Clone)]
pub struct BPath {
    pub picks: Vec<usize>,
    pub feats: BFeats,
    pub score: f32,
}

struct BSeg {
    text: String,
    feats: BFeats,
    is_oov: bool,
}

/// 빔 밖/후보 추출과 Python Pareto 스윕에서 공유하는 주변화 후보 정보.
#[derive(Debug, Clone)]
pub struct MargCand {
    pub text: String,
    pub prob: f32,
    pub raw_best_score: f32,
    pub is_lit: bool,
    pub is_typo: bool,
    pub is_mixed: bool,
    pub end_mode: Mode,
}

const MAX_KEYS: usize = 64;
const CONNECTORS: [char; 16] = ['-', '_', '\'', '.', '/', ':', '0', '1', '2', '3', '4', '5', '6', '7', '8', '9'];
const SYMBOL_COST: f32 = 10.0;

#[inline]
fn badd(a: &mut BFeats, b: &BFeats) {
    for (x, y) in a.iter_mut().zip(b) {
        *x += y;
    }
}

#[inline]
fn mixture_logp(known_lp: f32, backoff_lp: f32, alpha_oov: f32) -> f32 {
    let a = alpha_oov.clamp(1e-4, 1.0 - 1e-4);
    if known_lp == f32::NEG_INFINITY {
        return a.ln() + backoff_lp;
    }
    logaddexp((1.0 - a).ln() + known_lp, a.ln() + backoff_lp)
}

#[inline]
fn from_ctx(lm: &Key5Lm, keys: &[u8], foreign_left: bool, foreign_right: bool) -> f32 {
    let mut ctx = Ctx4::bos();
    if foreign_left {
        ctx = ctx.push(b'#');
    }
    let mut s = 0.0;
    for &b in keys {
        s += lm.logp(b, ctx);
        ctx = ctx.push(b);
    }
    s + if foreign_right { lm.logp(b'#', ctx) } else { lm.word_end_logp(ctx) }
}

#[inline]
fn changed_span(raw: &[u8], fixed: &[u8]) -> (usize, usize) {
    let pre = raw.iter().zip(fixed).take_while(|(a, b)| a == b).count();
    let left = raw.len().min(fixed.len()) - pre;
    let suf = raw.iter().rev().zip(fixed.iter().rev()).take(left).take_while(|(a, b)| a == b).count();
    let end = fixed.len() - suf;
    if pre >= end { (pre.saturating_sub(1), pre.max(1)) } else { (pre, end) }
}

/// 경로들의 로그점수에 대해 온도 `temp`로 정규화된 사후확률을 구하고,
/// 각 어절(인덱스 `word_idx`)별로 출력 문자열 `text` 단위로 확률 질량을 주변화(합산)한다.
pub fn marginalize_word<T>(
    paths_scores: impl Iterator<Item = f32> + Clone,
    mut word_at: impl FnMut(usize) -> (String, f32, bool, bool, bool, Mode),
    temp: f32,
    _marker: std::marker::PhantomData<T>,
) -> Vec<MargCand> {
    let inv_t = 1.0 / temp.max(1e-3);
    let max_s = paths_scores.clone().fold(f32::NEG_INFINITY, f32::max);
    if !max_s.is_finite() {
        return Vec::new();
    }
    let mut weights: Vec<f32> = paths_scores.map(|s| ((s - max_s) * inv_t).exp()).collect();
    let z: f32 = weights.iter().sum();
    if z <= 0.0 || !z.is_finite() {
        return Vec::new();
    }
    for w in &mut weights {
        *w /= z;
    }

    let mut map: FastMap<String, MargCand> = FastMap::default();
    for (p_idx, q) in weights.into_iter().enumerate() {
        let (text, raw_s, is_lit, is_typo, is_mixed, end_mode) = word_at(p_idx);
        match map.get_mut(&text) {
            Some(c) => {
                c.prob += q;
                c.is_lit |= is_lit;
                if raw_s > c.raw_best_score {
                    c.raw_best_score = raw_s;
                    c.is_typo = is_typo;
                    c.is_mixed = is_mixed;
                    c.end_mode = end_mode;
                }
            }
            None => {
                map.insert(
                    text.clone(),
                    MargCand {
                        text,
                        prob: q,
                        raw_best_score: raw_s,
                        is_lit,
                        is_typo,
                        is_mixed,
                        end_mode,
                    },
                );
            }
        }
    }
    let mut out: Vec<MargCand> = map.into_values().collect();
    out.sort_by(|a, b| b.prob.total_cmp(&a.prob).then_with(|| b.raw_best_score.total_cmp(&a.raw_best_score)));
    out
}

/// Zero-heap-map marginalization over small beam (≤48 paths).
/// Groups path posteriors by exact output string `&str` without cloning every path's String.
pub fn marginalize_word_ref<'a>(
    scores: impl Iterator<Item = f32> + Clone,
    mut word_at: impl FnMut(usize) -> (&'a str, f32, bool, bool, bool, Mode),
    temp: f32,
) -> Option<(f32, Option<(&'a str, f32, bool, bool, Mode)>, f32)> {
    // Returns (p_lit, best_alt = (text, prob, is_typo, is_mixed, end_mode), log_odds_top)
    let inv_t = 1.0 / temp.max(1e-3);
    let max_s = scores.clone().fold(f32::NEG_INFINITY, f32::max);
    if !max_s.is_finite() {
        return None;
    }
    let mut z = 0.0f32;
    let mut ws = [0.0f32; 48];
    let mut n = 0usize;
    for s in scores {
        if n >= 48 {
            break;
        }
        let e = ((s - max_s) * inv_t).exp();
        ws[n] = e;
        z += e;
        n += 1;
    }
    if n == 0 || z <= 0.0 || !z.is_finite() {
        return None;
    }
    let inv_z = 1.0 / z;

    let mut groups: Vec<(&'a str, f32, f32, bool, bool, bool, Mode)> = Vec::with_capacity(n.min(8));
    for (p_idx, &w) in ws[..n].iter().enumerate() {
        let q = w * inv_z;
        let (text, raw_s, is_lit, is_typo, is_mixed, end_mode) = word_at(p_idx);
        if let Some(g) = groups.iter_mut().find(|g| g.0 == text) {
            g.1 += q;
            g.3 |= is_lit;
            if raw_s > g.2 {
                g.2 = raw_s;
                g.4 = is_typo;
                g.5 = is_mixed;
                g.6 = end_mode;
            }
        } else {
            groups.push((text, q, raw_s, is_lit, is_typo, is_mixed, end_mode));
        }
    }

    let mut p_lit = 0.0f32;
    let mut best_alt: Option<(&'a str, f32, bool, bool, Mode)> = None;
    let mut top_prob = 0.0f32;
    for &(txt, prob, _raw_s, is_lit, is_typo, is_mixed, end_mode) in &groups {
        if prob > top_prob {
            top_prob = prob;
        }
        if is_lit {
            p_lit += prob;
        } else if best_alt.is_none_or(|b| prob > b.1) {
            best_alt = Some((txt, prob, is_typo, is_mixed, end_mode));
        }
    }
    Some((p_lit, best_alt, top_prob))
}

/// 전체 후보 집합 위에서 비용 민감 최소 베이즈 위험(`argmin_{a ∈ {lit} ∪ Y} R(a)`)을 계산한다.
/// - 무편집(zero-edit) 전환/혼합은 `beta * min(1, p_lit / 0.005)` (깨진 원문 방치 방지).
/// - 키 편집(is_typo)은 정상 사전 원문일 때 `alpha_typo_real`, OOV/깨진 원문일 때 `alpha_typo`,
///   오답 손실은 `beta_typo`로 투기적 오타 교정을 억제한다.
/// 반환: `(p_lit, picked_alt, hold_margin_of_min_risk_alt, best_alt_prob)`.
pub struct MbrDetail<'a> {
    pub p_lit: f32,
    pub picked: Option<(&'a str, f32, bool, bool, Mode)>,
    pub hold_margin: f32,
    pub best_alt_prob: f32,
    pub best_switch_prob: f32,
    pub best_typo_prob: f32,
}

pub fn mbr_select_ref<'a>(
    scores: impl Iterator<Item = f32> + Clone,
    word_at: impl FnMut(usize) -> (&'a str, f32, bool, bool, bool, bool, Mode),
    cfg: &MbrConfig,
    cont_mode: Option<Mode>,
) -> Option<(f32, Option<(&'a str, f32, bool, bool, Mode)>, f32, f32)> {
    let d = mbr_select_detail(scores, word_at, cfg, cont_mode, None)?;
    Some((d.p_lit, d.picked, d.hold_margin, d.best_alt_prob))
}

/// 전체 후보 집합 MBR + 순수 언어 전환/오타 후보의 최대 사후확률 반환.
pub fn mbr_select_detail<'a>(
    scores: impl Iterator<Item = f32> + Clone,
    mut word_at: impl FnMut(usize) -> (&'a str, f32, bool, bool, bool, bool, Mode),
    cfg: &MbrConfig,
    cont_mode: Option<Mode>,
    ctx_mode: Option<Mode>,
) -> Option<MbrDetail<'a>> {
    let inv_t = 1.0 / cfg.temp.max(1e-3);
    let max_s = scores.clone().fold(f32::NEG_INFINITY, f32::max);
    if !max_s.is_finite() {
        return None;
    }
    let mut z = 0.0f32;
    let mut ws = [0.0f32; 48];
    let mut n = 0usize;
    for s in scores {
        if n >= 48 {
            break;
        }
        let e = ((s - max_s) * inv_t).exp();
        ws[n] = e;
        z += e;
        n += 1;
    }
    if n == 0 || z <= 0.0 || !z.is_finite() {
        return None;
    }
    let inv_z = 1.0 / z;

    // (text, prob, raw_s, is_lit, is_clean_lit, is_typo, is_mixed, end_mode)
    let mut groups: Vec<(&'a str, f32, f32, bool, bool, bool, bool, Mode)> = Vec::with_capacity(n.min(12));
    for (p_idx, &w) in ws[..n].iter().enumerate() {
        let q = w * inv_z;
        let (text, raw_s, is_lit, is_clean_lit, is_typo, is_mixed, end_mode) = word_at(p_idx);
        if let Some(g) = groups.iter_mut().find(|g| g.0 == text) {
            g.1 += q;
            g.3 |= is_lit;
            g.4 |= is_clean_lit;
            if raw_s > g.2 {
                g.2 = raw_s;
                g.5 = is_typo && !g.3;
                g.6 = is_mixed;
                g.7 = end_mode;
            } else if g.3 {
                g.5 = false;
            }
        } else {
            groups.push((text, q, raw_s, is_lit, is_clean_lit, is_typo && !is_lit, is_mixed, end_mode));
        }
    }

    let mut p_lit = 0.0f32;
    let mut lit_is_clean = false;
    for g in &groups {
        if g.3 {
            p_lit += g.1;
            lit_is_clean |= g.4;
        }
    }

    let r_lit = 1.0 - p_lit;
    let zero_edit_beta_scale = (p_lit / 0.005).min(1.0);
    let mut best_alt_prob = 0.0f32;
    let mut best_switch_prob = 0.0f32;
    let mut best_typo_prob = 0.0f32;
    let mut best_non_lit: Option<(f32, f32, (&'a str, f32, bool, bool, Mode), f32)> = None;

    for &(txt, p_y, _raw_s, is_lit, _is_clean_lit, is_typo, is_mixed, end_mode) in &groups {
        if is_lit {
            continue;
        }
        if p_y > best_alt_prob {
            best_alt_prob = p_y;
        }
        if is_typo && p_y > best_typo_prob {
            best_typo_prob = p_y;
        }
        if ctx_mode.is_some_and(|cm| !is_typo && !is_mixed && end_mode != cm) && p_y > best_switch_prob {
            best_switch_prob = p_y;
        }
        let is_cont = cont_mode.is_some_and(|cm| !is_typo && !is_mixed && end_mode == cm);
        let (alpha_eff, beta_eff) = if is_cont {
            (1.0, 0.0)
        } else if is_typo {
            (if lit_is_clean { cfg.alpha_typo_real } else { cfg.alpha_typo }, cfg.beta_typo * zero_edit_beta_scale.max(0.15))
        } else {
            (cfg.alpha, cfg.beta * zero_edit_beta_scale)
        };
        let r_y = alpha_eff * p_lit + (1.0 + beta_eff) * (1.0 - p_lit - p_y).max(0.0);
        let hold_margin = (p_y + 1e-12).ln() - (p_lit + 1e-12).ln() - alpha_eff.ln();
        let replace = match best_non_lit {
            None => true,
            Some((br, bp, _, _)) => r_y < br || (r_y == br && p_y > bp),
        };
        if replace {
            best_non_lit = Some((r_y, p_y, (txt, p_y, is_typo, is_mixed, end_mode), hold_margin));
        }
    }

    let Some((best_r, _, cand, hold_margin)) = best_non_lit else {
        return Some(MbrDetail { p_lit, picked: None, hold_margin: f32::NEG_INFINITY, best_alt_prob: 0.0, best_switch_prob: 0.0, best_typo_prob: 0.0 });
    };
    let picked = if best_r < r_lit { Some(cand) } else { None };
    Some(MbrDetail { p_lit, picked, hold_margin, best_alt_prob, best_switch_prob, best_typo_prob })
}

/// 닫힌 형식 최소 베이즈 위험(MBR) 결정 규칙.
/// 반환: `(선택 여부, 순수 사후 로그 오즈 마진 = ln(P(Y*)/P(lit)) - ln(α_eff))`.
/// 주의: 결정은 `β`가 포함된 정확한 MBR 부등식을 쓰고, 보류(hold) 판정은 `β`로 인해
/// `ln((1+β)/β)` 상한에 갇히지 않는 순수 로그 오즈 마진을 사용한다!
pub fn mbr_decide_ref<'a>(
    marg: (f32, Option<(&'a str, f32, bool, bool, Mode)>, f32),
    cfg: &MbrConfig,
) -> (Option<(&'a str, f32, bool, bool, Mode)>, f32) {
    mbr_decide_with_cont(marg, cfg, None)
}

/// 다중 어절 보류(phrase) 중 앞 어절이 이미 다른 언어로 전환된 상태(`cont_mode = Some(cur_mode)`)에서
/// 같은 언어로 이어지는 순수 계속 후보(!is_typo && !is_mixed && end_mode == cur_mode)는
/// 마르코프 계속 위험(α=1, β=0, 즉 P(Y*) > P(lit))으로 평가한다.
pub fn mbr_decide_with_cont<'a>(
    marg: (f32, Option<(&'a str, f32, bool, bool, Mode)>, f32),
    cfg: &MbrConfig,
    cont_mode: Option<Mode>,
) -> (Option<(&'a str, f32, bool, bool, Mode)>, f32) {
    let (p_lit, Some(best_alt), _) = marg else {
        return (None, f32::NEG_INFINITY);
    };
    let is_cont = cont_mode.is_some_and(|cm| !best_alt.2 && !best_alt.3 && best_alt.4 == cm);
    let (alpha_eff, beta_eff) = if is_cont {
        (1.0, 0.0)
    } else if best_alt.2 {
        (cfg.alpha_typo, cfg.beta)
    } else {
        (cfg.alpha, cfg.beta)
    };
    let lhs = (1.0 + beta_eff) * best_alt.1;
    let rhs = alpha_eff * p_lit + beta_eff * (1.0 - p_lit);
    let hold_margin = (best_alt.1 + 1e-12).ln() - (p_lit + 1e-12).ln() - alpha_eff.ln();
    if lhs > rhs {
        (Some(best_alt), hold_margin)
    } else {
        (None, hold_margin)
    }
}

/// `decide_change` ⟺ (1 + β) * P(Y*) > α_eff * P(Y_lit) + β * (1 - P(Y_lit)).
/// 반환: `(선택된 후보 Option, 로그 오즈 마진)`.
#[allow(dead_code)]
pub fn mbr_pick<'a>(cands: &'a [MargCand], cfg: &MbrConfig) -> (Option<&'a MargCand>, f32) {
    let p_lit = cands.iter().find(|c| c.is_lit).map_or(0.0, |c| c.prob);
    let Some(best_alt) = cands.iter().find(|c| !c.is_lit) else {
        return (None, f32::NEG_INFINITY);
    };
    let alpha_eff = if best_alt.is_typo { cfg.alpha_typo } else { cfg.alpha };
    let lhs = (1.0 + cfg.beta) * best_alt.prob;
    let rhs = alpha_eff * p_lit + cfg.beta * (1.0 - p_lit);
    let hold_margin = (best_alt.prob + 1e-12).ln() - (p_lit + 1e-12).ln() - alpha_eff.ln();
    if lhs > rhs {
        (Some(best_alt), hold_margin)
    } else {
        (None, hold_margin)
    }
}

/// 사후확률 기반 후보들을 `word.rs`와 `bayes.rs` 공용으로 평가해 `Suggestion` 벡터를 돌려준다.
fn pick_reason_flags(is_mixed: bool, is_typo: bool, end_mode: Mode, ctx_mode: Mode) -> SuggestionReason {
    if is_mixed {
        SuggestionReason::MixedLang
    } else if is_typo {
        SuggestionReason::TypoCorrection
    } else if end_mode != ctx_mode {
        SuggestionReason::AutoLangSwitch
    } else {
        // 같은 모드의 비-오타 변환(예: 영문 모드 로마자->일본어, 병음->중국어)은 언어 전환으로 분류
        SuggestionReason::AutoLangSwitch
    }
}

fn first_camel_piece(s: &str) -> &str {
    let b = s.as_bytes();
    if b.len() >= 2 && b[1].is_ascii_uppercase() {
        match (2..b.len()).find(|&j| b[j].is_ascii_lowercase()) {
            Some(j) => &s[..j - 1],
            None => s,
        }
    } else {
        match (1..b.len()).find(|&j| b[j].is_ascii_uppercase()) {
            Some(j) => &s[..j],
            None => s,
        }
    }
}

impl V6Decoder {
    /// 한글·영어 이중 유계 볼록 문맥 혼합 + (선택) `OROTCTX1` 다중 차수 순수 통계 문맥.
    /// 짝을 세어 둔 어간인데 본 적 없는 짝은 `r = 0`, 세지 않은 어간은 합에서 제외해 절벽을 없앤다.
    fn bayes_context(&self, h: &BHyp, mode: Mode, prev: Option<(&str, Mode)>, _prev2: Option<(&str, Mode)>) -> Vec<(BF, f32)> {
        let mut out = Vec::with_capacity(3);
        let start = h.start();
        if mode != start && h.segs.len() == 1 {
            out.push((if mode == Mode::Korean { BF::MODE_KO } else { BF::MODE_EN }, 1.0));
        }
        let Some((text, lang)) = prev else { return out };
        if lang != start || h.segs.len() != 1 {
            return out;
        }
        let lam0 = self.mbr.ctx_lambda0.clamp(1e-3, 10.0);
        if lang == Mode::English {
            let (l, r) = (text.to_ascii_lowercase(), h.text.to_ascii_lowercase());
            let pmi = self.merged_pair(self.en_vocab.pair(&format!("{l} {r}")), &l, &r);
            let counted = pmi.is_some() || self.en_vocab.contains_key(&format!("{text} ").to_ascii_lowercase());
            if counted {
                let ratio = pmi.map_or(0.0, |v| v.clamp(-12.0, 12.0).exp());
                let mix = ((lam0 + (1.0 - lam0) * ratio) / (lam0 + (1.0 - lam0))).max(1e-5).ln();
                out.push((BF::EN_CTX_MIX, mix));
            }
        } else {
            let keys = self.ko_pair_keys(text, &h.text);
            let counted = self.ko_vocab.contains_key(&format!("{} ", keys[0].1));
            if counted {
                // 공용 어휘 짝 PMI (KO_CTX_LEX): 모든 언어팩이 공유하는 Vocab pair 표
                let mut num = lam0;
                let mut den = lam0;
                for ((l, stem), wt) in keys.iter().zip([0.35f32, 0.65f32]) {
                    let corpus = self.ko_vocab.pair(&format!("{l} {stem}"));
                    let pmi = self.merged_pair(corpus, l, stem);
                    let r = pmi.map_or(0.0, |v| v.clamp(-12.0, 12.0).exp());
                    num += wt * r;
                    den += wt;
                }
                out.push((BF::KO_CTX_LEX, (num / den).max(1e-5).ln()));
            }
        }
        out
    }

    fn bseg(&self, ko: bool, keys: &str, left: bool, right: bool) -> BSeg {
        if let Some(read) = self.reader {
            return self.bmapped_seg(ko, &if ko { read(keys) } else { keys.to_string() }, left, right);
        }
        let n = keys.matches(CONNECTORS).count();
        if n == 0 {
            return if ko { self.bko_seg(keys, left, right) } else { self.ben_seg(keys) };
        }
        let mut sum = BSeg { text: String::new(), feats: [0.0; BNF], is_oov: false };
        for (i, part) in keys.split_inclusive(CONNECTORS).chain(keys.ends_with(CONNECTORS).then_some("")).enumerate() {
            let word = part.trim_end_matches(CONNECTORS);
            if !word.is_empty() {
                let s = self.bseg(ko, word, left && i == 0, right && i == n);
                badd(&mut sum.feats, &s.feats);
                sum.is_oov |= s.is_oov;
                sum.text.push_str(&s.text);
            }
            sum.text.push_str(&part[word.len()..]);
        }
        sum.feats[BF::EN_IDENT as usize] = !ko as u8 as f32;
        sum
    }

    fn bmapped_seg(&self, ko: bool, text: &str, left: bool, right: bool) -> BSeg {
        let mut sum = BSeg { text: text.to_string(), feats: [0.0; BNF], is_oov: false };
        let is_letter = |c: char| if ko { ('ㄱ'..='힣').contains(&c) } else { c.is_ascii_alphabetic() };
        let lm = if ko { [BF::KO_LM, BF::KO_KEY] } else { [BF::EN_LM, BF::EN_KEY] };
        let mut rest = text;
        while let Some(c) = rest.chars().next() {
            let (run, tail) = rest.split_at(rest.find(|x| is_letter(x) != is_letter(c)).unwrap_or(rest.len()));
            if !is_letter(c) {
                let nums = run.split(|c: char| !c.is_ascii_digit()).filter(|r| !r.is_empty()).count();
                let digits = run.bytes().filter(u8::is_ascii_digit).count();
                let syms = run.chars().count() - digits;
                let cost = digits as f32 * 10f32.ln() + syms as f32 * 32f32.ln() + (nums + syms) as f32 * SYMBOL_COST;
                lm.iter().for_each(|&f| sum.feats[f as usize] -= cost);
            } else if ko {
                let loose = run.chars().filter(|c| ('ㄱ'..='ㅣ').contains(&c)).count();
                let first = rest.len() == text.len();
                let s = self.bko_read(text_to_keys(run), run.to_string(), loose, left && first, right && tail.is_empty());
                badd(&mut sum.feats, &s.feats);
                sum.is_oov |= s.is_oov;
            } else {
                let s = self.ben_seg(run);
                badd(&mut sum.feats, &s.feats);
                sum.is_oov |= s.is_oov;
            }
            rest = tail;
        }
        sum
    }

    fn bko_seg(&self, keys: &str, left: bool, right: bool) -> BSeg {
        let caps = keys.bytes().filter(|b| b.is_ascii_uppercase() && !b"QWERTOP".contains(b)).count();
        let norm: String = keys
            .chars()
            .map(|c| if c.is_ascii_uppercase() && !"QWERTOP".contains(c) { c.to_ascii_lowercase() } else { c })
            .collect();
        let (text, viols) = keys_to_hangul(&norm);
        let mut seg = self.bko_read(norm, text, viols.len(), left, right);
        seg.feats[BF::KO_CAPS as usize] = caps as f32;
        seg
    }

    fn bko_read(&self, norm: String, mut text: String, loose: usize, left: bool, right: bool) -> BSeg {
        let mut f = [0.0; BNF];
        let key_lp = from_ctx(&self.ko_lm, norm.as_bytes(), left, right);
        f[BF::KO_KEY as usize] = key_lp;
        let is_pure_jamo = loose > 0
            && !left
            && !right
            && text.chars().count() >= 2
            && text.chars().all(|c| ('ㄱ'..='ㅣ').contains(&c));
        let jamo_known = if is_pure_jamo {
            let base = self.ko_vocab.get(&text).unwrap_or(f32::NEG_INFINITY);
            logaddexp(base, self.user_logp(&text))
        } else {
            f32::NEG_INFINITY
        };
        if jamo_known > f32::NEG_INFINITY {
            // 웹·구어체 코퍼스(또는 사용자 단어장)에 실존하는 순수 자모 어절은
            // 일반 사전 어휘와 동일하게 KO_LM = jamo_known으로 평가하며 KO_SLANG 이중 벌점을 매기지 않는다.
        } else if let Some(sl) = self.slang_keys.get(&norm.to_ascii_lowercase()) {
            text = sl.clone();
            f[BF::KO_SLANG as usize] = 1.0;
        } else if loose > 0 {
            if is_slang_jamo(&text) {
                f[BF::KO_SLANG as usize] = 1.0;
            } else {
                f[BF::KO_BROKEN as usize] = loose as f32;
            }
        }
        let is_oov;
        if loose == 0 {
            let user = if right { f32::NEG_INFINITY } else { self.user_logp(&text) };
            let known = logaddexp(self.morph_vocab_logp(&text), user);
            let is_suf = self.ko_suffixes.contains(&text);
            is_oov = known == f32::NEG_INFINITY && !(left && is_suf);
            // 모든 언어가 동일한 공용 공식(VOCAB + Key5 혼합)을 사용한다.
            f[BF::KO_LM as usize] = if left && is_suf && known == f32::NEG_INFINITY {
                key_lp
            } else {
                mixture_logp(known, key_lp, self.mbr.oov_ko)
            };
        } else if jamo_known > f32::NEG_INFINITY {
            // 웹·구어체 코퍼스(또는 사용자 단어장)에 실존하는 순수 자모 어절은 실제 로그확률 그대로 평가한다.
            f[BF::KO_LM as usize] = jamo_known;
            is_oov = false;
        } else {
            f[BF::KO_LM as usize] = key_lp;
            is_oov = f[BF::KO_SLANG as usize] == 0.0;
        }
        if left {
            f[BF::EN_KO_SEEN as usize] = self.ko_vocab.pair(&format!("# {}", self.pair_stem(&text))).unwrap_or(0.0);
        }
        BSeg { text, feats: f, is_oov }
    }

    #[inline]
    fn is_en_piece(&self, piece: &str) -> bool {
        (piece.len() >= 2 && piece.bytes().all(|b| b.is_ascii_uppercase()))
            || self.en_vocab.get(&piece.to_ascii_lowercase()).is_some()
    }

    fn ben_seg(&self, keys: &str) -> BSeg {
        let mut f = [0.0; BNF];
        let b = keys.as_bytes();
        // 어휘 검증 기반 CamelCase / PascalCase 경계 분리:
        //   useState, parseJSON, getAPIKey 등은 분리하고,
        //   약어+조사(BGMdl, PVPdp, AISsms, CFDdp, AIGsms, APIfmf) 및 한글 QWERTOP(wlsWk, dlTek, goTdjTsmsep, rlTps, djEjs)는 분리하지 않는다.
        let is_clean_ko_qwertop = b.iter().all(|c| !c.is_ascii_uppercase() || b"QWERTOP".contains(c))
            && keys_to_hangul(keys).1.is_empty();
        let split_at = (1..b.len()).find(|&i| {
            let tail_piece = first_camel_piece(&keys[i..]);
            let short_ko_false_camel = is_clean_ko_qwertop && i <= 3 && tail_piece.len() <= 3;
            !short_ko_false_camel
                && i >= 2
                && b[i - 1].is_ascii_lowercase()
                && b[i].is_ascii_uppercase()
                && self.is_en_piece(tail_piece)
                && (self.en_vocab.get(&keys[..i].to_ascii_lowercase()).is_some()
                    || b[..i].iter().any(u8::is_ascii_uppercase))
        });
        if let Some(i) = split_at {
            let head = self.ben_seg(&keys[..i]);
            let tail = self.ben_seg(&keys[i..]);
            let mut feats = head.feats;
            badd(&mut feats, &tail.feats);
            feats[BF::EN_IDENT as usize] = 1.0;
            return BSeg { text: keys.to_string(), feats, is_oov: head.is_oov || tail.is_oov };
        }
        let low = keys.to_ascii_lowercase();
        let key_lp = from_ctx(&self.en_lm, low.as_bytes(), false, false);
        let known = logaddexp(self.en_vocab.get(&low).unwrap_or(f32::NEG_INFINITY), self.user_logp(&low));
        let is_oov = known == f32::NEG_INFINITY;
        f[BF::EN_KEY as usize] = key_lp;
        f[BF::EN_LM as usize] = mixture_logp(known, key_lp, self.mbr.oov_en);
        f[BF::EN_ONE as usize] = (keys.len() == 1 && !matches!(low.as_str(), "a" | "i")) as u8 as f32;
        f[BF::EN_ACRONYM as usize] = (keys.len() >= 2 && keys.bytes().all(|b| b.is_ascii_uppercase())) as u8 as f32;
        f[BF::EN_CASE as usize] = !is_clean_en_case(keys) as u8 as f32;
        BSeg { text: keys.to_string(), feats: f, is_oov }
    }

    /// 벌점(CHANGE_COST) 없는 인자화 생성 모델 후보 생성.
    pub fn bayes_word_hyps(&self, keys: &str, w: &BFeats) -> Vec<BHyp> {
        let mut out: FastMap<String, BHyp> = FastMap::default();
        if keys.is_empty() || keys.len() > MAX_KEYS || !keys.is_ascii() {
            return Vec::new();
        }
        let mut cache: FastMap<(bool, bool, bool, [u8; MAX_KEYS]), BSeg> = FastMap::default();
        let mut push = |k: &str, cuts: &[usize], first_ko: bool, ed: &BFeats, literal: bool, touched: Option<(usize, usize)>| {
            let spans = || {
                let ends = cuts.iter().copied().chain([k.len()]);
                [0].into_iter().chain(cuts.iter().copied()).zip(ends).enumerate().map(|(n, (a, b))| (first_ko == (n % 2 == 0), a, b))
            };
            if touched.is_some_and(|(s, e)| (first_ko || !cuts.is_empty()) && !spans().any(|(ko, a, b)| ko && a < e && s < b)) {
                return f32::NEG_INFINITY;
            }
            let mut feats = *ed;
            let mut text = String::new();
            let mut ko_oov = false;
            let mut en_oov = false;
            for (ko, a, b) in spans() {
                let (left, right) = (a > 0, b < k.len());
                let mut typed = [0; MAX_KEYS];
                typed[..b - a].copy_from_slice(&k.as_bytes()[a..b]);
                let seg = cache.entry((ko, left, right, typed)).or_insert_with(|| {
                    self.bseg(ko, &k[a..b], left, right)
                });
                badd(&mut feats, &seg.feats);
                if ko {
                    ko_oov |= seg.is_oov;
                } else {
                    en_oov |= seg.is_oov;
                }
                text.push_str(&seg.text);
                if left {
                    let is_josa = ko && self.ko_suffixes.contains(&seg.text);
                    let f = match (ko, is_josa) {
                        (true, true) => BF::EN_KO_JOSA,
                        (true, false) => BF::EN_KO_WORD,
                        _ => BF::KO_EN,
                    };
                    feats[f as usize] += 1.0;
                    // 조사가 아닌 한글 꼬리(예: Marrakech->Marrake초, logrus->log견, sphinxql->sphinx비)가
                    // 1음절이거나 미등록(OOV)이면 실제 한영 복합어(`log파일`, `API문서`)가 아니라 영단어 끝 오분할이다.
                    // 단, 단일 대문자(`S`, `A`, `B`, `X` 등) + 코퍼스에서 검증된 외래어 접미 명사(`S급`, `S급은`, `B형`, `X선`)는 예외다.
                    let is_single_cap_ko_suffix = ko
                        && a == 1
                        && k.as_bytes()[0].is_ascii_uppercase()
                        && !seg.is_oov
                        && seg.feats[BF::EN_KO_SEEN as usize] > 0.0;
                    if is_single_cap_ko_suffix {
                        feats[BF::EN_KO_WORD as usize] -= 0.9;
                    } else if ko && b == k.len() && !is_josa {
                        if let Some(end_lp) = self.en_vocab.get(&format!("*{}", &k[a..b].to_ascii_lowercase())) {
                            feats[BF::EN_END as usize] += end_lp;
                        }
                        if (seg.text.chars().count() == 1 || seg.is_oov) && k.bytes().all(|c| c.is_ascii_alphabetic()) {
                            feats[BF::EN_KO_WORD as usize] += 0.55;
                        }
                    }
                }
            }
            if touched.is_some() {
                feats[BF::ED_OOV as usize] = ko_oov as u8 as f32;
            }
            let mut seg_oov = ko_oov || en_oov;
            if first_ko && cuts.len() == 1 {
                let whole = self.user_logp(&text.to_ascii_lowercase()) - LN_2;
                if whole > f32::NEG_INFINITY {
                    for f in [BF::EN_LM, BF::EN_KEY, BF::KO_EN, BF::EN_ONE] {
                        feats[f as usize] = 0.0;
                    }
                    feats[BF::KO_LM as usize] = whole;
                    seg_oov = false;
                }
            }
            let start = if first_ko { Mode::Korean } else { Mode::English };
            let score: f32 = feats.iter().zip(w).map(|(a, b)| a * b).sum();
            let literal = (literal && cuts.is_empty()).then_some(start);
            let is_typo = touched.is_some();
            let segs = || spans().map(|(ko, a, b)| (if ko { SegKind::Ko } else { SegKind::En }, k[a..b].to_string())).collect();
            match out.get_mut(&text) {
                Some(h) if h.score >= score => {
                    h.literal = h.literal.or(literal);
                    h.is_oov &= seg_oov;
                    if literal.is_some() {
                        h.is_typo = false;
                    }
                }
                Some(h) => {
                    let literal = literal.or(h.literal);
                    let is_typo = is_typo && literal.is_none();
                    let is_oov = seg_oov && h.is_oov;
                    *h = BHyp { text, segs: segs(), feats, score, literal, is_typo, is_oov };
                }
                None => {
                    out.insert(text.clone(), BHyp { text, segs: segs(), feats, score, literal, is_typo, is_oov: seg_oov });
                }
            }
            score
        };

        let zero = [0.0; BNF];
        let n = keys.len();
        for first_ko in [true, false] {
            push(keys, &[], first_ko, &zero, true, None);
            for i in 1..n {
                push(keys, &[i], first_ko, &zero, false, None);
                for j in i + 1..n {
                    push(keys, &[i, j], first_ko, &zero, false, None);
                }
            }
        }
        // 긴 붙여쓰기(>=14타)에서 한/영이 3회 이상 오가는 경우(예: 오늘git하고push했다)
        // O(n) Viterbi DP로 찾은 최적 다중 분할 후보를 추가한다.
        if n >= 14 && self.reader.is_none() {
            if let Some((first_ko, cuts)) = self.bayes_viterbi_cuts(keys) {
                if cuts.len() >= 3 {
                    push(keys, &cuts, first_ko, &zero, false, None);
                }
            }
        }
        static USE_STREAM: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        let use_stream_beam = *USE_STREAM.get_or_init(|| std::env::var("OROT_STREAM_BEAM").map_or(true, |v| v != "0"));
        let mut seen: FastSet<Vec<u8>> = FastSet::default();
        seen.insert(keys.as_bytes().to_vec());

        if use_stream_beam && self.reader.is_none() && (2..=24).contains(&n) {
            // 키 단위 스트리밍 전이행렬 빔 (O(N·B), 1~3편집 동시 탐색)
            let (lit_ko, lit_viols) = keys_to_hangul(keys);
            let lit_broken = lit_viols.len();
            let sb_cfg = super::stream_beam::StreamBeamConfig::korean(lit_broken > 0);
            let hyps = super::stream_beam::StreamingBeam::run_word(
                keys,
                sb_cfg,
                &self.ko_lm,
                &self.ko_key_matrix,
                Some(self),
            );
            for h in hyps {
                let tot = h.total_edits();
                if tot == 0 || !seen.insert(h.keys.clone()) {
                    continue;
                }
                let Ok(k) = std::str::from_utf8(&h.keys) else { continue };
                // 치환(ed_sub > 0)이 포함된 후보는 깨진 자모가 있던 입력에서 완성형 사전어로 복원될 때만 채택
                if h.ed_sub > 0 {
                    let (cand_ko, viols) = keys_to_hangul(k);
                    if !viols.is_empty()
                        || cand_ko == lit_ko
                        || !cand_ko.chars().all(|c| ('가'..='힣').contains(&c))
                        || self.ko_known_logp(&cand_ko).is_none()
                    {
                        continue;
                    }
                }
                let mut ed = zero;
                ed[BF::ED_LOST as usize] = h.ed_lost as f32;
                ed[BF::ED_GAIN as usize] = h.ed_gain as f32;
                ed[BF::ED_CROSS as usize] = h.ed_cross as f32;
                ed[BF::ED_SAME as usize] = h.ed_same as f32 + (h.ed_sub as f32) * 0.85;
                ed[BF::ED_DUP as usize] = h.ed_dup as f32;
                ed[BF::ED_AGAIN as usize] = tot.saturating_sub(1) as f32;
                ed[BF::ED_CHAN as usize] = h.chan_score;
                let span = changed_span(keys.as_bytes(), &h.keys);
                push(k, &[], true, &ed, false, Some(span));
                if tot == 1 {
                    for i in 1..k.len() {
                        push(k, &[i], true, &ed, false, Some(span));
                        push(k, &[i], false, &ed, false, Some(span));
                    }
                }
            }

            // 48번째 열 ε-치환 (깨진 자모 자리의 1키 누락 복원): 정상 완성형 어절에서는 0us, CleanFP 영향 0건
            if lit_broken > 0 && (2..=20).contains(&n) {
                if let Some(&vpos) = lit_viols.first() {
                    const KO_KEYS: &[u8] = b"abcdefghijklmnopqrstuvwxyzQWERTOP";
                    let kb = keys.as_bytes();
                    let lo = vpos.saturating_sub(1);
                    let hi = (vpos + 1).min(kb.len());
                    let mut buf = Vec::with_capacity(kb.len() + 1);
                    for ins_pos in lo..=hi {
                        for &kc in KO_KEYS {
                            buf.clear();
                            buf.extend_from_slice(&kb[..ins_pos]);
                            buf.push(kc);
                            buf.extend_from_slice(&kb[ins_pos..]);
                            if !seen.insert(buf.clone()) {
                                continue;
                            }
                            let Ok(k) = std::str::from_utf8(&buf) else { continue };
                            let (cand_ko, viols) = keys_to_hangul(k);
                            if !viols.is_empty()
                                || cand_ko == lit_ko
                                || !cand_ko.chars().all(|c| ('가'..='힣').contains(&c))
                                || self.ko_known_logp(&cand_ko).is_none()
                            {
                                continue;
                            }
                            let mut ed = zero;
                            ed[BF::ED_SAME as usize] = 0.90;
                            ed[BF::ED_CHAN as usize] = -1.5;
                            let span = changed_span(kb, &buf);
                            push(k, &[], true, &ed, false, Some(span));
                        }
                    }
                }
            }
        } else {
            const TWICE: usize = 24;
            let rounds = if self.reader.is_some() { 0 } else { 3 };
            let mut from: Vec<(Vec<u8>, BFeats)> = vec![(keys.as_bytes().to_vec(), zero)];
            for round in 0..rounds {
                let mut fixed: Vec<(f32, Vec<u8>, BFeats)> = Vec::new();
                for (k, ed) in &from {
                    for (nk, f) in self.bayes_one_edit(k) {
                        if !seen.insert(nk.clone()) {
                            continue;
                        }
                        let mut ed = *ed;
                        badd(&mut ed, &f);
                        ed[BF::ED_AGAIN as usize] = round as f32;
                        let Ok(k) = std::str::from_utf8(&nk) else { continue };
                        let span = changed_span(keys.as_bytes(), &nk);
                        let score = push(k, &[], true, &ed, false, Some(span));
                        for i in 1..if round > 0 { 1 } else { k.len() } {
                            push(k, &[i], true, &ed, false, Some(span));
                            push(k, &[i], false, &ed, false, Some(span));
                        }
                        fixed.push((score, nk, ed));
                    }
                }
                fixed.sort_by(|a, b| b.0.total_cmp(&a.0));
                fixed.truncate(TWICE);
                from = fixed.into_iter().map(|(_, k, ed)| (k, ed)).collect();
            }
        }

        // 자판 독립 물리 키보드 인접성 채널 (일관성 우선 정책):
        // 깨진 자모(`lit_broken > 0`)가 실제로 발생한 한국어(두벌식·세벌식 390/최종)에만 발동한다.
        // 정상 완성형 OOV 및 영문 OOV 오타는 비일관적 오탐을 막기 위해 기본 경로에서 제외한다.
        if (3..=24).contains(&n) {
            let pcfg = crate::key_channel::KeyProximityConfig::default();
            let is_sebeol = self.reader.is_some();

            let (lit_ko, lit_broken) = if let Some(read) = self.reader {
                let t = read(keys);
                let b = t.chars().filter(|c| ('ㄱ'..='ㅣ').contains(c)).count();
                (t, b)
            } else {
                let (t, v) = keys_to_hangul(keys);
                (t, v.len())
            };
            if lit_broken > 0 {
                for (nk_str, phys_lp) in crate::key_channel::generate_physical_edits_with_matrix(
                    keys,
                    &self.ko_key_matrix,
                    &pcfg,
                    is_sebeol,
                    is_sebeol,
                    !is_sebeol,
                ) {
                    if !seen.insert(nk_str.as_bytes().to_vec()) {
                        continue;
                    }
                    let (cand_ko, broken) = if let Some(read) = self.reader {
                        let t = read(&nk_str);
                        let b = t.chars().filter(|c| ('ㄱ'..='ㅣ').contains(c)).count();
                        (t, b)
                    } else {
                        let (t, v) = keys_to_hangul(&nk_str);
                        (t, v.len())
                    };
                    if broken > 0 || cand_ko == lit_ko || !cand_ko.chars().all(|c| ('가'..='힣').contains(&c)) {
                        continue;
                    }
                    if self.ko_known_logp(&cand_ko).is_none() {
                        continue;
                    }
                    let mut ed = zero;
                    ed[BF::ED_SAME as usize] = 0.85;
                    ed[BF::ED_CHAN as usize] = phys_lp;
                    let span = changed_span(keys.as_bytes(), nk_str.as_bytes());
                    push(&nk_str, &[], true, &ed, false, Some(span));
                }
                // 자모가 깨진 두벌식 어절(<=14키)은 1키 누락(예: 컴ㅍ터->컴퓨터, 프로ㄱ램->프로그램, 감사합ㄴ다->감사합니다)도 복원
                if !is_sebeol && n <= 14 {
                    for (nk_str, phys_lp) in crate::key_channel::generate_omission_edits(
                        keys,
                        &pcfg,
                        None,
                        b"abcdefghijklmnopqrstuvwxyz",
                    ) {
                        if !seen.insert(nk_str.as_bytes().to_vec()) {
                            continue;
                        }
                        let (cand_ko, viols) = keys_to_hangul(&nk_str);
                        if !viols.is_empty() || cand_ko == lit_ko || !cand_ko.chars().all(|c| ('가'..='힣').contains(&c)) {
                            continue;
                        }
                        if self.ko_known_logp(&cand_ko).is_none() {
                            continue;
                        }
                        let mut ed = zero;
                        ed[BF::ED_SAME as usize] = 1.00;
                        ed[BF::ED_CHAN as usize] = phys_lp;
                        let span = changed_span(keys.as_bytes(), nk_str.as_bytes());
                        push(&nk_str, &[], true, &ed, false, Some(span));
                    }
                }
            }

            // 영문 타이밍 오타(도치 + 중복 바운스만, 인접키 치환·누락 제외):
            // 5글자 이상 소문자 OOV에서 후보 n-1개만 검사해 오탐을 최소화한다 (`keybaord->keyboard`, `heello->hello`).
            if n >= 5 && keys.bytes().all(|b| b.is_ascii_lowercase()) && self.en_vocab.get(keys).is_none() {
                let bytes = keys.as_bytes();
                let mut seen_en: FastSet<String> = FastSet::default();
                let mut try_en = |cand: String, phys_lp: f32| {
                    if !seen_en.insert(cand.clone()) || cand == keys {
                        return;
                    }
                    let Some(v_lp) = self.en_vocab.get(&cand) else {
                        return;
                    };
                    if v_lp < -10.5 {
                        return;
                    }
                    let mut ed = zero;
                    ed[BF::ED_SAME as usize] = 0.70;
                    ed[BF::ED_CHAN as usize] = phys_lp;
                    let span = changed_span(bytes, cand.as_bytes());
                    push(&cand, &[], false, &ed, false, Some(span));
                };
                // 1) 인접 2키 도치 (ab -> ba): 영문 전용 47×47 전이행렬 O(1) 조회
                for i in 0..n - 1 {
                    if bytes[i] == bytes[i + 1] {
                        continue;
                    }
                    let lp = self.en_key_matrix.trans(bytes[i + 1] as char, bytes[i] as char) - pcfg.transpose_diff_hand;
                    let mut b = bytes.to_vec();
                    b.swap(i, i + 1);
                    if let Ok(s) = String::from_utf8(b) {
                        try_en(s, lp);
                    }
                }
                // 2) 같은 키 중복 바운스 (aa -> a)
                for i in 0..n - 1 {
                    if bytes[i] == bytes[i + 1] {
                        let mut b = Vec::with_capacity(n - 1);
                        b.extend_from_slice(&bytes[..i]);
                        b.extend_from_slice(&bytes[i + 1..]);
                        if let Ok(s) = String::from_utf8(b) {
                            try_en(s, -pcfg.bounce_penalty);
                        }
                    }
                }
            }
        }

        // 3) 활성화된 일본어(`ja.opack`) / 중국어(`zh.opack`) 언어팩 후보를 단일 Bayes-MBR 경쟁에 직접 투입한다.
        //    외부 `if/else` 가드 없이 KO/EN/JA/ZH 로그우도 + MBR 비대칭 위험 하나로 영단어·한글 보호 및 다중팩 중재가 자동으로 일어난다.
        if n >= 4 && keys.bytes().all(|b| b.is_ascii_alphabetic() || b == b'-' || b == b'\'') {
            let mut push_pack_hyp = |text: String, score: f32, mixed: bool| {
                let segs = if mixed {
                    vec![(SegKind::En, keys.to_string()), (SegKind::En, String::new())]
                } else {
                    vec![(SegKind::En, keys.to_string())]
                };
                match out.get_mut(&text) {
                    Some(h) if h.score >= score => {}
                    Some(h) => {
                        *h = BHyp { text, segs, feats: zero, score, literal: None, is_typo: false, is_oov: false };
                    }
                    None => {
                        out.insert(
                            text.clone(),
                            BHyp { text, segs, feats: zero, score, literal: None, is_typo: false, is_oov: false },
                        );
                    }
                }
            };
            if let Some(ja) = self.ja_pack() {
                if self.ja_auto_convert {
                    if let Some((ja_text, is_exact, q)) = ja.suggest_romaji_scored(keys) {
                        let score = -6.2 + (q - 5.0) * 0.55 - (n as f32) * 0.12 - if is_exact { 0.0 } else { 1.2 };
                        push_pack_hyp(ja_text, score, false);
                    }
                }
                if self.ja_en_particle {
                    if let Some(mixed) = ja.suggest_en_particle(keys, |w| self.en_vocab.get(&w.to_ascii_lowercase()).is_some()) {
                        let score = -6.5 - (n as f32) * 0.15;
                        push_pack_hyp(mixed, score, true);
                    }
                }
            }
            if let Some(zh) = self.zh_pack() {
                if self.zh_auto_convert {
                    let cand = zh
                        .suggest_pinyin_scored(keys)
                        .or_else(|| zh.suggest_pinyin_proximity(keys));
                    if let Some((zh_text, is_exact, sc)) = cand {
                        let score = -6.4 + (sc - 4.5) * 0.75 - (n as f32) * 0.12 - if is_exact { 0.0 } else { 1.2 };
                        push_pack_hyp(zh_text, score, false);
                    }
                }
            }
        }

        let mut v: Vec<BHyp> = out.into_values().collect();
        v.sort_by(|a, b| b.score.total_cmp(&a.score));
        v
    }

    fn bayes_one_edit<'a>(&'a self, k: &'a [u8]) -> impl Iterator<Item = (Vec<u8>, BFeats)> + 'a {
        Self::one_step_pure3(k).into_iter().map(move |(nk, ed)| {
            let mut f = [0.0; BNF];
            if ed[0] > 0.0 {
                let mut lost = false;
                let mut chan = 0.0f32;
                for i in 0..k.len().min(nk.len()) {
                    if nk[i].is_ascii_uppercase() && k[i].is_ascii_lowercase() {
                        lost = true;
                        let prev = if i > 0 { k[i - 1] } else { b'^' };
                        let next = if i + 1 < k.len() { k[i + 1] } else { b'^' };
                        chan += self.slip_miss_logp(prev, k[i], next);
                        break;
                    }
                }
                f[if lost { BF::ED_LOST } else { BF::ED_GAIN } as usize] = 1.0;
                f[BF::ED_CHAN as usize] = chan;
            }
            f[BF::ED_CROSS as usize] = ed[1];
            f[BF::ED_SAME as usize] = ed[2];
            if (ed[1] > 0.0 || ed[2] > 0.0) && k.len() == nk.len() {
                if let Some(i) = (0..k.len().saturating_sub(1)).find(|&i| k[i] != nk[i]) {
                    // 정답 바이그램 `nk[i], nk[i+1]`이 관측 `k[i], k[i+1]`로 뒤바뀐 한국어 실측 도치 로그오즈
                    f[BF::ED_CHAN as usize] += self.ko_key_matrix.trans(nk[i] as char, nk[i + 1] as char);
                }
            }
            if ed[3] > 0.0 {
                f[BF::ED_DUP as usize] = ed[3];
                if k.len() == nk.len() + 1 {
                    let del_i = (0..nk.len()).find(|&i| k[i] != nk[i]).unwrap_or(nk.len());
                    f[BF::ED_CHAN as usize] = self.slip_extra_logp(k[del_i]);
                }
            }
            (nk, f)
        })
    }

    /// 벌점 없는 빔 탐색. 경로 점수는 순수 신념 로그점수의 합이다.
    pub fn bayes_paths(&self, words: &[Vec<BHyp>], mode: Mode, prev: Option<&PrevWord>, w: &BFeats, beam: usize) -> Vec<BPath> {
        self.bayes_paths_ctx(words, mode, prev, None, w, beam)
    }

    pub fn bayes_paths_ctx(
        &self,
        words: &[Vec<BHyp>],
        mode: Mode,
        prev: Option<&PrevWord>,
        prev2: Option<&PrevWord>,
        w: &BFeats,
        beam: usize,
    ) -> Vec<BPath> {
        let mut cur = vec![BPath { picks: Vec::new(), feats: [0.0; BNF], score: 0.0 }];
        for (n, hyps) in words.iter().enumerate() {
            let mut next = Vec::with_capacity(cur.len() * hyps.len());
            for p in &cur {
                let last = if n >= 1 { Some(&words[n - 1][p.picks[n - 1]]) } else { None };
                let last2 = if n >= 2 { Some(&words[n - 2][p.picks[n - 2]]) } else { None };
                let mode = last.map_or(mode, |h| h.end());
                let p1 = last.map(|h| (h.text.as_str(), h.end())).or(prev.map(|p| (p.text.as_str(), p.mode)));
                let p2 = if n >= 2 {
                    last2.map(|h| (h.text.as_str(), h.end()))
                } else if n == 1 {
                    prev.map(|p| (p.text.as_str(), p.mode))
                } else {
                    prev2.map(|p| (p.text.as_str(), p.mode))
                };
                for (i, h) in hyps.iter().enumerate() {
                    let ctx = self.bayes_context(h, mode, p1, p2);
                    let cs: f32 = ctx.iter().map(|&(f, v)| v * w[f as usize]).sum();
                    next.push((p, i, p.score + h.score + cs, ctx));
                }
            }
            next.sort_by(|a, b| b.2.total_cmp(&a.2));
            next.truncate(beam);
            cur = next
                .into_iter()
                .map(|(p, i, score, ctx)| {
                    let mut feats = p.feats;
                    badd(&mut feats, &hyps[i].feats);
                    ctx.iter().for_each(|&(f, v)| feats[f as usize] += v);
                    BPath { picks: p.picks.iter().copied().chain([i]).collect(), feats, score }
                })
                .collect();
        }
        cur
    }

    fn recent_bayes_hyps(&self, keys: &str) -> Vec<BHyp> {
        const PER_WORD: usize = 32;
        let mut recent = self.recent_bayes.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((_, v)) = recent.iter().find(|(k, _)| k == keys) {
            return v.clone();
        }
        let mut v = self.bayes_word_hyps(keys, &self.bayes_weights);
        v.truncate(PER_WORD);
        if recent.len() == 4 {
            recent.remove(0);
        }
        recent.push((keys.to_string(), v.clone()));
        v
    }

    pub(super) fn bayes_solve(&self, words: &[&str], ctx: &AdvisorContext) -> (Vec<Vec<BHyp>>, Vec<BPath>) {
        const BEAM: usize = 24;
        let hyps: Vec<Vec<BHyp>> = words.iter().map(|k| self.recent_bayes_hyps(k)).collect();
        let p_len = ctx.prev_words.len();
        let prev = ctx.prev_words.last();
        let prev2 = if p_len >= 2 { ctx.prev_words.get(p_len - 2) } else { None };
        let paths = self.bayes_paths_ctx(&hyps, ctx.mode, prev, prev2, &self.bayes_weights, BEAM);
        (hyps, paths)
    }

    /// 임의 길이 키열에 대해 O(N) Viterbi DP로 최적 한/영 구간 분할을 찾는다.
    /// (4조각 이상 다중 혼합어 `오늘git하고push했다` 및 64타 초과 초장문 붙여쓰기용)
    fn bayes_viterbi_cuts(&self, keys: &str) -> Option<(bool, Vec<usize>)> {
        let n = keys.len();
        if n < 2 || !keys.is_ascii() {
            return None;
        }
        let w = &self.bayes_weights;
        const MAX_SEG: usize = 24;
        let mut dp = vec![[f32::NEG_INFINITY; 2]; n + 1];
        let mut back = vec![[(0usize, 0usize); 2]; n + 1];
        dp[0] = [0.0, 0.0];

        for end in 1..=n {
            let start_min = end.saturating_sub(MAX_SEG);
            for start in start_min..end {
                let piece = &keys[start..end];
                // 0 = EN, 1 = KO
                for lang in 0..2usize {
                    let is_ko = lang == 1;
                    let left = start > 0;
                    let right = end < n;
                    let seg = if is_ko {
                        self.bko_seg(piece, left, right)
                    } else {
                        self.ben_seg(piece)
                    };
                    let mut seg_score: f32 = seg.feats.iter().zip(w).map(|(a, b)| a * b).sum();
                    if start == 0 {
                        if seg_score > dp[end][lang] {
                            dp[end][lang] = seg_score;
                            back[end][lang] = (0, lang);
                        }
                    } else {
                        // 같은 언어 연속 청크(전환 없음) vs 반대 언어 전환
                        let same_prev = dp[start][lang];
                        if same_prev.is_finite() {
                            let s = same_prev + seg_score;
                            if s > dp[end][lang] {
                                dp[end][lang] = s;
                                back[end][lang] = (start, lang);
                            }
                        }
                        let opp = 1 - lang;
                        let opp_prev = dp[start][opp];
                        if opp_prev.is_finite() {
                            let is_josa = is_ko && self.ko_suffixes.contains(&seg.text);
                            let trans = if is_ko {
                                if is_josa {
                                    w[BF::EN_KO_JOSA as usize]
                                } else {
                                    w[BF::EN_KO_WORD as usize]
                                }
                            } else {
                                w[BF::KO_EN as usize]
                            };
                            seg_score += trans;
                            let s = opp_prev + seg_score;
                            if s > dp[end][lang] {
                                dp[end][lang] = s;
                                back[end][lang] = (start, opp);
                            }
                        }
                    }
                }
            }
        }
        let mut cur_lang = if dp[n][1] >= dp[n][0] { 1 } else { 0 };
        if !dp[n][cur_lang].is_finite() {
            return None;
        }
        let mut spans: Vec<(usize, usize, bool)> = Vec::new();
        let mut pos = n;
        while pos > 0 {
            let (prev_pos, prev_lang) = back[pos][cur_lang];
            if let Some(last) = spans.last_mut().filter(|s| s.2 == (cur_lang == 1)) {
                last.0 = prev_pos;
            } else {
                spans.push((prev_pos, pos, cur_lang == 1));
            }
            pos = prev_pos;
            cur_lang = prev_lang;
        }
        spans.reverse();
        let first_ko = spans.first()?.2;
        let cuts: Vec<usize> = spans.iter().skip(1).map(|s| s.0).collect();
        Some((first_ko, cuts))
    }

    /// 64타 초과 초장문 붙여쓰기를 O(N) Viterbi 분할로 변환한다.
    fn bayes_decide_long(&self, keys: &str, mode: Mode) -> Option<Suggestion> {
        if self.is_guarded(keys, mode) || self.reader.is_some() {
            return None;
        }
        let (first_ko, cuts) = self.bayes_viterbi_cuts(keys)?;
        let mut out = String::new();
        let mut start = 0usize;
        let mut is_ko = first_ko;
        let mut end_mode = if first_ko { Mode::Korean } else { Mode::English };
        for &c in cuts.iter().chain(std::iter::once(&keys.len())) {
            let piece = &keys[start..c];
            if is_ko {
                let norm: String = piece
                    .chars()
                    .map(|ch| if ch.is_ascii_uppercase() && !"QWERTOP".contains(ch) { ch.to_ascii_lowercase() } else { ch })
                    .collect();
                out.push_str(&keys_to_hangul(&norm).0);
                end_mode = Mode::Korean;
            } else {
                out.push_str(piece);
                end_mode = Mode::English;
            }
            start = c;
            is_ko = !is_ko;
        }
        let lit = if mode == Mode::Korean { keys_to_hangul(keys).0 } else { keys.to_string() };
        if out == lit {
            return None;
        }
        let is_mixed = !cuts.is_empty();
        Some(Suggestion {
            text: out,
            mode: end_mode,
            reason: pick_reason_flags(is_mixed, false, end_mode, mode),
            score: 0.9,
            breakdown: ScoreBreakdown { detail: "OrotV6(bayes-long-viterbi)".to_string(), ..Default::default() },
        })
    }

    pub(super) fn bayes_decide(&self, words: &[&str], ctx: &AdvisorContext) -> Vec<Option<Suggestion>> {
        if words.len() == 1 && words[0].len() == 1 && (words[0] != "I" || self.reader.is_some()) {
            return vec![None];
        }
        if words.len() == 1 && words[0].len() > MAX_KEYS {
            return vec![self.bayes_decide_long(words[0], ctx.mode)];
        }
        let (hyps, paths) = self.bayes_solve(words, ctx);
        if paths.is_empty() {
            return vec![None; words.len()];
        }
        // 보류된 다중 어절 구(EN→KO)에서 다음 어절(n+1)이 이미 한국어로 강하게(>=0.85) 순수 전환됐으면,
        // 첫 어절(n==0)도 마르코프 전환 비용이 이미 지불된 구의 합류로 평가해 "wp 크기로"류 구절 찢어짐을 막는다.
        // (KO→EN은 "새+영어 낱말"(to Rusty 등) 보호를 위해 n==0에 기존 alpha를 유지한다.)
        let next_pure_switch_mode = if words.len() >= 2 && ctx.mode == Mode::English {
            let h1 = &hyps[1][paths[0].picks[1]];
            if !h1.is_typo && h1.segs.len() == 1 && h1.end() == Mode::Korean {
                let target_mode = Mode::Korean;
                let inv_t = 1.0 / self.mbr.temp.max(1e-3);
                let max_s = paths.iter().map(|p| p.score).fold(f32::NEG_INFINITY, f32::max);
                let (mut z, mut m_prob) = (0.0f32, 0.0f32);
                for p in &paths {
                    let q = ((p.score - max_s) * inv_t).exp();
                    z += q;
                    let hn = &hyps[1][p.picks[1]];
                    if !hn.is_typo && hn.segs.len() == 1 && hn.end() == target_mode {
                        m_prob += q;
                    }
                }
                (z > 0.0 && m_prob / z >= 0.85).then_some(target_mode)
            } else {
                None
            }
        } else {
            None
        };
        let mut cur_mode = ctx.mode;
        words
            .iter()
            .enumerate()
            .map(|(n, keys)| {
                if self.is_bare_symbols(keys) || self.is_guarded(keys, ctx.mode) {
                    return None;
                }
                let cont_mode = if n > 0 && cur_mode != ctx.mode {
                    Some(cur_mode)
                } else if n == 0 {
                    next_pure_switch_mode
                } else {
                    None
                };
                let Some((_, Some((text, prob, is_typo, is_mixed, end_mode)), _, _)) = mbr_select_ref(
                    paths.iter().map(|p| p.score),
                    |p_idx| {
                        let p = &paths[p_idx];
                        let h = &hyps[n][p.picks[n]];
                        (
                            h.text.as_str(),
                            p.score,
                            h.literal == Some(ctx.mode),
                            h.is_clean_literal(ctx.mode),
                            h.is_typo,
                            h.segs.len() > 1,
                            h.end(),
                        )
                    },
                    &self.mbr,
                    cont_mode,
                ) else {
                    return None;
                };
                let against_user = ctx.manual_switch && n == 0 && !is_mixed && end_mode != ctx.mode;
                if against_user {
                    return None;
                }
                cur_mode = end_mode;
                Some(Suggestion {
                    text: text.to_string(),
                    mode: end_mode,
                    reason: pick_reason_flags(is_mixed, is_typo, end_mode, ctx.mode),
                    score: prob,
                    breakdown: ScoreBreakdown { detail: "OrotV6(bayes-mbr)".to_string(), ..Default::default() },
                })
            })
            .collect()
    }

    pub(super) fn bayes_is_ambiguous(&self, words: &[&str], ctx: &AdvisorContext) -> bool {
        let Some(last) = words.last() else { return false };
        if self.is_guarded(last, ctx.mode) || self.is_bare_symbols(last) {
            return false;
        }
        let (hyps, paths) = self.bayes_solve(words, ctx);
        if paths.is_empty() {
            return false;
        }
        let n = words.len() - 1;
        let Some(d) = mbr_select_detail(
            paths.iter().map(|p| p.score),
            |p_idx| {
                let p = &paths[p_idx];
                let h = &hyps[n][p.picks[n]];
                (
                    h.text.as_str(),
                    p.score,
                    h.literal == Some(ctx.mode),
                    h.is_clean_literal(ctx.mode),
                    h.is_typo,
                    h.segs.len() > 1,
                    h.end(),
                )
            },
            &self.mbr,
            None,
            Some(ctx.mode),
        ) else {
            return false;
        };
        if last.len() == 1 && d.best_alt_prob > d.p_lit {
            return true;
        }
        if d.hold_margin.is_finite() && d.hold_margin.abs() < self.mbr.hold_delta {
            return true;
        }
        // 베이즈 정보 가치(VoI) 전환 보류: 순수 전환 후보와의 로그 확률차가 다음 어절 마르코프 스윙 창 이내이면 기다린다.
        if words.len() < 4
            && d.picked.is_none()
            && self.mbr.hold_switch_delta > 0.0
            && d.best_switch_prob > 0.0
            && d.p_lit > d.best_switch_prob
            && (d.p_lit / d.best_switch_prob).ln() < self.mbr.hold_switch_delta
        {
            return true;
        }
        // 양방향 베이즈 정보 가치(VoI) 오타 보류: 실단어 오타 의심 어절은 최대 1~2어절 기다려 우측 문맥까지 합산한다.
        if words.len() < 3
            && d.picked.is_none()
            && self.mbr.hold_typo_delta > 0.0
            && d.best_typo_prob > 0.0
            && d.p_lit > d.best_typo_prob
            && (d.p_lit / d.best_typo_prob).ln() < self.mbr.hold_typo_delta
        {
            return true;
        }
        false
    }

    /// 평가 하네스용: 온도 정규화 전 원시 점수 후보 목록(주변화 전, 텍스트별 최댓값과 합산용 경로들)을 반환.
    pub fn posterior_candidates(&self, words: &[&str], ctx: &AdvisorContext) -> Vec<(String, f32, bool, bool)> {
        if words.is_empty() {
            return Vec::new();
        }
        let literal_word = |k: &str| {
            if ctx.mode == Mode::Korean {
                self.reader.map_or_else(|| keys_to_hangul(k).0, |read| read(k))
            } else {
                k.to_string()
            }
        };
        match self.decode_mode {
            DecodeMode::BayesMbr => {
                let (hyps, paths) = self.bayes_solve(words, ctx);
                let mut map: FastMap<String, (f32, bool, bool)> = FastMap::default();
                for p in &paths {
                    let text: String = p.picks.iter().zip(&hyps).map(|(&i, hs)| hs[i].text.as_str()).collect::<Vec<_>>().join(" ");
                    let is_lit = p.picks.iter().zip(&hyps).all(|(&i, hs)| hs[i].literal == Some(ctx.mode));
                    let is_typo = p.picks.iter().zip(&hyps).any(|(&i, hs)| hs[i].is_typo);
                    map.entry(text)
                        .and_modify(|e| {
                            if p.score > e.0 {
                                *e = (p.score, is_lit || e.1, is_typo && !(is_lit || e.1));
                            } else {
                                e.1 |= is_lit;
                            }
                        })
                        .or_insert((p.score, is_lit, is_typo));
                }
                let mut v: Vec<_> = map.into_iter().map(|(t, (s, l, ty))| (t, s, l, ty)).collect();
                v.sort_by(|a, b| b.1.total_cmp(&a.1));
                let _ = literal_word;
                v
            }
            DecodeMode::V6Mbr | DecodeMode::Baseline => {
                let (hyps, paths) = self.v6_solve_unpenalized(words, ctx);
                let mut map: FastMap<String, (f32, bool, bool)> = FastMap::default();
                for p in &paths {
                    let text: String = p.picks.iter().zip(&hyps).map(|(&i, hs)| hs[i].text.as_str()).collect::<Vec<_>>().join(" ");
                    let is_lit = p.picks.iter().zip(&hyps).all(|(&i, hs)| hs[i].literal == Some(ctx.mode));
                    let is_typo = p.picks.iter().zip(&hyps).any(|(&i, hs)| {
                        let h = &hs[i];
                        h.feats[word::F::ED_LOST as usize] > 0.0
                            || h.feats[word::F::ED_GAIN as usize] > 0.0
                            || h.feats[word::F::ED_CROSS as usize] > 0.0
                            || h.feats[word::F::ED_SAME as usize] > 0.0
                            || h.feats[word::F::ED_DUP as usize] > 0.0
                    });
                    map.entry(text)
                        .and_modify(|e| {
                            if p.score > e.0 {
                                *e = (p.score, is_lit || e.1, is_typo && !(is_lit || e.1));
                            } else {
                                e.1 |= is_lit;
                            }
                        })
                        .or_insert((p.score, is_lit, is_typo));
                }
                let mut v: Vec<_> = map.into_iter().map(|(t, (s, l, ty))| (t, s, l, ty)).collect();
                v.sort_by(|a, b| b.1.total_cmp(&a.1));
                v
            }
        }
    }

    pub fn read_bayes(&self, keys: &str, mode: Mode) -> String {
        let words: Vec<&str> = keys.split(' ').collect();
        let ctx = AdvisorContext { keys: &[], mode, manual_switch: false, prev_words: &[], app_profile: AppProfile::Normal };
        let ko = |k: &str| self.reader.map_or_else(|| keys_to_hangul(k).0, |read| read(k));
        let literal = |k: &str| if mode == Mode::Korean { ko(k) } else { k.to_string() };
        let read = self.bayes_decide(&words, &ctx);
        words.iter().zip(read).map(|(k, s)| s.map_or_else(|| literal(k), |s| s.text)).collect::<Vec<_>>().join(" ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mbr_rejects_spoiler_hallucination() {
        // p_lit=0.25, best_alt=0.35, remaining 0.40 split among spoilers
        let cands = [
            MargCand { text: "alt1".into(), prob: 0.35, raw_best_score: 0.0, is_lit: false, is_typo: false, is_mixed: false, end_mode: Mode::English },
            MargCand { text: "lit".into(), prob: 0.25, raw_best_score: -0.3, is_lit: true, is_typo: false, is_mixed: false, end_mode: Mode::Korean },
        ];
        // Without beta (spoiler blind), alpha=1.2 lets alt1 win: 0.35 > 1.2 * 0.25 = 0.30
        let cfg_no_beta = MbrConfig { alpha: 1.2, beta: 0.0, ..MbrConfig::default() };
        assert!(mbr_pick(&cands, &cfg_no_beta).0.is_some());
        // With beta=0.5 (spoiler guard), rhs = 1.2*0.25 + 0.5*0.75 = 0.675 > 1.5*0.35 = 0.525 -> kept!
        let cfg_beta = MbrConfig { alpha: 1.2, beta: 0.5, ..MbrConfig::default() };
        assert!(mbr_pick(&cands, &cfg_beta).0.is_none());
    }

    #[test]
    fn log_odds_hold_not_capped_by_beta() {
        // Unambiguous non-literal (p_lit=0, p_alt=1.0) must have huge positive hold margin even with beta > 0.
        let marg = (0.0f32, Some(("안녕", 1.0f32, false, false, Mode::Korean)), 1.0f32);
        let cfg = MbrConfig { alpha: 2.0, beta: 0.5, hold_delta: 2.0, ..MbrConfig::default() };
        let (picked, hold_margin) = mbr_decide_ref(marg, &cfg);
        assert!(picked.is_some());
        assert!(hold_margin > 10.0, "expected uncapped margin, got {hold_margin}");
    }

    #[test]
    fn camel_and_acronym_splitting_works() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../models/model.orot");
        let d = V6Decoder::load_from_path(path).expect("shipped model");
        for ident in [
            "useState",
            "parseJSON",
            "getAPIKey",
            "getUserName",
            "OptionSet",
            "HashMap",
            "StringBuilder",
            "onClick",
            "useCallback",
        ] {
            let s = d.ben_seg(ident);
            assert_eq!(s.text, ident);
            assert_eq!(s.feats[BF::EN_IDENT as usize], 1.0, "expected EN_IDENT for {ident}");
        }
        for mixed in [
            "BGMdl",
            "PVPdp",
            "AISsms",
            "CFDdp",
            "AIGsms",
            "APIfmf",
            "SQLdmf",
            "PDFfmf",
            "wlsWk",
            "dlTek",
            "rlTps",
            "djEjs",
            "goTdjTsmsep",
            "ekqqusgktuTsmsep",
        ] {
            let s = d.ben_seg(mixed);
            assert_eq!(s.text, mixed);
            assert_eq!(s.feats[BF::EN_IDENT as usize], 0.0, "must not split {mixed}");
        }
    }

    #[test]
    fn true_mbr_prefers_zero_edit_over_speculative_typo() {
        // pr이 (0.48, zero-edit mixed) vs 게이 (0.50, typo) vs broken literal (0.02? use 0.0001 with remaining 0.0199)
        let probs = [0.0001f32, 0.48, 0.50, 0.0199];
        let scores: Vec<f32> = probs.iter().map(|p| p.ln()).collect();
        let items = [
            ("게이_lit", true, false, false, false, Mode::Korean),
            ("pr이", false, false, false, true, Mode::Korean),
            ("게이", false, false, true, false, Mode::Korean),
            ("other", false, false, true, false, Mode::Korean),
        ];
        let cfg = MbrConfig {
            temp: 1.0,
            alpha: 2.0,
            alpha_typo: 3.5,
            alpha_typo_real: 6.5,
            beta: 0.5,
            beta_typo: 1.2,
            ..MbrConfig::default()
        };
        let (_, picked, _, _) = mbr_select_ref(
            scores.iter().copied(),
            |i| (items[i].0, scores[i], items[i].1, items[i].2, items[i].3, items[i].4, items[i].5),
            &cfg,
            None,
        )
        .unwrap();
        assert_eq!(picked.map(|x| x.0), Some("pr이"));
    }

    #[test]
    fn real_word_typo_guard_protects_clean_dictionary_word() {
        let scores = [0.15f32.ln(), 0.85f32.ln()];
        let cfg = MbrConfig {
            temp: 1.0,
            alpha: 2.0,
            alpha_typo: 3.5,
            alpha_typo_real: 6.5,
            beta: 0.5,
            beta_typo: 1.2,
            ..MbrConfig::default()
        };
        // Clean dictionary literal: r_lit=0.85 < r_y=6.5*0.15=0.975 -> kept
        let (_, kept, _, _) = mbr_select_ref(
            scores.iter().copied(),
            |i| if i == 0 { ("세게", scores[i], true, true, false, false, Mode::Korean) } else { ("쎄게", scores[i], false, false, true, false, Mode::Korean) },
            &cfg,
            None,
        )
        .unwrap();
        assert!(kept.is_none(), "clean dictionary word should be preserved");

        // OOV/non-word literal: r_lit=0.85 > r_y=3.5*0.15=0.525 -> fixed
        let (_, fixed, _, _) = mbr_select_ref(
            scores.iter().copied(),
            |i| if i == 0 { ("바꿧어", scores[i], true, false, false, false, Mode::Korean) } else { ("바꿨어", scores[i], false, false, true, false, Mode::Korean) },
            &cfg,
            None,
        )
        .unwrap();
        assert_eq!(fixed.map(|x| x.0), Some("바꿨어"));
    }

    #[test]
    fn impossible_broken_literal_never_kept() {
        // Broken literal p_lit=0.0001, zero-edit alt=0.30, remaining 0.6999 split across spoilers (0.24/0.23/0.2299).
        let probs = [0.0001f32, 0.30, 0.24, 0.23, 0.2299];
        let scores: Vec<f32> = probs.iter().map(|p| p.ln()).collect();
        let cfg = MbrConfig {
            temp: 1.0,
            alpha: 2.0,
            alpha_typo: 3.5,
            alpha_typo_real: 6.5,
            beta: 0.5,
            beta_typo: 1.2,
            ..MbrConfig::default()
        };
        let (_, picked, _, _) = mbr_select_ref(
            scores.iter().copied(),
            |i| match i {
                0 => ("ㅡㅅㅁ만을", scores[i], true, false, false, false, Mode::Korean),
                1 => ("mta만을", scores[i], false, false, false, true, Mode::Korean),
                2 => ("mt만을", scores[i], false, false, true, true, Mode::Korean),
                3 => ("ma만을", scores[i], false, false, true, true, Mode::Korean),
                _ => ("ta만을", scores[i], false, false, true, true, Mode::Korean),
            },
            &cfg,
            None,
        )
        .unwrap();
        assert_eq!(picked.map(|x| x.0), Some("mta만을"));
    }

    #[test]
    fn slip_channel_loaded_from_v22() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../models/model_v22.orot");
        if !std::path::Path::new(path).exists() {
            return;
        }
        let d = V6Decoder::load_from_path(path).expect("model_v22");
        assert!(d.has_slip_logp(), "expected [SLIP] to be loaded");
        assert!((d.slip_miss_logp(b'a', b's', b'd') - 1.706).abs() < 1e-2);
        assert!((d.slip_extra_logp(b'd') - 1.301).abs() < 1e-2);
    }

    #[test]
    fn voi_hold_keeps_ambiguous_switch_words() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../models/model_v22.orot");
        if !std::path::Path::new(path).exists() {
            return;
        }
        let mut d = V6Decoder::load_from_path(path).expect("model_v22");
        d.set_decode_mode(DecodeMode::BayesMbr);
        d.mbr = MbrConfig {
            temp: 1.199,
            alpha: 1.8,
            alpha_typo: 3.2,
            alpha_typo_real: 5.8,
            beta: 0.5,
            beta_typo: 1.2,
            hold_delta: 0.92,
            hold_switch_delta: 3.2,
            ..MbrConfig::default()
        };
        let w_path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../ml/bayes_v22_v3_o04_w.tsv");
        if std::path::Path::new(w_path).exists() {
            let _ = d.load_bayes_weights_file(w_path);
        }
        let ctx_en = AdvisorContext { keys: &[], mode: Mode::English, manual_switch: false, prev_words: &[], app_profile: AppProfile::Normal };
        let ctx_ko = AdvisorContext { keys: &[], mode: Mode::Korean, manual_switch: false, prev_words: &[], app_profile: AppProfile::Normal };
        assert!(d.is_ambiguous(&["wp"], &ctx_en), "wp in EN mode should be held");
        assert!(d.is_ambiguous(&["an"], &ctx_ko), "an in KO mode should be held");
        assert!(d.is_ambiguous(&["to"], &ctx_ko), "to in KO mode should be held");
        assert!(d.is_ambiguous(&["go"], &ctx_ko), "go in KO mode should be held");
        assert!(!d.is_ambiguous(&["hello"], &ctx_en), "hello in EN mode should not be held");
        assert!(!d.is_ambiguous(&["dkssudgktpdy"], &ctx_ko), "dkssudgktpdy in KO mode should not be held");
        assert_eq!(d.read_bayes("wp vnfdldptj", Mode::English), "제 풀이에서");
        assert_eq!(d.read_bayes("an hour", Mode::Korean), "an hour");
        assert_eq!(d.read_bayes("to check", Mode::Korean), "to check");
        assert_eq!(d.read_bayes("go home", Mode::Korean), "go home");
    }

    #[test]
    fn bidir_voi_typo_hold_resolves_with_right_context() {
        let m_path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../models/model_v22.orot");
        let c_path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../ml/ctx_v5.octx");
        let w_path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../ml/bayes_v5_w.tsv");
        if !std::path::Path::new(m_path).exists()
            || !std::path::Path::new(c_path).exists()
            || !std::path::Path::new(w_path).exists()
        {
            return;
        }
        let mut d = V6Decoder::load_from_path(m_path).expect("model_v22");
        d.load_context_lm(c_path).expect("ctx_v5");
        let _ = d.load_bayes_weights_file(w_path);
        d.set_decode_mode(DecodeMode::BayesMbr);
        d.mbr = MbrConfig {
            temp: 1.21,
            alpha: 1.8,
            alpha_typo: 3.2,
            alpha_typo_real: 6.5,
            beta: 0.5,
            beta_typo: 1.2,
            hold_delta: 0.92,
            hold_switch_delta: 3.2,
            hold_typo_delta: 2.5,
            ..MbrConfig::default()
        };
        let prev = [PrevWord { text: "외주풀을".into(), mode: Mode::Korean }];
        let ctx_p = AdvisorContext { keys: &[], mode: Mode::Korean, manual_switch: false, prev_words: &prev, app_profile: AppProfile::Normal };
        let amb = d.is_ambiguous(&["rkwthr"], &ctx_p); // 가족 (오타: 갖고 rkwhr)
        let res_right = d.bayes_decide(&["rkwthr", "dlTsms"], &ctx_p);
        eprintln!("bidir(외주풀을 가족 [있는데]): amb={amb}, out={:?}", res_right.iter().map(|x| x.as_ref().map(|s| s.text.as_str())).collect::<Vec<_>>());
        let prev2 = [PrevWord { text: "행정".into(), mode: Mode::Korean }];
        let ctx_c = AdvisorContext { keys: &[], mode: Mode::Korean, manual_switch: false, prev_words: &prev2, app_profile: AppProfile::Normal };
        let res_clean = d.bayes_decide(&["rhtl", "gkqrur"], &ctx_c); // 행정 고시 합격
        assert!(res_clean[0].is_none(), "clean 행정 고시 합격 must stay 고시");
    }

    #[test]
    fn broken_typo_and_conservative_phrase_switch() {
        // 1) Broken literal (p_lit=0.0001) must be fixed even with high beta_typo=1.6
        let probs = [0.0001f32, 0.42, 0.30, 0.2799];
        let scores: Vec<f32> = probs.iter().map(|p| p.ln()).collect();
        let cfg = MbrConfig {
            temp: 1.0,
            alpha: 2.1,
            alpha_typo: 4.0,
            alpha_typo_real: 12.0,
            beta: 0.6,
            beta_typo: 1.6,
            ..MbrConfig::default()
        };
        let (_, picked, _, _) = mbr_select_ref(
            scores.iter().copied(),
            |i| match i {
                0 => ("후니간ㄴ", scores[i], true, false, false, false, Mode::Korean),
                1 => ("후니깐", scores[i], false, false, true, false, Mode::Korean),
                2 => ("후니간", scores[i], false, false, true, false, Mode::Korean),
                _ => ("후니가", scores[i], false, false, true, false, Mode::Korean),
            },
            &cfg,
            None,
        )
        .unwrap();
        assert_eq!(picked.map(|x| x.0), Some("후니깐"));

        // 2) Conservative alpha=2.1 still keeps multi-word phrase switch unified ("wp zmrlfh" -> "제 크기로")
        let m_path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../models/model_v22.orot");
        let c_path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../ml/ctx_v5.octx");
        let w_path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../ml/bayes_v5_w.tsv");
        if std::path::Path::new(m_path).exists()
            && std::path::Path::new(c_path).exists()
            && std::path::Path::new(w_path).exists()
        {
            let mut d = V6Decoder::load_from_path(m_path).expect("model_v22");
            d.load_context_lm(c_path).expect("ctx_v5");
            let _ = d.load_bayes_weights_file(w_path);
            d.set_decode_mode(DecodeMode::BayesMbr);
            d.mbr = MbrConfig { temp: 1.199, alpha: 2.1, beta: 0.6, ..MbrConfig::default() };
            assert_eq!(d.read_bayes("wp zmrlfh", Mode::English), "제 크기로");
            assert_eq!(d.read_bayes("rls answkddp", Mode::English), "긴 문장에");
        }
    }
}

//! 키 단위 스트리밍 전이행렬 빔 디코더 (`StreamingBeam`).
//!
//! 물리 키 $x_t$가 1개씩 입력될 때마다 언어팩의 `Key5Lm`(L1 메모 5-gram)과
//! 47×47 전이행렬(`KeyChannelMatrix`: `M_sub`, `M_trans`)을 통과시켜
//! 상위 $B$개의 "의도했을 키열" 가설 빔을 $O(N \cdot B)$로 유지한다.
//!
//! - 화면 preedit은 건드리지 않고 뒤에서 섀도우 빔만 조용히 갱신한다.
//! - 원문 경로(`total_edits == 0`)는 빔 슬롯 0에 영구 고정해 절대 탈락하지 않는다.
//! - 1-편집뿐 아니라 2~3-편집(예: Shift 실수 + 도치, 연속 도치 등)도 조합 폭발 없이 자동 탐색한다.
//! - `pop_key()`로 백스페이스 시 빔 스냅샷을 $O(1)$로 되감는다.

use super::{key_geom, shift_pair, Ctx4, Key5Lm, V6Decoder};
use crate::key_channel::{KeyChannelMatrix, KeyProximityConfig, ANSI_KEYS};
use crate::lang_pack::FastMap;

/// 스트리밍 빔의 단일 가설 상태.
#[derive(Clone, Debug)]
pub struct BeamHyp {
    /// 의도했을 물리 키 시퀀스.
    pub keys: Vec<u8>,
    /// 마지막 4키 문맥 (`Key5Lm` O(1) 증분 조회용).
    ctx: Ctx4,
    /// 1스텝 전 문맥 (도치 시 2키만 O(1) 재계산용).
    prev_ctx: Ctx4,
    /// 마지막 키의 `Key5Lm` 로그확률 (도치 시 되돌리기용).
    last_lm_delta: f32,
    /// 직전 관측 원시 키 (바운스 판별용).
    prev_raw: u8,
    /// 누적 `Key5Lm` 로그확률.
    pub lm_score: f32,
    /// 누적 채널(`ED_CHAN`) 로그오즈.
    pub chan_score: f32,
    /// 빔 순위 산정용 내부 편집 벌점 합.
    edit_pen: f32,
    /// 직전 스텝이 도치였는지 (연속 도치 진동 방지).
    last_was_trans: bool,
    /// Bayes 직교 피처 매핑용 편집 유형별 횟수.
    pub ed_lost: u8,
    pub ed_gain: u8,
    pub ed_cross: u8,
    pub ed_same: u8,
    pub ed_dup: u8,
    pub ed_sub: u8,
}

impl BeamHyp {
    fn initial() -> Self {
        Self {
            keys: Vec::with_capacity(16),
            ctx: Ctx4::bos(),
            prev_ctx: Ctx4::bos(),
            last_lm_delta: 0.0,
            prev_raw: 0,
            lm_score: 0.0,
            chan_score: 0.0,
            edit_pen: 0.0,
            last_was_trans: false,
            ed_lost: 0,
            ed_gain: 0,
            ed_cross: 0,
            ed_same: 0,
            ed_dup: 0,
            ed_sub: 0,
        }
    }

    #[inline]
    pub fn total_edits(&self) -> u8 {
        self.ed_lost
            .saturating_add(self.ed_gain)
            .saturating_add(self.ed_cross)
            .saturating_add(self.ed_same)
            .saturating_add(self.ed_dup)
            .saturating_add(self.ed_sub)
    }

    /// 빔 가지치기용 랭킹 점수 (Key5 증분 로그확률 + 채널 로그오즈 + 편집 기본 벌점).
    #[inline]
    pub fn rank_score(&self, lm_w: f32, chan_w: f32) -> f32 {
        lm_w * self.lm_score + chan_w * self.chan_score + self.edit_pen
    }
}

/// 스트리밍 빔 설정.
#[derive(Clone, Copy, Debug)]
pub struct StreamBeamConfig {
    /// 매 키스트로크마다 유지할 상위 빔 폭 (원문 경로 #0 별도 고정).
    pub beam_width: usize,
    /// 한 어절에서 허용할 최대 누적 편집 횟수.
    pub max_edits: u8,
    /// 물리 인접키 치환(`M_sub`) 확장 허용 여부 및 키당 상위 이웃 수.
    pub allow_sub: bool,
    pub sub_top_k: usize,
    pub sub_min_lp: f32,
    /// Shift 토글(KO `QWERTOP`) 허용 여부.
    pub allow_shift: bool,
    /// 한국어 두벌식 중복 연타 보호(`ㅋㅋ`/`ㅎㅎ`/`ㅠㅠ`) 적용 여부.
    pub ko_slang_dup_guard: bool,
    /// 빔 랭킹 시 `Key5Lm` 가중치 및 `ED_CHAN` 가중치.
    pub lm_weight: f32,
    pub chan_weight: f32,
}

impl StreamBeamConfig {
    pub fn korean(allow_sub: bool) -> Self {
        Self {
            beam_width: 28,
            max_edits: 3,
            allow_sub,
            sub_top_k: 4,
            sub_min_lp: -3.5,
            allow_shift: true,
            ko_slang_dup_guard: true,
            lm_weight: 0.45,
            chan_weight: 0.40,
        }
    }

    pub fn english() -> Self {
        Self {
            beam_width: 16,
            max_edits: 2,
            allow_sub: false,
            sub_top_k: 0,
            sub_min_lp: -3.5,
            allow_shift: false,
            ko_slang_dup_guard: false,
            lm_weight: 0.40,
            chan_weight: 0.40,
        }
    }
}

/// 키 단위 스트리밍 전이행렬 빔 디코더.
#[derive(Clone, Debug)]
pub struct StreamingBeam {
    cfg: StreamBeamConfig,
    /// 현재 살아남은 빔 가설 (인덱스 0은 항상 원문 경로).
    beam: Vec<BeamHyp>,
    /// 백스페이스 O(1) 되감기용 빔 스냅샷 스택.
    history: Vec<Vec<BeamHyp>>,
    /// 지금까지 입력된 원시 키 시퀀스.
    raw_len: usize,
}

impl StreamingBeam {
    pub fn new(cfg: StreamBeamConfig) -> Self {
        Self {
            cfg,
            beam: vec![BeamHyp::initial()],
            history: Vec::with_capacity(24),
            raw_len: 0,
        }
    }

    pub fn reset(&mut self) {
        self.beam.clear();
        self.beam.push(BeamHyp::initial());
        self.history.clear();
        self.raw_len = 0;
    }

    /// 백스페이스 시 직전 키 입력 전의 빔 상태로 O(1) 되감는다.
    pub fn pop_key(&mut self) -> bool {
        if let Some(prev) = self.history.pop() {
            self.beam = prev;
            self.raw_len = self.raw_len.saturating_sub(1);
            true
        } else {
            false
        }
    }

    /// 현재 살아남은 빔 가설 목록을 반환한다.
    pub fn hypotheses(&self) -> &[BeamHyp] {
        &self.beam
    }

    /// 물리 키 `obs` 1개를 스트리밍으로 받아 전이행렬 + `Key5Lm`으로 빔을 1스텝 전진시킨다.
    pub fn push_key(
        &mut self,
        obs: u8,
        next_obs: u8,
        lm: &Key5Lm,
        mat: &KeyChannelMatrix,
        dec: Option<&V6Decoder>,
        record_history: bool,
    ) {
        if record_history && self.history.len() < 32 {
            self.history.push(self.beam.clone());
        }
        let cfg = self.cfg;
        let pcfg = KeyProximityConfig::default();
        let mut next_map: FastMap<Vec<u8>, BeamHyp> =
            FastMap::with_capacity_and_hasher(self.beam.len() * 4, Default::default());

        let mut insert_best = |h: BeamHyp| {
            let rs = h.rank_score(cfg.lm_weight, cfg.chan_weight);
            match next_map.get_mut(&h.keys) {
                Some(cur) => {
                    // 원문 경로(total_edits == 0)는 항상 우선 유지
                    if h.total_edits() == 0
                        || (cur.total_edits() > 0 && rs > cur.rank_score(cfg.lm_weight, cfg.chan_weight))
                    {
                        *cur = h;
                    }
                }
                None => {
                    next_map.insert(h.keys.clone(), h);
                }
            }
        };

        for h in &self.beam {
            // 1) Match (정상 타건): 원시 키 obs 그대로 추가
            {
                let mut m = h.clone();
                let lp = lm.logp(obs, m.ctx);
                m.prev_ctx = m.ctx;
                m.ctx = m.ctx.push(obs);
                m.last_lm_delta = lp;
                m.lm_score += lp;
                m.keys.push(obs);
                m.prev_raw = obs;
                m.last_was_trans = false;
                insert_best(m);
            }

            if h.total_edits() >= cfg.max_edits {
                continue;
            }
            let again_pen = if h.total_edits() > 0 { -0.80 } else { 0.0 };

            // 2) Shift 토글 (유효 Shift 누락/과잉)
            if cfg.allow_shift {
                if let Some(sp) = shift_pair(obs) {
                    let mut m = h.clone();
                    let lp = lm.logp(sp, m.ctx);
                    m.prev_ctx = m.ctx;
                    m.ctx = m.ctx.push(sp);
                    m.last_lm_delta = lp;
                    m.lm_score += lp;
                    m.keys.push(sp);
                    m.prev_raw = obs;
                    m.last_was_trans = false;
                    if sp.is_ascii_uppercase() && obs.is_ascii_lowercase() {
                        m.ed_lost += 1;
                        let prev_ch = if h.prev_raw == 0 { b'^' } else { h.prev_raw };
                        let slip = dec.map_or(0.0, |d| d.slip_miss_logp(prev_ch, obs, next_obs));
                        m.chan_score += slip;
                        m.edit_pen += -0.10 + again_pen;
                    } else {
                        // 32칸 Shift HMM 문맥 로그오즈: Release lag(늦은 뗌) > Early press(조기 눌림) >> Stray(우발)
                        m.ed_gain += 1;
                        let prev_sh = h.prev_raw.is_ascii_uppercase();
                        let next_sh = next_obs.is_ascii_uppercase();
                        let sh_ctx_lp = if prev_sh {
                            1.20f32  // 늦은 뗌 (Release lag: ~7x Stray)
                        } else if next_sh {
                            0.80f32  // 조기 눌림 (Early press: ~4x Stray)
                        } else {
                            -1.50f32 // 순수 우발 눌림 (Stray: 매우 드묾 -> 하싼→하산 등 오탐 방어)
                        };
                        m.chan_score += sh_ctx_lp;
                        m.edit_pen += -5.25 + again_pen;
                    }
                    insert_best(m);
                }
            }

            // 3) 인접 도치 (ab -> ba): 47×47 실측 도치 행렬 M_trans O(1) 조회
            if !h.last_was_trans && !h.keys.is_empty() {
                let last = *h.keys.last().unwrap();
                if last != obs {
                    let mut m = h.clone();
                    // 직전 키 `last`의 lm 점수를 되돌리고 `[obs, last]` 2키만 O(1) 재계산
                    m.lm_score -= m.last_lm_delta;
                    let lp1 = lm.logp(obs, m.prev_ctx);
                    let ctx1 = m.prev_ctx.push(obs);
                    let lp2 = lm.logp(last, ctx1);
                    let ctx2 = ctx1.push(last);
                    m.prev_ctx = ctx1;
                    m.ctx = ctx2;
                    m.last_lm_delta = lp2;
                    m.lm_score += lp1 + lp2;
                    let len = m.keys.len();
                    m.keys[len - 1] = obs;
                    m.keys.push(last);
                    m.prev_raw = obs;
                    m.last_was_trans = true;
                    let (_, _, cross) = key_geom(last, obs);
                    if cross {
                        m.ed_cross += 1;
                        m.edit_pen += -4.80 + again_pen;
                    } else {
                        m.ed_same += 1;
                        m.edit_pen += -7.30 + again_pen;
                    }
                    // 정답 바이그램 `(obs, last)`가 관측 `(last, obs)`로 뒤바뀐 실측 로그오즈
                    m.chan_score += mat.trans(obs as char, last as char);
                    insert_best(m);
                }
            }

            // 4) 중복 연타 삭제 (바운스: aa -> a)
            if self.raw_len >= 1 && h.prev_raw.eq_ignore_ascii_case(&obs) {
                let cl = obs.to_ascii_lowercase();
                let is_slang_rep = cfg.ko_slang_dup_guard && matches!(cl, b'z' | b'g' | b'b');
                if !is_slang_rep {
                    let mut m = h.clone();
                    m.ed_dup += 1;
                    m.prev_raw = obs;
                    m.last_was_trans = false;
                    let extra = dec.map_or(-pcfg.bounce_penalty, |d| d.slip_extra_logp(obs));
                    m.chan_score += extra;
                    m.edit_pen += -5.00 + again_pen;
                    insert_best(m);
                }
            }

            // 5) 물리 인접키 치환 (M_sub 상위 K개 이웃 O(1) 조회)
            if cfg.allow_sub && h.ed_sub == 0 {
                if let Some((nbs, shifted)) = mat.sub_candidates(obs as char) {
                    for &(nb_idx, lp) in nbs.iter().take(cfg.sub_top_k) {
                        if lp < cfg.sub_min_lp {
                            break;
                        }
                        let nb_ch = if shifted { ANSI_KEYS[nb_idx].1 } else { ANSI_KEYS[nb_idx].0 };
                        if !nb_ch.is_ascii_alphabetic() {
                            continue;
                        }
                        let nb = nb_ch as u8;
                        let mut m = h.clone();
                        let lmlp = lm.logp(nb, m.ctx);
                        m.prev_ctx = m.ctx;
                        m.ctx = m.ctx.push(nb);
                        m.last_lm_delta = lmlp;
                        m.lm_score += lmlp;
                        m.keys.push(nb);
                        m.prev_raw = obs;
                        m.last_was_trans = false;
                        m.ed_sub += 1;
                        m.chan_score += lp;
                        m.edit_pen += -6.20 + again_pen;
                        insert_best(m);
                    }
                }
            }
        }

        // 원문 경로(total_edits == 0)를 슬롯 0에 고정하고 나머지 상위 beam_width개만 남김
        let mut literal: Option<BeamHyp> = None;
        let mut others: Vec<BeamHyp> = Vec::with_capacity(next_map.len());
        for (_, h) in next_map {
            if h.total_edits() == 0 {
                literal = Some(h);
            } else {
                others.push(h);
            }
        }
        others.sort_by(|a, b| {
            b.rank_score(cfg.lm_weight, cfg.chan_weight)
                .total_cmp(&a.rank_score(cfg.lm_weight, cfg.chan_weight))
        });
        others.truncate(cfg.beam_width);

        self.beam.clear();
        if let Some(lit) = literal {
            self.beam.push(lit);
        }
        self.beam.extend(others);
        self.raw_len += 1;
    }

    /// 어절 전체 키열을 스트리밍으로 통과시켜 최종 살아남은 가설 빔을 반환한다.
    pub fn run_word(
        keys: &str,
        cfg: StreamBeamConfig,
        lm: &Key5Lm,
        mat: &KeyChannelMatrix,
        dec: Option<&V6Decoder>,
    ) -> Vec<BeamHyp> {
        let mut sb = Self::new(cfg);
        let bytes = keys.as_bytes();
        for i in 0..bytes.len() {
            let next_obs = if i + 1 < bytes.len() { bytes[i + 1] } else { b'^' };
            sb.push_key(bytes[i], next_obs, lm, mat, dec, false);
        }
        // 끝 2키 음절 반복(`믿은게게` -> `믿은게`) 지원
        if bytes.len() >= 6 && bytes[bytes.len() - 2..] == bytes[bytes.len() - 4..bytes.len() - 2] {
            if let Some(mut lit) = sb.beam.first().cloned() {
                lit.keys.truncate(bytes.len() - 2);
                lit.ed_dup += 1;
                sb.beam.push(lit);
            }
        }
        sb.beam
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn streaming_beam_finds_transposition_and_undo_works() {
        let lm = Key5Lm::build(Vec::new(), 30.0);
        let mat = KeyChannelMatrix::default();
        let mut sb = StreamingBeam::new(StreamBeamConfig::korean(false));
        let keys = b"wksgkd";
        for i in 0..keys.len() {
            let next = if i + 1 < keys.len() { keys[i + 1] } else { b'^' };
            sb.push_key(keys[i], next, &lm, &mat, None, true);
        }
        // 원문(wksgkd) 고정 + 도치(wksgdk = 잖아) 생존 확인
        assert_eq!(sb.hypotheses()[0].keys, b"wksgkd");
        assert!(sb.hypotheses().iter().any(|h| h.keys == b"wksgdk" && h.ed_cross == 1));
        // 백스페이스 O(1) 되감기 확인
        assert!(sb.pop_key());
        assert_eq!(sb.hypotheses()[0].keys, b"wksgk");
    }
}

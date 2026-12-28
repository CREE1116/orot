//! 자판 독립 물리 키보드 인접성 보정 채널 (`KeyProximityChannel`).
//!
//! - 언어 모델 P(y) (`ko.opack`, `en.opack`)와 완전히 직교하는 물리 노이즈 채널 P(x|y)만 담당한다.
//! - ANSI 엇갈림(stagger) 2D 좌표 (x, y) 기반 가우시안 공간 확률 모델을 사용하므로,
//!   두벌식·세벌식 390/최종·QWERTY·Colemak·Dvorak 등 모든 자판에 동일 공식으로 동작한다.
//! - 오탐 방지 3중 가드:
//!   1) 원문이 이미 사전에 등재된 정상 단어이거나 코드 식별자(숫자·대문자 혼용·기호)면 건드리지 않음.
//!   2) 교정 결과는 반드시 고빈도 사전 어휘여야 함 (OOV→OOV 추측 금지).
//!   3) 1위 후보가 원문 및 2위 후보 대비 충분한 사후 로그오즈 여유(ambiguity margin)를 가질 때만 채택.

use crate::hangul::keys_to_hangul;
use crate::v6::V6Decoder;

/// 키보드 타건 손 구분 (`Ambi`는 ANSI 엇갈림 경계 키 `b`: 두벌식 `ㅠ`는 오른손, 영문은 양손 혼용).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hand {
    Left,
    Right,
    Ambi,
}

/// 키보드 타건 손가락 구분.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Finger {
    Pinky,
    Ring,
    Middle,
    Index,
}

/// 물리 ANSI 키 개수 (47개).
pub const NUM_KEYS: usize = 47;

/// `KeyChannelMatrix` 바이너리 매직.
pub const KCM_MAGIC: &[u8; 4] = b"KCM1";

/// 물리 ANSI 키보드의 (x, y) 좌표, Shift 쌍, 표준 터치타이핑 (Hand, Finger).
/// (unshifted, shifted, x, y, hand, finger)
pub(crate) const ANSI_KEYS: &[(char, char, f32, f32, Hand, Finger); NUM_KEYS] = &[
    // Row 0 (stagger 0.0)
    ('`', '~', 0.0, 0.0, Hand::Left, Finger::Pinky),
    ('1', '!', 1.0, 0.0, Hand::Left, Finger::Pinky),
    ('2', '@', 2.0, 0.0, Hand::Left, Finger::Ring),
    ('3', '#', 3.0, 0.0, Hand::Left, Finger::Middle),
    ('4', '$', 4.0, 0.0, Hand::Left, Finger::Index),
    ('5', '%', 5.0, 0.0, Hand::Left, Finger::Index),
    ('6', '^', 6.0, 0.0, Hand::Right, Finger::Index),
    ('7', '&', 7.0, 0.0, Hand::Right, Finger::Index),
    ('8', '*', 8.0, 0.0, Hand::Right, Finger::Middle),
    ('9', '(', 9.0, 0.0, Hand::Right, Finger::Ring),
    ('0', ')', 10.0, 0.0, Hand::Right, Finger::Pinky),
    ('-', '_', 11.0, 0.0, Hand::Right, Finger::Pinky),
    ('=', '+', 12.0, 0.0, Hand::Right, Finger::Pinky),
    // Row 1 (stagger 1.5)
    ('q', 'Q', 1.5, 1.0, Hand::Left, Finger::Pinky),
    ('w', 'W', 2.5, 1.0, Hand::Left, Finger::Ring),
    ('e', 'E', 3.5, 1.0, Hand::Left, Finger::Middle),
    ('r', 'R', 4.5, 1.0, Hand::Left, Finger::Index),
    ('t', 'T', 5.5, 1.0, Hand::Left, Finger::Index),
    ('y', 'Y', 6.5, 1.0, Hand::Right, Finger::Index),
    ('u', 'U', 7.5, 1.0, Hand::Right, Finger::Index),
    ('i', 'I', 8.5, 1.0, Hand::Right, Finger::Middle),
    ('o', 'O', 9.5, 1.0, Hand::Right, Finger::Ring),
    ('p', 'P', 10.5, 1.0, Hand::Right, Finger::Pinky),
    ('[', '{', 11.5, 1.0, Hand::Right, Finger::Pinky),
    (']', '}', 12.5, 1.0, Hand::Right, Finger::Pinky),
    ('\\', '|', 13.5, 1.0, Hand::Right, Finger::Pinky),
    // Row 2 (stagger 1.75)
    ('a', 'A', 1.75, 2.0, Hand::Left, Finger::Pinky),
    ('s', 'S', 2.75, 2.0, Hand::Left, Finger::Ring),
    ('d', 'D', 3.75, 2.0, Hand::Left, Finger::Middle),
    ('f', 'F', 4.75, 2.0, Hand::Left, Finger::Index),
    ('g', 'G', 5.75, 2.0, Hand::Left, Finger::Index),
    ('h', 'H', 6.75, 2.0, Hand::Right, Finger::Index),
    ('j', 'J', 7.75, 2.0, Hand::Right, Finger::Index),
    ('k', 'K', 8.75, 2.0, Hand::Right, Finger::Middle),
    ('l', 'L', 9.75, 2.0, Hand::Right, Finger::Ring),
    (';', ':', 10.75, 2.0, Hand::Right, Finger::Pinky),
    ('\'', '"', 11.75, 2.0, Hand::Right, Finger::Pinky),
    // Row 3 (stagger 2.25)
    ('z', 'Z', 2.25, 3.0, Hand::Left, Finger::Pinky),
    ('x', 'X', 3.25, 3.0, Hand::Left, Finger::Ring),
    ('c', 'C', 4.25, 3.0, Hand::Left, Finger::Middle),
    ('v', 'V', 5.25, 3.0, Hand::Left, Finger::Index),
    ('b', 'B', 6.25, 3.0, Hand::Ambi, Finger::Index),
    ('n', 'N', 7.25, 3.0, Hand::Right, Finger::Index),
    ('m', 'M', 8.25, 3.0, Hand::Right, Finger::Index),
    (',', '<', 9.25, 3.0, Hand::Right, Finger::Middle),
    ('.', '>', 10.25, 3.0, Hand::Right, Finger::Ring),
    ('/', '?', 11.25, 3.0, Hand::Right, Finger::Pinky),
];

/// 물리 키보드 생체역학(양손·8손가락 + 연속 가우시안) 채널 하이퍼파라미터.
#[derive(Clone, Copy, Debug)]
pub struct KeyProximityConfig {
    /// 가우시안 표준편차 (키 너비 단위). 기본 0.75 (d=1.0 -> -0.89, d=2.0 -> -3.56, d=3.0 -> -8.00).
    pub sigma: f32,
    /// 연속 가우시안 분포의 탐색 반경 (키 너비 단위). 기본 100.0 (전체 키보드 연속 분포).
    pub max_dist: f32,
    /// 다른 손 키로의 치환(예: `g(ㅎ)↔h(ㅗ)`, `t(ㅅ)↔y(ㅛ)`) 추가 로그우도 벌점.
    /// 실측(`splits/train.jsonl` 8만 문장): `g↔h`는 같은 손 인접쌍 대비 4.6배 드묾 (`ln 4.6 ≈ 1.53`).
    pub diff_hand_sub_penalty: f32,
    /// 편집 후보 생성 시 치환 로그우도 하한 (이보다 극단적으로 낮은 비현실적 치환은 가지치기).
    pub min_sub_logp: f32,
    /// 같은 물리 키에서 Shift 상태만 뒤바뀐 실수의 로그우도 벌점.
    pub shift_penalty: f32,
    /// 다른 손 교차 도치(`hand(a) ≠ hand(b)`, 실측 93.7%)의 로그우도 벌점.
    pub transpose_diff_hand: f32,
    /// 같은 손 · 다른 손가락 도치(롤오버, 실측 4.8%)의 로그우도 벌점.
    pub transpose_same_hand: f32,
    /// 같은 손가락 도치(실측 1.4%)의 로그우도 벌점.
    pub transpose_same_finger: f32,
    /// 같은 키를 한 번 더 누른 중복(바운스) 실수의 로그우도 벌점.
    pub bounce_penalty: f32,
    /// 쳐야 할 키 1개가 빠진 누락 실수의 로그우도 벌점.
    pub omission_penalty: f32,
    /// 1위 후보가 2위 후보보다 최소 이만큼 높아야 모호하지 않은 교정으로 채택.
    pub ambiguity_margin: f32,
}

impl Default for KeyProximityConfig {
    fn default() -> Self {
        Self {
            sigma: 0.75,
            max_dist: 100.0,
            diff_hand_sub_penalty: 1.55,
            min_sub_logp: -8.5,
            shift_penalty: 1.6,
            transpose_diff_hand: 1.2,
            transpose_same_hand: 2.5,
            transpose_same_finger: 3.8,
            bounce_penalty: 1.5,
            omission_penalty: 2.2,
            ambiguity_margin: 1.0,
        }
    }
}

/// ASCII 문자 `c`의 47키 테이블 인덱스 (`0..47`)를 O(1)로 반환한다.
#[inline]
pub fn key_idx(c: char) -> Option<usize> {
    const TABLE: [u8; 128] = {
        let mut t = [255u8; 128];
        let mut i = 0;
        while i < NUM_KEYS {
            let (lo, hi, _, _, _, _) = ANSI_KEYS[i];
            t[lo as usize] = i as u8;
            t[hi as usize] = i as u8;
            i += 1;
        }
        t
    };
    let b = c as u32;
    if b < 128 {
        let idx = TABLE[b as usize];
        if idx != 255 {
            return Some(idx as usize);
        }
    }
    None
}

/// 47×47 물리 키 치환·도치 실측 전이행렬 (17.6 KB, L1 캐시 상주, O(1) 조회).
///
/// - `sub_logp[a * 47 + b]`: 정답 키 `a`를 `b`로 잘못 칠 조건부 로그오즈 (물리 사전분포 P0 스무딩).
/// - `trans_logp[a * 47 + b]`: 정답 키 쌍 `ab`가 `ba`로 뒤바뀔 조건부 로그오즈 (평균 교차-손 도치=0.0 기준).
/// - `top_sub[a]`: 키 `a`에서 치환 확률이 높은 상위 이웃 `(key_idx, logp)` 사전 정렬 캐시 (가지치기 완료).
#[derive(Clone, Debug)]
pub struct KeyChannelMatrix {
    pub sub_logp: Vec<f32>,
    pub trans_logp: Vec<f32>,
    top_sub: Vec<Vec<(usize, f32)>>,
    pub empirical: bool,
}

impl Default for KeyChannelMatrix {
    fn default() -> Self {
        Self::from_prior(&KeyProximityConfig::default())
    }
}

impl KeyChannelMatrix {
    /// 물리 좌표·양손 사전분포 P0만으로 기본 47×47 행렬을 초기화한다.
    pub fn from_prior(cfg: &KeyProximityConfig) -> Self {
        Self::from_prior_with_b_hand(cfg, Hand::Ambi)
    }

    /// 영문 QWERTY 표준 터치타이핑(`b` = 왼손 검지) 기준 47×47 사전분포 행렬을 초기화한다.
    pub fn from_prior_en(cfg: &KeyProximityConfig) -> Self {
        Self::from_prior_with_b_hand(cfg, Hand::Left)
    }

    fn from_prior_with_b_hand(cfg: &KeyProximityConfig, b_hand: Hand) -> Self {
        let mut sub_logp = vec![-12.0f32; NUM_KEYS * NUM_KEYS];
        let mut trans_logp = vec![0.0f32; NUM_KEYS * NUM_KEYS];
        let inv_2s2 = 1.0 / (2.0 * cfg.sigma * cfg.sigma);
        let eff_hand = |idx: usize| -> Hand {
            let h = ANSI_KEYS[idx].4;
            if h == Hand::Ambi { b_hand } else { h }
        };
        for a in 0..NUM_KEYS {
            let (_, _, ax, ay, _, af) = ANSI_KEYS[a];
            let ah = eff_hand(a);
            for b in 0..NUM_KEYS {
                if a == b {
                    sub_logp[a * NUM_KEYS + b] = 0.0;
                    trans_logp[a * NUM_KEYS + b] = -6.0;
                    continue;
                }
                let (_, _, bx, by, _, bf) = ANSI_KEYS[b];
                let bh = eff_hand(b);
                let d2 = (ax - bx) * (ax - bx) + (ay - by) * (ay - by);
                let diff_hand = matches!((ah, bh), (Hand::Left, Hand::Right) | (Hand::Right, Hand::Left));
                let same_f = af == bf && !diff_hand;
                sub_logp[a * NUM_KEYS + b] =
                    (-d2 * inv_2s2 - if diff_hand { cfg.diff_hand_sub_penalty } else { 0.0 }).clamp(-12.0, 4.0);
                // 평균 교차-손 도치를 0.0으로 중심화 (같은 손 -1.3, 같은 손가락 -2.6)
                trans_logp[a * NUM_KEYS + b] = if diff_hand {
                    0.0
                } else if same_f {
                    -2.6
                } else {
                    -1.3
                };
            }
        }
        let top_sub = Self::build_top_sub(&sub_logp, cfg.min_sub_logp);
        Self { sub_logp, trans_logp, top_sub, empirical: false }
    }

    /// 코퍼스 실측 빈도로부터 경험적 베이즈(Empirical Bayes) 47×47 치환·도치 전이행렬을 학습한다.
    ///
    /// - `key_cnt[a]`: 정답 텍스트에서 키 `a`가 등장한 총 횟수
    /// - `sub_cnt[a * 47 + b]`: 정답 키 `a`를 `b`로 치환 오타 낸 횟수
    /// - `bigram_cnt[a * 47 + b]`: 정답 텍스트에서 연속 키 쌍 `ab`가 등장한 총 횟수
    /// - `trans_cnt[a * 47 + b]`: 정답 키 쌍 `ab`를 `ba`로 도치 오타 낸 횟수
    pub fn from_counts(
        key_cnt: &[f64; NUM_KEYS],
        sub_cnt: &[f64],
        bigram_cnt: &[f64],
        trans_cnt: &[f64],
    ) -> Self {
        let cfg = KeyProximityConfig::default();
        let inv_2s2 = 1.0 / (2.0 * cfg.sigma * cfg.sigma);
        let mut sub_logp = vec![-12.0f32; NUM_KEYS * NUM_KEYS];
        let mut trans_logp = vec![0.0f32; NUM_KEYS * NUM_KEYS];

        // 1) 치환 행렬: 조건부 치환율 P(b|a) = (sub_cnt + k * P0) / (key_cnt + k)
        let total_keys: f64 = key_cnt.iter().sum::<f64>().max(1.0);
        let total_subs: f64 = sub_cnt.iter().sum::<f64>().max(1.0);
        let base_sub_rate = (total_subs / total_keys).clamp(1e-5, 0.05);
        let ref_sub = (base_sub_rate * 0.12).max(1e-7); // 평균 인접 치환 기준점
        let kappa_sub = 2000.0f64;

        for a in 0..NUM_KEYS {
            let (_, _, ax, ay, ah, _) = ANSI_KEYS[a];
            let mut raw_w = [0.0f64; NUM_KEYS];
            let mut sum_w = 0.0f64;
            for b in 0..NUM_KEYS {
                if a == b {
                    continue;
                }
                let (_, _, bx, by, bh, _) = ANSI_KEYS[b];
                let d2 = ((ax - bx) * (ax - bx) + (ay - by) * (ay - by)) as f64;
                let diff_hand = matches!((ah, bh), (Hand::Left, Hand::Right) | (Hand::Right, Hand::Left));
                let w = (-d2 * inv_2s2 as f64 - if diff_hand { cfg.diff_hand_sub_penalty as f64 } else { 0.0 }).exp();
                raw_w[b] = w;
                sum_w += w;
            }
            let denom = key_cnt[a] + kappa_sub;
            for b in 0..NUM_KEYS {
                if a == b {
                    sub_logp[a * NUM_KEYS + b] = 0.0;
                    continue;
                }
                let p0 = base_sub_rate * (raw_w[b] / sum_w.max(1e-12));
                let p = (sub_cnt[a * NUM_KEYS + b] + kappa_sub * p0) / denom;
                sub_logp[a * NUM_KEYS + b] = ((p / ref_sub).max(1e-6).ln() as f32).clamp(-12.0, 4.0);
            }
        }

        // 2) 도치 행렬: 조건부 도치율 P(ab->ba | ab) = (trans_cnt + k * P0) / (bigram_cnt + k)
        let mut cross_bg = 0.0f64;
        let mut cross_tr = 0.0f64;
        for a in 0..NUM_KEYS {
            let ah = ANSI_KEYS[a].4;
            for b in 0..NUM_KEYS {
                if a == b {
                    continue;
                }
                let bh = ANSI_KEYS[b].4;
                if matches!((ah, bh), (Hand::Left, Hand::Right) | (Hand::Right, Hand::Left)) {
                    cross_bg += bigram_cnt[a * NUM_KEYS + b];
                    cross_tr += trans_cnt[a * NUM_KEYS + b];
                }
            }
        }
        let base_cross_rate = (cross_tr / cross_bg.max(1.0)).clamp(1e-5, 0.05);
        let kappa_trans = 500.0f64;

        for a in 0..NUM_KEYS {
            let (_, _, _, _, ah, af) = ANSI_KEYS[a];
            for b in 0..NUM_KEYS {
                if a == b {
                    trans_logp[a * NUM_KEYS + b] = -6.0;
                    continue;
                }
                let (_, _, _, _, bh, bf) = ANSI_KEYS[b];
                let diff_hand = matches!((ah, bh), (Hand::Left, Hand::Right) | (Hand::Right, Hand::Left));
                let same_f = af == bf && !diff_hand;
                let p0 = base_cross_rate * if diff_hand { 1.0 } else if same_f { 0.05 } else { 0.25 };
                let idx = a * NUM_KEYS + b;
                let p = (trans_cnt[idx] + kappa_trans * p0) / (bigram_cnt[idx] + kappa_trans);
                // 평균 교차-손 도치율 대비 로그오즈 (평균=0.0, d+k 등 고빈도 도치>0, 희귀 도치<0)
                trans_logp[idx] = ((p / base_cross_rate).max(1e-4).ln() as f32).clamp(-5.0, 3.5);
            }
        }

        let top_sub = Self::build_top_sub(&sub_logp, cfg.min_sub_logp);
        Self { sub_logp, trans_logp, top_sub, empirical: true }
    }

    fn build_top_sub(sub_logp: &[f32], min_lp: f32) -> Vec<Vec<(usize, f32)>> {
        // top_sub[obs] = 정답 키 `intended`가 관측 키 `obs`로 잘못 쳐질 확률이 높은 후보 목록
        (0..NUM_KEYS)
            .map(|obs| {
                let mut v: Vec<(usize, f32)> = (0..NUM_KEYS)
                    .filter(|&intended| intended != obs)
                    .map(|intended| (intended, sub_logp[intended * NUM_KEYS + obs]))
                    .filter(|&(_, lp)| lp >= min_lp)
                    .collect();
                v.sort_by(|x, y| y.1.total_cmp(&x.1));
                v
            })
            .collect()
    }

    /// O(1) 치환 로그오즈 조회 (정답 `intended` -> 관측 `observed`).
    #[inline]
    pub fn sub(&self, intended: char, observed: char) -> f32 {
        match (key_idx(intended), key_idx(observed)) {
            (Some(a), Some(b)) => self.sub_logp[a * NUM_KEYS + b],
            _ => -12.0,
        }
    }

    /// O(1) 도치 로그오즈 조회 (정답 `ab` -> 관측 `ba`).
    #[inline]
    pub fn trans(&self, intended_a: char, intended_b: char) -> f32 {
        match (key_idx(intended_a), key_idx(intended_b)) {
            (Some(a), Some(b)) => self.trans_logp[a * NUM_KEYS + b],
            _ => -2.0,
        }
    }

    /// O(1) 사전 정렬·가지치기된 치환 이웃 `(키 문자, 로그오즈)` 조회.
    /// 주의: `observed`가 관측된 키일 때, `intended -> observed` 확률이 높은 정답 키 후보를 찾는다.
    #[inline]
    pub fn sub_candidates(&self, observed: char) -> Option<(&[(usize, f32)], bool)> {
        let idx = key_idx(observed)?;
        let shifted = ANSI_KEYS[idx].1 == observed;
        Some((&self.top_sub[idx], shifted))
    }

    /// 바이너리 직렬화 (`KCM1` 4B + sub 8.8KB + trans 8.8KB = 17,676B).
    pub fn to_bytes(&self) -> Vec<u8> {
        let n = NUM_KEYS * NUM_KEYS;
        let mut buf = Vec::with_capacity(4 + n * 8);
        buf.extend_from_slice(KCM_MAGIC);
        for &v in &self.sub_logp[..n] {
            buf.extend_from_slice(&v.to_le_bytes());
        }
        for &v in &self.trans_logp[..n] {
            buf.extend_from_slice(&v.to_le_bytes());
        }
        buf
    }

    /// 바이너리 역직렬화.
    pub fn from_bytes(data: &[u8]) -> Option<Self> {
        let n = NUM_KEYS * NUM_KEYS;
        let need = 4 + n * 8;
        if data.len() < need || &data[..4] != KCM_MAGIC {
            return None;
        }
        let mut sub_logp = Vec::with_capacity(n);
        let mut trans_logp = Vec::with_capacity(n);
        let mut at = 4;
        for _ in 0..n {
            sub_logp.push(f32::from_le_bytes(data[at..at + 4].try_into().ok()?));
            at += 4;
        }
        for _ in 0..n {
            trans_logp.push(f32::from_le_bytes(data[at..at + 4].try_into().ok()?));
            at += 4;
        }
        let cfg = KeyProximityConfig::default();
        let top_sub = Self::build_top_sub(&sub_logp, cfg.min_sub_logp);
        Some(Self { sub_logp, trans_logp, top_sub, empirical: true })
    }
}

/// ASCII 문자 c의 물리 좌표 (x, y, shifted, partner_char)를 반환한다.
#[inline]
pub fn key_coord(c: char) -> Option<(f32, f32, bool, char)> {
    for &(lo, hi, x, y, _, _) in ANSI_KEYS {
        if c == lo {
            return Some((x, y, false, hi));
        }
        if c == hi {
            return Some((x, y, true, lo));
        }
    }
    None
}

/// ASCII 문자 c의 타건 손과 손가락을 반환한다.
#[inline]
pub fn key_biomech(c: char) -> Option<(Hand, Finger)> {
    for &(lo, hi, _, _, hand, finger) in ANSI_KEYS {
        if c == lo || c == hi {
            return Some((hand, finger));
        }
    }
    None
}

/// 두 물리 키가 서로 다른 손(Left vs Right)인지 판별한다 (`Ambi` 키는 양손 모두와 같은 손으로 취급).
#[inline]
pub fn hands_differ(a: char, b: char) -> bool {
    match (key_biomech(a), key_biomech(b)) {
        (Some((Hand::Left, _)), Some((Hand::Right, _)))
        | (Some((Hand::Right, _)), Some((Hand::Left, _))) => true,
        _ => false,
    }
}

/// 두 물리 키가 같은 손의 같은 손가락으로 쳐지는지 판별한다.
#[inline]
pub fn same_finger(a: char, b: char) -> bool {
    match (key_biomech(a), key_biomech(b)) {
        (Some((ha, fa)), Some((hb, fb))) => {
            fa == fb && !matches!((ha, hb), (Hand::Left, Hand::Right) | (Hand::Right, Hand::Left))
        }
        _ => false,
    }
}

/// 연속 두 물리 키 도치(`ab -> ba`)의 생체역학 로그우도를 반환한다.
/// 다른 손 교차 도치(93.7%) > 같은 손 다른 손가락(4.8%) > 같은 손가락(1.4%).
#[inline]
pub fn transpose_logp(a: char, b: char, cfg: &KeyProximityConfig) -> f32 {
    if hands_differ(a, b) {
        -cfg.transpose_diff_hand
    } else if same_finger(a, b) {
        -cfg.transpose_same_finger
    } else {
        -cfg.transpose_same_hand
    }
}

/// 두 물리 키 사이의 유클리드 거리.
#[inline]
pub fn physical_distance(a: char, b: char) -> Option<f32> {
    let (ax, ay, _, _) = key_coord(a)?;
    let (bx, by, _, _) = key_coord(b)?;
    let dx = ax - bx;
    let dy = ay - by;
    Some((dx * dx + dy * dy).sqrt())
}

/// 물리 키 `c`의 치환 이웃 `(이웃 문자, 생체역학 로그우도)` 목록을 반환한다 (동일 Shift 상태).
pub fn physical_neighbors(c: char, cfg: &KeyProximityConfig) -> Vec<(char, f32)> {
    let Some((cx, cy, shifted, _)) = key_coord(c) else {
        return Vec::new();
    };
    let c_hand = key_biomech(c).map(|(h, _)| h);
    let inv_2s2 = 1.0 / (2.0 * cfg.sigma * cfg.sigma);
    let max_d2 = cfg.max_dist * cfg.max_dist;
    let mut out = Vec::with_capacity(ANSI_KEYS.len());
    for &(lo, hi, x, y, hand, _) in ANSI_KEYS {
        let cand = if shifted { hi } else { lo };
        if cand == c {
            continue;
        }
        let dx = cx - x;
        let dy = cy - y;
        let d2 = dx * dx + dy * dy;
        if d2 > 0.0 && d2 <= max_d2 {
            let diff_hand = matches!(
                (c_hand, hand),
                (Some(Hand::Left), Hand::Right) | (Some(Hand::Right), Hand::Left)
            );
            let lp = -d2 * inv_2s2 - if diff_hand { cfg.diff_hand_sub_penalty } else { 0.0 };
            out.push((cand, lp));
        }
    }
    // 생체역학적으로 확률이 높은 키 순으로 정렬
    out.sort_by(|a, b| b.1.total_cmp(&a.1));
    out
}

/// 물리 키열 `raw`에서 1-편집 후보를 실측 47×47 전이행렬(`KeyChannelMatrix`)로 O(1) 생성한다.
pub fn generate_physical_edits_with_matrix(
    raw: &str,
    mat: &KeyChannelMatrix,
    cfg: &KeyProximityConfig,
    allow_shift_flip: bool,
    allow_transpose: bool,
    ascii_letters_only: bool,
) -> Vec<(String, f32)> {
    let bytes = raw.as_bytes();
    let n = bytes.len();
    if n < 2 {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(n * 8);
    let mut buf = Vec::with_capacity(n);

    // 1) 치환 후보 (O(1) 사전 정렬 이웃 조회 + Shift 반전)
    for i in 0..n {
        let c = bytes[i] as char;
        if let Some((nbs, shifted)) = mat.sub_candidates(c) {
            for &(nb_idx, lp) in nbs {
                if lp < cfg.min_sub_logp {
                    break;
                }
                let nb = if shifted { ANSI_KEYS[nb_idx].1 } else { ANSI_KEYS[nb_idx].0 };
                if ascii_letters_only && !nb.is_ascii_alphabetic() {
                    continue;
                }
                buf.clear();
                buf.extend_from_slice(&bytes[..i]);
                buf.push(nb as u8);
                buf.extend_from_slice(&bytes[i + 1..]);
                if let Ok(s) = std::str::from_utf8(&buf) {
                    out.push((s.to_string(), lp));
                }
            }
        }
        if allow_shift_flip {
            if let Some((_, _, _, partner)) = key_coord(c) {
                if !ascii_letters_only || partner.is_ascii_alphabetic() {
                    buf.clear();
                    buf.extend_from_slice(&bytes[..i]);
                    buf.push(partner as u8);
                    buf.extend_from_slice(&bytes[i + 1..]);
                    if let Ok(s) = std::str::from_utf8(&buf) {
                        out.push((s.to_string(), -cfg.shift_penalty));
                    }
                }
            }
        }
    }

    // 2) 도치 후보 (ab -> ba): 정답 `bytes[i+1], bytes[i]`가 `bytes[i], bytes[i+1]`로 뒤바뀐 O(1) 조회
    if allow_transpose {
        for i in 0..n - 1 {
            if bytes[i] == bytes[i + 1] {
                continue;
            }
            let lp = mat.trans(bytes[i + 1] as char, bytes[i] as char) - cfg.transpose_diff_hand;
            buf.clear();
            buf.extend_from_slice(bytes);
            buf.swap(i, i + 1);
            if let Ok(s) = std::str::from_utf8(&buf) {
                out.push((s.to_string(), lp));
            }
        }
    }

    // 3) 같은 키 중복(바운스) 삭제 (aa -> a)
    for i in 0..n - 1 {
        if bytes[i] == bytes[i + 1] {
            buf.clear();
            buf.extend_from_slice(&bytes[..i]);
            buf.extend_from_slice(&bytes[i + 1..]);
            if let Ok(s) = std::str::from_utf8(&buf) {
                out.push((s.to_string(), -cfg.bounce_penalty));
            }
        }
    }

    out
}

/// 물리 키열 `raw`에서 1-편집(물리 인접키 치환, Shift 반전, 인접 도치) 후보 `(키열, 물리_로그우도)`를 생성한다.
pub fn generate_physical_edits(
    raw: &str,
    cfg: &KeyProximityConfig,
    allow_shift_flip: bool,
    allow_transpose: bool,
    ascii_letters_only: bool,
) -> Vec<(String, f32)> {
    let bytes = raw.as_bytes();
    let n = bytes.len();
    if n < 2 {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(n * 6);
    let mut buf = Vec::with_capacity(n);

    // 1) 물리 인접키 치환 (및 동일 키 Shift 반전) — 극저확률 원거리 치환은 가지치기
    for i in 0..n {
        let c = bytes[i] as char;
        for (nb, lp) in physical_neighbors(c, cfg) {
            if lp < cfg.min_sub_logp {
                break;
            }
            if ascii_letters_only && !nb.is_ascii_alphabetic() {
                continue;
            }
            buf.clear();
            buf.extend_from_slice(&bytes[..i]);
            buf.push(nb as u8);
            buf.extend_from_slice(&bytes[i + 1..]);
            if let Ok(s) = std::str::from_utf8(&buf) {
                out.push((s.to_string(), lp));
            }
        }
        if allow_shift_flip {
            if let Some((_, _, _, partner)) = key_coord(c) {
                if !ascii_letters_only || partner.is_ascii_alphabetic() {
                    buf.clear();
                    buf.extend_from_slice(&bytes[..i]);
                    buf.push(partner as u8);
                    buf.extend_from_slice(&bytes[i + 1..]);
                    if let Ok(s) = std::str::from_utf8(&buf) {
                        out.push((s.to_string(), -cfg.shift_penalty));
                    }
                }
            }
        }
    }

    // 2) 연속 두 물리 키 도치 (ab -> ba): 양손 교차 > 같은 손 다른 손가락 > 같은 손가락
    if allow_transpose {
        for i in 0..n - 1 {
            if bytes[i] == bytes[i + 1] {
                continue;
            }
            let lp = transpose_logp(bytes[i] as char, bytes[i + 1] as char, cfg);
            buf.clear();
            buf.extend_from_slice(bytes);
            buf.swap(i, i + 1);
            if let Ok(s) = std::str::from_utf8(&buf) {
                out.push((s.to_string(), lp));
            }
        }
    }

    // 3) 같은 키 중복(바운스) 삭제 (aa -> a)
    for i in 0..n - 1 {
        if bytes[i] == bytes[i + 1] {
            buf.clear();
            buf.extend_from_slice(&bytes[..i]);
            buf.extend_from_slice(&bytes[i + 1..]);
            if let Ok(s) = std::str::from_utf8(&buf) {
                out.push((s.to_string(), -cfg.bounce_penalty));
            }
        }
    }

    out
}

/// 1키 누락 복원 후보 `(키열, 물리_로그우도)`를 생성한다.
///
/// - `positions`: 삽입을 시도할 바이트 위치 목록 (`None`이면 `0..=raw.len()` 전체).
/// - `alphabet`: 삽입할 후보 ASCII 문자 목록 (예: 영문 `a..=z`, 두벌식 자모 키).
pub fn generate_omission_edits(
    raw: &str,
    cfg: &KeyProximityConfig,
    positions: Option<&[usize]>,
    alphabet: &[u8],
) -> Vec<(String, f32)> {
    let bytes = raw.as_bytes();
    let n = bytes.len();
    if n < 2 || n >= 24 {
        return Vec::new();
    }
    let all_pos: Vec<usize>;
    let pos_slice: &[usize] = match positions {
        Some(p) => p,
        None => {
            all_pos = (0..=n).collect();
            &all_pos
        }
    };
    let mut out = Vec::with_capacity(pos_slice.len() * alphabet.len());
    let mut buf = Vec::with_capacity(n + 1);
    let lp = -cfg.omission_penalty;
    for &pos in pos_slice {
        if pos > n {
            continue;
        }
        for &ch in alphabet {
            buf.clear();
            buf.extend_from_slice(&bytes[..pos]);
            buf.push(ch);
            buf.extend_from_slice(&bytes[pos..]);
            if let Ok(s) = std::str::from_utf8(&buf) {
                out.push((s.to_string(), lp));
            }
        }
    }
    out
}

/// 보정 제안 결과.
#[derive(Clone, Debug, PartialEq)]
pub struct ProximitySuggestion {
    pub text: String,
    pub fixed_keys: String,
    pub score: f32,
    pub phys_lp: f32,
    pub vocab_lp: f32,
}

/// 한국어(두벌식 또는 세벌식) 물리 키열에 대해 인접키/Shift/도치 보정 후보를 평가한다.
///
/// - `compose_fn`: 물리 키열을 한글 문자열로 변환하는 자판 함수 (`None`이면 두벌식 `keys_to_hangul`).
/// - 원문이 이미 사전에 있거나 형태소(어간+조사)로 해석되면 `None`을 반환해 정상어 오탐을 원천 차단한다.
pub fn suggest_ko_proximity(
    dec: &V6Decoder,
    raw_keys: &str,
    compose_fn: Option<fn(&str) -> (String, usize)>,
    cfg: &KeyProximityConfig,
    min_vocab_lp: f32,
) -> Option<ProximitySuggestion> {
    if raw_keys.len() < 3 || raw_keys.len() > 24 {
        return None;
    }
    let is_dubeol = compose_fn.is_none();
    let decode = |k: &str| -> (String, usize) {
        if let Some(f) = compose_fn {
            f(k)
        } else {
            let (t, v) = keys_to_hangul(k);
            (t, v.len())
        }
    };

    let (raw_text, raw_broken) = decode(raw_keys);
    // 정상 한글 사전어(또는 형태소 어간+조사)면 절대 건드리지 않음
    if raw_broken == 0 && dec.ko_known_logp(&raw_text).is_some() {
        return None;
    }

    // 두벌식: 알파벳 키만 치환, 세벌식: 숫자·기호 열도 자모이므로 전체 ANSI 키 치환 + Shift 반전 허용
    let edits = generate_physical_edits(raw_keys, cfg, !is_dubeol, true, is_dubeol);
    let mut best: Option<ProximitySuggestion> = None;
    let mut second_score = f32::NEG_INFINITY;

    for (cand_keys, phys_lp) in edits {
        let (cand_text, broken) = decode(&cand_keys);
        if broken > 0 || cand_text == raw_text || cand_text.is_empty() {
            continue;
        }
        // 반드시 한글 완성형만 포함하고 사전에 등재된 고빈도 어휘여야 함
        if !cand_text.chars().all(|c| ('가'..='힣').contains(&c)) {
            continue;
        }
        let Some(vocab_lp) = dec.ko_known_logp(&cand_text) else {
            continue;
        };
        if vocab_lp < min_vocab_lp {
            continue;
        }
        let score = vocab_lp + phys_lp;
        if let Some(ref cur) = best {
            if cur.text == cand_text {
                if score > cur.score {
                    best = Some(ProximitySuggestion { text: cand_text, fixed_keys: cand_keys, score, phys_lp, vocab_lp });
                }
                continue;
            }
            if score > cur.score {
                second_score = cur.score;
                best = Some(ProximitySuggestion { text: cand_text, fixed_keys: cand_keys, score, phys_lp, vocab_lp });
            } else if score > second_score {
                second_score = score;
            }
        } else {
            best = Some(ProximitySuggestion { text: cand_text, fixed_keys: cand_keys, score, phys_lp, vocab_lp });
        }
    }

    let winner = best?;
    // 1위와 2위 격차가 작으면(모호하면) 보정하지 않음
    if second_score.is_finite() && (winner.score - second_score) < cfg.ambiguity_margin {
        return None;
    }
    // 원문이 깨진 자모가 없는 OOV일 때는 훨씬 보수적인 기준을 요구 (신조어·고유명사 보호)
    if raw_broken == 0 && winner.vocab_lp < min_vocab_lp + 2.5 {
        return None;
    }
    Some(winner)
}

/// 영문(QWERTY / Colemak / Dvorak) 물리 키열에 대해 인접키/도치 보정 후보를 평가한다.
///
/// - `map_char_fn`: 물리 QWERTY 문자를 활성 영문 자판 문자로 변환하는 함수.
/// - 5글자 미만(짧은 변수명·약어), 대문자 혼용(camelCase), 숫자·기호 포함, 사전 등재 단어는 건드리지 않는다.
pub fn suggest_en_proximity(
    dec: &V6Decoder,
    raw_phys_keys: &str,
    map_char_fn: fn(char) -> char,
    cfg: &KeyProximityConfig,
    min_vocab_lp: f32,
) -> Option<ProximitySuggestion> {
    if raw_phys_keys.len() < 5 || raw_phys_keys.len() > 24 {
        return None;
    }
    let raw_word: String = raw_phys_keys.chars().map(map_char_fn).collect();
    if !raw_word.bytes().all(|b| b.is_ascii_lowercase()) {
        return None;
    }
    if dec.en_known_logp(&raw_word).is_some() {
        return None;
    }

    // 물리 키열에서 1-편집을 생성한 뒤 영문 자판 매핑을 적용
    let edits = generate_physical_edits(raw_phys_keys, cfg, false, true, false);
    let mut best: Option<ProximitySuggestion> = None;
    let mut second_score = f32::NEG_INFINITY;

    for (cand_phys, phys_lp) in edits {
        let cand_word: String = cand_phys.chars().map(map_char_fn).collect();
        if cand_word == raw_word || !cand_word.bytes().all(|b| b.is_ascii_lowercase()) {
            continue;
        }
        let Some(vocab_lp) = dec.en_known_logp(&cand_word) else {
            continue;
        };
        if vocab_lp < min_vocab_lp {
            continue;
        }
        let score = vocab_lp + phys_lp;
        if let Some(ref cur) = best {
            if cur.text == cand_word {
                if score > cur.score {
                    best = Some(ProximitySuggestion { text: cand_word, fixed_keys: cand_phys, score, phys_lp, vocab_lp });
                }
                continue;
            }
            if score > cur.score {
                second_score = cur.score;
                best = Some(ProximitySuggestion { text: cand_word, fixed_keys: cand_phys, score, phys_lp, vocab_lp });
            } else if score > second_score {
                second_score = score;
            }
        } else {
            best = Some(ProximitySuggestion { text: cand_word, fixed_keys: cand_phys, score, phys_lp, vocab_lp });
        }
    }

    let winner = best?;
    if second_score.is_finite() && (winner.score - second_score) < cfg.ambiguity_margin {
        return None;
    }
    Some(winner)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn physical_neighbors_match_ansi_stagger() {
        let cfg = KeyProximityConfig::default();
        let nbs = physical_neighbors('f', &cfg);
        // 전체 키보드 연속 분포: 가까운 키가 먼 키보다 항상 높은 로그우도를 가진다
        assert!(nbs.len() >= 40);
        let lp_of = |ch: char| nbs.iter().find(|(c, _)| *c == ch).unwrap().1;
        assert!(lp_of('g') > lp_of('r')); // 같은 행 인접(d=1.0) > 대각선 인접(d≈1.03)
        assert!(lp_of('r') > lp_of('h')); // 1칸 대각선 > 2칸 같은 행(d=2.0)
        assert!(lp_of('h') > lp_of('p')); // 2칸 > 반대편 손(d≈5.8)
        let d_same = physical_distance('f', 'g').unwrap();
        let d_diag = physical_distance('f', 'r').unwrap();
        assert!((d_same - 1.0).abs() < 1e-3);
        assert!(d_diag > 1.0 && d_diag < 1.2);

        // 양손 생체역학 검증: 물리 거리가 같은 1.0u라도 f(ㄹ)↔g(ㅎ) > g(ㅎ)↔h(ㅗ)
        let nbs_g = physical_neighbors('g', &cfg);
        let lp_g = |ch: char| nbs_g.iter().find(|(c, _)| *c == ch).unwrap().1;
        assert!(lp_g('f') > lp_g('h') + 1.0);
        // 도치(순서 바뀜)는 반대로 다른 손(g↔h) > 같은 손 다른 손가락(d↔f) > 같은 손가락(f↔g)
        assert!(transpose_logp('g', 'h', &cfg) > transpose_logp('d', 'f', &cfg));
        assert!(transpose_logp('d', 'f', &cfg) > transpose_logp('f', 'g', &cfg));
    }
}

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

/// 물리 ANSI 키보드의 (x, y) 좌표 및 Shift 쌍.
/// (unshifted, shifted, x, y)
const ANSI_KEYS: &[(char, char, f32, f32)] = &[
    // Row 0 (stagger 0.0)
    ('`', '~', 0.0, 0.0), ('1', '!', 1.0, 0.0), ('2', '@', 2.0, 0.0), ('3', '#', 3.0, 0.0),
    ('4', '$', 4.0, 0.0), ('5', '%', 5.0, 0.0), ('6', '^', 6.0, 0.0), ('7', '&', 7.0, 0.0),
    ('8', '*', 8.0, 0.0), ('9', '(', 9.0, 0.0), ('0', ')', 10.0, 0.0), ('-', '_', 11.0, 0.0),
    ('=', '+', 12.0, 0.0),
    // Row 1 (stagger 1.5)
    ('q', 'Q', 1.5, 1.0), ('w', 'W', 2.5, 1.0), ('e', 'E', 3.5, 1.0), ('r', 'R', 4.5, 1.0),
    ('t', 'T', 5.5, 1.0), ('y', 'Y', 6.5, 1.0), ('u', 'U', 7.5, 1.0), ('i', 'I', 8.5, 1.0),
    ('o', 'O', 9.5, 1.0), ('p', 'P', 10.5, 1.0), ('[', '{', 11.5, 1.0), (']', '}', 12.5, 1.0),
    ('\\', '|', 13.5, 1.0),
    // Row 2 (stagger 1.75)
    ('a', 'A', 1.75, 2.0), ('s', 'S', 2.75, 2.0), ('d', 'D', 3.75, 2.0), ('f', 'F', 4.75, 2.0),
    ('g', 'G', 5.75, 2.0), ('h', 'H', 6.75, 2.0), ('j', 'J', 7.75, 2.0), ('k', 'K', 8.75, 2.0),
    ('l', 'L', 9.75, 2.0), (';', ':', 10.75, 2.0), ('\'', '"', 11.75, 2.0),
    // Row 3 (stagger 2.25)
    ('z', 'Z', 2.25, 3.0), ('x', 'X', 3.25, 3.0), ('c', 'C', 4.25, 3.0), ('v', 'V', 5.25, 3.0),
    ('b', 'B', 6.25, 3.0), ('n', 'N', 7.25, 3.0), ('m', 'M', 8.25, 3.0), (',', '<', 9.25, 3.0),
    ('.', '>', 10.25, 3.0), ('/', '?', 11.25, 3.0),
];

/// 물리 키보드 인접성 채널 하이퍼파라미터.
#[derive(Clone, Copy, Debug)]
pub struct KeyProximityConfig {
    /// 가우시안 표준편차 (키 너비 단위). 기본 0.75 (d=1.0 -> -0.89, d=2.0 -> -3.56, d=3.0 -> -8.00).
    pub sigma: f32,
    /// 연속 가우시안 분포의 탐색 반경 (키 너비 단위). 기본 100.0 (하드 컷오프 없이 전체 키보드 연속 분포).
    pub max_dist: f32,
    /// 같은 물리 키에서 Shift 상태만 뒤바뀐 실수의 로그우도 벌점.
    pub shift_penalty: f32,
    /// 연속 두 물리 키의 순서가 뒤바뀐(도치) 실수의 로그우도 벌점.
    pub transpose_penalty: f32,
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
            shift_penalty: 1.6,
            transpose_penalty: 1.8,
            bounce_penalty: 1.5,
            omission_penalty: 2.2,
            ambiguity_margin: 1.0,
        }
    }
}

/// ASCII 문자 c의 물리 좌표 (x, y, shifted, partner_char)를 반환한다.
#[inline]
pub fn key_coord(c: char) -> Option<(f32, f32, bool, char)> {
    for &(lo, hi, x, y) in ANSI_KEYS {
        if c == lo {
            return Some((x, y, false, hi));
        }
        if c == hi {
            return Some((x, y, true, lo));
        }
    }
    None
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

/// 물리 키 `c`의 인접키 `(이웃 문자, 로그우도)` 목록을 반환한다 (동일 Shift 상태).
pub fn physical_neighbors(c: char, cfg: &KeyProximityConfig) -> Vec<(char, f32)> {
    let Some((cx, cy, shifted, _)) = key_coord(c) else {
        return Vec::new();
    };
    let inv_2s2 = 1.0 / (2.0 * cfg.sigma * cfg.sigma);
    let max_d2 = cfg.max_dist * cfg.max_dist;
    let mut out = Vec::with_capacity(ANSI_KEYS.len());
    for &(lo, hi, x, y) in ANSI_KEYS {
        let cand = if shifted { hi } else { lo };
        if cand == c {
            continue;
        }
        let dx = cx - x;
        let dy = cy - y;
        let d2 = dx * dx + dy * dy;
        if d2 > 0.0 && d2 <= max_d2 {
            out.push((cand, -d2 * inv_2s2));
        }
    }
    // 물리적으로 가까운 키(높은 로그우도) 순으로 정렬
    out.sort_by(|a, b| b.1.total_cmp(&a.1));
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

    // 1) 물리 인접키 치환 (및 동일 키 Shift 반전)
    for i in 0..n {
        let c = bytes[i] as char;
        for (nb, lp) in physical_neighbors(c, cfg) {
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

    // 2) 연속 두 물리 키 도치 (ab -> ba)
    if allow_transpose {
        for i in 0..n - 1 {
            if bytes[i] == bytes[i + 1] {
                continue;
            }
            buf.clear();
            buf.extend_from_slice(bytes);
            buf.swap(i, i + 1);
            if let Ok(s) = std::str::from_utf8(&buf) {
                out.push((s.to_string(), -cfg.transpose_penalty));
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
    }
}

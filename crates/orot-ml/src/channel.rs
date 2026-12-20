//! 파라메트릭 물리 타이핑 오타 채널 (Parametric Physical Noisy Channel).
//!
//! - 거리·같은 행·같은 손가락·같은 손으로 매개변수화된 인접 키 혼동 확률
//! - (연산, Δt 버킷, 손 패턴) 조건부 채널 로그확률

use std::collections::HashMap;

pub const KO_CONSONANT_KEYS: &[u8] = b"qwertasdfgzxcv";
pub const KO_VOWEL_KEYS: &[u8] = b"yuiophjklbnm";
pub const KO_COMMON_JONG_KEYS: &[u8] = b"rsdfaqtwg";

#[derive(Debug, Clone, Copy)]
struct KeyMeta {
    x: f32,
    y: f32,
    row: u8,
    right_hand: bool,
    finger: u8,
}

fn key_meta(b: u8) -> Option<KeyMeta> {
    Some(match b.to_ascii_lowercase() {
        b'q' => KeyMeta { x: 0.0, y: 0.0, row: 0, right_hand: false, finger: 0 },
        b'w' => KeyMeta { x: 1.0, y: 0.0, row: 0, right_hand: false, finger: 1 },
        b'e' => KeyMeta { x: 2.0, y: 0.0, row: 0, right_hand: false, finger: 2 },
        b'r' => KeyMeta { x: 3.0, y: 0.0, row: 0, right_hand: false, finger: 3 },
        b't' => KeyMeta { x: 4.0, y: 0.0, row: 0, right_hand: false, finger: 3 },
        b'y' => KeyMeta { x: 5.0, y: 0.0, row: 0, right_hand: true, finger: 4 },
        b'u' => KeyMeta { x: 6.0, y: 0.0, row: 0, right_hand: true, finger: 4 },
        b'i' => KeyMeta { x: 7.0, y: 0.0, row: 0, right_hand: true, finger: 5 },
        b'o' => KeyMeta { x: 8.0, y: 0.0, row: 0, right_hand: true, finger: 6 },
        b'p' => KeyMeta { x: 9.0, y: 0.0, row: 0, right_hand: true, finger: 7 },
        b'a' => KeyMeta { x: 0.25, y: 1.0, row: 1, right_hand: false, finger: 0 },
        b's' => KeyMeta { x: 1.25, y: 1.0, row: 1, right_hand: false, finger: 1 },
        b'd' => KeyMeta { x: 2.25, y: 1.0, row: 1, right_hand: false, finger: 2 },
        b'f' => KeyMeta { x: 3.25, y: 1.0, row: 1, right_hand: false, finger: 3 },
        b'g' => KeyMeta { x: 4.25, y: 1.0, row: 1, right_hand: false, finger: 3 },
        b'h' => KeyMeta { x: 5.25, y: 1.0, row: 1, right_hand: true, finger: 4 },
        b'j' => KeyMeta { x: 6.25, y: 1.0, row: 1, right_hand: true, finger: 4 },
        b'k' => KeyMeta { x: 7.25, y: 1.0, row: 1, right_hand: true, finger: 5 },
        b'l' => KeyMeta { x: 8.25, y: 1.0, row: 1, right_hand: true, finger: 6 },
        b'z' => KeyMeta { x: 0.75, y: 2.0, row: 2, right_hand: false, finger: 0 },
        b'x' => KeyMeta { x: 1.75, y: 2.0, row: 2, right_hand: false, finger: 1 },
        b'c' => KeyMeta { x: 2.75, y: 2.0, row: 2, right_hand: false, finger: 2 },
        b'v' => KeyMeta { x: 3.75, y: 2.0, row: 2, right_hand: false, finger: 3 },
        b'b' => KeyMeta { x: 4.75, y: 2.0, row: 2, right_hand: false, finger: 3 },
        b'n' => KeyMeta { x: 5.75, y: 2.0, row: 2, right_hand: true, finger: 4 },
        b'm' => KeyMeta { x: 6.75, y: 2.0, row: 2, right_hand: true, finger: 4 },
        _ => return None,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DtBucket {
    None,
    Fast,
    Mid,
    Slow,
}

impl DtBucket {
    pub fn from_ms(dt_ms: Option<u32>) -> Self {
        match dt_ms {
            None => DtBucket::None,
            Some(ms) if ms < 65 => DtBucket::Fast,
            Some(ms) if ms < 160 => DtBucket::Mid,
            Some(_) => DtBucket::Slow,
        }
    }
}

pub struct ParametricChannel {
    op_shift_miss: f32,
    op_shift_extra: f32,
    op_adj_sub: f32,
    op_trans: f32,
    op_del: f32,
    op_ins: f32,
    op_dtap: f32,
    /// 각 소문자 키(0..26)에 대한 상위 인접 키 (emit_key, sub_delta_logp)
    neighbors: [Vec<(u8, f32)>; 26],
}

impl ParametricChannel {
    pub fn new(op_logp: &HashMap<String, f32>, adj_sub_logp: &HashMap<(u8, u8), f32>) -> Self {
        let mut neighbors: [Vec<(u8, f32)>; 26] = std::array::from_fn(|_| Vec::new());
        for i in 0..26u8 {
            let k1 = b'a' + i;
            let Some(m1) = key_meta(k1) else { continue };
            let mut list = Vec::new();
            for j in 0..26u8 {
                if i == j {
                    continue;
                }
                let k2 = b'a' + j;
                let Some(m2) = key_meta(k2) else { continue };
                let d = (m1.x - m2.x).hypot(m1.y - m2.y);
                if d <= 1.55 {
                    let mut param_lp = -1.2 * d;
                    if m1.row == m2.row {
                        param_lp += 0.45;
                    }
                    if m1.finger == m2.finger {
                        param_lp += 0.55;
                    }
                    if m1.right_hand == m2.right_hand {
                        param_lp += 0.25;
                    }
                    let lp = if let Some(&emp) = adj_sub_logp.get(&(k2, k1)) {
                        0.5 * emp + 0.5 * param_lp
                    } else {
                        param_lp - 0.5
                    };
                    list.push((k2, lp));
                }
            }
            list.sort_by(|a, b| b.1.total_cmp(&a.1));
            list.truncate(5);
            neighbors[i as usize] = list;
        }

        Self {
            op_shift_miss: op_logp.get("shift_miss").copied().unwrap_or(-5.2),
            op_shift_extra: op_logp.get("shift_extra").copied().unwrap_or(-8.8),
            op_adj_sub: op_logp.get("adjacent_sub").copied().unwrap_or(-5.0),
            op_trans: op_logp.get("transposition").copied().unwrap_or(-6.7),
            op_del: op_logp.get("insert_1key").copied().unwrap_or(-6.0),
            op_ins: op_logp.get("delete_1key").copied().unwrap_or(-4.8),
            op_dtap: op_logp.get("double_tap").copied().unwrap_or(-7.2),
            neighbors,
        }
    }

    pub fn neighbors_of(&self, obs_ch: u8) -> &[(u8, f32)] {
        let low = obs_ch.to_ascii_lowercase();
        if (b'a'..=b'z').contains(&low) {
            &self.neighbors[(low - b'a') as usize]
        } else {
            &[]
        }
    }

    pub fn shift_cost(&self, obs_ch: u8, dt_ms: Option<u32>) -> f32 {
        let mut base = if obs_ch.is_ascii_lowercase() {
            self.op_shift_miss
        } else {
            self.op_shift_extra
        };
        match DtBucket::from_ms(dt_ms) {
            DtBucket::Fast => base += 0.35,
            DtBucket::Slow => base -= 0.40,
            _ => {}
        }
        base
    }

    pub fn sub_cost(&self, delta_lp: f32) -> f32 {
        self.op_adj_sub + delta_lp
    }

    pub fn transpose_cost(&self, obs_a: u8, obs_b: u8, dt_ms: Option<u32>) -> f32 {
        let mut base = self.op_trans;
        if let (Some(ma), Some(mb)) = (key_meta(obs_a), key_meta(obs_b)) {
            if ma.right_hand != mb.right_hand {
                base += 0.65; // 양손 교대(자음<->모음) 도치
            } else {
                base -= 0.35;
            }
        }
        match DtBucket::from_ms(dt_ms) {
            DtBucket::Fast => base += 0.80,
            DtBucket::Slow => base -= 1.20,
            _ => {}
        }
        base
    }

    pub fn delete_cost(&self, obs_ch: u8, prev_ch: Option<u8>, next_ch: Option<u8>, dt_ms: Option<u32>) -> (bool, f32) {
        let is_dtap = prev_ch == Some(obs_ch) || next_ch == Some(obs_ch);
        if is_dtap {
            let mut base = self.op_dtap;
            if DtBucket::from_ms(dt_ms) == DtBucket::Fast {
                base += 0.90;
            }
            (true, base)
        } else {
            (false, self.op_del)
        }
    }

    pub fn insert_cost(&self) -> f32 {
        self.op_ins - 2.8
    }
}

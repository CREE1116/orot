//! 순수 기하학 QWERTY 물리 키보드 정보.
//!
//! 채널 비용 상수(거리 감쇠, 손 보너스, 연산 기본 비용 등)는 코드에 하드코딩하지 않고,
//! 이 모듈이 제공하는 순수 물리 사실(거리, 행, 양손 교대, 인접 그래프)만 CRF 피처로 넘겨
//! 데이터에서 직접 학습한다.

#[derive(Debug, Clone, Copy)]
struct KeyMeta {
    x: f32,
    y: f32,
    row: u8,
    right_hand: bool,
}

fn key_meta(b: u8) -> Option<KeyMeta> {
    Some(match b.to_ascii_lowercase() {
        b'q' => KeyMeta { x: 0.0, y: 0.0, row: 0, right_hand: false },
        b'w' => KeyMeta { x: 1.0, y: 0.0, row: 0, right_hand: false },
        b'e' => KeyMeta { x: 2.0, y: 0.0, row: 0, right_hand: false },
        b'r' => KeyMeta { x: 3.0, y: 0.0, row: 0, right_hand: false },
        b't' => KeyMeta { x: 4.0, y: 0.0, row: 0, right_hand: false },
        b'y' => KeyMeta { x: 5.0, y: 0.0, row: 0, right_hand: true },
        b'u' => KeyMeta { x: 6.0, y: 0.0, row: 0, right_hand: true },
        b'i' => KeyMeta { x: 7.0, y: 0.0, row: 0, right_hand: true },
        b'o' => KeyMeta { x: 8.0, y: 0.0, row: 0, right_hand: true },
        b'p' => KeyMeta { x: 9.0, y: 0.0, row: 0, right_hand: true },
        b'a' => KeyMeta { x: 0.25, y: 1.0, row: 1, right_hand: false },
        b's' => KeyMeta { x: 1.25, y: 1.0, row: 1, right_hand: false },
        b'd' => KeyMeta { x: 2.25, y: 1.0, row: 1, right_hand: false },
        b'f' => KeyMeta { x: 3.25, y: 1.0, row: 1, right_hand: false },
        b'g' => KeyMeta { x: 4.25, y: 1.0, row: 1, right_hand: false },
        b'h' => KeyMeta { x: 5.25, y: 1.0, row: 1, right_hand: true },
        b'j' => KeyMeta { x: 6.25, y: 1.0, row: 1, right_hand: true },
        b'k' => KeyMeta { x: 7.25, y: 1.0, row: 1, right_hand: true },
        b'l' => KeyMeta { x: 8.25, y: 1.0, row: 1, right_hand: true },
        b'z' => KeyMeta { x: 0.75, y: 2.0, row: 2, right_hand: false },
        b'x' => KeyMeta { x: 1.75, y: 2.0, row: 2, right_hand: false },
        b'c' => KeyMeta { x: 2.75, y: 2.0, row: 2, right_hand: false },
        b'v' => KeyMeta { x: 3.75, y: 2.0, row: 2, right_hand: false },
        b'b' => KeyMeta { x: 4.75, y: 2.0, row: 2, right_hand: false },
        b'n' => KeyMeta { x: 5.75, y: 2.0, row: 2, right_hand: true },
        b'm' => KeyMeta { x: 6.75, y: 2.0, row: 2, right_hand: true },
        _ => return None,
    })
}

/// 물리 키의 손 구분: `b'L'`(왼손), `b'R'`(오른손), `b'^'`(경계/기타).
#[inline]
pub fn hand_code(b: u8) -> u8 {
    match key_meta(b) {
        Some(m) if m.right_hand => b'R',
        Some(_) => b'L',
        None => b'^',
    }
}

/// 두 물리 키의 순수 기하학 관계: (유클리드 거리, 같은 행, 양손 교대).
#[inline]
pub fn key_geom(a: u8, b: u8) -> (f32, bool, bool) {
    match (key_meta(a), key_meta(b)) {
        (Some(ma), Some(mb)) => (
            (ma.x - mb.x).hypot(ma.y - mb.y),
            ma.row == mb.row,
            ma.right_hand != mb.right_hand,
        ),
        _ => (2.0, false, false),
    }
}

pub struct ParametricChannel {
    /// 각 소문자 키(0..26)에 대한 물리적 인접 키 목록 (유클리드 거리 오름차순).
    neighbors: [Vec<u8>; 26],
}

impl Default for ParametricChannel {
    fn default() -> Self {
        Self::new()
    }
}

impl ParametricChannel {
    pub fn new() -> Self {
        let mut neighbors: [Vec<u8>; 26] = std::array::from_fn(|_| Vec::new());
        for i in 0..26u8 {
            let k1 = b'a' + i;
            let Some(m1) = key_meta(k1) else { continue };
            let mut list: Vec<(u8, f32)> = Vec::new();
            for j in 0..26u8 {
                if i == j {
                    continue;
                }
                let k2 = b'a' + j;
                let Some(m2) = key_meta(k2) else { continue };
                let d = (m1.x - m2.x).hypot(m1.y - m2.y);
                if d <= 1.55 {
                    list.push((k2, d));
                }
            }
            list.sort_by(|a, b| a.1.total_cmp(&b.1));
            neighbors[i as usize] = list.into_iter().map(|(k, _)| k).collect();
        }
        Self { neighbors }
    }

    #[inline]
    pub fn neighbors_of(&self, obs_ch: u8) -> &[u8] {
        let low = obs_ch.to_ascii_lowercase();
        if (b'a'..=b'z').contains(&low) {
            &self.neighbors[(low - b'a') as usize]
        } else {
            &[]
        }
    }
}

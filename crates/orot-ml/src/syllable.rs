//! 한글 음절 1~3-gram (Witten-Bell). 앞 음절이 같은 줄끼리 이어 적은 표를 `mmap`한 파일에서 바로 찾는다.
//!
//! 짧은 줄이 뒤에 이어지는 긴 줄의 시작 자리를 가리킨다. 구간의 합이 문맥의 총 횟수이고 길이가 이어진 종류 수다.
//!
//! `개수 u32 × 3 | 1-gram × (개수 + 1) | 2-gram × (개수 + 1) | 3-gram`.
//! 줄은 `끝 글자 u16, 횟수 u16`이고, 1·2-gram에는 다음 표의 시작 자리 u32가 붙는다.

use std::io;
use std::sync::Arc;

use crate::lang_pack::FastMap;
use crate::mmap_store::{pack_pos_f32, u32_at, unpack_pos_f32, MappedBuf};

fn key_of(chars: &[char]) -> Option<u64> {
    chars.iter().try_fold(0, |k, &c| Some(k << 16 | u16::try_from(c as u32).ok()? as u64))
}

/// 텍스트 모델에서 읽은 줄을 모은다.
#[derive(Default)]
pub struct SyllableRows([Vec<(u64, u16)>; 3]);

impl SyllableRows {
    pub fn push(&mut self, n: usize, gram: &str, count: f32) {
        let chars: Vec<char> = gram.chars().take(n).collect();
        if let (true, Some(key)) = (chars.len() == n, key_of(&chars)) {
            self.0[n - 1].push((key, pack_pos_f32(count, 11) as u16));
        }
    }

    pub fn build(mut self) -> SyllableLm {
        // 긴 줄의 앞부분이 짧은 표에 없으면 횟수 0으로 넣어 가리킬 자리를 만든다
        for n in (1..3).rev() {
            let heads: Vec<_> = self.0[n].iter().map(|r| (r.0 >> 16, 0)).collect();
            self.0[n - 1].extend(heads);
        }
        for rows in &mut self.0 {
            rows.sort_unstable_by_key(|r| (r.0, std::cmp::Reverse(r.1)));
            rows.dedup_by_key(|r| r.0);
        }
        let mut bytes: Vec<u8> = self.0.iter().flat_map(|r| (r.len() as u32).to_le_bytes()).collect();
        for (n, rows) in self.0.iter().enumerate() {
            let mut next = 0;
            for &(key, count) in rows.iter().chain((n < 2).then_some(&(u64::MAX, 0))) {
                bytes.extend_from_slice(&(key as u16).to_le_bytes());
                bytes.extend_from_slice(&count.to_le_bytes());
                if n < 2 {
                    next += self.0[n + 1][next..].partition_point(|r| r.0 >> 16 < key);
                    bytes.extend_from_slice(&(next as u32).to_le_bytes());
                }
            }
        }
        let len = bytes.len();
        SyllableLm::from_mapped(Arc::new(MappedBuf::from_vec(bytes)), 0, len).expect("방금 만든 표")
    }
}

/// 같은 길이의 줄들
#[derive(Clone, Copy, Default)]
struct Table {
    offset: usize,
    width: usize,
    len: usize,
}

impl Table {
    #[inline]
    fn row(&self, data: &[u8], i: usize) -> (u16, f32) {
        let at = self.offset + i * self.width;
        let u16_at = |at: usize| data.get(at..at + 2).map_or(0, |b| u16::from_le_bytes([b[0], b[1]]));
        (u16_at(at), unpack_pos_f32(u16_at(at + 2) as u32, 11))
    }

    /// `i`째 줄 뒤에 이어지는 긴 줄들
    #[inline]
    fn next(&self, data: &[u8], i: usize) -> (usize, usize) {
        let at = self.offset + i * self.width + 4;
        (u32_at(data, at), u32_at(data, at + self.width))
    }

    fn find(&self, data: &[u8], (mut lo, end): (usize, usize), ch: u16) -> Option<usize> {
        let mut hi = end;
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            if self.row(data, mid).0 < ch { lo = mid + 1 } else { hi = mid }
        }
        (lo < end && self.row(data, lo).0 == ch).then_some(lo)
    }
}

/// 한 음절의 횟수와, 그 음절로 시작하는 2-gram 구간·합·종류 수
struct Row {
    uni: f32,
    bi: (usize, usize),
    bi_total: f32,
    bi_types: f32,
}

/// 음절 3-gram + 초·중·종성 분해 음운 백오프.
/// 스무딩 상수 0개: 각 문맥의 총 횟수 N과 이어진 종류 수 T로 자동 보간한다.
pub struct SyllableLm {
    buf: Arc<MappedBuf>,
    section: (usize, usize),
    bi: Table,
    tri: Table,
    rows: FastMap<u16, Row>,
    uni_total: f32,
    uni_types: f32,
    p_cho: [f32; 19],
    p_jung: [[f32; 21]; 19],
    p_jong: [f32; 28],
}

impl Default for SyllableLm {
    fn default() -> Self {
        Self {
            buf: Arc::new(MappedBuf::from_vec(Vec::new())),
            section: (0, 0),
            bi: Table::default(),
            tri: Table::default(),
            rows: FastMap::default(),
            uni_total: 0.0,
            uni_types: 0.0,
            p_cho: [1.0 / 19.0; 19],
            p_jung: [[1.0 / 21.0; 21]; 19],
            p_jong: [1.0 / 28.0; 28],
        }
    }
}

fn jamo(s: char) -> Option<(usize, usize, usize)> {
    let code = ('가'..='힣').contains(&s).then(|| s as usize - 0xAC00)?;
    Some((code / 588, code % 588 / 28, code % 28))
}

impl SyllableLm {
    pub fn from_mapped(buf: Arc<MappedBuf>, offset: usize, len: usize) -> io::Result<Self> {
        if len == 0 {
            return Ok(Self::default());
        }
        let bad = || io::Error::new(io::ErrorKind::InvalidData, "invalid syllable table");
        let data = buf.as_slice().get(..offset + len).filter(|_| len >= 12).ok_or_else(bad)?;
        let mut at = offset + 12;
        let [uni, bi, tri] = [(0, 8, 1), (1, 8, 1), (2, 4, 0)].map(|(i, width, extra)| {
            let t = Table { offset: at, width, len: u32_at(data, offset + i * 4) };
            at += (t.len + extra) * width;
            t
        });
        if at != data.len() {
            return Err(bad());
        }
        let mut rows: FastMap<u16, Row> = FastMap::default();
        let (mut total, mut cho, mut jung, mut jong) = (0.0f64, [1.0f32; 19], [[1.0f32; 21]; 19], [1.0f32; 28]);
        for i in 0..uni.len {
            let (key, count) = uni.row(data, i);
            let (lo, hi) = uni.next(data, i);
            if lo > hi || hi > bi.len {
                return Err(bad());
            }
            let (mut bi_total, mut bi_types) = (0.0, 0.0);
            for n in (lo..hi).map(|j| bi.row(data, j).1).filter(|&n| n > 0.0) {
                bi_total += n;
                bi_types += 1.0;
            }
            rows.insert(key, Row { uni: count, bi: (lo, hi), bi_total, bi_types });
            total += count as f64;
            if let Some((a, b, c)) = char::from_u32(key as u32).and_then(jamo) {
                cho[a] += count;
                jung[a][b] += count;
                jong[c] += count;
            }
        }
        let share = |xs: &[f32], x: f32| x / xs.iter().sum::<f32>();
        Ok(Self {
            p_cho: cho.map(|x| share(&cho, x)),
            p_jung: jung.map(|r| r.map(|x| share(&r, x))),
            p_jong: jong.map(|x| share(&jong, x)),
            section: (offset, len),
            bi,
            tri,
            uni_total: total as f32,
            uni_types: rows.values().filter(|r| r.uni > 0.0).count() as f32,
            rows,
            buf,
        })
    }

    /// `orot/3`의 음절 섹션
    pub fn section_bytes(&self) -> &[u8] {
        &self.buf.as_slice()[self.section.0..self.section.0 + self.section.1]
    }

    /// `cur`의 로그 확률과, 다음 음절의 문맥이 될 (앞 음절, `cur`) 줄. `ctx`는 앞에서 받은 (앞앞, 앞 음절) 줄이다.
    fn step_logp(&self, ctx: Option<usize>, prev: char, cur: char) -> (f32, Option<usize>) {
        let data = self.buf.as_slice();
        let code = |c: char| u16::try_from(c as u32).ok();
        let row = |c: char| self.rows.get(&code(c)?);
        let uni = row(cur).map_or(0.0, |r| r.uni);
        let mut p = match jamo(cur) {
            Some((a, b, c)) => {
                let pf = self.p_cho[a] * self.p_jung[a][b] * self.p_jong[c];
                (uni + self.uni_types * pf) / (self.uni_total + self.uni_types)
            }
            None => (uni + 1.0) / (self.uni_total + self.uni_types + 1.0),
        };
        let mut next = None;
        if let Some(r) = row(prev) {
            next = code(cur).and_then(|c| self.bi.find(data, r.bi, c));
            if r.bi_total > 0.0 {
                let count = next.map_or(0.0, |i| self.bi.row(data, i).1);
                p = (count + r.bi_types * p) / (r.bi_total + r.bi_types);
            }
        }
        if let Some(i) = ctx {
            // 구간이 짧아(평균 4줄) 한 번 훑으며 합·종류·횟수를 함께 얻는다
            let (lo, hi) = self.bi.next(data, i);
            let (mut total, mut count) = (0.0, 0.0);
            for (ch, n) in (lo..hi.min(self.tri.len)).map(|j| self.tri.row(data, j)) {
                total += n;
                if Some(ch) == code(cur) {
                    count = n;
                }
            }
            if total > 0.0 {
                let types = (hi - lo) as f32;
                p = (count + types * p) / (total + types);
            }
        }
        (p.max(1e-12).ln(), next)
    }

    pub fn seq_logp(&self, word: &str) -> f32 {
        let (mut ctx, mut prev, mut tot) = (None, '^', 0.0);
        for ch in word.chars().chain(['$']) {
            let (lp, next) = self.step_logp(ctx, prev, ch);
            tot += lp;
            (ctx, prev) = (next, ch);
        }
        tot
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_back_what_it_counted() {
        let mut rows = SyllableRows::default();
        for (n, g, c) in [
            (1, "나", 7.0), (1, "가", 9.0), (2, "^가", 5.0), (2, "가나", 4.0), (2, "가$", 2.0),
            (3, "^가나", 3.0), (3, "^가$", 1.0), (3, "가나다", 2.0), (3, "나나다", 1.0),
        ] {
            rows.push(n, g, c);
        }
        let lm = rows.build();
        // 1-gram에 없는 ^와 2-gram에 없는 나나도 문맥이 된다. 종류 수에는 들지 않는다
        assert_eq!(lm.uni_types, 2.0);
        let ctx = |a, b| lm.step_logp(None, a, b).1;
        assert!(ctx('^', '가').is_some() && ctx('나', '나').is_some() && ctx('다', '가').is_none());
        // ^가 뒤: 횟수 3+1, 종류 2
        let short = lm.step_logp(None, '가', '나').0.exp();
        let want = (3.0 + 2.0 * short) / 6.0;
        assert!((lm.step_logp(ctx('^', '가'), '가', '나').0.exp() - want).abs() < 1e-3);
        assert!(lm.seq_logp("가나") > lm.seq_logp("나가"));
        assert!(SyllableLm::from_mapped(Arc::new(MappedBuf::from_vec(vec![9; 20])), 0, 20).is_err());
    }
}

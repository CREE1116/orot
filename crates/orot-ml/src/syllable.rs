//! 한글 음절 1~3-gram (Witten-Bell). 정렬한 표를 `mmap`한 파일에서 바로 찾는다.
//!
//! 정렬하면 앞 음절이 같은 줄이 한곳에 모인다. 그 구간의 합이 문맥의 총 횟수이고 길이가 이어진 종류 수라,
//! 문맥 표를 따로 두지 않는다.

use std::io;
use std::sync::Arc;

use crate::lang_pack::FastMap;
use crate::mmap_store::{pack_pos_f32, unpack_pos_f32, MappedBuf};

/// 글자마다 2바이트, 끝에 횟수 2바이트. 1-gram부터 3-gram까지 `개수 u32 + 줄들`로 이어 적는다.
fn encode(rows: &[Vec<(u64, u16)>; 3]) -> Vec<u8> {
    let mut out = Vec::new();
    for (i, rows) in rows.iter().enumerate() {
        out.extend_from_slice(&(rows.len() as u32).to_le_bytes());
        for &(key, v) in rows {
            for j in (0..=i).rev() {
                out.extend_from_slice(&((key >> (16 * j)) as u16).to_le_bytes());
            }
            out.extend_from_slice(&v.to_le_bytes());
        }
    }
    out
}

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
        for rows in &mut self.0 {
            rows.sort_unstable();
            rows.dedup_by_key(|r| r.0);
        }
        let bytes = encode(&self.0);
        let len = bytes.len();
        SyllableLm::from_mapped(Arc::new(MappedBuf::from_vec(bytes)), 0, len).expect("방금 만든 표")
    }
}

/// `n`글자 줄이 이어진 구간
#[derive(Clone, Copy, Default)]
struct Table {
    offset: usize,
    n: usize,
    len: usize,
}

impl Table {
    #[inline]
    fn key(&self, data: &[u8], i: usize) -> u64 {
        let at = self.offset + i * (self.n + 1) * 2;
        let ch = |j: usize| u16::from_le_bytes([data[at + j], data[at + j + 1]]) as u64;
        match self.n {
            1 => ch(0),
            2 => ch(0) << 16 | ch(2),
            _ => ch(0) << 32 | ch(2) << 16 | ch(4),
        }
    }

    #[inline]
    fn count(&self, data: &[u8], i: usize) -> f32 {
        let at = self.offset + i * (self.n + 1) * 2 + self.n * 2;
        unpack_pos_f32(u16::from_le_bytes([data[at], data[at + 1]]) as u32, 11)
    }

    /// `lo..hi`에서 `key` 이상인 첫 자리
    fn lower_bound(&self, data: &[u8], mut lo: usize, mut hi: usize, key: u64) -> usize {
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            if self.key(data, mid) < key { lo = mid + 1 } else { hi = mid }
        }
        lo
    }

    fn find(&self, data: &[u8], (lo, hi): (usize, usize), key: u64) -> f32 {
        let i = self.lower_bound(data, lo, hi, key);
        if i < hi && self.key(data, i) == key { self.count(data, i) } else { 0.0 }
    }

}

/// 한 음절의 횟수와, 그 음절로 시작하는 2·3-gram 구간
#[derive(Default)]
struct Row {
    uni: f32,
    bi: (usize, usize),
    bi_total: f32,
    tri: (usize, usize),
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

fn jamo(s: char) -> Option<(usize, usize, usize)> {
    let code = ('가'..='힣').contains(&s).then(|| s as usize - 0xAC00)?;
    Some((code / 588, code % 588 / 28, code % 28))
}

impl SyllableLm {
    pub fn from_mapped(buf: Arc<MappedBuf>, offset: usize, len: usize) -> io::Result<Self> {
        let bad = || io::Error::new(io::ErrorKind::InvalidData, "invalid syllable table");
        let data = buf.as_slice().get(..offset + len).ok_or_else(bad)?;
        let mut tables = [Table::default(); 3];
        let mut at = offset;
        for (i, t) in tables.iter_mut().enumerate() {
            let n = data.get(at..at + 4).ok_or_else(bad)?;
            *t = Table { offset: at + 4, n: i + 1, len: u32::from_le_bytes(n.try_into().unwrap()) as usize };
            at = t.offset + t.len.min(data.len()) * (t.n + 1) * 2;
            if at > data.len() {
                return Err(bad());
            }
        }
        // 0.6.6까지 만든 모델은 순서가 섞여 있다. 한 번 정렬해 메모리에 둔다
        if tables.iter().any(|t| (1..t.len).any(|i| t.key(data, i - 1) >= t.key(data, i))) {
            let rows = tables.map(|t| {
                (0..t.len)
                    .map(|i| (t.key(data, i), pack_pos_f32(t.count(data, i), 11) as u16))
                    .collect()
            });
            return Ok(SyllableRows(rows).build());
        }

        let [uni, bi, tri] = tables;
        let mut rows: FastMap<u16, Row> = FastMap::default();
        let (mut total, mut cho, mut jung, mut jong) = (0.0f64, [1.0f32; 19], [[1.0f32; 21]; 19], [1.0f32; 28]);
        for i in 0..uni.len {
            let (key, count) = (uni.key(data, i) as u16, uni.count(data, i));
            rows.entry(key).or_default().uni = count;
            total += count as f64;
            if let Some((a, b, c)) = char::from_u32(key as u32).and_then(jamo) {
                cho[a] += count;
                jung[a][b] += count;
                jong[c] += count;
            }
        }
        for t in [bi, tri] {
            let shift = 16 * (t.n - 1);
            let mut lo = 0;
            while lo < t.len {
                let first = t.key(data, lo) >> shift;
                let hi = t.lower_bound(data, lo, t.len, (first + 1) << shift);
                let row = rows.entry(first as u16).or_default();
                if t.n == 2 {
                    row.bi = (lo, hi);
                    row.bi_total = (lo..hi).map(|i| t.count(data, i)).sum();
                } else {
                    row.tri = (lo, hi);
                }
                lo = hi;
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
            rows,
            uni_total: total as f32,
            uni_types: uni.len as f32,
            buf,
        })
    }

    /// `orot/3`의 음절 섹션
    pub fn section_bytes(&self) -> &[u8] {
        &self.buf.as_slice()[self.section.0..self.section.0 + self.section.1]
    }

    fn step_logp(&self, prev2: char, prev: char, cur: char) -> f32 {
        let data = self.buf.as_slice();
        let row = |c: char| self.rows.get(&u16::try_from(c as u32).ok()?);
        let uni = row(cur).map_or(0.0, |r| r.uni);
        let mut p = match jamo(cur) {
            Some((a, b, c)) => {
                let pf = self.p_cho[a] * self.p_jung[a][b] * self.p_jong[c];
                (uni + self.uni_types * pf) / (self.uni_total + self.uni_types)
            }
            None => (uni + 1.0) / (self.uni_total + self.uni_types + 1.0),
        };
        if let Some(r) = row(prev).filter(|r| r.bi_total > 0.0) {
            let types = (r.bi.1 - r.bi.0) as f32;
            let count = key_of(&[prev, cur]).map_or(0.0, |k| self.bi.find(data, r.bi, k));
            p = (count + types * p) / (r.bi_total + types);
        }
        if let (true, Some(r), Some(ctx)) = (prev2 != '\0', row(prev2), key_of(&[prev2, prev])) {
            // 구간이 짧아(평균 4줄) 한 번 훑으며 합·종류·횟수를 함께 얻는다
            let next = u16::try_from(cur as u32).ok().map(|c| ctx << 16 | c as u64);
            let (mut total, mut types, mut count) = (0.0, 0.0, 0.0);
            for i in self.tri.lower_bound(data, r.tri.0, r.tri.1, ctx << 16)..r.tri.1 {
                let key = self.tri.key(data, i);
                if key >> 16 != ctx {
                    break;
                }
                let n = self.tri.count(data, i);
                total += n;
                types += 1.0;
                if Some(key) == next {
                    count = n;
                }
            }
            if total > 0.0 {
                p = (count + types * p) / (total + types);
            }
        }
        p.max(1e-12).ln()
    }

    pub fn seq_logp(&self, word: &str) -> f32 {
        let (mut p2, mut p1, mut tot) = ('\0', '^', 0.0);
        for ch in word.chars().chain(['$']) {
            tot += self.step_logp(p2, p1, ch);
            (p2, p1) = (p1, ch);
        }
        tot
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unsorted_section_reads_the_same_as_sorted() {
        let mut rows = SyllableRows::default();
        for (n, g, c) in [
            (1, "나", 7.0), (1, "가", 9.0), (2, "^가", 5.0), (2, "가나", 4.0), (2, "가$", 2.0),
            (3, "^가나", 3.0), (3, "^가$", 1.0), (3, "가나다", 2.0),
        ] {
            rows.push(n, g, c);
        }
        let mixed = encode(&rows.0);
        let sorted = rows.build();
        let len = mixed.len();
        let read = SyllableLm::from_mapped(Arc::new(MappedBuf::from_vec(mixed)), 0, len).unwrap();
        assert_eq!(read.section_bytes(), sorted.section_bytes());

        // ^가 뒤: 횟수 3+1, 종류 2
        let uni = |lm: &SyllableLm, a, b| lm.step_logp('\0', a, b).exp();
        let want = (3.0 + 2.0 * uni(&sorted, '가', '나')) / 6.0;
        assert!((sorted.step_logp('^', '가', '나').exp() - want).abs() < 1e-3);
        assert!(read.seq_logp("가나") > read.seq_logp("나가"));
        assert!(SyllableLm::from_mapped(Arc::new(MappedBuf::from_vec(vec![9; 20])), 0, 20).is_err());
    }
}

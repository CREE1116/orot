//! 순수 통계 기반 다중 차수 문맥 모델 (`OROTCTX1`, Zero-Copy `mmap`, 외부 의존성 0, 신경망 0).
//!
//! 구성:
//! 1. `XSyllLm`: 어절 경계 횡단 한글 음절 4-gram Witten-Bell LM.
//!    `xsyll_pmi(prev, cur) = log P_x4(cur + '$' | tail2(prev), ' ') - log P_x4(cur + '$' | '^', '^', ' ')`
//!    4-gram 특성상 첫 3토큰 이후는 문맥이 `prev`를 보지 않아 정확히 0으로 상쇄되므로,
//!    최대 3스텝만으로 전체 어절의 정확한 로그우도비를 계산한다.
//! 2. `SurfCtx`: 감마-포아송 경험 베이즈 사후비 `ln E[r | c, E] = ln((c + m) / (E + m))` 기반
//!    - 한글 표면형 바이그램 (`KS prev cur`), 꼬리 1·2음절+표면형 (`K1`, `K2`), 2-어절 스킵 (`K2W`)
//!    - 영어/코딩 표면형 바이그램 (`E prev cur`)
//!    희귀어는 `E ≈ 0`이라 자동으로 `0.0`으로 수축(절벽 없음),
//!    흔한데 함께 나오지 않은 비문은 `E >> 1, c = 0`이라 자연스러운 음수,
//!    단일 1회 노이즈는 `m`으로 자동 감쇠한다.

use std::io;
use std::path::Path;
use std::sync::Arc;

use crate::lang_pack::FastMap;
use crate::mmap_store::{pack_pos_f32, u32_at, unpack_pos_f32, MappedBuf};

pub const OROTCTX_MAGIC: &[u8; 8] = b"OROTCTX1";
pub const OROTCTX_VERSION: u32 = 1;
pub const OROTCTX_HEADER_SIZE: usize = 64;

const BOS_CH: u16 = b'^' as u16;
const EOS_CH: u16 = b'$' as u16;
const SPC_CH: u16 = b' ' as u16;

/// 한국어 어절의 문법 역할/어미 서명 (품사·격틀 호응 통계용, 힙 할당 0).
/// 미등록 명사·어간(`외주풀을`, `분배망을`, `블록딜로`)도 조사·어미만으로 정확한 격틀 클래스를 돌려준다.
pub fn ko_gram_sig(word: &str) -> &'static str {
    let w = word.trim_matches(|c: char| !('가'..='힣').contains(&c));
    if w.is_empty() {
        return "";
    }
    let n_chars = w.chars().count();
    if n_chars >= 2 {
        for (suf, tag) in [
            ("에서부터", "LOC_ES"),
            ("으로서의", "INST"),
            ("에게서", "LOC_ES"),
            ("한테서", "LOC_ES"),
            ("에서도", "LOC_ES"),
            ("에서는", "LOC_ES"),
            ("에게는", "LOC_ES"),
            ("으로는", "INST"),
            ("으로도", "INST"),
            ("으로서", "INST"),
            ("으로써", "INST"),
            ("까지도", "DELIM"),
            ("지만요", "CONN_JI"),
            ("지만은", "CONN_JI"),
            ("인데요", "CONN_JI"),
            ("하면서", "CONN_MY"),
            ("습니다", "END_DA"),
            ("입니다", "END_DA"),
            ("에서", "LOC_ES"),
            ("에게", "LOC_ES"),
            ("한테", "LOC_ES"),
            ("으로", "INST"),
            ("로써", "INST"),
            ("로서", "INST"),
            ("이랑", "CONJ"),
            ("이며", "CONJ"),
            ("까지", "DELIM"),
            ("부터", "DELIM"),
            ("처럼", "DELIM"),
            ("보다", "DELIM"),
            ("마다", "DELIM"),
            ("조차", "DELIM"),
            ("밖에", "DELIM"),
            ("만큼", "DELIM"),
            ("지만", "CONN_JI"),
            ("는데", "CONN_JI"),
            ("인데", "CONN_JI"),
            ("거든", "CONN_JI"),
            ("니까", "CONN_JI"),
            ("으나", "CONN_JI"),
            ("면서", "CONN_MY"),
            ("으며", "CONN_MY"),
            ("이면", "CONN_MY"),
            ("으면", "CONN_MY"),
            ("다면", "CONN_MY"),
            ("라면", "CONN_MY"),
            ("해서", "CONN_EO"),
            ("하여", "CONN_EO"),
            ("되어", "CONN_EO"),
            ("하며", "CONN_EO"),
            ("니다", "END_DA"),
            ("예요", "END_DA"),
            ("이에요", "END_DA"),
            ("이다", "END_DA"),
            ("했다", "END_DA"),
            ("됐다", "END_DA"),
            ("한다", "END_DA"),
            ("된다", "END_DA"),
            ("해요", "END_DA"),
            ("네요", "END_DA"),
            ("군요", "END_DA"),
            ("지요", "END_DA"),
            ("잖아", "END_DA"),
            ("있는", "ADNOM_N"),
            ("없는", "ADNOM_N"),
            ("하는", "ADNOM_N"),
            ("되는", "ADNOM_N"),
            ("했던", "ADNOM_N"),
            ("됐던", "ADNOM_N"),
        ] {
            if w.ends_with(suf) && n_chars >= suf.chars().count() {
                // `있는`/`없는` 같은 통째 관형형(2글자)은 허용하고, 2글자 어미가 어절 전체와 같을 때만 조심
                return tag;
            }
        }
    }
    let last = w.chars().last().unwrap();
    if n_chars >= 2 {
        match last {
            '을' | '를' => return "OBJ",
            '이' | '가' => return "SUBJ",
            '은' | '는' => return "TOP",
            '의' => return "GEN",
            '에' => return "LOC_E",
            '로' => return "INST",
            '와' | '과' | '랑' => return "CONJ",
            '도' | '만' => return "DELIM",
            '게' => return "CONN_GE",
            '고' => return "CONN_GO",
            '며' | '면' => return "CONN_MY",
            '어' | '아' | '여' | '해' => return "CONN_EO",
            '다' | '요' | '죠' | '네' | '까' => return "END_DA",
            _ => {}
        }
    }
    let code = last as usize - 0xAC00;
    let jong = code % 28;
    if jong == 8 {
        "ADNOM_L"
    } else if jong == 4 {
        "ADNOM_N"
    } else {
        "BARE"
    }
}

/// 감마-포아송 사전 강도 `m` (경험 베이즈 수축).
const EB_PRIOR_M: f32 = 1.5;

#[inline]
fn spread(h: u64) -> u64 {
    (h ^ h >> 32).wrapping_mul(0x9E37_79B9_7F4A_7C15)
}

#[inline]
fn fnv_init() -> u64 {
    0xcbf2_9ce4_8422_2325
}

#[inline]
fn fnv_feed(mut h: u64, bytes: &[u8]) -> u64 {
    for &b in bytes {
        h ^= b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

#[inline]
pub fn hash_tagged_pair(tag: &[u8], a: &str, b: &str) -> u64 {
    let mut h = fnv_init();
    h = fnv_feed(h, tag);
    h = fnv_feed(h, a.as_bytes());
    h = fnv_feed(h, b" ");
    fnv_feed(h, b.as_bytes())
}

#[inline]
pub fn hash_tagged_one(tag: &[u8], a: &str) -> u64 {
    let mut h = fnv_init();
    h = fnv_feed(h, tag);
    fnv_feed(h, a.as_bytes())
}

#[inline]
fn jamo(s: char) -> Option<(usize, usize, usize)> {
    let code = ('가'..='힣').contains(&s).then(|| s as usize - 0xAC00)?;
    Some((code / 588, code % 588 / 28, code % 28))
}

#[inline]
fn push_u32(out: &mut Vec<u8>, v: usize) {
    out.extend_from_slice(&(v as u32).to_le_bytes());
}

fn push_starts(out: &mut Vec<u8>, buckets: usize, keys: impl Iterator<Item = usize>) {
    let mut starts = vec![0usize; buckets + 1];
    keys.for_each(|k| starts[k + 1] += 1);
    let mut sum = 0;
    for n in starts {
        sum += n;
        push_u32(out, sum);
    }
}

fn bad(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, format!("invalid context_lm {what}"))
}

// --- Quantized flat hash table: 32 bits/entry (22-bit hash tag + 10-bit signed float) ---

#[derive(Clone)]
pub struct FloatHashTable {
    buf: Arc<MappedBuf>,
    bits: u32,
    starts: usize,
    rows: usize,
    end: usize,
    min_v: f32,
    scale: f32,
}

impl FloatHashTable {
    pub fn from_mapped(buf: Arc<MappedBuf>, offset: usize, len: usize, min_v: f32, max_v: f32) -> io::Result<Self> {
        let data = buf.as_slice().get(..offset + len).ok_or_else(|| bad("hash"))?;
        if len < 4 {
            return Err(bad("hash len"));
        }
        let bits = u32_at(data, offset) as u32;
        if !(1..=24).contains(&bits) {
            return Err(bad("hash bits"));
        }
        let starts = offset + 4;
        let rows = starts + ((1 << bits) + 1) * 4;
        let end = offset + len;
        if rows > end || rows + u32_at(data, rows - 4) * 4 != end {
            return Err(bad("hash bounds"));
        }
        let scale = 1023.0 / (max_v - min_v).max(1e-6);
        Ok(Self { buf, bits, starts, rows, end, min_v, scale })
    }

    pub fn build_bytes(entries: &[(u64, f32)], min_v: f32, max_v: f32) -> Vec<u8> {
        let bits = (entries.len() / 4).max(2).ilog2().clamp(1, 24);
        let scale = 1023.0 / (max_v - min_v).max(1e-6);
        let mut rows: Vec<(u64, f32)> = entries.iter().map(|&(h, v)| (spread(h) >> (42 - bits), v)).collect();
        rows.sort_unstable_by(|a, b| a.0.cmp(&b.0).then(b.1.total_cmp(&a.1)));
        rows.dedup_by_key(|r| r.0);
        let mut out = Vec::with_capacity(4 + ((1 << bits) + 1) * 4 + rows.len() * 4);
        push_u32(&mut out, bits as usize);
        push_starts(&mut out, 1 << bits, rows.iter().map(|r| (r.0 >> 22) as usize));
        for (h, v) in rows {
            let q = ((v.clamp(min_v, max_v) - min_v) * scale).round() as u32;
            out.extend_from_slice(&((h as u32) << 10 | q.min(1023)).to_le_bytes());
        }
        out
    }

    #[inline]
    pub fn get(&self, h: u64) -> Option<f32> {
        let data = &self.buf.as_slice()[..self.end];
        let h = spread(h) >> (42 - self.bits);
        let bucket = self.starts + (h >> 22) as usize * 4;
        let rows = data.get(self.rows + u32_at(data, bucket) * 4..self.rows + u32_at(data, bucket + 4) * 4)?;
        let tag = h as u32 & 0x3F_FFFF;
        let row = rows
            .chunks_exact(4)
            .map(|r| u32::from_le_bytes(r.try_into().unwrap()))
            .find(|r| r >> 10 == tag)?;
        Some(self.min_v + (row & 0x3FF) as f32 / self.scale)
    }
}

// --- 4-gram Cross-Word Boundary Syllable Witten-Bell LM ---

#[derive(Clone, Copy, Default)]
struct XTable {
    offset: usize,
    width: usize,
    len: usize,
}

impl XTable {
    #[inline]
    fn row(&self, data: &[u8], i: usize) -> (u16, f32) {
        let at = self.offset + i * self.width;
        let u16_at = |at: usize| u16::from_le_bytes([data[at], data[at + 1]]);
        (u16_at(at), unpack_pos_f32(u16_at(at + 2) as u32, 11))
    }

    #[inline]
    fn next(&self, data: &[u8], i: usize) -> (usize, usize) {
        let at = self.offset + i * self.width + 4;
        (u32_at(data, at), u32_at(data, at + self.width))
    }

    #[inline]
    fn find(&self, data: &[u8], (mut lo, end): (usize, usize), ch: u16) -> Option<usize> {
        let mut hi = end;
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            if self.row(data, mid).0 < ch { lo = mid + 1 } else { hi = mid }
        }
        (lo < end && self.row(data, lo).0 == ch).then_some(lo)
    }
}

struct XRow {
    uni: f32,
    bi: (usize, usize),
    bi_total: f32,
}

/// 빌더용 어절 경계 음절 4-gram 수집기.
#[derive(Default)]
pub struct XSyllRows(pub [Vec<(u64, u16)>; 4]);

impl XSyllRows {
    /// 이미 집계된 `(key, count)` 목록을 넣는다. `key`는 16비트 문자코드 패킹.
    pub fn build_bytes(mut lists: [Vec<(u64, f32)>; 4]) -> Vec<u8> {
        // 긴 n-gram의 접두어가 짧은 표에 없으면 count=0 자리표시자를 넣어 포인터가 이어지게 한다.
        let mut maps: [Vec<(u64, u16)>; 4] = [Vec::new(), Vec::new(), Vec::new(), Vec::new()];
        for n in 0..4 {
            maps[n] = lists[n]
                .drain(..)
                .map(|(k, c)| (k, pack_pos_f32(c.max(1.0), 11) as u16))
                .collect();
        }
        for n in (1..4).rev() {
            let heads: Vec<(u64, u16)> = maps[n].iter().map(|r| (r.0 >> 16, 0)).collect();
            maps[n - 1].extend(heads);
        }
        for rows in &mut maps {
            rows.sort_unstable_by_key(|r| (r.0, std::cmp::Reverse(r.1)));
            rows.dedup_by_key(|r| r.0);
        }
        let mut bytes: Vec<u8> = maps.iter().flat_map(|r| (r.len() as u32).to_le_bytes()).collect();
        for (n, rows) in maps.iter().enumerate() {
            let mut next = 0usize;
            let sentinel = (u64::MAX, 0u16);
            let iter = rows.iter().chain((n < 3).then_some(&sentinel));
            for &(key, count) in iter {
                bytes.extend_from_slice(&(key as u16).to_le_bytes());
                bytes.extend_from_slice(&count.to_le_bytes());
                if n < 3 {
                    let sub = &maps[n + 1];
                    while next < sub.len() && (sub[next].0 >> 16) < key {
                        next += 1;
                    }
                    bytes.extend_from_slice(&(next as u32).to_le_bytes());
                }
            }
        }
        bytes
    }
}

pub struct XSyllLm {
    buf: Arc<MappedBuf>,
    end: usize,
    bi: XTable,
    tri: XTable,
    quad: XTable,
    rows: FastMap<u16, XRow>,
    uni_total: f32,
    uni_types: f32,
    p_cho: [f32; 19],
    p_jung: [[f32; 21]; 19],
    p_jong: [f32; 28],
}

impl XSyllLm {
    pub fn from_mapped(buf: Arc<MappedBuf>, offset: usize, len: usize) -> io::Result<Self> {
        let data = buf.as_slice().get(..offset + len).filter(|_| len >= 16).ok_or_else(|| bad("xsyll"))?;
        let mut at = offset + 16;
        let [uni, bi, tri, quad] = [(0, 8, 1), (1, 8, 1), (2, 8, 1), (3, 4, 0)].map(|(i, width, extra)| {
            let t = XTable { offset: at, width, len: u32_at(data, offset + i * 4) };
            at += (t.len + extra) * width;
            t
        });
        if at != offset + len {
            return Err(bad("xsyll size"));
        }
        let mut rows: FastMap<u16, XRow> = FastMap::default();
        let (mut total, mut cho, mut jung, mut jong) = (0.0f64, [1.0f32; 19], [[1.0f32; 21]; 19], [1.0f32; 28]);
        for i in 0..uni.len {
            let (key, count) = uni.row(data, i);
            let (lo, hi) = uni.next(data, i);
            if lo > hi || hi > bi.len {
                return Err(bad("xsyll bi"));
            }
            let mut bi_total = 0.0;
            for j in lo..hi {
                let n = bi.row(data, j).1;
                if n > 0.0 {
                    bi_total += n;
                }
            }
            rows.insert(key, XRow { uni: count, bi: (lo, hi), bi_total });
            total += count as f64;
            if let Some((a, b, c)) = char::from_u32(key as u32).and_then(jamo) {
                cho[a] += count;
                jung[a][b] += count;
                jong[c] += count;
            }
        }
        let uni_types = rows.values().filter(|r| r.uni > 0.0).count().max(1) as f32;
        let share = |xs: &[f32], x: f32| x / xs.iter().sum::<f32>();
        Ok(Self {
            buf,
            end: offset + len,
            bi,
            tri,
            quad,
            rows,
            uni_total: total.max(1.0) as f32,
            uni_types,
            p_cho: cho.map(|x| share(&cho, x)),
            p_jung: jung.map(|r| r.map(|x| share(&r, x))),
            p_jong: jong.map(|x| share(&jong, x)),
        })
    }

    /// 계층적 Dirichlet 평활 비율: `ln(P(cur | prev_ctx) / P(cur | no_prev_ctx))`.
    /// `t=0`: `P(c0 | p2, p1, ' ') / P(c0 | ' ')`
    /// `t=1`: `P(c1 | p1, ' ', c0) / P(c1 | ' ', c0)`
    /// `t>=2`: 4-gram 창이 `p1`을 벗어나므로 정확히 `0.0` (상쇄).
    /// `c(prev_ctx, cur) == 0`이면 항상 `<= 0.0`이 수학적으로 보장되어 희귀 음절 폭발이 없다.
    pub fn xsyll_pmi(&self, prev: &str, cur: &str) -> f32 {
        const M_TRI: f32 = 20.0;
        const M_QUAD: f32 = 15.0;
        let prev = prev.trim_matches(|c: char| !('가'..='힣').contains(&c));
        if prev.is_empty() || cur.is_empty() || !cur.chars().all(|c| ('가'..='힣').contains(&c)) {
            return 0.0;
        }
        let data = &self.buf.as_slice()[..self.end];
        let mut p_iter = prev.chars().rev();
        let p1 = p_iter.next().map_or(BOS_CH, |c| c as u16);
        let p2 = p_iter.next().map_or(BOS_CH, |c| c as u16);
        let mut c_iter = cur.chars().chain(['$']);
        let c0 = c_iter.next().map(|c| if c == '$' { EOS_CH } else { c as u16 }).unwrap();
        let c1_opt = c_iter.next().map(|c| if c == '$' { EOS_CH } else { c as u16 });

        let uni_p = |ch: u16| -> f32 {
            let uni = self.rows.get(&ch).map_or(0.0, |r| r.uni);
            match char::from_u32(ch as u32).and_then(jamo) {
                Some((a, b, c)) => (uni + 10.0 * self.p_cho[a] * self.p_jung[a][b] * self.p_jong[c]) / (self.uni_total + 10.0),
                None => (uni + 1.0) / (self.uni_total + self.uni_types + 1.0),
            }
            .max(1e-12)
        };
        let tri_step = |a: u16, b: u16, cur: u16, p_back: f32| -> f32 {
            let Some(ra) = self.rows.get(&a) else { return p_back };
            let Some(i_bi) = self.bi.find(data, ra.bi, b) else { return p_back };
            let (lo, hi) = self.bi.next(data, i_bi);
            let hi = hi.min(self.tri.len);
            let (mut tot, mut cnt) = (0.0f32, 0.0f32);
            for j in lo..hi {
                let (ch, n) = self.tri.row(data, j);
                if n > 0.0 {
                    tot += n;
                    if ch == cur {
                        cnt = n;
                    }
                }
            }
            if tot > 0.0 { (cnt + M_TRI * p_back) / (tot + M_TRI) } else { p_back }
        };
        let quad_step = |a: u16, b: u16, c: u16, cur: u16, p_back: f32| -> f32 {
            let Some(ra) = self.rows.get(&a) else { return p_back };
            let Some(i_bi) = self.bi.find(data, ra.bi, b) else { return p_back };
            let r3 = self.bi.next(data, i_bi);
            let Some(i_tri) = self.tri.find(data, (r3.0, r3.1.min(self.tri.len)), c) else { return p_back };
            let (lo, hi) = self.tri.next(data, i_tri);
            let hi = hi.min(self.quad.len);
            let (mut tot, mut cnt) = (0.0f32, 0.0f32);
            for j in lo..hi {
                let (ch, n) = self.quad.row(data, j);
                tot += n;
                if ch == cur {
                    cnt = n;
                }
            }
            if tot > 0.0 { (cnt + M_QUAD * p_back) / (tot + M_QUAD) } else { p_back }
        };

        // t=0: P(c0 | p2, p1, ' ') / P(c0 | ' ')
        let p_c0_base = match self.rows.get(&SPC_CH) {
            Some(rs) if rs.bi_total > 0.0 => {
                let cnt = self.bi.find(data, rs.bi, c0).map_or(0.0, |i| self.bi.row(data, i).1);
                (cnt + 30.0 * uni_p(c0)) / (rs.bi_total + 30.0)
            }
            _ => uni_p(c0),
        }
        .max(1e-12);
        let p_c0_tri = tri_step(p1, SPC_CH, c0, p_c0_base);
        let p_c0_quad = quad_step(p2, p1, SPC_CH, c0, p_c0_tri);
        let mut ll_diff = (p_c0_quad / p_c0_base).ln();

        // t=1: P(c1 | p1, ' ', c0) / P(c1 | ' ', c0)
        if let Some(c1) = c1_opt {
            let p_c1_bi = match self.rows.get(&c0) {
                Some(rc) if rc.bi_total > 0.0 => {
                    let cnt = self.bi.find(data, rc.bi, c1).map_or(0.0, |i| self.bi.row(data, i).1);
                    (cnt + 30.0 * uni_p(c1)) / (rc.bi_total + 30.0)
                }
                _ => uni_p(c1),
            }
            .max(1e-12);
            let p_c1_base = tri_step(SPC_CH, c0, c1, p_c1_bi).max(1e-12);
            let p_c1_quad = quad_step(p1, SPC_CH, c0, c1, p_c1_base);
            ll_diff += (p_c1_quad / p_c1_base).ln();
        }
        ll_diff.clamp(-8.0, 8.0)
    }
}

/// 통합 통계 문맥 모델 (`OROTCTX1`).
pub struct ContextLm {
    buf: Arc<MappedBuf>,
    base_off: usize,
    base_len: usize,
    pub xsyll: XSyllLm,
    /// `ln(count)` 저장 (미등재 시 `None`).
    pub bi_counts: FloatHashTable,
    /// `ln P(token)` 저장 (미등재 시 `None`).
    pub uni_lp: FloatHashTable,
    pub total_ko: f32,
    pub total_en: f32,
    pub total_ko_skip: f32,
}

impl ContextLm {
    pub fn load_from_path<P: AsRef<Path>>(path: P) -> io::Result<Self> {
        let mapped = Arc::new(MappedBuf::map_file(path)?);
        let len = mapped.as_slice().len();
        Self::from_mapped_slice(mapped, 0, len)
    }

    pub fn from_bytes(bytes: Vec<u8>) -> io::Result<Self> {
        let len = bytes.len();
        Self::from_mapped_slice(Arc::new(MappedBuf::from_vec(bytes)), 0, len)
    }

    pub fn from_mapped(buf: Arc<MappedBuf>) -> io::Result<Self> {
        let len = buf.as_slice().len();
        Self::from_mapped_slice(buf, 0, len)
    }

    /// `OROT3` 단일 파일 안의 임의 오프셋 섹션에서도 복사 없이 zero-copy `mmap` 로드한다.
    pub fn from_mapped_slice(buf: Arc<MappedBuf>, base_off: usize, base_len: usize) -> io::Result<Self> {
        let data = buf.as_slice().get(base_off..base_off + base_len).ok_or_else(|| bad("slice"))?;
        if data.len() < OROTCTX_HEADER_SIZE || &data[0..8] != OROTCTX_MAGIC {
            return Err(bad("magic"));
        }
        let ver = u32::from_le_bytes(data[8..12].try_into().unwrap());
        if ver != OROTCTX_VERSION {
            return Err(bad("version"));
        }
        let f32_at = |at: usize| f32::from_le_bytes(data[at..at + 4].try_into().unwrap());
        let total_ko = f32_at(12);
        let total_en = f32_at(16);
        let total_ko_skip = f32_at(20);
        let sec = |idx: usize| -> (usize, usize) {
            let at = 24 + idx * 8;
            (u32_at(data, at), u32_at(data, at + 4))
        };
        let (x_off, x_len) = sec(0);
        let (b_off, b_len) = sec(1);
        let (u_off, u_len) = sec(2);
        let xsyll = XSyllLm::from_mapped(Arc::clone(&buf), base_off + x_off, x_len)?;
        let bi_counts = FloatHashTable::from_mapped(Arc::clone(&buf), base_off + b_off, b_len, 0.0, 18.0)?;
        let uni_lp = FloatHashTable::from_mapped(Arc::clone(&buf), base_off + u_off, u_len, -20.0, 0.0)?;
        Ok(Self { buf, base_off, base_len, xsyll, bi_counts, uni_lp, total_ko, total_en, total_ko_skip })
    }

    /// `OROT3` 패킹용 원본 바이트 슬라이스.
    pub fn raw_bytes(&self) -> &[u8] {
        &self.buf.as_slice()[self.base_off..self.base_off + self.base_len]
    }

    pub fn build_bytes(
        xsyll_bytes: &[u8],
        bi_entries: &[(u64, f32)],
        uni_entries: &[(u64, f32)],
        total_ko: f32,
        total_en: f32,
        total_ko_skip: f32,
    ) -> Vec<u8> {
        let bi_bytes = FloatHashTable::build_bytes(bi_entries, 0.0, 18.0);
        let uni_bytes = FloatHashTable::build_bytes(uni_entries, -20.0, 0.0);

        let mut header = vec![0u8; OROTCTX_HEADER_SIZE];
        header[0..8].copy_from_slice(OROTCTX_MAGIC);
        header[8..12].copy_from_slice(&OROTCTX_VERSION.to_le_bytes());
        header[12..16].copy_from_slice(&total_ko.to_le_bytes());
        header[16..20].copy_from_slice(&total_en.to_le_bytes());
        header[20..24].copy_from_slice(&total_ko_skip.to_le_bytes());

        let payloads: [&[u8]; 3] = [xsyll_bytes, &bi_bytes, &uni_bytes];
        let mut offset = OROTCTX_HEADER_SIZE;
        let mut pads = [0usize; 3];
        for (i, p) in payloads.iter().enumerate() {
            let pad = (8 - (offset % 8)) % 8;
            offset += pad;
            pads[i] = pad;
            let at = 24 + i * 8;
            header[at..at + 4].copy_from_slice(&(offset as u32).to_le_bytes());
            header[at + 4..at + 8].copy_from_slice(&(p.len() as u32).to_le_bytes());
            offset += p.len();
        }
        let mut out = header;
        for (pad, p) in pads.into_iter().zip(payloads) {
            out.resize(out.len() + pad, 0);
            out.extend_from_slice(p);
        }
        out
    }

    #[inline]
    fn eb_log_ratio(&self, bi_key: u64, lp_a: f32, lp_b: f32, total_n: f32) -> Option<f32> {
        let e_ab = (total_n * (lp_a + lp_b).exp()).max(0.0);
        let c_ab = self.bi_counts.get(bi_key).map_or(0.0, f32::exp);
        if c_ab == 0.0 && e_ab < 0.05 {
            return None;
        }
        Some(((c_ab + EB_PRIOR_M) / (e_ab + EB_PRIOR_M)).ln().clamp(-6.0, 6.0))
    }

    #[inline]
    pub fn xsyll_pmi(&self, prev: &str, cur: &str) -> f32 {
        self.xsyll.xsyll_pmi(prev, cur)
    }

    /// 한글 다중 해상도 경험 베이즈 PMI:
    /// - 표면형 바이그램 (`KS`)
    /// - 앞 어절 끝 2음절 + 현재 어절 (`K2`)
    /// - 앞 어절 끝 1음절 + 현재 어절 (`K1`)
    /// - (선택) 2어절 앞 어간 + 현재 어간 스킵 바이그램 (`K2W`)
    pub fn surf_ko_pmi(&self, prev2_stem: Option<&str>, prev: &str, cur: &str, cur_stem: &str) -> f32 {
        let prev = prev.trim_matches(|c: char| !('가'..='힣').contains(&c));
        if prev.is_empty() || cur.is_empty() || !cur.chars().all(|c| ('가'..='힣').contains(&c)) {
            return 0.0;
        }
        let mut weighted = 0.0f32;
        let mut wsum = 0.0f32;
        if let Some(lp_b) = self.uni_lp.get(hash_tagged_one(b"US", cur)) {
            // 1) 정확한 표면형 바이그램 (가장 높은 가중치)
            if let Some(lp_a) = self.uni_lp.get(hash_tagged_one(b"US", prev)) {
                if let Some(r) = self.eb_log_ratio(hash_tagged_pair(b"KS", prev, cur), lp_a, lp_b, self.total_ko) {
                    weighted += 0.55 * r;
                    wsum += 0.55;
                }
            }
            // 2) 앞 어절 끝 2음절 + 현재 표면형 (`~하게 된`, `~할 때가`)
            let p_chars = prev.chars().count();
            if p_chars >= 2 {
                let start2 = prev.char_indices().nth(p_chars - 2).map_or(0, |(i, _)| i);
                let tail2 = &prev[start2..];
                if let Some(lp_a) = self.uni_lp.get(hash_tagged_one(b"U2", tail2)) {
                    if let Some(r) = self.eb_log_ratio(hash_tagged_pair(b"K2", tail2, cur), lp_a, lp_b, self.total_ko) {
                        weighted += 0.30 * r;
                        wsum += 0.30;
                    }
                }
            }
            // 3) 앞 어절 끝 1음절 + 현재 표면형 (`~과 달리`, `~을 뺀`)
            if let Some((start1, _)) = prev.char_indices().last() {
                let tail1 = &prev[start1..];
                if let Some(lp_a) = self.uni_lp.get(hash_tagged_one(b"U1", tail1)) {
                    if let Some(r) = self.eb_log_ratio(hash_tagged_pair(b"K1", tail1, cur), lp_a, lp_b, self.total_ko) {
                        weighted += 0.15 * r;
                        wsum += 0.15;
                    }
                }
            }
        }
        // 4) 2-어절 스킵 바이그램
        if let Some(p2) = prev2_stem {
            if let (Some(lp_a), Some(lp_b)) = (
                self.uni_lp.get(hash_tagged_one(b"UST", p2)),
                self.uni_lp.get(hash_tagged_one(b"UST", cur_stem)),
            ) {
                if let Some(r) = self.eb_log_ratio(hash_tagged_pair(b"K2W", p2, cur_stem), lp_a, lp_b, self.total_ko_skip) {
                    weighted += 0.25 * r;
                    wsum += 0.25;
                }
            }
        }
        if wsum > 0.0 { (weighted / wsum).clamp(-6.0, 6.0) } else { 0.0 }
    }

    /// 한국어 조사·어미 기반 품사/격틀 호응 경험 베이즈 사후비:
    /// - `MG` (`0.70`): `(g_prev, cur)` — 예: `(OBJ, "갖고")` vs `(OBJ, "가족")`, `(CONN_JI, "좋아")` vs `(CONN_JI, "조항")`
    /// - `GG` (`0.30`): `(g_prev, g_cur)` — 예: `(OBJ, CONN_GO)` vs `(OBJ, BARE)`
    /// 미등록 명사(`외주풀을`, `분배망을`) 뒤에서도 격틀 호응을 그대로 보존한다.
    #[inline]
    pub fn morph_ko_pmi(&self, prev: &str, cur: &str) -> f32 {
        let gp = ko_gram_sig(prev);
        let gc = ko_gram_sig(cur);
        if gp.is_empty() || gc.is_empty() {
            return 0.0;
        }
        let mut weighted = 0.0f32;
        let mut wsum = 0.0f32;
        if let Some(lp_gp) = self.uni_lp.get(hash_tagged_one(b"UMG", gp)) {
            if let Some(lp_cur) = self.uni_lp.get(hash_tagged_one(b"US", cur)) {
                if let Some(r) = self.eb_log_ratio(hash_tagged_pair(b"MG", gp, cur), lp_gp, lp_cur, self.total_ko) {
                    weighted += 0.70 * r;
                    wsum += 0.70;
                }
            }
            if let Some(lp_gc) = self.uni_lp.get(hash_tagged_one(b"UMGR", gc)) {
                if let Some(r) = self.eb_log_ratio(hash_tagged_pair(b"GG", gp, gc), lp_gp, lp_gc, self.total_ko) {
                    weighted += 0.30 * r;
                    wsum += 0.30;
                }
            }
        }
        if wsum > 0.0 { (weighted / wsum).clamp(-6.0, 6.0) } else { 0.0 }
    }

    /// 영어/코딩 표면형 바이그램 경험 베이즈 PMI (`E prev cur`).
    pub fn surf_en_pmi(&self, prev: &str, cur: &str) -> f32 {
        let p = prev.trim_matches(|c: char| !c.is_ascii_alphanumeric()).to_ascii_lowercase();
        let c = cur.trim_matches(|c: char| !c.is_ascii_alphanumeric()).to_ascii_lowercase();
        if p.is_empty() || c.is_empty() {
            return 0.0;
        }
        let (Some(lp_a), Some(lp_b)) = (
            self.uni_lp.get(hash_tagged_one(b"UE", &p)),
            self.uni_lp.get(hash_tagged_one(b"UE", &c)),
        ) else {
            return 0.0;
        };
        self.eb_log_ratio(hash_tagged_pair(b"E", &p, &c), lp_a, lp_b, self.total_en).unwrap_or(0.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xsyll_and_surf_roundtrip() {
        let pack = |cs: &[u16]| cs.iter().fold(0u64, |acc, &c| (acc << 16) | c as u64);
        let (sp, end) = (SPC_CH, EOS_CH);
        let (용, 될, 때, 는, 대, bos) = ('용' as u16, '될' as u16, '때' as u16, '는' as u16, '대' as u16, BOS_CH);
        let xbytes = XSyllRows::build_bytes([
            vec![(bos as u64, 100.0), (sp as u64, 100.0), (용 as u64, 20.0), (될 as u64, 20.0), (때 as u64, 40.0), (대 as u64, 40.0), (는 as u64, 40.0), (end as u64, 100.0)],
            vec![(pack(&[용, 될]), 20.0), (pack(&[될, sp]), 20.0), (pack(&[sp, 때]), 30.0), (pack(&[sp, 대]), 30.0), (pack(&[때, 는]), 25.0), (pack(&[대, 는]), 25.0), (pack(&[는, end]), 40.0)],
            vec![(pack(&[용, 될, sp]), 20.0), (pack(&[될, sp, 때]), 20.0), (pack(&[될, sp, 대]), 1.0), (pack(&[sp, 때, 는]), 25.0), (pack(&[sp, 대, 는]), 25.0)],
            vec![(pack(&[용, 될, sp, 때]), 18.0), (pack(&[될, sp, 때, 는]), 18.0)],
        ]);
        let bi = vec![
            (hash_tagged_pair(b"KS", "사용될", "때는"), 20.0f32.ln()),
            (hash_tagged_pair(b"E", "an", "oriental"), 5.0f32.ln()),
        ];
        let uni = vec![
            (hash_tagged_one(b"US", "사용될"), (100.0f32 / 10000.0).ln()),
            (hash_tagged_one(b"US", "때는"), (200.0f32 / 10000.0).ln()),
            (hash_tagged_one(b"US", "대는"), (200.0f32 / 10000.0).ln()),
            (hash_tagged_one(b"UE", "an"), (500.0f32 / 10000.0).ln()),
            (hash_tagged_one(b"UE", "oriental"), (20.0f32 / 10000.0).ln()),
        ];
        let blob = ContextLm::build_bytes(&xbytes, &bi, &uni, 10000.0, 10000.0, 10000.0);
        let ctx = ContextLm::from_bytes(blob).expect("load roundtrip");
        assert!(ctx.xsyll_pmi("사용될", "때는") > ctx.xsyll_pmi("사용될", "대는"));
        assert!(ctx.surf_ko_pmi(None, "사용될", "때는", "때") > ctx.surf_ko_pmi(None, "사용될", "대는", "대"));
        assert!(ctx.surf_en_pmi("an", "Oriental") > 0.0);
    }

    #[test]
    fn real_ctx_v4_sanity() {
        let p = concat!(env!("CARGO_MANIFEST_DIR"), "/../../ml/ctx_v4.octx");
        if !std::path::Path::new(p).exists() {
            return;
        }
        let ctx = ContextLm::load_from_path(p).expect("load ctx_v4.octx");
        let pairs = [
            ("사용될", "때는", "대는"),
            ("존재하게", "된", "도니"),
            ("제품과", "달리", "다릴"),
            ("알고", "보니", "뵌"),
        ];
        for (prev, good, bad) in pairs {
            let g = ctx.xsyll_pmi(prev, good);
            let b = ctx.xsyll_pmi(prev, bad);
            eprintln!("xsyll({prev}, {good})={g:.3} vs ({prev}, {bad})={b:.3}");
            assert!(g > b, "expected xsyll({prev}, {good})={g} > ({prev}, {bad})={b}");
        }
        let sg = ctx.surf_ko_pmi(None, "손에", "땀을", "땀");
        let sb = ctx.surf_ko_pmi(None, "손에", "담을", "담");
        eprintln!("surf(손에, 땀을)={sg:.3} vs (손에, 담을)={sb:.3}");
        assert!(sg > sb, "expected surf(손에, 땀을)={sg} > (손에, 담을)={sb}");

        let eg = ctx.surf_en_pmi("git", "commit");
        let ec = ctx.surf_en_pmi("to", "check");
        eprintln!("en(git, commit)={eg:.3}, en(to, check)={ec:.3}");
        assert!(eg > 0.0, "expected en(git, commit) > 0, got {eg}");
        assert!(ec > 0.0, "expected en(to, check) > 0, got {ec}");
    }

    #[test]
    fn ko_gram_sig_classifies_roles() {
        assert_eq!(ko_gram_sig("외주풀을"), "OBJ");
        assert_eq!(ko_gram_sig("분배망을"), "OBJ");
        assert_eq!(ko_gram_sig("아니지만"), "CONN_JI");
        assert_eq!(ko_gram_sig("사용될"), "ADNOM_L");
        assert_eq!(ko_gram_sig("공부한"), "ADNOM_N");
        assert_eq!(ko_gram_sig("갖고"), "CONN_GO");
        assert_eq!(ko_gram_sig("가족"), "BARE");
    }

    #[test]
    fn real_ctx_v5_sanity() {
        let p = concat!(env!("CARGO_MANIFEST_DIR"), "/../../ml/ctx_v5.octx");
        if !std::path::Path::new(p).exists() {
            return;
        }
        let ctx = ContextLm::load_from_path(p).expect("load ctx_v5.octx");
        for (prev, good, bad) in [
            ("외주풀을", "갖고", "가족"),
            ("아니지만", "좋아", "조항"),
            ("있는", "곳이", "고시"),
            ("공부한", "적이", "저기"),
        ] {
            let g = ctx.morph_ko_pmi(prev, good);
            let b = ctx.morph_ko_pmi(prev, bad);
            eprintln!("morph({prev}, {good})={g:.3} vs ({prev}, {bad})={b:.3}");
            assert!(g > b, "expected morph({prev}, {good})={g} > ({prev}, {bad})={b}");
        }
        let rg = ctx.morph_ko_pmi("갖고", "있는데");
        let rb = ctx.morph_ko_pmi("가족", "있는데");
        eprintln!("morph(갖고, 있는데)={rg:.3} vs (가족, 있는데)={rb:.3}");
        assert!(rg > rb, "expected right-side morph(갖고, 있는데)={rg} > (가족, 있는데)={rb}");
    }
}

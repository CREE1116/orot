//! `orot/3` 바이너리 모델 포맷 & 크로스플랫폼 Zero-Copy `mmap` 정렬 표 (Pure-std, 외부 의존성 0).
//!
//! 특징:
//! - 정렬한 표 앞에 키 앞자리의 시작 자리를 적는다. 앞자리와 문맥은 줄마다 되풀이하지 않는다
//! - 문맥이 같은 n-gram이 이어져 있어, 한 번 훑으면 횟수·합·종류 수가 함께 나온다
//! - macOS(`mmap`), Windows(`CreateFileMappingW`/`MapViewOfFile`)는 매핑하고 나머지는 통째로 읽는다(`Owned(Vec<u8>)`)

#[cfg(any(target_os = "macos", windows))]
use std::fs::File;
use std::hash::Hasher;
use std::io;
use std::path::Path;
use std::sync::Arc;

use crate::lang_pack::FxHasher;

pub const OROT3_MAGIC: &[u8; 8] = b"OROT3BIN";
pub const OROT3_VERSION: u32 = 3;
pub const OROT3_SECTIONS: usize = 16;
pub const OROT3_HEADER_SIZE: usize = 16 + OROT3_SECTIONS * 16; // 272 bytes (8-byte aligned)

/// 섹션 인덱스 상수
pub const SEC_META: usize = 0;
pub const SEC_KO_GRAMS: usize = 1;
pub const SEC_EN_GRAMS: usize = 2;
pub const SEC_KO_VOCAB: usize = 3;
pub const SEC_EN_VOCAB: usize = 4;
pub const SEC_SYLL: usize = 5;
/// Bayes-MBR v5 확장 섹션 (기존 OROT3 헤더의 빈 슬롯 6..8 사용 — 구버전 파일과 100% 하위 호환)
pub const SEC_BAYES: usize = 6;
pub const SEC_KO_CLASS: usize = 7;
pub const SEC_CTX_LM: usize = 8;

/// 읽기 전용 메모리 매핑 또는 소유 바이트 버퍼.
pub enum MappedBuf {
    #[cfg(target_os = "macos")]
    MacMmap { ptr: *mut u8, len: usize },
    #[cfg(windows)]
    WinMmap {
        ptr: *const u8,
        len: usize,
        mapping: isize,
    },
    Owned(Vec<u8>),
}

// 읽기 전용 불변 버퍼이므로 Send + Sync 안전
unsafe impl Send for MappedBuf {}
unsafe impl Sync for MappedBuf {}

impl MappedBuf {
    #[inline]
    pub fn as_slice(&self) -> &[u8] {
        match self {
            #[cfg(target_os = "macos")]
            Self::MacMmap { ptr, len } => unsafe { std::slice::from_raw_parts(*ptr, *len) },
            #[cfg(windows)]
            Self::WinMmap { ptr, len, .. } => unsafe { std::slice::from_raw_parts(*ptr, *len) },
            Self::Owned(v) => v.as_slice(),
        }
    }

    pub fn from_vec(v: Vec<u8>) -> Self {
        Self::Owned(v)
    }

    #[cfg(target_os = "macos")]
    pub fn map_file<P: AsRef<Path>>(path: P) -> io::Result<Self> {
        use std::os::unix::io::AsRawFd;
        const PROT_READ: i32 = 1;
        const MAP_PRIVATE: i32 = 2;
        extern "C" {
            fn mmap(
                addr: *mut u8,
                length: usize,
                prot: i32,
                flags: i32,
                fd: i32,
                offset: i64,
            ) -> *mut u8;
        }
        let file = File::open(path)?;
        let len = file.metadata()?.len() as usize;
        if len == 0 {
            return Ok(Self::Owned(Vec::new()));
        }
        let ptr = unsafe { mmap(std::ptr::null_mut(), len, PROT_READ, MAP_PRIVATE, file.as_raw_fd(), 0) };
        if ptr == usize::MAX as *mut u8 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self::MacMmap { ptr, len })
    }

    #[cfg(windows)]
    pub fn map_file<P: AsRef<Path>>(path: P) -> io::Result<Self> {
        use std::os::windows::io::AsRawHandle;
        const PAGE_READONLY: u32 = 0x02;
        const FILE_MAP_READ: u32 = 0x0004;
        #[link(name = "kernel32")]
        extern "system" {
            fn CreateFileMappingW(
                hfile: isize,
                attrs: *const u8,
                protect: u32,
                max_high: u32,
                max_low: u32,
                name: *const u16,
            ) -> isize;
            fn MapViewOfFile(
                hmapping: isize,
                access: u32,
                off_high: u32,
                off_low: u32,
                bytes: usize,
            ) -> *const u8;
            fn CloseHandle(h: isize) -> i32;
        }
        let file = File::open(path)?;
        let len = file.metadata()?.len() as usize;
        if len == 0 {
            return Ok(Self::Owned(Vec::new()));
        }
        let mapping = unsafe {
            CreateFileMappingW(
                file.as_raw_handle() as isize,
                std::ptr::null(),
                PAGE_READONLY,
                0,
                0,
                std::ptr::null(),
            )
        };
        if mapping == 0 {
            return Err(io::Error::last_os_error());
        }
        let ptr = unsafe { MapViewOfFile(mapping, FILE_MAP_READ, 0, 0, len) };
        if ptr.is_null() {
            let err = io::Error::last_os_error();
            unsafe {
                CloseHandle(mapping);
            }
            return Err(err);
        }
        Ok(Self::WinMmap { ptr, len, mapping })
    }

    // 리눅스에서는 매핑한 파일을 덮어쓰면 프로세스가 SIGBUS로 죽는다. 사용자가 model.orot을 갈아 끼우므로 통째로 읽는다
    #[cfg(not(any(target_os = "macos", windows)))]
    pub fn map_file<P: AsRef<Path>>(path: P) -> io::Result<Self> {
        Ok(Self::Owned(std::fs::read(path)?))
    }
}

impl Drop for MappedBuf {
    fn drop(&mut self) {
        match self {
            #[cfg(target_os = "macos")]
            Self::MacMmap { ptr, len } => {
                extern "C" {
                    fn munmap(addr: *mut u8, length: usize) -> i32;
                }
                if *len > 0 {
                    unsafe {
                        munmap(*ptr, *len);
                    }
                }
            }
            #[cfg(windows)]
            Self::WinMmap { ptr, mapping, .. } => {
                #[link(name = "kernel32")]
                extern "system" {
                    fn UnmapViewOfFile(addr: *const u8) -> i32;
                    fn CloseHandle(h: isize) -> i32;
                }
                unsafe {
                    if !ptr.is_null() {
                        UnmapViewOfFile(*ptr);
                    }
                    if *mapping != 0 {
                        CloseHandle(*mapping);
                    }
                }
            }
            Self::Owned(_) => {}
        }
    }
}

/// 양수 f32 (값 >= 1.0, 최대 2^31) -> N비트 미니플로트 (5bit exp + (N-5)bit mantissa).
#[inline]
pub fn pack_pos_f32(v: f32, mant_bits: u32) -> u32 {
    if v <= 0.0 {
        return 0;
    }
    let bits = v.to_bits();
    let exp = ((bits >> 23) & 0xFF) as i32 - 127;
    if exp < 0 {
        return 1;
    }
    let e = (exp as u32).min(31);
    let m = (bits >> (23 - mant_bits)) & ((1u32 << mant_bits) - 1);
    let packed = (e << mant_bits) | m;
    if packed == 0 { 1 } else { packed }
}

#[inline]
pub fn unpack_pos_f32(packed: u32, mant_bits: u32) -> f32 {
    if packed == 0 {
        return 0.0;
    }
    let e = (packed >> mant_bits) & 0x1F;
    let m = packed & ((1u32 << mant_bits) - 1);
    let bits = ((e + 127) << 23) | (m << (23 - mant_bits));
    f32::from_bits(bits)
}

#[inline]
pub fn u32_at(data: &[u8], at: usize) -> usize {
    data.get(at..at + 4).map_or(0, |b| u32::from_le_bytes(b.try_into().unwrap()) as usize)
}

fn push_u32(out: &mut Vec<u8>, v: usize) {
    out.extend_from_slice(&u32::try_from(v).expect("표가 너무 크다").to_le_bytes());
}

/// 헤더의 체크섬 자리(12..16)를 뺀 파일 내용의 체크섬
pub fn checksum(file: &[u8]) -> u32 {
    let mut h = FxHasher::default();
    let words = file[16..].chunks_exact(8);
    let rest = words.remainder();
    words.for_each(|w| h.write_u64(u64::from_le_bytes(w.try_into().unwrap())));
    h.write(rest);
    let h = h.finish();
    (h ^ h >> 32) as u32
}

fn invalid(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, format!("invalid {what} table"))
}

/// 정렬한 `keys`(0..buckets)마다 시작 자리. 끝에 총 개수를 더 적는다.
fn push_starts(out: &mut Vec<u8>, buckets: usize, keys: impl Iterator<Item = usize>) {
    let mut starts = vec![0usize; buckets + 1];
    keys.for_each(|k| starts[k + 1] += 1);
    let mut sum = 0;
    for n in starts {
        sum += n;
        push_u32(out, sum);
    }
}

/// 키 3~5-gram. 문맥(글자 넷, 24비트)의 가까운 두 글자로 구간을 찾고, 구간 안에서 먼 두 글자를 찾는다.
/// 그래서 한 글자를 예측할 때 보는 문맥 셋(2·3·4글자)이 모두 한 구간에 있다.
///
/// `구간 시작 u32 × 4097 | 문맥 (먼 두 글자 12비트, 첫 줄 자리 20비트) u32 × (개수 + 1) | 줄 (글자 6비트, 횟수 10비트) u16`
#[derive(Clone)]
pub struct GramTable {
    buf: Arc<MappedBuf>,
    /// 문맥 표와 줄 표의 자리, 파일에서 이 표가 끝나는 자리
    at: [usize; 4],
}

const GRAM_BUCKETS: usize = 1 << 12;
const GRAM_MANT: u32 = 5;

impl GramTable {
    pub fn from_mapped(buf: Arc<MappedBuf>, offset: usize, len: usize) -> io::Result<Self> {
        let data = buf.as_slice().get(..offset + len).ok_or_else(|| invalid("gram"))?;
        let ctxs = offset + (GRAM_BUCKETS + 1) * 4;
        let rows = ctxs + (u32_at(data, ctxs - 4) + 1) * 4;
        if rows > data.len() || rows + (u32_at(data, rows - 4) & 0xF_FFFF) * 2 != data.len() {
            return Err(invalid("gram"));
        }
        let at = [offset, ctxs, rows, data.len()];
        Ok(Self { buf, at })
    }

    /// `(문맥 << 6 | 글자, 횟수)`
    pub fn build(mut grams: Vec<(u32, f32)>) -> Self {
        let near_first = |g: u32| (g >> 6 & 0xFFF) << 12 | g >> 18;
        grams.sort_unstable_by_key(|g| (near_first(g.0), g.0 & 0x3F));
        grams.dedup_by_key(|g| g.0);
        assert!(grams.len() < 1 << 20, "키 n-gram이 너무 많다");
        let mut ctxs: Vec<(usize, usize)> = grams.iter().enumerate().map(|(i, g)| (near_first(g.0) as usize, i)).collect();
        ctxs.dedup_by_key(|c| c.0);
        let mut out = Vec::new();
        push_starts(&mut out, GRAM_BUCKETS, ctxs.iter().map(|c| c.0 >> 12));
        for &(c, i) in ctxs.iter().chain([&(0, grams.len())]) {
            push_u32(&mut out, (c & 0xFFF) << 20 | i);
        }
        for (g, n) in grams {
            let row = (g & 0x3F) << (GRAM_MANT + 5) | pack_pos_f32(n, GRAM_MANT);
            out.extend_from_slice(&(row as u16).to_le_bytes());
        }
        let len = out.len();
        Self::from_mapped(Arc::new(MappedBuf::from_vec(out)), 0, len).expect("방금 만든 표")
    }

    pub fn bytes(&self) -> &[u8] {
        &self.buf.as_slice()[self.at[0]..self.at[3]]
    }

    /// 가까운 두 글자 `near`로 끝나는 문맥들의 구간
    #[inline]
    pub fn near(&self, near: u32) -> (usize, usize) {
        let data = self.buf.as_slice();
        let at = self.at[0] + near as usize * 4;
        (u32_at(data, at), u32_at(data, at + 4))
    }

    /// `near` 구간에서 먼 두 글자가 `far`인 문맥 뒤에 `sym`이 온 횟수, 문맥의 총 횟수, 이어진 종류 수
    #[inline]
    pub fn get(&self, (mut lo, end): (usize, usize), far: u32, sym: u32) -> Option<(f32, f32, f32)> {
        let data = &self.buf.as_slice()[..self.at[3]];
        let (mut hi, low) = (end.min(lo + far as usize + 1), far as usize);
        let entry = |i: usize| u32_at(data, self.at[1] + i * 4);
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            if entry(mid) >> 20 < low { lo = mid + 1 } else { hi = mid }
        }
        if lo >= end || entry(lo) >> 20 != low {
            return None;
        }
        let row = |i: usize| self.at[2] + (i & 0xF_FFFF) * 2;
        let rows = data.get(row(entry(lo))..row(entry(lo + 1)))?;
        let (mut count, mut total) = (0.0, 0.0);
        for r in rows.chunks_exact(2) {
            let r = u16::from_le_bytes([r[0], r[1]]) as u32;
            let n = unpack_pos_f32(r & 0x3FF, GRAM_MANT);
            total += n;
            if r >> 10 == sym {
                count = n;
            }
        }
        Some((count, total, (rows.len() / 2) as f32))
    }

    /// Modified Kneser-Ney (MKN) 조회: `(count, total, d_sum)` 반환.
    /// 기존 `GramTable` 바이너리 포맷 그대로(0 B 추가), 루프 1회전으로 3-discount 합계
    /// `D1*N1 + D2*N2 + D3+*N3+`를 계산해 Σ P_MKN(w|h) = 1.0을 엄격히 보존한다.
    #[inline]
    pub fn get_mkn(&self, (mut lo, end): (usize, usize), far: u32, sym: u32) -> Option<(f32, f32, f32)> {
        const D1: f32 = 0.75;
        const D2: f32 = 1.00;
        const D3: f32 = 1.25;
        let data = &self.buf.as_slice()[..self.at[3]];
        let (mut hi, low) = (end.min(lo + far as usize + 1), far as usize);
        let entry = |i: usize| u32_at(data, self.at[1] + i * 4);
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            if entry(mid) >> 20 < low { lo = mid + 1 } else { hi = mid }
        }
        if lo >= end || entry(lo) >> 20 != low {
            return None;
        }
        let row = |i: usize| self.at[2] + (i & 0xF_FFFF) * 2;
        let rows = data.get(row(entry(lo))..row(entry(lo + 1)))?;
        let (mut count, mut total, mut d_sum) = (0.0f32, 0.0f32, 0.0f32);
        for r in rows.chunks_exact(2) {
            let r = u16::from_le_bytes([r[0], r[1]]) as u32;
            let n = unpack_pos_f32(r & 0x3FF, GRAM_MANT);
            total += n;
            let d = if n < 1.5 { D1.min(n) } else if n < 2.5 { D2.min(n) } else { D3.min(n) };
            d_sum += d;
            if r >> 10 == sym {
                count = n;
            }
        }
        Some((count, total, d_sum))
    }

    /// 저장된 모든 `(packed_gram_u32, count_f32)` 항목을 복원한다 (엔트로피 프루닝용).
    pub fn to_vec(&self) -> Vec<(u32, f32)> {
        let data = &self.buf.as_slice()[..self.at[3]];
        let mut out = Vec::new();
        for near in 0..GRAM_BUCKETS {
            let lo = u32_at(data, self.at[0] + near * 4);
            let hi = u32_at(data, self.at[0] + (near + 1) * 4);
            for idx in lo..hi {
                let e = u32_at(data, self.at[1] + idx * 4);
                let e_next = u32_at(data, self.at[1] + (idx + 1) * 4);
                let far = (e >> 20) as u32;
                let r_lo = self.at[2] + (e & 0xF_FFFF) * 2;
                let r_hi = self.at[2] + (e_next & 0xF_FFFF) * 2;
                if r_hi > data.len() || r_lo > r_hi {
                    continue;
                }
                for r in data[r_lo..r_hi].chunks_exact(2) {
                    let raw = u16::from_le_bytes([r[0], r[1]]) as u32;
                    let sym = raw >> 10;
                    let n = unpack_pos_f32(raw & 0x3FF, GRAM_MANT);
                    let g = (far << 18) | ((near as u32) << 6) | sym;
                    out.push((g, n));
                }
            }
        }
        out
    }
}

/// 낱말과 앞말 짝의 로그 확률. 해시 앞자리로 구간을 찾고, 구간(평균 여덟 줄 아래)에서 다음 22비트를 견준다.
///
/// `앞자리 비트 수 u32 | 구간 시작 u32 × (2^비트 + 1) | 줄 (해시 22비트, 값 10비트) u32`
#[derive(Clone)]
pub struct VocabTable {
    buf: Arc<MappedBuf>,
    bits: u32,
    starts: usize,
    rows: usize,
    end: usize,
}

const VOCAB_MIN_LP: f32 = -24.0;
const VOCAB_SCALE: f32 = 1023.0 / 24.0;

/// FNV는 마지막 글자가 윗자리까지 퍼지지 않는다
fn spread(h: u64) -> u64 {
    (h ^ h >> 32).wrapping_mul(0x9E37_79B9_7F4A_7C15)
}

impl VocabTable {
    #[inline]
    pub fn bytes(&self) -> &[u8] {
        &self.buf.as_slice()[self.starts - 4..self.end]
    }

    pub fn from_mapped(buf: Arc<MappedBuf>, offset: usize, len: usize) -> io::Result<Self> {
        let data = buf.as_slice().get(..offset + len).ok_or_else(|| invalid("vocab"))?;
        let (bits, starts, end) = (u32_at(data, offset) as u32, offset + 4, data.len());
        if len < 4 || !(1..=24).contains(&bits) {
            return Err(invalid("vocab"));
        }
        let rows = starts + ((1 << bits) + 1) * 4;
        if rows > end || rows + u32_at(data, rows - 4) * 4 != end {
            return Err(invalid("vocab"));
        }
        Ok(Self { buf, bits, starts, rows, end })
    }

    pub fn build_bytes(entries: &[(u64, f32)]) -> Vec<u8> {
        let bits = (entries.len() / 4).max(2).ilog2();
        let mut rows: Vec<(u64, f32)> = entries.iter().map(|&(h, lp)| (spread(h) >> (42 - bits), lp)).collect();
        rows.sort_unstable_by(|a, b| a.0.cmp(&b.0).then(b.1.total_cmp(&a.1)));
        rows.dedup_by_key(|r| r.0);
        let mut out = Vec::new();
        push_u32(&mut out, bits as usize);
        push_starts(&mut out, 1 << bits, rows.iter().map(|r| (r.0 >> 22) as usize));
        for (h, lp) in rows {
            let q = ((lp.clamp(VOCAB_MIN_LP, 0.0) - VOCAB_MIN_LP) * VOCAB_SCALE).round() as u32;
            out.extend_from_slice(&((h as u32) << 10 | q).to_le_bytes());
        }
        out
    }

    #[inline]
    pub fn get(&self, h: u64) -> Option<f32> {
        let data = &self.buf.as_slice()[..self.end];
        let h = spread(h) >> (42 - self.bits);
        let bucket = self.starts + (h >> 22) as usize * 4;
        let rows = data.get(self.rows + u32_at(data, bucket) * 4..self.rows + u32_at(data, bucket + 4) * 4)?;
        let row = rows.chunks_exact(4).map(|r| u32::from_le_bytes(r.try_into().unwrap())).find(|r| r >> 10 == h as u32 & 0x3F_FFFF)?;
        Some(VOCAB_MIN_LP + (row & 0x3FF) as f32 / VOCAB_SCALE)
    }

    /// 기존 압축 테이블에 새 `(fnv1a_64, logp)` 항목들을 무손실 병합한 새 `VocabTable` 바이트를 만든다.
    pub fn filter_out_bytes(&self, remove_hashes: &[u64]) -> Vec<u8> {
        let mut rm_keys: Vec<u64> = remove_hashes
            .iter()
            .map(|&h| spread(h) >> (42 - self.bits))
            .collect();
        rm_keys.sort_unstable();
        rm_keys.dedup();
        let data = &self.buf.as_slice()[..self.end];
        let n_buckets = 1usize << self.bits;
        let mut rows: Vec<(u64, u32)> = Vec::with_capacity((self.end - self.rows) / 4);
        for b in 0..n_buckets {
            let s = u32_at(data, self.starts + b * 4);
            let e = u32_at(data, self.starts + (b + 1) * 4);
            for chunk in data[self.rows + s * 4..self.rows + e * 4].chunks_exact(4) {
                let r = u32::from_le_bytes(chunk.try_into().unwrap());
                let key = ((b as u64) << 22) | ((r >> 10) as u64);
                if rm_keys.binary_search(&key).is_err() {
                    rows.push((key, r & 0x3FF));
                }
            }
        }
        let mut out = Vec::new();
        push_u32(&mut out, self.bits as usize);
        push_starts(&mut out, n_buckets, rows.iter().map(|r| (r.0 >> 22) as usize));
        for &(key, q) in &rows {
            push_u32(&mut out, (((key & 0x3F_FFFF) as usize) << 10) | (q as usize));
        }
        out
    }

    pub fn merge_bytes(&self, extra: &[(u64, f32)]) -> Vec<u8> {
        let data = &self.buf.as_slice()[..self.end];
        let n_buckets = 1usize << self.bits;
        let mut rows: Vec<(u64, u32)> = Vec::with_capacity((self.end - self.rows) / 4 + extra.len());
        for b in 0..n_buckets {
            let s = u32_at(data, self.starts + b * 4);
            let e = u32_at(data, self.starts + (b + 1) * 4);
            for chunk in data[self.rows + s * 4..self.rows + e * 4].chunks_exact(4) {
                let r = u32::from_le_bytes(chunk.try_into().unwrap());
                let key = ((b as u64) << 22) | ((r >> 10) as u64);
                rows.push((key, r & 0x3FF));
            }
        }
        for &(h, lp) in extra {
            let key = spread(h) >> (42 - self.bits);
            let q = ((lp.clamp(VOCAB_MIN_LP, 0.0) - VOCAB_MIN_LP) * VOCAB_SCALE).round() as u32;
            rows.push((key, q));
        }
        rows.sort_unstable_by(|a, b| a.0.cmp(&b.0).then(b.1.cmp(&a.1)));
        rows.dedup_by_key(|r| r.0);
        let mut out = Vec::new();
        push_u32(&mut out, self.bits as usize);
        push_starts(&mut out, n_buckets, rows.iter().map(|r| (r.0 >> 22) as usize));
        for (k, q) in rows {
            out.extend_from_slice(&(((k as u32) << 10) | q).to_le_bytes());
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grams_share_their_context() {
        let (far, near) = (5 << 6 | 6, 7 << 6 | 8);
        let gram = |far: u32, near: u32, sym: u32| far << 18 | near << 6 | sym;
        let t = GramTable::build(vec![(gram(far, near, 3), 100.0), (gram(far, near, 1), 28.0), (gram(0, near, 3), 7.0)]);
        let get = |far, near, sym| t.get(t.near(near), far, sym);
        assert_eq!(get(far, near, 3), Some((100.0, 128.0, 2.0)));
        assert_eq!(get(far, near, 2), Some((0.0, 128.0, 2.0)));
        assert_eq!(get(0, near, 3), Some((7.0, 7.0, 1.0)));
        assert_eq!(get(6, near, 3), None);
        assert_eq!(get(0, near + 1, 3), None);
        let none = GramTable::build(vec![]);
        assert_eq!(none.get(none.near(near), 0, 3), None);
        assert!(GramTable::from_mapped(Arc::new(MappedBuf::from_vec(vec![9; 40_000])), 0, 40_000).is_err());
        assert!(VocabTable::from_mapped(Arc::new(MappedBuf::from_vec(vec![9; 40])), 0, 40).is_err());
    }
}

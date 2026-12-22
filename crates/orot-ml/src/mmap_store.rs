//! `orot/3` 바이너리 모델 포맷 & 크로스플랫폼 Zero-Copy `mmap` 정적 해시 테이블 (Pure-std, 외부 의존성 0).
//!
//! 특징:
//! - Frequency-Ordered Linear Probing + Lemire fast range (로드팩터 80%, 나눗셈 0)
//! - 빈도 높은(Hot) 엔트리를 먼저 삽입해 자주 조회되는 n-gram/단어는 probe 0(첫 슬롯)에서 즉시 히트
//! - Unix(`mmap`), Windows(`CreateFileMappingW`/`MapViewOfFile`), WASM(`Owned(Vec<u8>)`) 모두 지원

use std::fs::File;
use std::io;
use std::path::Path;
use std::sync::Arc;

pub const OROT3_MAGIC: &[u8; 8] = b"OROT3BIN";
pub const OROT3_VERSION: u32 = 1;
pub const OROT3_SECTIONS: usize = 16;
pub const OROT3_HEADER_SIZE: usize = 16 + OROT3_SECTIONS * 16; // 272 bytes (8-byte aligned)

/// 섹션 인덱스 상수
pub const SEC_META: usize = 0;
pub const SEC_KO_GRAMS35: usize = 1;
pub const SEC_KO_CTX34: usize = 2;
pub const SEC_EN_GRAMS35: usize = 3;
pub const SEC_EN_CTX34: usize = 4;
pub const SEC_KO_VOCAB: usize = 5;
pub const SEC_EN_VOCAB: usize = 6;
pub const SEC_SYLL: usize = 7;

/// 읽기 전용 메모리 매핑 또는 소유 바이트 버퍼.
pub enum MappedBuf {
    #[cfg(unix)]
    UnixMmap { ptr: *mut u8, len: usize },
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
            #[cfg(unix)]
            Self::UnixMmap { ptr, len } => unsafe { std::slice::from_raw_parts(*ptr, *len) },
            #[cfg(windows)]
            Self::WinMmap { ptr, len, .. } => unsafe { std::slice::from_raw_parts(*ptr, *len) },
            Self::Owned(v) => v.as_slice(),
        }
    }

    pub fn from_vec(v: Vec<u8>) -> Self {
        Self::Owned(v)
    }

    #[cfg(unix)]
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
        Ok(Self::UnixMmap { ptr, len })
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

    #[cfg(not(any(unix, windows)))]
    pub fn map_file<P: AsRef<Path>>(path: P) -> io::Result<Self> {
        Ok(Self::Owned(std::fs::read(path)?))
    }
}

impl Drop for MappedBuf {
    fn drop(&mut self) {
        match self {
            #[cfg(unix)]
            Self::UnixMmap { ptr, len } => {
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

#[inline]
pub fn mix32(mut x: u32) -> u32 {
    x ^= x >> 16;
    x = x.wrapping_mul(0x85eb_ca6b);
    x ^= x >> 13;
    x = x.wrapping_mul(0xc2b2_ae35);
    x ^ (x >> 16)
}

#[inline]
pub fn fast_range(hash: u32, cap: usize) -> usize {
    ((hash as u64 * cap as u64) >> 32) as usize
}

/// 8바이트/슬롯 정적 해시 테이블 (`key: u32` != 0, `val: f32`).
#[derive(Clone)]
pub struct StaticU32F32Table {
    buf: Arc<MappedBuf>,
    offset: usize,
    cap: usize,
}

impl StaticU32F32Table {
    pub fn from_mapped(buf: Arc<MappedBuf>, offset: usize, len: usize) -> io::Result<Self> {
        if len % 8 != 0 || offset + len > buf.as_slice().len() {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "invalid u32f32 table"));
        }
        Ok(Self {
            buf,
            offset,
            cap: len / 8,
        })
    }

    pub fn build_bytes(entries: &[(u32, f32)]) -> Vec<u8> {
        if entries.is_empty() {
            return Vec::new();
        }
        // 빈도 내림차순 정렬 -> Hot 엔트리가 probe 0에 배치됨
        let mut sorted: Vec<(u32, f32)> = entries.iter().copied().filter(|&(k, _)| k != 0).collect();
        sorted.sort_unstable_by(|a, b| b.1.total_cmp(&a.1));
        let cap = ((sorted.len() * 10) / 8 + 16).max(16);
        let mut raw = vec![0u8; cap * 8];
        for (k, v) in sorted {
            let mut idx = fast_range(mix32(k), cap);
            loop {
                let off = idx * 8;
                let cur = u32::from_le_bytes(raw[off..off + 4].try_into().unwrap());
                if cur == 0 || cur == k {
                    raw[off..off + 4].copy_from_slice(&k.to_le_bytes());
                    raw[off + 4..off + 8].copy_from_slice(&v.to_le_bytes());
                    break;
                }
                idx += 1;
                if idx == cap {
                    idx = 0;
                }
            }
        }
        raw
    }

    #[inline]
    pub fn get(&self, key: u32) -> f32 {
        if self.cap == 0 || key == 0 {
            return 0.0;
        }
        let data = &self.buf.as_slice()[self.offset..self.offset + self.cap * 8];
        let mut idx = fast_range(mix32(key), self.cap);
        loop {
            let off = idx * 8;
            let k = u32::from_le_bytes([data[off], data[off + 1], data[off + 2], data[off + 3]]);
            if k == key {
                return f32::from_le_bytes([
                    data[off + 4],
                    data[off + 5],
                    data[off + 6],
                    data[off + 7],
                ]);
            }
            if k == 0 {
                return 0.0;
            }
            idx += 1;
            if idx == self.cap {
                idx = 0;
            }
        }
    }

    pub fn is_empty(&self) -> bool {
        self.cap == 0
    }
}

/// 12바이트/슬롯 정적 해시 테이블 (`key: u32` != 0, `tot: f32`, `ty: f32`).
#[derive(Clone)]
pub struct StaticCtx34Table {
    buf: Arc<MappedBuf>,
    offset: usize,
    cap: usize,
}

impl StaticCtx34Table {
    pub fn from_mapped(buf: Arc<MappedBuf>, offset: usize, len: usize) -> io::Result<Self> {
        if len % 12 != 0 || offset + len > buf.as_slice().len() {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "invalid ctx34 table"));
        }
        Ok(Self {
            buf,
            offset,
            cap: len / 12,
        })
    }

    pub fn build_bytes(entries: &[(u32, (f32, f32))]) -> Vec<u8> {
        if entries.is_empty() {
            return Vec::new();
        }
        let mut sorted: Vec<(u32, (f32, f32))> =
            entries.iter().copied().filter(|&(k, _)| k != 0).collect();
        sorted.sort_unstable_by(|a, b| b.1 .0.total_cmp(&a.1 .0));
        let cap = ((sorted.len() * 10) / 8 + 16).max(16);
        let mut raw = vec![0u8; cap * 12];
        for (k, (tot, ty)) in sorted {
            let mut idx = fast_range(mix32(k), cap);
            loop {
                let off = idx * 12;
                let cur = u32::from_le_bytes(raw[off..off + 4].try_into().unwrap());
                if cur == 0 || cur == k {
                    raw[off..off + 4].copy_from_slice(&k.to_le_bytes());
                    raw[off + 4..off + 8].copy_from_slice(&tot.to_le_bytes());
                    raw[off + 8..off + 12].copy_from_slice(&ty.to_le_bytes());
                    break;
                }
                idx += 1;
                if idx == cap {
                    idx = 0;
                }
            }
        }
        raw
    }

    #[inline]
    pub fn get(&self, key: u32) -> Option<(f32, f32)> {
        if self.cap == 0 || key == 0 {
            return None;
        }
        let data = &self.buf.as_slice()[self.offset..self.offset + self.cap * 12];
        let mut idx = fast_range(mix32(key), self.cap);
        loop {
            let off = idx * 12;
            let k = u32::from_le_bytes([data[off], data[off + 1], data[off + 2], data[off + 3]]);
            if k == key {
                let tot = f32::from_le_bytes([
                    data[off + 4],
                    data[off + 5],
                    data[off + 6],
                    data[off + 7],
                ]);
                let ty = f32::from_le_bytes([
                    data[off + 8],
                    data[off + 9],
                    data[off + 10],
                    data[off + 11],
                ]);
                return Some((tot, ty));
            }
            if k == 0 {
                return None;
            }
            idx += 1;
            if idx == self.cap {
                idx = 0;
            }
        }
    }
}

/// 8바이트/슬롯 정적 어휘 테이블 (`h48 << 16 | quant_u16`, logp 범위 `[-24.0, 0.0]`, 정밀도 0.00037).
#[derive(Clone)]
pub struct StaticVocabTable {
    buf: Arc<MappedBuf>,
    offset: usize,
    cap: usize,
}

const VOCAB_MIN_LP: f32 = -24.0;
const VOCAB_SCALE: f32 = 65535.0 / 24.0;

#[inline]
fn quant_logp(lp: f32) -> u16 {
    let clamped = lp.clamp(VOCAB_MIN_LP, 0.0);
    ((clamped - VOCAB_MIN_LP) * VOCAB_SCALE).round() as u16
}

#[inline]
fn dequant_logp(q: u16) -> f32 {
    VOCAB_MIN_LP + (q as f32) / VOCAB_SCALE
}

#[inline]
fn hash_to_tag48(h: u64) -> u64 {
    let t = h >> 16;
    if t == 0 { 1 } else { t }
}

impl StaticVocabTable {
    pub fn from_mapped(buf: Arc<MappedBuf>, offset: usize, len: usize) -> io::Result<Self> {
        if len % 8 != 0 || offset + len > buf.as_slice().len() {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "invalid vocab table"));
        }
        Ok(Self {
            buf,
            offset,
            cap: len / 8,
        })
    }

    pub fn build_bytes(entries: &[(u64, f32)]) -> Vec<u8> {
        if entries.is_empty() {
            return Vec::new();
        }
        // 고빈도(logp 큰 순) 먼저 배치 -> 자주 쓰이는 단어는 probe 0
        let mut sorted: Vec<(u64, f32)> = entries.to_vec();
        sorted.sort_unstable_by(|a, b| b.1.total_cmp(&a.1));
        let cap = ((sorted.len() * 10) / 8 + 16).max(16);
        let mut raw = vec![0u8; cap * 8];
        for (h, lp) in sorted {
            let tag = hash_to_tag48(h);
            let packed = (tag << 16) | (quant_logp(lp) as u64);
            let mut idx = fast_range(mix32(h as u32 ^ (h >> 32) as u32), cap);
            loop {
                let off = idx * 8;
                let cur = u64::from_le_bytes(raw[off..off + 8].try_into().unwrap());
                if cur == 0 || (cur >> 16) == tag {
                    raw[off..off + 8].copy_from_slice(&packed.to_le_bytes());
                    break;
                }
                idx += 1;
                if idx == cap {
                    idx = 0;
                }
            }
        }
        raw
    }

    #[inline]
    pub fn get(&self, h: u64) -> Option<f32> {
        if self.cap == 0 {
            return None;
        }
        let data = &self.buf.as_slice()[self.offset..self.offset + self.cap * 8];
        let tag = hash_to_tag48(h);
        let mut idx = fast_range(mix32(h as u32 ^ (h >> 32) as u32), self.cap);
        loop {
            let off = idx * 8;
            let slot = u64::from_le_bytes([
                data[off],
                data[off + 1],
                data[off + 2],
                data[off + 3],
                data[off + 4],
                data[off + 5],
                data[off + 6],
                data[off + 7],
            ]);
            if slot == 0 {
                return None;
            }
            if (slot >> 16) == tag {
                return Some(dequant_logp((slot & 0xFFFF) as u16));
            }
            idx += 1;
            if idx == self.cap {
                idx = 0;
            }
        }
    }
}

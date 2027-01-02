//! `OPACK1` 언어별 독립 제로카피 `mmap` 팩 포맷 & `MmapLangPack` 트레이트 (Pure-std, 외부 의존성 0).
//!
//! 각 언어(`ko.opack`, `en.opack`, 향후 `ja.opack`, `ru.opack` 등)는 독립된 `OPACK1` 파일로 배포되며,
//! 사용자가 선택한 언어팩만 런타임에 제로카피 `mmap`으로 올려 `V6Decoder` / `Bayes-MBR`을 구성한다.
//!
//! 바이너리 레이아웃 (160바이트 헤더, 8바이트 정렬):
//!   [0..8]    magic:    b"OPACK1\0\0"
//!   [8..12]   version:  u32 LE (= 1)
//!   [12..16]  checksum: u32 LE (`mmap_store::checksum`, [0..12] + [16..] FNV)
//!   [16..24]  lang_id:  [u8; 8] (ASCII, null-padded, 예: "ko", "en", "ja")
//!   [24..32]  flags:    u64 LE (예약, 0)
//!   [32..160] sections: 8 × (offset: u64 LE, len: u64 LE)

use std::fs;
use std::io;
use std::path::Path;
use std::sync::Arc;

use crate::mmap_store::{checksum, MappedBuf};

pub const OPACK_MAGIC: &[u8; 8] = b"OPACK1\0\0";
pub const OPACK_VERSION: u32 = 1;
pub const OPACK_SECTIONS: usize = 8;
pub const OPACK_HEADER_SIZE: usize = 32 + OPACK_SECTIONS * 16; // 160 bytes

/// `OPACK1` 섹션 인덱스
pub const OPACK_META: usize = 0;
pub const OPACK_GRAMS: usize = 1;
pub const OPACK_VOCAB: usize = 2;
pub const OPACK_SYLL: usize = 3;
pub const OPACK_BAYES: usize = 4;
pub const OPACK_CLASS: usize = 5;
pub const OPACK_CTX_LM: usize = 6;
pub const OPACK_EXTRA: usize = 7;

/// `OPACK_EXTRA` 내부 태그 기반 순수 그래프 번들(`GRPH1`) 매직 및 청크 태그.
pub const GRAPH_BUNDLE_MAGIC: &[u8; 8] = b"GRPH1\0\0\0";
pub const TAG_UNITIG: &[u8; 4] = b"UNTG";
pub const TAG_BRIDGE: &[u8; 4] = b"BRDG";
pub const TAG_PCHAN: &[u8; 4] = b"PCHN";
pub const TAG_SWALPHA: &[u8; 4] = b"SWAL";

/// `(tag, payload)` 목록을 `OPACK_EXTRA`용 `GRPH1` 바이너리 번들로 직렬화한다.
pub fn encode_graph_bundle(chunks: &[(&[u8; 4], &[u8])]) -> Vec<u8> {
    let active: Vec<(&[u8; 4], &[u8])> = chunks.iter().copied().filter(|(_, p)| !p.is_empty()).collect();
    if active.is_empty() {
        return Vec::new();
    }
    let total: usize = 12 + active.iter().map(|(_, p)| 8 + p.len()).sum::<usize>();
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(GRAPH_BUNDLE_MAGIC);
    out.extend_from_slice(&(active.len() as u32).to_le_bytes());
    for (tag, payload) in active {
        out.extend_from_slice(tag);
        out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        out.extend_from_slice(payload);
    }
    out
}

/// `OPACK_EXTRA` 슬라이스에서 `GRPH1` 번들의 `(tag, payload)` 목록을 파싱한다.
pub fn decode_graph_bundle(data: &[u8]) -> io::Result<Vec<([u8; 4], &[u8])>> {
    if data.is_empty() {
        return Ok(Vec::new());
    }
    if data.len() < 12 || &data[0..8] != GRAPH_BUNDLE_MAGIC {
        return Ok(Vec::new()); // 알 수 없는 확장 포맷은 하위 호환을 위해 무시
    }
    let n = u32::from_le_bytes(data[8..12].try_into().unwrap()) as usize;
    let mut cur = 12usize;
    let mut out = Vec::with_capacity(n.min(16));
    for _ in 0..n {
        if cur + 8 > data.len() {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "truncated GRPH1 chunk header"));
        }
        let tag: [u8; 4] = data[cur..cur + 4].try_into().unwrap();
        let len = u32::from_le_bytes(data[cur + 4..cur + 8].try_into().unwrap()) as usize;
        cur += 8;
        if cur + len > data.len() {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "truncated GRPH1 chunk payload"));
        }
        out.push((tag, &data[cur..cur + len]));
        cur += len;
    }
    Ok(out)
}

/// 언어별 독립 `mmap` 팩의 공통 메타 인터페이스.
/// `ko`, `en`뿐 아니라 향후 `ja`, `ru` 등 새 언어팩도 동일한 포맷과 트레이트로 확장한다.
pub trait MmapLangPack: Send + Sync {
    fn lang_id(&self) -> &str;
    fn version(&self) -> &str;
    fn has_syll_lm(&self) -> bool {
        false
    }
    fn has_ctx_lm(&self) -> bool {
        false
    }
}

/// 검증된 읽기 전용 `OPACK1` 매핑 핸들.
#[derive(Clone)]
pub struct OpackFile {
    buf: Arc<MappedBuf>,
    lang_id: String,
    flags: u64,
    secs: [(usize, usize); OPACK_SECTIONS],
}

impl OpackFile {
    pub fn map_file<P: AsRef<Path>>(path: P) -> io::Result<Self> {
        let buf = Arc::new(MappedBuf::map_file(path)?);
        Self::from_mapped(buf)
    }

    pub fn from_bytes(bytes: Vec<u8>) -> io::Result<Self> {
        Self::from_mapped(Arc::new(MappedBuf::from_vec(bytes)))
    }

    pub fn from_mapped(buf: Arc<MappedBuf>) -> io::Result<Self> {
        let data = buf.as_slice();
        if data.len() < OPACK_HEADER_SIZE || &data[0..8] != OPACK_MAGIC {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "invalid opack magic"));
        }
        let ver = u32::from_le_bytes(data[8..12].try_into().unwrap());
        if ver != OPACK_VERSION {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "unsupported opack version"));
        }
        if data[12..16] != checksum(data).to_le_bytes() {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "opack checksum mismatch"));
        }
        let raw_id = &data[16..24];
        let id_end = raw_id.iter().position(|&b| b == 0).unwrap_or(raw_id.len());
        let lang_id = std::str::from_utf8(&raw_id[..id_end])
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid opack lang_id"))?
            .to_string();
        if lang_id.is_empty() {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "empty opack lang_id"));
        }
        let flags = u64::from_le_bytes(data[24..32].try_into().unwrap());
        let mut secs = [(0usize, 0usize); OPACK_SECTIONS];
        for i in 0..OPACK_SECTIONS {
            let off = 32 + i * 16;
            let s_off = u64::from_le_bytes(data[off..off + 8].try_into().unwrap()) as usize;
            let s_len = u64::from_le_bytes(data[off + 8..off + 16].try_into().unwrap()) as usize;
            if s_off + s_len > data.len() {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "opack section out of bounds"));
            }
            secs[i] = (s_off, s_len);
        }
        Ok(Self { buf, lang_id, flags, secs })
    }

    pub fn build_bytes(lang_id: &str, flags: u64, payloads: &[&[u8]; OPACK_SECTIONS]) -> io::Result<Vec<u8>> {
        let id_bytes = lang_id.as_bytes();
        if id_bytes.is_empty() || id_bytes.len() > 8 || !id_bytes.iter().all(|b| b.is_ascii_alphanumeric() || *b == b'_' || *b == b'-') {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "invalid opack lang_id"));
        }
        let mut header = vec![0u8; OPACK_HEADER_SIZE];
        header[0..8].copy_from_slice(OPACK_MAGIC);
        header[8..12].copy_from_slice(&OPACK_VERSION.to_le_bytes());
        header[16..16 + id_bytes.len()].copy_from_slice(id_bytes);
        header[24..32].copy_from_slice(&flags.to_le_bytes());

        let mut offset = OPACK_HEADER_SIZE;
        let mut paddings = [0usize; OPACK_SECTIONS];
        for (i, p) in payloads.iter().enumerate() {
            if p.is_empty() {
                continue;
            }
            let align_pad = (8 - (offset % 8)) % 8;
            offset += align_pad;
            paddings[i] = align_pad;
            let h_off = 32 + i * 16;
            header[h_off..h_off + 8].copy_from_slice(&(offset as u64).to_le_bytes());
            header[h_off + 8..h_off + 16].copy_from_slice(&(p.len() as u64).to_le_bytes());
            offset += p.len();
        }

        let mut file = header;
        file.reserve(offset - OPACK_HEADER_SIZE);
        for (pad, p) in paddings.into_iter().zip(payloads.iter()) {
            if p.is_empty() {
                continue;
            }
            file.resize(file.len() + pad, 0);
            file.extend_from_slice(p);
        }
        let csum = checksum(&file);
        file[12..16].copy_from_slice(&csum.to_le_bytes());
        Ok(file)
    }

    pub fn write_file<P: AsRef<Path>>(
        path: P,
        lang_id: &str,
        flags: u64,
        payloads: &[&[u8]; OPACK_SECTIONS],
    ) -> io::Result<usize> {
        let bytes = Self::build_bytes(lang_id, flags, payloads)?;
        let len = bytes.len();
        fs::write(path, bytes)?;
        Ok(len)
    }

    #[inline]
    pub fn lang_id(&self) -> &str {
        &self.lang_id
    }

    #[inline]
    pub fn flags(&self) -> u64 {
        self.flags
    }

    #[inline]
    pub fn buf(&self) -> &Arc<MappedBuf> {
        &self.buf
    }

    #[inline]
    pub fn section_range(&self, idx: usize) -> (usize, usize) {
        self.secs[idx]
    }

    #[inline]
    pub fn section_bytes(&self, idx: usize) -> &[u8] {
        let (off, len) = self.secs[idx];
        &self.buf.as_slice()[off..off + len]
    }

    #[inline]
    pub fn has_section(&self, idx: usize) -> bool {
        self.secs[idx].1 > 0
    }
}

/// 로드된 언어팩의 경량 디스크립터 (`MmapLangPack` 구현체).
#[derive(Clone, Debug)]
pub struct PackDescriptor {
    pub lang_id: String,
    pub version: String,
    pub has_syll: bool,
    pub has_ctx: bool,
}

impl MmapLangPack for PackDescriptor {
    fn lang_id(&self) -> &str {
        &self.lang_id
    }
    fn version(&self) -> &str {
        &self.version
    }
    fn has_syll_lm(&self) -> bool {
        self.has_syll
    }
    fn has_ctx_lm(&self) -> bool {
        self.has_ctx
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opack_roundtrip_and_checksum_validation() {
        let payloads: [&[u8]; OPACK_SECTIONS] = [
            b"meta-payload",
            b"grams-12345678",
            b"vocab-abc",
            b"",
            b"",
            b"",
            b"",
            b"",
        ];
        let bytes = OpackFile::build_bytes("ko", 0, &payloads).unwrap();
        let pack = OpackFile::from_bytes(bytes.clone()).unwrap();
        assert_eq!(pack.lang_id(), "ko");
        assert_eq!(pack.section_bytes(OPACK_META), b"meta-payload");
        assert_eq!(pack.section_bytes(OPACK_GRAMS), b"grams-12345678");
        assert_eq!(pack.section_bytes(OPACK_VOCAB), b"vocab-abc");
        assert!(!pack.has_section(OPACK_SYLL));

        // 1비트만 변조해도 체크섬 검증에서 거부되어야 한다
        let mut damaged = bytes;
        let last = damaged.len() - 1;
        damaged[last] ^= 0x01;
        assert!(OpackFile::from_bytes(damaged).is_err());
    }
}

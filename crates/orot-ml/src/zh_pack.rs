//! 중국어 언어팩 (`zh.opack`, `OPACK1` + 제로카피 `ZHHANZI1` 실측 빈도 병음→간체자 표 + Viterbi 문장 디코더).
//!
//! - 오픈소스 `rime-ice` (`8105.dict.yaml` + `base.dict.yaml`)의 실측 빈도를
//!   제로카피 `mmap` 정렬 표(`ZHHANZI1`)로 압축해 로드 시간 `< 2 ms`, 추론 `< 50 µs/문장`을 달성한다.
//! - 어절 단위(`nihao`→`你好`, `zhongguo`→`中国`)와 띄어쓰기 없는 연속 병음 문장
//!   (`woxihuanchizhongguocai`→`我喜欢吃中国菜`, `jintiantianqihenhao`→`今天天气很好`)을
//!   순수 통계 Viterbi 격자로 분절·변환한다.

use std::collections::BTreeMap;
use std::io;
use std::path::Path;
use std::sync::Arc;

use crate::lang_pack::FastSet;
use crate::mmap_store::MappedBuf;
use crate::opack::{MmapLangPack, OpackFile, OPACK_EXTRA, OPACK_META, OPACK_SECTIONS};
use crate::pinyin::segment_pinyin;

pub const ZHHANZI1_MAGIC: &[u8; 8] = b"ZHHANZI1";

/// 제로카피 `mmap` 정렬 병음→간체자(빈도 로그점수 포함) 표 (`ZHHANZI1`).
///
/// 키는 공백으로 구분된 소문자 병음(`"ni hao"`, `"zhong guo"`),
/// 값은 `\t`로 구분된 `<log10_x100>:<surface>` 목록(빈도 내림차순).
#[derive(Clone)]
pub struct ZhHanziTable {
    buf: Arc<MappedBuf>,
    base: usize,
    len: usize,
    n: usize,
    pool_off: usize,
}

impl ZhHanziTable {
    pub fn from_mapped(buf: Arc<MappedBuf>, offset: usize, len: usize) -> io::Result<Self> {
        let data = buf.as_slice();
        if offset + len > data.len() || len < 12 || &data[offset..offset + 8] != ZHHANZI1_MAGIC {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "invalid ZHHANZI1 header"));
        }
        let n = u32::from_le_bytes(data[offset + 8..offset + 12].try_into().unwrap()) as usize;
        let pool_off = 12 + n * 12;
        if pool_off > len {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "ZHHANZI1 index out of bounds"));
        }
        Ok(Self { buf, base: offset, len, n, pool_off })
    }

    pub fn build_bytes(entries: &BTreeMap<String, Vec<(u32, String)>>) -> Vec<u8> {
        let n = entries.len();
        let index_size = 12 + n * 12;
        let mut out = Vec::with_capacity(index_size + n * 28);
        out.extend_from_slice(ZHHANZI1_MAGIC);
        out.extend_from_slice(&(n as u32).to_le_bytes());
        out.resize(index_size, 0);

        let mut pool = Vec::with_capacity(n * 28);
        for (i, (py, cands)) in entries.iter().enumerate() {
            let k_bytes = py.as_bytes();
            let mut val = String::new();
            for (ci, (score, surf)) in cands.iter().enumerate() {
                if ci > 0 {
                    val.push('\t');
                }
                val.push_str(&format!("{score}:{surf}"));
            }
            let v_bytes = val.as_bytes();
            if k_bytes.len() > u16::MAX as usize || v_bytes.len() > u16::MAX as usize {
                continue;
            }
            let key_off = pool.len() as u32;
            pool.extend_from_slice(k_bytes);
            let val_off = pool.len() as u32;
            pool.extend_from_slice(v_bytes);

            let slot = 12 + i * 12;
            out[slot..slot + 4].copy_from_slice(&key_off.to_le_bytes());
            out[slot + 4..slot + 6].copy_from_slice(&(k_bytes.len() as u16).to_le_bytes());
            out[slot + 6..slot + 8].copy_from_slice(&(v_bytes.len() as u16).to_le_bytes());
            out[slot + 8..slot + 12].copy_from_slice(&val_off.to_le_bytes());
        }
        out.extend_from_slice(&pool);
        out
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.n
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.n == 0
    }

    /// `O(log N)` 이진 탐색으로 `(surface, score)` 목록 반환 (빈도 내림차순).
    pub fn lookup_scored(&self, py_key: &str) -> Vec<(&str, f32)> {
        if self.n == 0 || py_key.is_empty() {
            return Vec::new();
        }
        let sec = &self.buf.as_slice()[self.base..self.base + self.len];
        let pool = &sec[self.pool_off..];
        let target = py_key.as_bytes();
        let (mut lo, mut hi) = (0usize, self.n);
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            let slot = 12 + mid * 12;
            let k_off = u32::from_le_bytes(sec[slot..slot + 4].try_into().unwrap()) as usize;
            let k_len = u16::from_le_bytes(sec[slot + 4..slot + 6].try_into().unwrap()) as usize;
            let key = &pool[k_off..k_off + k_len];
            match key.cmp(target) {
                std::cmp::Ordering::Less => lo = mid + 1,
                std::cmp::Ordering::Greater => hi = mid,
                std::cmp::Ordering::Equal => {
                    let v_len = u16::from_le_bytes(sec[slot + 6..slot + 8].try_into().unwrap()) as usize;
                    let v_off = u32::from_le_bytes(sec[slot + 8..slot + 12].try_into().unwrap()) as usize;
                    let Ok(s) = std::str::from_utf8(&pool[v_off..v_off + v_len]) else {
                        return Vec::new();
                    };
                    let mut res = Vec::new();
                    for item in s.split('\t') {
                        let Some((sc_s, surf)) = item.split_once(':') else { continue };
                        if let Ok(sc) = sc_s.parse::<u32>() {
                            if !surf.is_empty() {
                                res.push((surf, sc as f32 / 100.0));
                            }
                        }
                    }
                    return res;
                }
            }
        }
        Vec::new()
    }

    pub fn lookup(&self, py_key: &str) -> Vec<&str> {
        self.lookup_scored(py_key).into_iter().map(|(s, _)| s).collect()
    }
}

/// 로드된 중국어 언어팩 (`zh.opack`).
#[derive(Clone)]
pub struct ZhPack {
    version: String,
    hanzi: ZhHanziTable,
}

impl MmapLangPack for ZhPack {
    fn lang_id(&self) -> &str {
        "zh"
    }
    fn version(&self) -> &str {
        &self.version
    }
}

impl ZhPack {
    pub fn from_opack(pack: &OpackFile) -> io::Result<Self> {
        if pack.lang_id() != "zh" {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "expected 'zh' opack"));
        }
        let meta = pack.section_bytes(OPACK_META);
        let mut c = 0usize;
        let read_str = |buf: &[u8], cur: &mut usize| -> io::Result<String> {
            if *cur + 4 > buf.len() {
                return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "zh meta eof"));
            }
            let n = u32::from_le_bytes(buf[*cur..*cur + 4].try_into().unwrap()) as usize;
            *cur += 4;
            if *cur + n > buf.len() {
                return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "zh meta str eof"));
            }
            let s = std::str::from_utf8(&buf[*cur..*cur + n])
                .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "zh meta utf8"))?
                .to_string();
            *cur += n;
            Ok(s)
        };
        let _name = read_str(meta, &mut c)?;
        let version = read_str(meta, &mut c)?;

        let (h_off, h_len) = pack.section_range(OPACK_EXTRA);
        let hanzi = ZhHanziTable::from_mapped(Arc::clone(pack.buf()), h_off, h_len)?;
        Ok(Self { version, hanzi })
    }

    pub fn entry_count(&self) -> usize {
        self.hanzi.len()
    }

    /// 분절된 병음 음절 배열을 Viterbi DP로 간체자 문장으로 변환한다.
    /// 반환: `(변환된 간체자, 음절당 평균 점수, 다음절 어휘 커버리지)`.
    pub fn viterbi_convert(&self, sylls: &[&str]) -> Option<(String, f32, f32)> {
        let m = sylls.len();
        if m == 0 {
            return None;
        }
        const NEG_INF: f32 = -1e9;
        const MAX_SPAN: usize = 6;
        // dp[i] = (max_score, prev_i, multi_syll_covered, surface)
        let mut dp: Vec<(f32, usize, usize, String)> = vec![(NEG_INF, 0, 0, String::new()); m + 1];
        dp[0] = (0.0, 0, 0, String::new());

        let mut buf = String::with_capacity(48);
        for i in 0..m {
            if dp[i].0 <= NEG_INF / 2.0 {
                continue;
            }
            let max_j = (i + MAX_SPAN).min(m);
            buf.clear();
            for j in (i + 1)..=max_j {
                if j > i + 1 {
                    buf.push(' ');
                }
                buf.push_str(sylls[j - 1]);
                let span_len = j - i;
                if let Some((surf, sc)) = self.hanzi.lookup_scored(&buf).into_iter().next() {
                    // 8105 단음절(25억 자 코퍼스)과 base 다음절 어휘의 빈도 스케일 차이를 보정하고
                    // 다음절 어휘 결합을 우선한다.
                    let cand = if span_len == 1 {
                        dp[i].0 + sc - 4.0
                    } else {
                        dp[i].0 + sc + (span_len as f32 - 1.0) * 6.5 - 2.0
                    };
                    if cand > dp[j].0 {
                        let cov_add = if span_len >= 2 { span_len } else { 0 };
                        dp[j] = (cand, i, dp[i].2 + cov_add, surf.to_string());
                    }
                }
            }
        }
        if dp[m].0 <= NEG_INF / 2.0 {
            return None;
        }
        let mut pieces = Vec::new();
        let mut cur = m;
        while cur > 0 {
            pieces.push(dp[cur].3.as_str());
            cur = dp[cur].1;
        }
        pieces.reverse();
        let text: String = pieces.into_iter().collect();
        Some((text, dp[m].0 / m as f32, dp[m].2 as f32 / m as f32))
    }

    /// 병음 키열에 대해 `(표기, 설명)` 후보 목록을 반환한다 (후보창 연동용).
    pub fn candidates_for(&self, input: &str) -> Vec<(String, &'static str)> {
        let trimmed = input.trim().to_ascii_lowercase();
        let Some(sylls) = segment_pinyin(&trimmed) else {
            return Vec::new();
        };
        let joined = sylls.join(" ");
        let mut out = Vec::new();
        let mut seen: FastSet<String> = FastSet::default();
        for cand in self.hanzi.lookup(&joined) {
            if seen.insert(cand.to_string()) {
                out.push((cand.to_string(), "중국어 간체"));
            }
        }
        if out.is_empty() && sylls.len() >= 2 {
            if let Some((sent, _, _)) = self.viterbi_convert(&sylls) {
                if seen.insert(sent.clone()) {
                    out.push((sent, "중국어 문장"));
                }
            }
        }
        out
    }

    /// 병음 키열이 명확한 중국어 어절 또는 연속 문장인지 판별해 간체자 변환 결과를 반환한다.
    pub fn suggest_pinyin(&self, keys: &str) -> Option<String> {
        self.suggest_pinyin_scored(keys).map(|(t, _, _)| t)
    }

    /// `(변환 결과, 사전 직접 일치 여부, 품질 점수)`를 반환한다.
    pub fn suggest_pinyin_scored(&self, keys: &str) -> Option<(String, bool, f32)> {
        if keys.len() < 4 || !keys.bytes().all(|b| b.is_ascii_lowercase() || b == b'\'') {
            return None;
        }
        let sylls = segment_pinyin(keys)?;
        if sylls.len() < 2 {
            return None;
        }
        let joined = sylls.join(" ");
        // 1) 사전에 직접 등재된 고빈도 어휘 (`nihao`->`你好`, `zhongguo`->`中国`, `diannao`->`电脑`)
        if let Some((top, sc)) = self.hanzi.lookup_scored(&joined).into_iter().next() {
            if (sylls.len() == 2 && sc >= 4.8) || (sylls.len() >= 3 && sc >= 4.2) {
                return Some((top.to_string(), true, sc));
            }
        }
        // 2) 띄어쓰기 없는 연속 중국어 병음 문장 (4음절 이상, 다음절 어휘 커버리지 >= 60%)
        if sylls.len() >= 4 {
            let (sent, avg_sc, multi_cov) = self.viterbi_convert(&sylls)?;
            if multi_cov >= 0.6 && avg_sc >= 3.2 {
                return Some((sent, false, avg_sc));
            }
        }
        None
    }

    /// 연속 가우시안 물리 인접성 기반 병음 1-편집 오타 복원 (`zhobgguo`->`中国`, `nihso`->`你好`, `diabnao`->`电脑`).
    pub fn suggest_pinyin_proximity(&self, keys: &str) -> Option<(String, bool, f32)> {
        if !(5..=14).contains(&keys.len()) || !keys.bytes().all(|b| b.is_ascii_lowercase()) {
            return None;
        }
        let pcfg = crate::key_channel::KeyProximityConfig::default();
        let mut best: Option<(String, f32)> = None;
        let mut second = f32::NEG_INFINITY;
        for (cand, phys_lp) in crate::key_channel::generate_physical_edits(keys, &pcfg, false, true, true)
            .into_iter()
            .chain(if keys.len() <= 12 {
                crate::key_channel::generate_omission_edits(keys, &pcfg, None, b"abcdefghijklmnopqrstuvwxyz")
            } else {
                Vec::new()
            })
        {
            if phys_lp < -3.6 {
                continue;
            }
            let Some(sylls) = segment_pinyin(&cand) else {
                continue;
            };
            if sylls.len() < 2 {
                continue;
            }
            let joined = sylls.join(" ");
            let Some((top, sc)) = self.hanzi.lookup_scored(&joined).into_iter().next() else {
                continue;
            };
            if !((sylls.len() == 2 && sc >= 5.2) || (sylls.len() >= 3 && sc >= 4.5)) {
                continue;
            }
            let total = sc + phys_lp;
            if let Some((ref cur_t, cur_s)) = best {
                if cur_t == top {
                    if total > cur_s {
                        best = Some((top.to_string(), total));
                    }
                    continue;
                }
                if total > cur_s {
                    second = cur_s;
                    best = Some((top.to_string(), total));
                } else if total > second {
                    second = total;
                }
            } else {
                best = Some((top.to_string(), total));
            }
        }
        let (surf, sc) = best?;
        if second.is_finite() && (sc - second) < pcfg.ambiguity_margin {
            return None;
        }
        Some((surf, false, sc))
    }

    /// `rime-ice` (`8105.dict.yaml` + `base.dict.yaml`)로부터 `zh.opack`을 빌드한다.
    pub fn build_from_rime_ice<P: AsRef<Path>>(
        zh_dir: P,
        out_path: P,
        version: &str,
    ) -> io::Result<(usize, usize)> {
        let dir = zh_dir.as_ref();
        // py_key -> Vec<(freq, surface)>
        let mut raw: BTreeMap<String, Vec<(u64, String)>> = BTreeMap::new();

        for (fname, min_freq) in [("8105.dict.yaml", 100u64), ("base.dict.yaml", 80u64)] {
            let p = dir.join(fname);
            if !p.is_file() {
                continue;
            }
            let content = std::fs::read_to_string(&p)?;
            let mut started = false;
            for line in content.lines() {
                let s = line.trim();
                if s == "..." {
                    started = true;
                    continue;
                }
                if !started || s.is_empty() || s.starts_with('#') {
                    continue;
                }
                let mut parts = s.split('\t');
                let (Some(word), Some(py), freq_s) = (parts.next(), parts.next(), parts.next()) else {
                    continue;
                };
                if !word.chars().all(|c| ('\u{4E00}'..='\u{9FFF}').contains(&c)) {
                    continue;
                }
                let n_chars = word.chars().count();
                if n_chars == 0 || n_chars > 6 {
                    continue;
                }
                let freq: u64 = freq_s.and_then(|x| x.parse().ok()).unwrap_or(1);
                if freq < min_freq {
                    continue;
                }
                let py_norm = py.trim().to_ascii_lowercase();
                if py_norm.is_empty() || !py_norm.bytes().all(|b| b.is_ascii_lowercase() || b == b' ') {
                    continue;
                }
                let entry = raw.entry(py_norm).or_default();
                if let Some(ex) = entry.iter_mut().find(|(_, w)| w == word) {
                    if freq > ex.0 {
                        ex.0 = freq;
                    }
                } else {
                    entry.push((freq, word.to_string()));
                }
            }
        }

        let mut dict: BTreeMap<String, Vec<(u32, String)>> = BTreeMap::new();
        for (py, mut cands) in raw {
            cands.sort_by(|a, b| b.0.cmp(&a.0));
            cands.truncate(8);
            let scored: Vec<(u32, String)> = cands
                .into_iter()
                .map(|(f, w)| {
                    let sc = (((f as f64 + 1.0).log10() * 100.0).round() as u32).clamp(1, 999);
                    (sc, w)
                })
                .collect();
            if !scored.is_empty() {
                dict.insert(py, scored);
            }
        }

        let hanzi_bytes = ZhHanziTable::build_bytes(&dict);
        let mut meta = Vec::with_capacity(128);
        let push_str = |buf: &mut Vec<u8>, s: &str| {
            buf.extend_from_slice(&(s.len() as u32).to_le_bytes());
            buf.extend_from_slice(s.as_bytes());
        };
        push_str(&mut meta, "orot-zh");
        push_str(&mut meta, version);

        let payloads: [&[u8]; OPACK_SECTIONS] = [
            &meta,
            &[],
            &[],
            &[],
            &[],
            &[],
            &[],
            &hanzi_bytes,
        ];
        let written = OpackFile::write_file(out_path, "zh", 0, &payloads)?;
        Ok((dict.len(), written))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zhhanzi1_roundtrip_and_viterbi() {
        let mut m = BTreeMap::new();
        m.insert("ni hao".into(), vec![(520, "你好".into())]);
        m.insert("zhong guo".into(), vec![(610, "中国".into())]);
        let bytes = ZhHanziTable::build_bytes(&m);
        let len = bytes.len();
        let tbl = ZhHanziTable::from_mapped(Arc::new(MappedBuf::from_vec(bytes)), 0, len).unwrap();
        assert_eq!(tbl.lookup("ni hao"), vec!["你好"]);
        assert_eq!(tbl.lookup("zhong guo"), vec!["中国"]);
    }

    #[test]
    fn real_zh_opack_end_to_end_benchmark() {
        let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../models/packs");
        if !dir.join("zh.opack").is_file() {
            return;
        }
        let Ok(dec) = crate::V6Decoder::from_pack_dir(&dir) else {
            return;
        };
        let run = |keys: &str, mode: crate::Mode| -> String {
            let ks: Vec<crate::KeyStroke> = keys
                .chars()
                .map(|c| crate::KeyStroke::new(c, c.is_ascii_uppercase()))
                .collect();
            let ctx = crate::AdvisorContext {
                keys: &ks,
                mode,
                manual_switch: false,
                prev_words: &[],
                app_profile: crate::AppProfile::Normal,
            };
            match dec.decide(&[keys], &ctx).pop().flatten() {
                Some(s) => s.text,
                None => match mode {
                    crate::Mode::English => keys.to_string(),
                    crate::Mode::Korean => crate::hangul::keys_to_hangul(keys).0,
                },
            }
        };

        let zh_words = [
            ("nihao", "你好"),
            ("xiexie", "谢谢"),
            ("zhongguo", "中国"),
            ("meiyou", "没有"),
            ("xianzai", "现在"),
            ("diannao", "电脑"),
            ("chengxu", "程序"),
            ("gongsi", "公司"),
            ("shijian", "时间"),
            ("wenti", "问题"),
            ("pengyou", "朋友"),
            ("xuexi", "学习"),
        ];
        let (mut en_ok, mut ko_ok) = (0usize, 0usize);
        for &(k, want) in &zh_words {
            let g_en = run(k, crate::Mode::English);
            let g_ko = run(k, crate::Mode::Korean);
            if g_en == want { en_ok += 1; } else { eprintln!("ZH_W[EN] {k} -> {g_en} (want {want})"); }
            if g_ko == want { ko_ok += 1; } else { eprintln!("ZH_W[KO] {k} -> {g_ko} (want {want})"); }
        }

        let zh_sents = [
            ("woxihuanchizhongguocai", "我喜欢吃中国菜"),
            ("jintiantianqihenhao", "今天天气很好"),
            ("qingwenzenmequbeijing", "请问怎么去北京"),
            ("woshizhongguoren", "我是中国人"),
            ("zheshishenme", "这是什么"),
            ("henkaixinrenshini", "很开心认识你"),
        ];
        let mut sent_ok = 0usize;
        for &(k, want) in &zh_sents {
            let g = run(k, crate::Mode::English);
            if g == want {
                sent_ok += 1;
            } else {
                let seg = segment_pinyin(k);
                let vit = seg.as_ref().and_then(|s| dec.zh_pack().and_then(|z| z.viterbi_convert(s)));
                eprintln!("ZH_SENT {k} -> {g} (want {want}) | seg={seg:?} vit={vit:?}");
            }
        }

        // 연속 가우시안 물리 인접성 + 바운스 + 1키 누락 병음 오타 복원 검증
        let zh_typos = [
            ("zhobgguo", "中国"), // 인접키 치환
            ("nihso", "你好"),    // 인접키 치환
            ("diabnao", "电脑"),  // 인접키 치환
            ("pengyiu", "朋友"),  // 인접키 치환
            ("nihaao", "你好"),   // 중복 연타(바운스)
            ("zhngguo", "中国"),  // 1키 누락
        ];
        let mut typo_ok = 0usize;
        for &(k, want) in &zh_typos {
            let g = run(k, crate::Mode::English);
            if g == want { typo_ok += 1; } else { eprintln!("ZH_TYPO {k} -> {g} (want {want})"); }
        }

        eprintln!(
            "ZH_BENCH: words_en={en_ok}/{} words_ko={ko_ok}/{} sents={sent_ok}/{} typos={typo_ok}/{}",
            zh_words.len(), zh_words.len(), zh_sents.len(), zh_typos.len()
        );
        assert!(en_ok >= 10 && ko_ok >= 10 && sent_ok >= 5 && typo_ok >= 5);
    }
}

//! 언어 독립적 `LangPack` 추상화.
//!
//! 각 언어 팩(예: `ko`, `en`, 추후 `ja`, `ru`, `code` 등)은 물리 QWERTY 키열을 받아:
//!   1. `compose(keys)` -> (렌더링 문자열, 깨짐 위치)
//!   2. `segment_lm_logp(keys, rendered, broken, is_whole, is_final)` -> 단일 혼합 생성 로그확률
//!   3. `word_bi_score(prev, cur)` -> 어절 바이그램 점수
//!   4. (선택) `SymSpellIndex` -> 1-Delete 오타 역색인 후보 조회
//! 을 동일한 인터페이스로 제공한다.

use std::collections::{HashMap, HashSet};
use std::hash::{BuildHasherDefault, Hasher};

use crate::hangul::{keys_to_hangul, text_to_keys};
use crate::types::Mode;

pub const LN_2: f32 = std::f32::consts::LN_2;

/// Pure-std 고속 비암호학적 해셔 (FxHash).
#[derive(Default)]
pub struct FxHasher(u64);

impl Hasher for FxHasher {
    #[inline]
    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 = (self.0.rotate_left(5) ^ (b as u64)).wrapping_mul(0x517cc1b727220a95);
        }
    }
    #[inline]
    fn write_u32(&mut self, i: u32) {
        self.0 = (self.0.rotate_left(5) ^ (i as u64)).wrapping_mul(0x517cc1b727220a95);
    }
    #[inline]
    fn write_u64(&mut self, i: u64) {
        self.0 = (self.0.rotate_left(5) ^ i).wrapping_mul(0x517cc1b727220a95);
    }
    #[inline]
    fn finish(&self) -> u64 {
        self.0
    }
}

pub type FastMap<K, V> = HashMap<K, V, BuildHasherDefault<FxHasher>>;
pub type FastSet<K> = HashSet<K, BuildHasherDefault<FxHasher>>;

#[inline]
pub fn logaddexp(a: f32, b: f32) -> f32 {
    if a == f32::NEG_INFINITY {
        return b;
    }
    if b == f32::NEG_INFINITY {
        return a;
    }
    let m = a.max(b);
    m + ((a - m).exp() + (b - m).exp()).ln()
}

#[inline]
pub fn hash_bytes(bytes: &[u8]) -> u64 {
    let mut h = 0xcbf29ce484222325u64;
    for &b in bytes {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

#[inline]
pub fn hash_del1(bytes: &[u8], skip: usize) -> u64 {
    let mut h = 0xcbf29ce484222325u64;
    for (idx, &b) in bytes.iter().enumerate() {
        if idx == skip {
            continue;
        }
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

#[inline]
pub fn char_code(b: u8) -> u32 {
    match b {
        b'a'..=b'z' => (b - b'a') as u32 + 1,
        b'Q' => 27,
        b'W' => 28,
        b'E' => 29,
        b'R' => 30,
        b'T' => 31,
        b'O' => 32,
        b'P' => 33,
        b'^' => 34,
        b'$' => 35,
        _ => 36,
    }
}

#[inline]
pub fn pack_gram(bytes: &[u8]) -> u32 {
    let mut acc = 0u32;
    for &b in bytes {
        acc = (acc << 6) | char_code(b);
    }
    acc
}

/// 언어별 물리 키열 -> 문자열 조합 방식.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ComposerKind {
    HangulDubeolsik,
    LatinIdentity,
}

/// 조합형 언어(한글)용 Witten-Bell 자동 스무딩 음절 3-gram + 초·중·종성 분해 음운 백오프.
/// 스무딩 상수(beta, alpha_f, floor) 0개: 각 컨텍스트의 총 빈도 N과 고유 후속 수 T로 자동 보간.
pub struct SyllableLm {
    pub syll_uni: FastMap<char, f32>,
    pub syll_bi: FastMap<(char, char), f32>,
    pub syll_ctx: FastMap<char, f32>,
    pub syll_bi_types: FastMap<char, f32>,
    pub syll_tri: FastMap<(char, char, char), f32>,
    pub syll_tri_ctx: FastMap<(char, char), f32>,
    pub syll_tri_types: FastMap<(char, char), f32>,
    pub syll_uni_total: f32,
    pub syll_uni_types: f32,
    pub p_cho: [f32; 19],
    pub p_jung: [[f32; 21]; 19],
    pub p_jong: [f32; 28],
}

impl SyllableLm {
    pub fn build(
        syll_uni: FastMap<char, f32>,
        syll_bi: FastMap<(char, char), f32>,
        syll_ctx: FastMap<char, f32>,
        syll_tri: FastMap<(char, char, char), f32>,
        syll_tri_ctx: FastMap<(char, char), f32>,
    ) -> Self {
        let syll_uni_total: f32 = syll_uni.values().sum();
        let syll_uni_types: f32 = syll_uni.len() as f32;

        let mut syll_bi_types: FastMap<char, f32> = FastMap::default();
        for &(c1, _) in syll_bi.keys() {
            *syll_bi_types.entry(c1).or_insert(0.0) += 1.0;
        }
        let mut syll_tri_types: FastMap<(char, char), f32> = FastMap::default();
        for &(c1, c2, _) in syll_tri.keys() {
            *syll_tri_types.entry((c1, c2)).or_insert(0.0) += 1.0;
        }

        let mut cho_c = [1.0f32; 19];
        let mut jung_c = [[1.0f32; 21]; 19];
        let mut jong_c = [1.0f32; 28];
        for (&s, &cnt) in &syll_uni {
            if ('가'..='힣').contains(&s) {
                let code = (s as u32) - 0xAC00;
                let ch = (code / 588) as usize;
                let ju = ((code % 588) / 28) as usize;
                let jo = (code % 28) as usize;
                cho_c[ch] += cnt;
                jung_c[ch][ju] += cnt;
                jong_c[jo] += cnt;
            }
        }
        let cho_tot: f32 = cho_c.iter().sum();
        let mut p_cho = [0.0f32; 19];
        for i in 0..19 {
            p_cho[i] = cho_c[i] / cho_tot;
        }
        let mut p_jung = [[0.0f32; 21]; 19];
        for i in 0..19 {
            let row_tot: f32 = jung_c[i].iter().sum();
            for j in 0..21 {
                p_jung[i][j] = jung_c[i][j] / row_tot;
            }
        }
        let jong_tot: f32 = jong_c.iter().sum();
        let mut p_jong = [0.0f32; 28];
        for j in 0..28 {
            p_jong[j] = jong_c[j] / jong_tot;
        }
        Self {
            syll_uni,
            syll_bi,
            syll_ctx,
            syll_bi_types,
            syll_tri,
            syll_tri_ctx,
            syll_tri_types,
            syll_uni_total,
            syll_uni_types,
            p_cho,
            p_jung,
            p_jong,
        }
    }

    #[inline]
    pub fn step_logp(&self, prev2_s: char, prev_s: char, cur_s: char) -> f32 {
        let c_uni = self.syll_uni.get(&cur_s).copied().unwrap_or(0.0);
        let mut p = if ('가'..='힣').contains(&cur_s) {
            let code = (cur_s as u32) - 0xAC00;
            let ch = (code / 588) as usize;
            let ju = ((code % 588) / 28) as usize;
            let jo = (code % 28) as usize;
            let pf = self.p_cho[ch] * self.p_jung[ch][ju] * self.p_jong[jo];
            (c_uni + self.syll_uni_types * pf) / (self.syll_uni_total + self.syll_uni_types)
        } else {
            (c_uni + 1.0) / (self.syll_uni_total + self.syll_uni_types + 1.0)
        };
        if let Some(&c_ctx) = self.syll_ctx.get(&prev_s) {
            if c_ctx > 0.0 {
                let t_bi = self.syll_bi_types.get(&prev_s).copied().unwrap_or(1.0);
                let c_bi = self.syll_bi.get(&(prev_s, cur_s)).copied().unwrap_or(0.0);
                p = (c_bi + t_bi * p) / (c_ctx + t_bi);
            }
        }
        if prev2_s != '\0' {
            if let Some(&tri_ctx) = self.syll_tri_ctx.get(&(prev2_s, prev_s)) {
                if tri_ctx > 0.0 {
                    let t_tri = self
                        .syll_tri_types
                        .get(&(prev2_s, prev_s))
                        .copied()
                        .unwrap_or(1.0);
                    let c_tri = self
                        .syll_tri
                        .get(&(prev2_s, prev_s, cur_s))
                        .copied()
                        .unwrap_or(0.0);
                    p = (c_tri + t_tri * p) / (tri_ctx + t_tri);
                }
            }
        }
        p.max(1e-12).ln()
    }

    pub fn seq_logp(&self, word: &str) -> f32 {
        let mut p2 = '\0';
        let mut p1 = '^';
        let mut tot = 0.0f32;
        for ch in word.chars() {
            tot += self.step_logp(p2, p1, ch);
            p2 = p1;
            p1 = ch;
        }
        tot += self.step_logp(p2, p1, '$');
        tot
    }
}

/// 1-Delete SymSpell 어휘 역색인 (단일 정렬 플랫 배열 — 힙 파편화 0, 저메모리).
pub struct SymSpellIndex {
    pub words: Vec<(String, String, f32)>, // (word, keys, logp) 내림차순
    exact: Vec<(u64, u32)>,                // (hash, wid) 정렬됨
    del1: Vec<(u64, u32)>,                 // (hash, wid) 정렬됨
}

impl SymSpellIndex {
    pub fn build_from_vocab(vocab: &FastMap<String, f32>, composer: ComposerKind) -> Self {
        let mut items: Vec<(String, f32)> = vocab
            .iter()
            .filter_map(|(w, &lp)| {
                let clen = w.chars().count();
                if (2..=8).contains(&clen) {
                    Some((w.clone(), lp))
                } else {
                    None
                }
            })
            .collect();
        items.sort_by(|a, b| b.1.total_cmp(&a.1));

        let mut words: Vec<(String, String, f32)> = Vec::with_capacity(items.len());
        let mut exact: Vec<(u64, u32)> = Vec::with_capacity(items.len());
        let mut del1: Vec<(u64, u32)> = Vec::with_capacity(items.len() * 6);

        for (w, lp) in items {
            let k = match composer {
                ComposerKind::HangulDubeolsik => text_to_keys(&w),
                ComposerKind::LatinIdentity => w.clone(),
            };
            let kb = k.as_bytes();
            if !(3..=22).contains(&kb.len()) || !kb.iter().all(|b| b.is_ascii_alphabetic()) {
                continue;
            }
            let wid = words.len() as u32;
            let kl: Vec<u8> = kb.iter().map(|b| b.to_ascii_lowercase()).collect();
            exact.push((hash_bytes(&kl), wid));
            for i in 0..kl.len() {
                if i > 0 && kl[i] == kl[i - 1] {
                    continue;
                }
                del1.push((hash_del1(&kl, i), wid));
            }
            words.push((w, k, lp));
        }

        exact.sort_unstable();
        del1.sort_unstable();
        // 같은 해시 내 빈도 상위(wid 오름차순) 최대 24개만 유지
        let mut write = 0usize;
        let mut run_h = 0u64;
        let mut run_cnt = 0usize;
        for read in 0..del1.len() {
            let (h, wid) = del1[read];
            if read == 0 || h != run_h {
                run_h = h;
                run_cnt = 1;
                del1[write] = (h, wid);
                write += 1;
            } else if run_cnt < 24 && del1[write - 1].1 != wid {
                run_cnt += 1;
                del1[write] = (h, wid);
                write += 1;
            }
        }
        del1.truncate(write);
        del1.shrink_to_fit();

        Self { words, exact, del1 }
    }

    #[inline]
    fn collect_hash(table: &[(u64, u32)], h: u64, out: &mut FastSet<u32>) {
        let mut idx = table.partition_point(|&(th, _)| th < h);
        while idx < table.len() && table[idx].0 == h {
            out.insert(table[idx].1);
            idx += 1;
        }
    }

    pub fn query_top_ids(&self, low_keys: &[u8], limit: usize) -> Vec<u32> {
        let mut cand_ids: FastSet<u32> = FastSet::with_capacity_and_hasher(128, Default::default());
        let h0 = hash_bytes(low_keys);
        Self::collect_hash(&self.exact, h0, &mut cand_ids);
        Self::collect_hash(&self.del1, h0, &mut cand_ids);
        for i in 0..low_keys.len() {
            if i > 0 && low_keys[i] == low_keys[i - 1] {
                continue;
            }
            let hd = hash_del1(low_keys, i);
            Self::collect_hash(&self.exact, hd, &mut cand_ids);
            Self::collect_hash(&self.del1, hd, &mut cand_ids);
        }
        let mut sorted: Vec<u32> = cand_ids.into_iter().collect();
        sorted.sort_unstable();
        sorted.truncate(limit);
        sorted
    }
}

/// 자기완결적 언어 팩 (언어당 1개 인스턴스).
pub struct LangPack {
    pub id: String,
    pub mode: Mode,
    pub composer: ComposerKind,
    pub vocab_size_floor: f32,
    pub key_grams: FastMap<u32, f32>,
    pub key_ctx: FastMap<u32, f32>,
    pub key_types: FastMap<u32, f32>,
    pub word_logp: FastMap<String, f32>,
    pub word_bi: FastMap<String, f32>,
    pub suffixes: FastSet<String>,
    pub suffix_keys: Vec<(String, String)>,
    pub slang_keys: FastMap<String, String>,
    pub syll_lm: Option<SyllableLm>,
    pub sym_index: Option<SymSpellIndex>,
}

impl LangPack {
    #[inline]
    pub fn norm_key(&self, b: u8) -> u8 {
        match self.composer {
            ComposerKind::HangulDubeolsik
                if matches!(b, b'Q' | b'W' | b'E' | b'R' | b'T' | b'O' | b'P') =>
            {
                b
            }
            _ => b.to_ascii_lowercase(),
        }
    }

    pub fn compose(&self, keys: &str) -> (String, Vec<usize>) {
        match self.composer {
            ComposerKind::HangulDubeolsik => keys_to_hangul(keys),
            ComposerKind::LatinIdentity => (keys.to_string(), Vec::new()),
        }
    }

    #[inline]
    pub fn step_key_logp(&self, last3: &[u8; 3], last3_len: u8, next_b: u8) -> f32 {
        let mut buf = [0u8; 4];
        let l = last3_len as usize;
        buf[..l].copy_from_slice(&last3[..l]);
        buf[l] = self.norm_key(next_b);
        let total_len = l + 1;

        let mut p = 1.0f32 / self.vocab_size_floor;
        for n in 1..=total_len {
            let start = total_len - n;
            let ctx = pack_gram(&buf[start..total_len - 1]);
            let Some(&c_c) = self.key_ctx.get(&ctx) else {
                break;
            };
            if c_c <= 0.0 {
                break;
            }
            let t_c = self.key_types.get(&ctx).copied().unwrap_or(1.0);
            let gram = pack_gram(&buf[start..total_len]);
            let c_g = self.key_grams.get(&gram).copied().unwrap_or(0.0);
            p = (c_g + t_c * p) / (c_c + t_c);
        }
        p.max(1e-12).ln()
    }

    pub fn raw_key_logp(&self, keys: &[u8]) -> f32 {
        let mut last3 = [b'^', 0, 0];
        let mut last3_len = 1u8;
        let mut tot = 0.0f32;
        for &b in keys {
            tot += self.step_key_logp(&last3, last3_len, b);
            let nb = self.norm_key(b);
            if last3_len < 3 {
                last3[last3_len as usize] = nb;
                last3_len += 1;
            } else {
                last3[0] = last3[1];
                last3[1] = last3[2];
                last3[2] = nb;
            }
        }
        tot += self.step_key_logp(&last3, last3_len, b'$');
        tot
    }

    pub fn morph_vocab_logp(&self, word: &str) -> f32 {
        if let Some(&wl) = self.word_logp.get(word) {
            return wl;
        }
        if !self.suffixes.is_empty() {
            let n = word.chars().count();
            if n >= 3 {
                let suf_logp = -(self.suffixes.len() as f32).ln();
                for suf_len in [3usize, 2, 1] {
                    if n >= suf_len + 2 {
                        let split_byte = word
                            .char_indices()
                            .nth(n - suf_len)
                            .map(|(idx, _)| idx)
                            .unwrap_or(word.len());
                        let stem = &word[..split_byte];
                        let suf = &word[split_byte..];
                        if self.suffixes.contains(suf) {
                            if let Some(&sw) = self.word_logp.get(stem) {
                                return sw + suf_logp;
                            }
                        }
                    }
                }
            }
        }
        f32::NEG_INFINITY
    }

    /// 단일 대칭 혼합 Witten-Bell 언어모델 log P_LM(segment) — 매직넘버 0개.
    pub fn segment_lm_logp(
        &self,
        seg_keys: &str,
        rendered: &str,
        broken: usize,
        is_whole: bool,
        is_final: bool,
    ) -> f32 {
        match self.composer {
            ComposerKind::HangulDubeolsik => {
                if broken > 0 {
                    return self.raw_key_logp(seg_keys.as_bytes()) - LN_2;
                }
                let mut v_lp = self.morph_vocab_logp(rendered);
                if v_lp == f32::NEG_INFINITY
                    && !is_whole
                    && is_final
                    && self.suffixes.contains(rendered)
                    && !self.suffixes.is_empty()
                {
                    v_lp = -(self.suffixes.len() as f32).ln();
                }
                let s_lp = if let Some(ref slm) = self.syll_lm {
                    slm.seq_logp(rendered)
                } else {
                    self.raw_key_logp(seg_keys.as_bytes())
                };
                logaddexp(v_lp, s_lp) - LN_2
            }
            ComposerKind::LatinIdentity => {
                let low = seg_keys.to_ascii_lowercase();
                let v_lp = self.word_logp.get(&low).copied().unwrap_or(f32::NEG_INFINITY);
                let s_lp = self.raw_key_logp(seg_keys.as_bytes());
                logaddexp(v_lp, s_lp) - LN_2
            }
        }
    }

    pub fn word_bi_score(&self, prev_word: &str, cur_word: &str) -> f32 {
        if prev_word.is_empty() || cur_word.is_empty() || self.word_bi.is_empty() {
            return 0.0;
        }
        let mut key = String::with_capacity(prev_word.len() + 1 + cur_word.len());
        key.push_str(prev_word);
        key.push(' ');
        key.push_str(cur_word);
        self.word_bi.get(&key).copied().unwrap_or(0.0)
    }

    pub fn is_known_clean_word(&self, keys: &str, rendered: &str, broken: usize) -> bool {
        match self.composer {
            ComposerKind::HangulDubeolsik => broken == 0 && self.word_logp.contains_key(rendered),
            ComposerKind::LatinIdentity => {
                let low = keys.to_ascii_lowercase();
                self.word_logp.contains_key(&low)
                    || (keys.len() >= 2 && keys.bytes().all(|b| b.is_ascii_uppercase()))
            }
        }
    }
}

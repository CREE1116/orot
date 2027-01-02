//! 차세대 자료구조 실험실 (신경망 0개, 순수 자료구조 A/B 검증용):
//!   1. `PrefixTrie`: 어절 사전 Prefix Trie — OOV 절벽을 2조각 사전 접합(`어텐션+이`, `compile+Sdk`)으로 해소
//!      (유니그램의 1글자 오타 과분할 없이 정상 복합어/교착어만 통과).
//!   2. `VarOrderTrie`: 역방향 문맥 가변 차수 트라이 (VMM, 최대 10-gram, 공백 포함) —
//!      고정 5-gram(4키 창)을 넘어 공백 너머 8~10키 연속 문맥을 O(L)로 조회 + Witten-Bell 백오프.
//!   3. `SkipBigram`: 1~2어절 건너뛴 어간 스킵 바이그램 (`w_{t-1} -> w_t`, `w_{t-2} -> w_t`).

use std::collections::HashMap;
use std::fs::File;
use std::io::{self, BufRead, BufReader};
use std::path::Path;

use crate::lang_pack::FastMap;

/// 1. Prefix Trie (문자 단위 압축 노드) — OOV 어절의 2조각 사전 접합을 O(L)로 탐색.
pub struct PrefixTrie {
    /// 각 노드의 `(자식 char -> child_idx)` 및 단어 종단 로그확률
    children: Vec<Vec<(char, u32)>>,
    end_lp: Vec<f32>,
    pub n_words: usize,
}

impl PrefixTrie {
    pub fn from_vocab_tsv(path: &Path, max_words: usize) -> io::Result<Self> {
        let mut trie = Self {
            children: vec![Vec::new()],
            end_lp: vec![f32::NEG_INFINITY],
            n_words: 0,
        };
        let f = File::open(path)?;
        for line in BufReader::new(f).lines() {
            let line = line?;
            let mut it = line.split('\t');
            let Some(w) = it.next().filter(|s| !s.is_empty()) else { continue };
            let _cnt = it.next();
            let Some(lp) = it.next().and_then(|s| s.parse::<f32>().ok()) else { continue };
            trie.insert(w, lp);
            trie.n_words += 1;
            if trie.n_words >= max_words {
                break;
            }
        }
        // 이진 탐색용 정렬
        for ch in &mut trie.children {
            ch.sort_unstable_by_key(|x| x.0);
        }
        Ok(trie)
    }

    fn insert(&mut self, word: &str, lp: f32) {
        let mut cur = 0usize;
        for c in word.chars() {
            let next = if let Some(&(_, idx)) = self.children[cur].iter().find(|&&(ch, _)| ch == c) {
                idx as usize
            } else {
                let idx = self.children.len() as u32;
                self.children[cur].push((c, idx));
                self.children.push(Vec::new());
                self.end_lp.push(f32::NEG_INFINITY);
                idx as usize
            };
            cur = next;
        }
        if lp > self.end_lp[cur] {
            self.end_lp[cur] = lp;
        }
    }

    #[inline]
    fn step(&self, node: usize, c: char) -> Option<usize> {
        let ch = &self.children[node];
        ch.binary_search_by_key(&c, |&(x, _)| x).ok().map(|i| ch[i].1 as usize)
    }

    #[inline]
    pub fn get(&self, word: &str) -> Option<f32> {
        let mut cur = 0usize;
        for c in word.chars() {
            cur = self.step(cur, c)?;
        }
        let lp = self.end_lp[cur];
        if lp > f32::NEG_INFINITY { Some(lp) } else { None }
    }

    /// OOV 어절 `word`를 사전에 있는 2조각(`prefix + suffix`, 각 1글자 이상, 한국어는 prefix >= 2음절 또는 suffix >= 1음절)으로
    /// 분해해 LogSumExp 합산 로그확률을 반환한다. (1글자씩 3~4조각 쪼개는 오타 과분할 원천 차단!)
    pub fn compound2_logp(&self, word: &str, min_prefix_chars: usize, min_suffix_chars: usize) -> Option<f32> {
        let mut cur = 0usize;
        let mut n_chars = 0usize;
        let total_chars = word.chars().count();
        if total_chars < min_prefix_chars + min_suffix_chars {
            return None;
        }
        let mut best = f32::NEG_INFINITY;
        for (byte_idx, c) in word.char_indices() {
            let Some(next) = self.step(cur, c) else { break };
            cur = next;
            n_chars += 1;
            let rem = total_chars - n_chars;
            if n_chars >= min_prefix_chars && rem >= min_suffix_chars {
                let lp1 = self.end_lp[cur];
                if lp1 > f32::NEG_INFINITY {
                    let tail = &word[byte_idx + c.len_utf8()..];
                    if let Some(lp2) = self.get(tail) {
                        // 접합 사전확률(ln P_join ≈ -1.5) 포함
                        let sc = lp1 + lp2 - 1.5;
                        best = if best == f32::NEG_INFINITY {
                            sc
                        } else {
                            let m = best.max(sc);
                            m + ((best - m).exp() + (sc - m).exp()).ln()
                        };
                    }
                }
            }
        }
        if best > f32::NEG_INFINITY { Some(best) } else { None }
    }

    pub fn approx_bytes(&self) -> usize {
        let edges: usize = self.children.iter().map(|v| v.len()).sum();
        // 실제 압축 DAT/LOUDS 시 노드당 4B + 엣지당 4B 수준
        self.children.len() * 4 + edges * 4
    }
}

/// 2. 역방향 문맥 가변 차수 트라이 (VMM, 최대 `MAX_ORDER = 10`, 공백 포함 연속 시퀀스).
/// 루트에서 최근 키 `x_{t-1}, x_{t-2}, ..., x_{t-k}` 순으로 내려가며
/// 각 노드에서 다음 키 `x_t`의 분포를 Witten-Bell 재귀 보간으로 계산한다.
pub const VMM_MAX_CTX: usize = 9; // 최대 10-gram (9키 문맥 + 1키 예측)
const VMM_SYM: usize = 39;

#[inline]
fn vmm_code(b: u8) -> u8 {
    match b {
        b'a'..=b'z' => b - b'a' + 1,
        b'Q' => 27,
        b'W' => 28,
        b'E' => 29,
        b'R' => 30,
        b'T' => 31,
        b'O' => 32,
        b'P' => 33,
        b' ' | b'_' => 34,
        b'#' => 35,
        b'^' => 36,
        b'$' => 37,
        _ => 38,
    }
}

struct VmmNode {
    /// 역방향 문맥 자식 `(prev_sym -> child_node)`
    children: Vec<(u8, u32)>,
    /// 이 문맥 뒤 다음 심볼 분포 `(next_sym, count)` (정렬됨)
    nexts: Vec<(u8, u32)>,
    total: f32,
    types: f32,
}

pub struct VarOrderTrie {
    nodes: Vec<VmmNode>,
    vocab_size: f32,
}

impl VarOrderTrie {
    /// 정제 코퍼스(`weight\tsentence`)로부터 공백 연속 가변 차수(1..=10-gram) 트라이를 빌드한다.
    pub fn build_ko_from_clean(path: &Path, max_lines: usize, min_cnt_hi: u32) -> io::Result<Self> {
        use crate::hangul::text_to_keys;

        // 1패스: 문맥별 `(next_sym -> count)`를 빈도 컷으로 수집 (메모리 절약을 위해 길이별 프루닝)
        let mut root_next: [u32; VMM_SYM] = [0; VMM_SYM];
        let mut bi_next: Vec<[u32; VMM_SYM]> = vec![[0; VMM_SYM]; VMM_SYM];
        // 길이 2..=VMM_MAX_CTX 역방향 문맥 -> `(next_sym -> count)`
        let mut ctx_map: HashMap<Vec<u8>, Vec<(u8, u32)>> = HashMap::with_capacity(600_000);

        let f = File::open(path)?;
        let mut seq: Vec<u8> = Vec::with_capacity(256);
        let mut lines = 0usize;
        for line in BufReader::new(f).lines() {
            let line = line?;
            lines += 1;
            if lines > max_lines {
                break;
            }
            let (wt, sent) = match line.split_once('\t') {
                Some((ws, rest)) => (ws.parse::<u32>().unwrap_or(1), rest),
                None => (1u32, line.as_str()),
            };
            seq.clear();
            seq.push(vmm_code(b'^'));
            let mut prev_foreign = false;
            for raw_tok in sent.split_whitespace() {
                let tok = raw_tok.trim_matches(|c: char| !c.is_alphanumeric() && !('가'..='힣').contains(&c));
                if tok.is_empty() {
                    continue;
                }
                let has_ko = tok.chars().any(|c| ('가'..='힣').contains(&c));
                if has_ko {
                    let ko_only: String = tok.chars().filter(|c| ('가'..='힣').contains(&c)).collect();
                    if ko_only.is_empty() || ko_only.chars().count() > 12 {
                        continue;
                    }
                    let keys = text_to_keys(&ko_only);
                    if keys.is_empty() || !keys.is_ascii() {
                        continue;
                    }
                    if seq.len() > 1 {
                        seq.push(vmm_code(b' '));
                    }
                    for &b in keys.as_bytes() {
                        seq.push(vmm_code(b));
                    }
                    prev_foreign = false;
                } else if tok.chars().any(|c| c.is_ascii_alphanumeric()) && !prev_foreign {
                    if seq.len() > 1 {
                        seq.push(vmm_code(b' '));
                    }
                    seq.push(vmm_code(b'#'));
                    prev_foreign = true;
                }
            }
            if seq.len() <= 2 {
                continue;
            }
            seq.push(vmm_code(b'$'));

            let n = seq.len();
            for i in 1..n {
                let sym = seq[i];
                root_next[sym as usize] += wt;
                let p1 = seq[i - 1];
                bi_next[p1 as usize][sym as usize] += wt;
                // 길이 2..=VMM_MAX_CTX: 역방향 문맥 (최근 키가 앞)
                let max_k = i.min(VMM_MAX_CTX);
                // 긴 차수(5..9)는 공백을 걸치거나 고빈도 패턴 위주로 자연 수렴하도록 모두 누적 후 프루닝
                let mut rev = Vec::with_capacity(max_k);
                for k in 1..=max_k {
                    rev.push(seq[i - k]);
                    if k >= 2 {
                        // 메모리 폭증 방지: 6키 이상은 공백(34)을 포함하는 교차-어절 문맥 또는 짝수 스텝
                        if k >= 6 && !rev.contains(&34) {
                            continue;
                        }
                        let entry = ctx_map.entry(rev.clone()).or_default();
                        if let Some(pair) = entry.iter_mut().find(|x| x.0 == sym) {
                            pair.1 += wt;
                        } else {
                            entry.push((sym, wt));
                        }
                    }
                }
            }
            // 주기적 저빈도 정리 (메모리 상한 유지)
            if lines % 80_000 == 0 && ctx_map.len() > 2_000_000 {
                ctx_map.retain(|k, v| {
                    let thr = if k.len() >= 5 { 2 } else { 1 };
                    v.iter().map(|x| x.1).sum::<u32>() > thr
                });
            }
        }

        // 프루닝: 길이 2..4는 min_cnt_hi, 길이 5..9(공백 너머 장거리!)는 min_cnt_hi * 2 이상만 유지
        let mut nodes: Vec<VmmNode> = Vec::with_capacity(400_000);
        // root (0)
        let mut r_nexts = Vec::new();
        let mut r_tot = 0.0f32;
        for (s, &c) in root_next.iter().enumerate() {
            if c > 0 {
                r_nexts.push((s as u8, c));
                r_tot += c as f32;
            }
        }
        let r_types = r_nexts.len() as f32;
        nodes.push(VmmNode { children: Vec::new(), nexts: r_nexts, total: r_tot, types: r_types });

        // 1-gram 문맥 노드들
        for p1 in 0..VMM_SYM {
            let mut nxt = Vec::new();
            let mut tot = 0.0f32;
            for (s, &c) in bi_next[p1].iter().enumerate() {
                if c > 0 {
                    nxt.push((s as u8, c));
                    tot += c as f32;
                }
            }
            if !nxt.is_empty() {
                let idx = nodes.len() as u32;
                let ty = nxt.len() as f32;
                nodes[0].children.push((p1 as u8, idx));
                nodes.push(VmmNode { children: Vec::new(), nexts: nxt, total: tot, types: ty });
            }
        }

        // 길이순 정렬해서 부모 노드부터 트라이에 삽입
        let mut kept: Vec<(Vec<u8>, Vec<(u8, u32)>)> = ctx_map
            .into_iter()
            .filter_map(|(k, mut v)| {
                let thr = if k.len() >= 5 { min_cnt_hi * 2 } else { min_cnt_hi };
                v.retain(|x| x.1 >= thr);
                if v.is_empty() { None } else { Some((k, v)) }
            })
            .collect();
        kept.sort_unstable_by_key(|(k, _)| k.len());

        for (rev_ctx, mut nxt) in kept {
            let mut cur = 0usize;
            let mut ok = true;
            for (depth, &sym) in rev_ctx.iter().enumerate() {
                if let Some(&(_, ci)) = nodes[cur].children.iter().find(|&&(s, _)| s == sym) {
                    cur = ci as usize;
                } else if depth + 1 == rev_ctx.len() {
                    let idx = nodes.len() as u32;
                    nodes[cur].children.push((sym, idx));
                    nodes.push(VmmNode { children: Vec::new(), nexts: Vec::new(), total: 0.0, types: 0.0 });
                    cur = idx as usize;
                } else {
                    // 중간 조상 노드가 프루닝된 경우 건너뜀
                    ok = false;
                    break;
                }
            }
            if ok {
                nxt.sort_unstable_by_key(|x| x.0);
                let tot: f32 = nxt.iter().map(|x| x.1 as f32).sum();
                let ty = nxt.len() as f32;
                nodes[cur].nexts = nxt;
                nodes[cur].total = tot;
                nodes[cur].types = ty;
            }
        }
        for n in &mut nodes {
            n.children.sort_unstable_by_key(|x| x.0);
        }

        let vocab_size = (r_types + 1.0).max(30.0);
        Ok(Self { nodes, vocab_size })
    }

    /// 역방향 문맥 `history` (최근 키가 맨 뒤)에서 다음 키 `ch`의 가변 차수 Witten-Bell 로그확률.
    #[inline]
    pub fn logp(&self, ch: u8, history: &[u8]) -> f32 {
        let sym = vmm_code(ch);
        let mut p = 1.0f32 / self.vocab_size;
        let mut cur = 0usize;
        // 0-gram (root)
        let rn = &self.nodes[0];
        if rn.total > 0.0 {
            let c = rn.nexts.binary_search_by_key(&sym, |x| x.0).ok().map_or(0.0, |i| rn.nexts[i].1 as f32);
            p = (c + rn.types * p) / (rn.total + rn.types);
        }
        // 1..=9-gram (역방향 문맥 1칸씩 전진, 없으면 즉시 중단 = 가변 차수 백오프!)
        let max_k = history.len().min(VMM_MAX_CTX);
        for k in 1..=max_k {
            let prev_sym = vmm_code(history[history.len() - k]);
            let Ok(ci) = self.nodes[cur].children.binary_search_by_key(&prev_sym, |x| x.0) else {
                break;
            };
            cur = self.nodes[cur].children[ci].1 as usize;
            let nd = &self.nodes[cur];
            if nd.total <= 0.0 {
                break;
            }
            let c = nd.nexts.binary_search_by_key(&sym, |x| x.0).ok().map_or(0.0, |i| nd.nexts[i].1 as f32);
            p = (c + nd.types * p) / (nd.total + nd.types);
        }
        p.max(1e-12).ln()
    }

    pub fn seq_logp(&self, history: &[u8], word_keys: &[u8]) -> f32 {
        let mut buf = Vec::with_capacity(history.len() + word_keys.len() + 1);
        buf.extend_from_slice(history);
        let mut s = 0.0f32;
        for &b in word_keys {
            s += self.logp(b, &buf);
            buf.push(b);
        }
        let lp_sp = self.logp(b' ', &buf);
        let lp_eos = self.logp(b'$', &buf);
        let m = lp_sp.max(lp_eos);
        s + m + ((lp_sp - m).exp() + (lp_eos - m).exp()).ln()
    }

    pub fn stats(&self) -> (usize, usize, usize) {
        let edges: usize = self.nodes.iter().map(|n| n.children.len()).sum();
        let nexts: usize = self.nodes.iter().map(|n| n.nexts.len()).sum();
        // 압축 DAT + 2B/next 엔트리 기준 실전 바이너리 용량 추정
        let approx_bytes = self.nodes.len() * 4 + edges * 4 + nexts * 2;
        (self.nodes.len(), nexts, approx_bytes)
    }
}

/// 3. Skip-2 어절 문맥 표 (`w_{t-1} -> w_t` + `w_{t-2} -> w_t` PMI).
pub struct SkipBigram {
    adj: FastMap<(String, String), f32>,
    skip2: FastMap<(String, String), f32>,
}

impl SkipBigram {
    pub fn build_ko_from_clean(path: &Path, vocab_path: &Path, max_lines: usize, min_cnt: u32) -> io::Result<Self> {
        let mut uni: FastMap<String, f64> = FastMap::default();
        let mut tot = 0.0f64;
        {
            let f = File::open(vocab_path)?;
            for line in BufReader::new(f).lines().take(120_000) {
                let line = line?;
                let mut it = line.split('\t');
                let (Some(w), Some(c)) = (it.next(), it.next().and_then(|s| s.parse::<f64>().ok())) else {
                    continue;
                };
                uni.insert(w.to_string(), c);
                tot += c;
            }
        }
        let mut adj_c: HashMap<(String, String), u32> = HashMap::with_capacity(600_000);
        let mut sk2_c: HashMap<(String, String), u32> = HashMap::with_capacity(600_000);
        let f = File::open(path)?;
        for (idx, line) in BufReader::new(f).lines().enumerate() {
            if idx >= max_lines {
                break;
            }
            let line = line?;
            let (wt, sent) = match line.split_once('\t') {
                Some((ws, rest)) => (ws.parse::<u32>().unwrap_or(1), rest),
                None => (1u32, line.as_str()),
            };
            let words: Vec<&str> = sent
                .split_whitespace()
                .map(|t| t.trim_matches(|c: char| !('가'..='힣').contains(&c)))
                .filter(|t| !t.is_empty() && uni.contains_key(*t))
                .collect();
            for i in 1..words.len() {
                *adj_c.entry((words[i - 1].to_string(), words[i].to_string())).or_insert(0) += wt;
                if i >= 2 {
                    *sk2_c.entry((words[i - 2].to_string(), words[i].to_string())).or_insert(0) += wt;
                }
            }
        }
        let to_pmi = |m: HashMap<(String, String), u32>, lim: usize| -> FastMap<(String, String), f32> {
            let mut v: Vec<_> = m.into_iter().filter(|(_, c)| *c >= min_cnt).collect();
            if v.len() > lim {
                v.select_nth_unstable_by(lim, |a, b| b.1.cmp(&a.1));
                v.truncate(lim);
            }
            let mut out: FastMap<(String, String), f32> = FastMap::with_capacity_and_hasher(v.len(), Default::default());
            for ((a, b), c) in v {
                let ca = *uni.get(&a).unwrap_or(&1.0);
                let cb = *uni.get(&b).unwrap_or(&1.0);
                let pmi = ((c as f64 * tot) / (ca * cb)).ln().clamp(-10.0, 10.0) as f32;
                out.insert((a, b), pmi);
            }
            out
        };
        Ok(Self {
            adj: to_pmi(adj_c, 200_000),
            skip2: to_pmi(sk2_c, 200_000),
        })
    }

    #[inline]
    pub fn delta(&self, prev1: Option<&str>, prev2: Option<&str>, cur: &str) -> f32 {
        let mut s = 0.0f32;
        if let Some(p1) = prev1 {
            if let Some(&pmi) = self.adj.get(&(p1.to_string(), cur.to_string())) {
                s += 0.5 * pmi.clamp(-6.0, 8.0);
            }
        }
        if let Some(p2) = prev2 {
            if let Some(&pmi) = self.skip2.get(&(p2.to_string(), cur.to_string())) {
                s += 0.3 * pmi.clamp(-6.0, 8.0);
            }
        }
        s
    }

    pub fn stats(&self) -> (usize, usize, usize) {
        let tot = self.adj.len() + self.skip2.len();
        // MPHF 4-byte/entry 압축 기준 용량
        (self.adj.len(), self.skip2.len(), tot * 4)
    }
}

// ============================================================================
// 4. 순수 그래프 이론 실험실 (Bisimulation 노드 병합 · Unitig 경로 축약)
// ============================================================================

/// 4A. `BisimGraph`: De Bruijn 그래프의 수평 노드 병합 (Bisimulation / Sibling State Merging).
/// - 1~3-gram은 기반 `Key5Lm`을 100% 보존.
/// - 4~5-gram 문맥 노드 중 **최근 접미사(2~3키)가 같고 나가는 간선 분포의 JSD가 임계값 이하인 형제 노드들**을
///   하나의 동치 상태(MergedState)로 합쳐, 간선 수 압축 + 형제 간 통계 공유(설명 가능한 일반화)를 동시 달성한다.
pub struct MergedState {
    edges: Vec<(u8, f32)>, // 정렬된 (sym_code, summed_count)
    total: f32,
    types: f32,
}

pub struct BisimGraph {
    ctx_to_state: FastMap<u32, u32>,
    states: Vec<MergedState>,
    pub orig_nodes: usize,
    pub orig_edges: usize,
    pub merged_nodes: usize,
    pub merged_edges: usize,
}

#[inline]
fn jsd_sparse(a: &[(u8, f32)], tot_a: f32, b: &[(u8, f32)], tot_b: f32) -> f32 {
    if tot_a <= 0.0 || tot_b <= 0.0 {
        return 1.0;
    }
    let inv_a = 1.0 / tot_a;
    let inv_b = 1.0 / tot_b;
    let (mut i, mut j) = (0usize, 0usize);
    let mut div = 0.0f32;
    while i < a.len() || j < b.len() {
        let (pa, pb) = if i < a.len() && (j >= b.len() || a[i].0 < b[j].0) {
            let p = a[i].1 * inv_a;
            i += 1;
            (p, 0.0)
        } else if j < b.len() && (i >= a.len() || b[j].0 < a[i].0) {
            let q = b[j].1 * inv_b;
            j += 1;
            (0.0, q)
        } else {
            let p = a[i].1 * inv_a;
            let q = b[j].1 * inv_b;
            i += 1;
            j += 1;
            (p, q)
        };
        let m = 0.5 * (pa + pb);
        if pa > 0.0 {
            div += 0.5 * pa * (pa / m).ln();
        }
        if pb > 0.0 {
            div += 0.5 * pb * (pb / m).ln();
        }
    }
    div
}

fn merge_edges(dst: &mut Vec<(u8, f32)>, src: &[(u8, f32)]) {
    let mut out = Vec::with_capacity(dst.len() + src.len());
    let (mut i, mut j) = (0usize, 0usize);
    while i < dst.len() && j < src.len() {
        if dst[i].0 < src[j].0 {
            out.push(dst[i]);
            i += 1;
        } else if src[j].0 < dst[i].0 {
            out.push(src[j]);
            j += 1;
        } else {
            out.push((dst[i].0, dst[i].1 + src[j].1));
            i += 1;
            j += 1;
        }
    }
    out.extend_from_slice(&dst[i..]);
    out.extend_from_slice(&src[j..]);
    *dst = out;
}

impl BisimGraph {
    /// `Key5Lm`의 4~5-gram 문맥 노드들을 형제 JSD 임계값 `jsd_thresh` 이하끼리 병합한다.
    pub fn from_key5(lm: &super::Key5Lm, jsd_thresh: f32) -> Self {
        let raw = lm.grams.to_vec();
        let mut by_ctx: FastMap<u32, Vec<(u8, f32)>> = FastMap::default();
        let mut orig_edges = 0usize;
        for (g, cnt) in raw {
            if g >> 18 == 0 {
                continue; // 3-gram은 base_lm에서 100% 보존
            }
            orig_edges += 1;
            by_ctx.entry(g >> 6).or_default().push(((g & 0x3F) as u8, cnt));
        }
        let orig_nodes = by_ctx.len();

        // 형제 버킷: 4-gram은 최근 2키(12비트), 5-gram은 최근 3키(18비트)가 같은 노드끼리만 병합 후보
        let mut buckets: FastMap<(bool, u32), Vec<(u32, Vec<(u8, f32)>, f32)>> = FastMap::default();
        for (ctx_key, mut edges) in by_ctx {
            edges.sort_unstable_by_key(|x| x.0);
            let tot: f32 = edges.iter().map(|x| x.1).sum();
            let is_5g = (ctx_key >> 18) != 0;
            let suffix = if is_5g { ctx_key & 0x3FFFF } else { ctx_key & 0xFFF };
            buckets.entry((is_5g, suffix)).or_default().push((ctx_key, edges, tot));
        }

        let mut ctx_to_state: FastMap<u32, u32> = FastMap::with_capacity_and_hasher(orig_nodes, Default::default());
        let mut states: Vec<MergedState> = Vec::new();

        for (_, mut group) in buckets {
            // 빈도가 높은 대표 노드부터 클러스터 시드로 삼는다
            group.sort_unstable_by(|a, b| b.2.total_cmp(&a.2));
            let mut local_ids: Vec<usize> = Vec::new();
            for (ctx_key, edges, tot) in group {
                let mut best_sid: Option<usize> = None;
                let mut best_jsd = jsd_thresh;
                for &sid in &local_ids {
                    let st = &states[sid];
                    let d = jsd_sparse(&edges, tot, &st.edges, st.total);
                    if d <= best_jsd {
                        best_jsd = d;
                        best_sid = Some(sid);
                    }
                }
                if let Some(sid) = best_sid {
                    let st = &mut states[sid];
                    merge_edges(&mut st.edges, &edges);
                    st.total += tot;
                    st.types = st.edges.len() as f32;
                    ctx_to_state.insert(ctx_key, sid as u32);
                } else {
                    let sid = states.len();
                    let types = edges.len() as f32;
                    states.push(MergedState { edges, total: tot, types });
                    local_ids.push(sid);
                    ctx_to_state.insert(ctx_key, sid as u32);
                }
            }
        }
        let merged_nodes = states.len();
        let merged_edges: usize = states.iter().map(|s| s.edges.len()).sum();
        Self {
            ctx_to_state,
            states,
            orig_nodes,
            orig_edges,
            merged_nodes,
            merged_edges,
        }
    }

    #[inline]
    fn sym_code(ch: u8) -> u8 {
        match ch {
            b'a'..=b'z' => (ch - b'a') + 1,
            b'Q' => 27, b'W' => 28, b'E' => 29, b'R' => 30,
            b'T' => 31, b'O' => 32, b'P' => 33,
            b' ' | b'_' => 34, b'#' => 35, b'^' => 36, b'$' => 37,
            _ => 0,
        }
    }

    /// 병합된 그래프에서 `log P(ch | ctx)` 계산 (Witten-Bell 재귀 보간, 1~3-gram은 `base` 사용).
    #[inline]
    pub fn logp_with_ctx(&self, base: &super::Key5Lm, ch: u8, ctx: [u8; 4]) -> f32 {
        let sym = Self::sym_code(ch);
        if sym == 0 {
            return -12.0;
        }
        // 1~3-gram 기반 확률 (base의 3-gram 이하만 조회하도록 앞 2키 0으로 마스킹)
        let mut p = base.logp_with_ctx(ch, [0, 0, ctx[2], ctx[3]]).exp();

        let c3 = Self::sym_code(ctx[3]) as u32;
        let c2 = Self::sym_code(ctx[2]) as u32;
        let c1 = Self::sym_code(ctx[1]) as u32;
        let c0 = Self::sym_code(ctx[0]) as u32;

        // 4-gram 병합 상태
        if c1 != 0 && c2 != 0 && c3 != 0 {
            let k4 = (c1 << 12) | (c2 << 6) | c3;
            if let Some(&sid) = self.ctx_to_state.get(&k4) {
                let st = &self.states[sid as usize];
                let c = st.edges.binary_search_by_key(&sym, |x| x.0).ok().map_or(0.0, |i| st.edges[i].1);
                let denom = st.total + st.types;
                if denom > 0.0 {
                    p = (c + st.types * p) / denom;
                }
            }
        }
        // 5-gram 병합 상태
        if c0 != 0 && c1 != 0 && c2 != 0 && c3 != 0 {
            let k5 = (c0 << 18) | (c1 << 12) | (c2 << 6) | c3;
            if let Some(&sid) = self.ctx_to_state.get(&k5) {
                let st = &self.states[sid as usize];
                let c = st.edges.binary_search_by_key(&sym, |x| x.0).ok().map_or(0.0, |i| st.edges[i].1);
                let denom = st.total + st.types;
                if denom > 0.0 {
                    p = (c + st.types * p) / denom;
                }
            }
        }
        p.max(1e-12).ln()
    }

    /// 압축 표현 기준 추정 크기 (ctx->state MPHF 2B/node + merged edges 4B/edge)
    pub fn approx_bytes(&self) -> usize {
        self.orig_nodes * 2 + self.merged_edges * 4
    }
}

/// 4B. `UnitigGraph`: 축약 드 브루인 그래프 (Compacted De Bruijn / Motif Super-Edge 3-gram).
/// - 분기가 적고 응집도가 높은 2~3키 일자 경로(Unitig, 예: `dks`, `gks`, `ek`, `ms`)를 슈퍼 노드로 축약.
/// - 슈퍼 노드 위에서 3-gram 전이를 학습하면, 깊이 3만으로 6~8키(약 2.5~3음절 + 공백 너머)의 문맥을
///   초경량(300~600 KB)으로 포착한다.
pub struct UnitigGraph {
    /// unitig 문자열(3바이트) -> id (정렬 배열, 이진 탐색)
    motif_to_id: Vec<([u8; 3], u16)>,
    /// 2바이트 motif -> id (정렬 배열, 이진 탐색)
    motif2_to_id: Vec<([u8; 2], u16)>,
    pub n_motifs: usize,
    uni: Vec<f32>,
    uni_tot: f32,
    bi: Vec<(u32, f32)>,          // sorted (u1<<16|u2) -> count
    bi_ctx: Vec<(f32, f32)>,      // O(1) indexed by u1 -> (total, types)
    tri: Vec<(u64, f32)>,         // sorted (u0<<32|u1<<16|u2) -> count
    tri_ctx: Vec<(u32, f32, f32)>, // sorted (u0<<16|u1) -> (total, types)
}

impl UnitigGraph {
    #[inline]
    fn base_id(b: u8) -> u16 {
        vmm_code(b) as u16
    }

    #[inline]
    fn lookup_m3(&self, k: [u8; 3]) -> Option<u16> {
        self.motif_to_id.binary_search_by_key(&k, |x| x.0).ok().map(|i| self.motif_to_id[i].1)
    }

    #[inline]
    fn lookup_m2(&self, k: [u8; 2]) -> Option<u16> {
        self.motif2_to_id.binary_search_by_key(&k, |x| x.0).ok().map(|i| self.motif2_to_id[i].1)
    }

    pub fn build_from_corpus(
        path: &Path,
        max_lines: usize,
        max_motifs: usize,
        max_tri: usize,
    ) -> io::Result<Self> {
        Self::build_from_corpus_lang(path, max_lines, max_motifs, max_tri, true)
    }

    pub fn build_from_en_corpus(
        path: &Path,
        max_lines: usize,
        max_motifs: usize,
        max_tri: usize,
    ) -> io::Result<Self> {
        Self::build_from_corpus_lang(path, max_lines, max_motifs, max_tri, false)
    }

    fn build_from_corpus_lang(
        path: &Path,
        max_lines: usize,
        max_motifs: usize,
        max_tri: usize,
        is_ko: bool,
    ) -> io::Result<Self> {
        // Pass 1: 2-key / 3-key 빈도 및 응집도(PMI/조건부 확률)로 Unitig 후보 선정
        let mut c1 = [0u64; 40];
        let mut c2: HashMap<[u8; 2], u64> = HashMap::new();
        let mut c3: HashMap<[u8; 3], u64> = HashMap::new();
        let mut seqs: Vec<(u32, Vec<u8>)> = Vec::with_capacity(max_lines.min(250_000));

        let f = File::open(path)?;
        for (idx, line) in BufReader::new(f).lines().enumerate() {
            if idx >= max_lines {
                break;
            }
            let line = line?;
            let (wt, sent) = match line.split_once('\t') {
                Some((ws, rest)) => (ws.parse::<u32>().unwrap_or(1), rest),
                None => (1u32, line.as_str()),
            };
            let mut seq: Vec<u8> = Vec::with_capacity(128);
            for raw_tok in sent.split_whitespace() {
                if is_ko {
                    let ko_only: String = raw_tok.chars().filter(|c| ('가'..='힣').contains(c)).collect();
                    if ko_only.is_empty() || ko_only.chars().count() > 12 {
                        continue;
                    }
                    let keys = crate::hangul::text_to_keys(&ko_only);
                    if keys.is_empty() || !keys.is_ascii() {
                        continue;
                    }
                    if !seq.is_empty() {
                        seq.push(b' ');
                    }
                    seq.extend_from_slice(keys.as_bytes());
                } else {
                    let en_only: String = raw_tok
                        .bytes()
                        .filter(|b| b.is_ascii_alphabetic())
                        .map(|b| b.to_ascii_lowercase() as char)
                        .collect();
                    if en_only.is_empty() || en_only.len() > 20 {
                        continue;
                    }
                    if !seq.is_empty() {
                        seq.push(b' ');
                    }
                    seq.extend_from_slice(en_only.as_bytes());
                }
            }
            if seq.len() < 4 {
                continue;
            }
            let bs = seq.as_slice();
            for i in 0..bs.len() {
                let a = bs[i];
                c1[vmm_code(a) as usize] += wt as u64;
                if a == b' ' {
                    continue;
                }
                if i + 1 < bs.len() && bs[i + 1] != b' ' {
                    *c2.entry([a, bs[i + 1]]).or_insert(0) += wt as u64;
                    if i + 2 < bs.len() && bs[i + 2] != b' ' {
                        *c3.entry([a, bs[i + 1], bs[i + 2]]).or_insert(0) += wt as u64;
                    }
                }
            }
            seqs.push((wt, seq));
        }

        // Unitig 점수: count * P(b|a) (or P(c|ab)) -> 자주 나오고 분기가 적은 일자 경로 우선!
        let mut cand3: Vec<(f64, [u8; 3])> = c3
            .iter()
            .filter(|(_, &cnt)| cnt >= 200)
            .map(|(&k, &cnt)| {
                let parent = *c2.get(&[k[0], k[1]]).unwrap_or(&cnt);
                let p_cond = cnt as f64 / parent.max(1) as f64;
                ((cnt as f64) * p_cond.sqrt(), k)
            })
            .collect();
        cand3.sort_unstable_by(|a, b| b.0.total_cmp(&a.0));
        let n3 = (max_motifs * 2 / 3).min(cand3.len());
        cand3.truncate(n3);

        let mut cand2: Vec<(f64, [u8; 2])> = c2
            .iter()
            .filter(|(_, &cnt)| cnt >= 500)
            .map(|(&k, &cnt)| {
                let parent = c1[vmm_code(k[0]) as usize];
                let p_cond = cnt as f64 / parent.max(1) as f64;
                ((cnt as f64) * p_cond.sqrt(), k)
            })
            .collect();
        cand2.sort_unstable_by(|a, b| b.0.total_cmp(&a.0));
        let n2 = (max_motifs - n3).min(cand2.len());
        cand2.truncate(n2);

        let mut motif_to_id: Vec<([u8; 3], u16)> = Vec::with_capacity(cand3.len());
        let mut motif2_to_id: Vec<([u8; 2], u16)> = Vec::with_capacity(cand2.len());
        let mut next_id = 40u16;
        for (_, k) in cand3 {
            motif_to_id.push((k, next_id));
            next_id += 1;
        }
        for (_, k) in cand2 {
            motif2_to_id.push((k, next_id));
            next_id += 1;
        }
        motif_to_id.sort_unstable_by_key(|x| x.0);
        motif2_to_id.sort_unstable_by_key(|x| x.0);
        let n_motifs = (next_id - 40) as usize;
        let vocab = next_id as usize;

        let mut g = Self {
            motif_to_id,
            motif2_to_id,
            n_motifs,
            uni: vec![0.0; vocab],
            uni_tot: 0.0,
            bi: Vec::new(),
            bi_ctx: vec![(0.0, 0.0); vocab],
            tri: Vec::new(),
            tri_ctx: Vec::new(),
        };

        // Pass 2: 시퀀스를 Unitig 슈퍼 노드열로 축약 후 1~3-gram 전이 집계
        let mut bi_raw: HashMap<u32, u32> = HashMap::new();
        let mut tri_raw: HashMap<u64, u32> = HashMap::new();
        let mut nodes: Vec<u16> = Vec::with_capacity(64);
        let bos = Self::base_id(b'^');
        let eos = Self::base_id(b'$');

        for (wt, seq) in &seqs {
            nodes.clear();
            nodes.push(bos);
            nodes.push(bos);
            g.encode_into(seq, &mut nodes);
            nodes.push(eos);
            for i in 2..nodes.len() {
                let u0 = nodes[i - 2];
                let u1 = nodes[i - 1];
                let u2 = nodes[i];
                g.uni[u2 as usize] += *wt as f32;
                g.uni_tot += *wt as f32;
                let bk = ((u1 as u32) << 16) | (u2 as u32);
                *bi_raw.entry(bk).or_insert(0) += *wt;
                let tk = ((u0 as u64) << 32) | ((u1 as u64) << 16) | (u2 as u64);
                *tri_raw.entry(tk).or_insert(0) += *wt;
            }
        }

        // 2-gram (최소 빈도 3, 키 오름차순 정렬)
        g.bi = bi_raw.into_iter().filter(|&(_, c)| c >= 3).map(|(k, c)| (k, c as f32)).collect();
        g.bi.sort_unstable_by_key(|x| x.0);
        for &(bk, cnt) in &g.bi {
            let u1 = (bk >> 16) as usize;
            if u1 < g.bi_ctx.len() {
                g.bi_ctx[u1].0 += cnt;
                g.bi_ctx[u1].1 += 1.0;
            }
        }
        // 3-gram 상위 max_tri개 유지 (최소 빈도 3, 키 오름차순 정렬)
        let mut tri_vec: Vec<(u64, u32)> = tri_raw.into_iter().filter(|&(_, c)| c >= 3).collect();
        if tri_vec.len() > max_tri {
            tri_vec.select_nth_unstable_by(max_tri, |a, b| b.1.cmp(&a.1));
            tri_vec.truncate(max_tri);
        }
        g.tri = tri_vec.into_iter().map(|(k, c)| (k, c as f32)).collect();
        g.tri.sort_unstable_by_key(|x| x.0);
        for &(tk, cnt) in &g.tri {
            let ctx = (tk >> 16) as u32;
            if let Some(last) = g.tri_ctx.last_mut().filter(|x| x.0 == ctx) {
                last.1 += cnt;
                last.2 += 1.0;
            } else {
                g.tri_ctx.push((ctx, cnt, 1.0));
            }
        }
        Ok(g)
    }

    pub fn encode_into(&self, seq: &[u8], out: &mut Vec<u16>) {
        let mut i = 0usize;
        while i < seq.len() {
            if seq[i] != b' ' {
                if i + 2 < seq.len() && seq[i + 1] != b' ' && seq[i + 2] != b' ' {
                    if let Some(id) = self.lookup_m3([seq[i], seq[i + 1], seq[i + 2]]) {
                        out.push(id);
                        i += 3;
                        continue;
                    }
                }
                if i + 1 < seq.len() && seq[i + 1] != b' ' {
                    if let Some(id) = self.lookup_m2([seq[i], seq[i + 1]]) {
                        out.push(id);
                        i += 2;
                        continue;
                    }
                }
            }
            out.push(Self::base_id(seq[i]));
            i += 1;
        }
    }

    #[inline]
    fn step_logp(&self, u0: u16, u1: u16, u2: u16) -> f32 {
        let v = self.uni.len() as f32;
        let mut p = (self.uni.get(u2 as usize).copied().unwrap_or(0.0) + 0.5) / (self.uni_tot + 0.5 * v);
        if let Some(&(tot, typ)) = self.bi_ctx.get(u1 as usize) {
            if tot > 0.0 {
                let bk = ((u1 as u32) << 16) | (u2 as u32);
                let c = self.bi.binary_search_by_key(&bk, |x| x.0).ok().map_or(0.0, |i| self.bi[i].1);
                p = (c + typ * p) / (tot + typ);
            }
        }
        let ctx = ((u0 as u32) << 16) | (u1 as u32);
        if let Ok(ci) = self.tri_ctx.binary_search_by_key(&ctx, |x| x.0) {
            let (_, tot, typ) = self.tri_ctx[ci];
            let tk = ((ctx as u64) << 16) | (u2 as u64);
            let c = self.tri.binary_search_by_key(&tk, |x| x.0).ok().map_or(0.0, |i| self.tri[i].1);
            p = (c + typ * p) / (tot + typ);
        }
        p.max(1e-12).ln()
    }

    /// `(left_keys, word_keys, right_keys)` 전체 구간을 Unitig 슈퍼 노드 3-gram으로 채점한다.
    pub fn score_span(&self, left: Option<&[u8]>, word: &[u8], right: Option<&[u8]>) -> f32 {
        let mut seq = Vec::with_capacity(64);
        if let Some(lk) = left {
            seq.extend_from_slice(lk);
            seq.push(b' ');
        }
        seq.extend_from_slice(word);
        if let Some(rk) = right {
            seq.push(b' ');
            seq.extend_from_slice(rk);
        }
        let mut nodes = Vec::with_capacity(40);
        let bos = Self::base_id(b'^');
        nodes.push(bos);
        nodes.push(bos);
        self.encode_into(&seq, &mut nodes);
        if right.is_none() {
            nodes.push(Self::base_id(b'$'));
        }
        let mut lp = 0.0f32;
        for i in 2..nodes.len() {
            lp += self.step_logp(nodes[i - 2], nodes[i - 1], nodes[i]);
        }
        lp
    }

    /// 단일 어절(선택적 선행 공백/문맥 없이)을 Unitig 슈퍼 노드 3-gram으로 초고속 채점한다 (스택 버퍼, 힙 할당 0).
    #[inline]
    pub fn score_word(&self, word: &[u8]) -> f32 {
        let mut nodes = [0u16; 72];
        let bos = Self::base_id(b'^');
        nodes[0] = bos;
        nodes[1] = bos;
        let mut n = 2usize;
        let mut i = 0usize;
        while i < word.len() && n + 2 < nodes.len() {
            if word[i] != b' ' {
                if i + 2 < word.len() && word[i + 1] != b' ' && word[i + 2] != b' ' {
                    if let Some(id) = self.lookup_m3([word[i], word[i + 1], word[i + 2]]) {
                        nodes[n] = id;
                        n += 1;
                        i += 3;
                        continue;
                    }
                }
                if i + 1 < word.len() && word[i + 1] != b' ' {
                    if let Some(id) = self.lookup_m2([word[i], word[i + 1]]) {
                        nodes[n] = id;
                        n += 1;
                        i += 2;
                        continue;
                    }
                }
            }
            nodes[n] = Self::base_id(word[i]);
            n += 1;
            i += 1;
        }
        nodes[n] = Self::base_id(b'$');
        n += 1;
        let mut lp = 0.0f32;
        for k in 2..n {
            lp += self.step_logp(nodes[k - 2], nodes[k - 1], nodes[k]);
        }
        lp
    }

    /// 보류 해제 시 `prev_word -> ' ' -> next_word` 경계의 Unitig 연속 문맥 로그우도 차이를 반환한다 (힙 할당 0).
    #[inline]
    pub fn cross_space_delta(&self, prev_keys: &[u8], next_keys: &[u8]) -> f32 {
        let mut p_nodes = [0u16; 32];
        let mut pn = 0usize;
        let mut i = 0usize;
        while i < prev_keys.len() && pn < p_nodes.len() {
            if prev_keys[i] != b' ' {
                if i + 2 < prev_keys.len() {
                    if let Some(id) = self.lookup_m3([prev_keys[i], prev_keys[i + 1], prev_keys[i + 2]]) {
                        p_nodes[pn] = id; pn += 1; i += 3; continue;
                    }
                }
                if i + 1 < prev_keys.len() {
                    if let Some(id) = self.lookup_m2([prev_keys[i], prev_keys[i + 1]]) {
                        p_nodes[pn] = id; pn += 1; i += 2; continue;
                    }
                }
            }
            p_nodes[pn] = Self::base_id(prev_keys[i]);
            pn += 1; i += 1;
        }
        if pn == 0 {
            return 0.0;
        }
        let sp = Self::base_id(b' ');
        let bos = Self::base_id(b'^');
        let mut c0 = p_nodes[pn - 1];
        let mut c1 = sp;
        let mut b0 = bos;
        let mut b1 = bos;

        let mut delta = 0.0f32;
        let mut j = 0usize;
        let mut steps = 0usize;
        while j < next_keys.len() && steps < 2 {
            let u = if j + 2 < next_keys.len() {
                if let Some(id) = self.lookup_m3([next_keys[j], next_keys[j + 1], next_keys[j + 2]]) {
                    j += 3; id
                } else if let Some(id) = self.lookup_m2([next_keys[j], next_keys[j + 1]]) {
                    j += 2; id
                } else {
                    let id = Self::base_id(next_keys[j]); j += 1; id
                }
            } else if j + 1 < next_keys.len() {
                if let Some(id) = self.lookup_m2([next_keys[j], next_keys[j + 1]]) {
                    j += 2; id
                } else {
                    let id = Self::base_id(next_keys[j]); j += 1; id
                }
            } else {
                let id = Self::base_id(next_keys[j]); j += 1; id
            };
            delta += self.step_logp(c0, c1, u) - self.step_logp(b0, b1, u);
            c0 = c1; c1 = u;
            b0 = b1; b1 = u;
            steps += 1;
        }
        delta.clamp(-4.0, 4.0)
    }

    pub fn stats(&self) -> (usize, usize, usize, usize) {
        let bytes = self.n_motifs * 4 + (self.bi.len() + self.tri.len()) * 4;
        (self.n_motifs, self.bi.len(), self.tri.len(), bytes)
    }

    /// `OPACK_EXTRA` (`UNTG`) 저장용 정렬 바이너리 직렬화 (해시맵 0, 키 오름차순으로 zstd 압축 최적화).
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(64 + self.bi.len() * 8 + self.tri.len() * 12);
        out.extend_from_slice(&(self.motif_to_id.len() as u32).to_le_bytes());
        for &(k, id) in &self.motif_to_id {
            out.extend_from_slice(&k);
            out.extend_from_slice(&id.to_le_bytes());
        }
        out.extend_from_slice(&(self.motif2_to_id.len() as u32).to_le_bytes());
        for &(k, id) in &self.motif2_to_id {
            out.extend_from_slice(&k);
            out.extend_from_slice(&id.to_le_bytes());
        }
        out.extend_from_slice(&(self.uni.len() as u32).to_le_bytes());
        out.extend_from_slice(&self.uni_tot.to_le_bytes());
        for &v in &self.uni {
            out.extend_from_slice(&v.to_le_bytes());
        }
        out.extend_from_slice(&(self.bi.len() as u32).to_le_bytes());
        for &(k, cnt) in &self.bi {
            out.extend_from_slice(&k.to_le_bytes());
            out.extend_from_slice(&cnt.to_le_bytes());
        }
        out.extend_from_slice(&(self.tri.len() as u32).to_le_bytes());
        for &(k, cnt) in &self.tri {
            out.extend_from_slice(&k.to_le_bytes());
            out.extend_from_slice(&cnt.to_le_bytes());
        }
        out
    }

    pub fn from_bytes(data: &[u8]) -> io::Result<Self> {
        let mut cur = 0usize;
        let ru32 = |c: &mut usize| -> io::Result<u32> {
            if *c + 4 > data.len() { return Err(io::Error::new(io::ErrorKind::InvalidData, "unitig eof")); }
            let v = u32::from_le_bytes(data[*c..*c + 4].try_into().unwrap());
            *c += 4;
            Ok(v)
        };
        let ru16 = |c: &mut usize| -> io::Result<u16> {
            if *c + 2 > data.len() { return Err(io::Error::new(io::ErrorKind::InvalidData, "unitig eof")); }
            let v = u16::from_le_bytes(data[*c..*c + 2].try_into().unwrap());
            *c += 2;
            Ok(v)
        };
        let ru64 = |c: &mut usize| -> io::Result<u64> {
            if *c + 8 > data.len() { return Err(io::Error::new(io::ErrorKind::InvalidData, "unitig eof")); }
            let v = u64::from_le_bytes(data[*c..*c + 8].try_into().unwrap());
            *c += 8;
            Ok(v)
        };
        let rf32 = |c: &mut usize| -> io::Result<f32> { Ok(f32::from_bits(ru32(c)?)) };

        let n3 = ru32(&mut cur)? as usize;
        let mut motif_to_id: Vec<([u8; 3], u16)> = Vec::with_capacity(n3);
        for _ in 0..n3 {
            if cur + 3 > data.len() { return Err(io::Error::new(io::ErrorKind::InvalidData, "unitig eof")); }
            let k = [data[cur], data[cur + 1], data[cur + 2]];
            cur += 3;
            motif_to_id.push((k, ru16(&mut cur)?));
        }
        motif_to_id.sort_unstable_by_key(|x| x.0);
        let n2 = ru32(&mut cur)? as usize;
        let mut motif2_to_id: Vec<([u8; 2], u16)> = Vec::with_capacity(n2);
        for _ in 0..n2 {
            if cur + 2 > data.len() { return Err(io::Error::new(io::ErrorKind::InvalidData, "unitig eof")); }
            let k = [data[cur], data[cur + 1]];
            cur += 2;
            motif2_to_id.push((k, ru16(&mut cur)?));
        }
        motif2_to_id.sort_unstable_by_key(|x| x.0);
        let n_uni = ru32(&mut cur)? as usize;
        let uni_tot = rf32(&mut cur)?;
        let mut uni = Vec::with_capacity(n_uni);
        for _ in 0..n_uni {
            uni.push(rf32(&mut cur)?);
        }
        let n_bi = ru32(&mut cur)? as usize;
        let mut bi: Vec<(u32, f32)> = Vec::with_capacity(n_bi);
        let mut bi_sorted = true;
        let mut prev_bk = 0u32;
        for idx in 0..n_bi {
            let k = ru32(&mut cur)?;
            let cnt = rf32(&mut cur)?;
            if idx > 0 && k < prev_bk { bi_sorted = false; }
            prev_bk = k;
            bi.push((k, cnt));
        }
        if !bi_sorted {
            bi.sort_unstable_by_key(|x| x.0);
        }
        let mut bi_ctx = vec![(0.0f32, 0.0f32); n_uni];
        for &(k, cnt) in &bi {
            let u1 = (k >> 16) as usize;
            if u1 < bi_ctx.len() {
                bi_ctx[u1].0 += cnt;
                bi_ctx[u1].1 += 1.0;
            }
        }
        let n_tri = ru32(&mut cur)? as usize;
        let mut tri: Vec<(u64, f32)> = Vec::with_capacity(n_tri);
        let mut tri_sorted = true;
        let mut prev_tk = 0u64;
        for idx in 0..n_tri {
            let k = ru64(&mut cur)?;
            let cnt = rf32(&mut cur)?;
            if idx > 0 && k < prev_tk { tri_sorted = false; }
            prev_tk = k;
            tri.push((k, cnt));
        }
        if !tri_sorted {
            tri.sort_unstable_by_key(|x| x.0);
        }
        let mut tri_ctx: Vec<(u32, f32, f32)> = Vec::with_capacity(n_tri / 3 + 1);
        for &(k, cnt) in &tri {
            let ctx = (k >> 16) as u32;
            if let Some(last) = tri_ctx.last_mut().filter(|x| x.0 == ctx) {
                last.1 += cnt;
                last.2 += 1.0;
            } else {
                tri_ctx.push((ctx, cnt, 1.0));
            }
        }
        Ok(Self {
            n_motifs: n3 + n2,
            motif_to_id,
            motif2_to_id,
            uni,
            uni_tot,
            bi,
            bi_ctx,
            tri,
            tri_ctx,
        })
    }
}

/// 4C. `BridgeGraph`: 앞 단어 → 뒷 단어 문맥 이분 그래프 (정렬 64비트 FNV 해시 테이블, 힙 할당 0, 9B/엔트리).
///   - 정밀 간선: `prev_word -> cur_word` (직접 어절 바이그램 PMI)
///   - 브릿지 간선: `tail(prev, 1..=2음절) -> head(cur, 1..=2음절)` 및 `tail(prev) -> cur_word`
///   예: `미워한 → 적이`가 희소해도 `(*한) → (적이)`, `(*다는) → (뜻*)`, `(*구) → (마곡)` 간선이 즉시 연결!
pub struct BridgeGraph {
    /// 정렬된 `(fnv64(kind, a, b), quantized_pmi_i8)` 테이블 — 문자열 0개, 조회 시 힙 할당 0회!
    entries: Vec<(u64, i8)>,
    pub n_ww: usize,
    pub n_tw: usize,
    pub n_th: usize,
}

impl BridgeGraph {
    #[inline]
    fn hash_pair(kind: u8, a: &str, b: &str) -> u64 {
        let mut h = 0xcbf2_9ce4_8422_2325u64 ^ (kind as u64);
        h = h.wrapping_mul(0x100_0000_01b3);
        for &x in a.as_bytes() {
            h ^= x as u64;
            h = h.wrapping_mul(0x100_0000_01b3);
        }
        h ^= 0xff;
        h = h.wrapping_mul(0x100_0000_01b3);
        for &x in b.as_bytes() {
            h ^= x as u64;
            h = h.wrapping_mul(0x100_0000_01b3);
        }
        h
    }

    #[inline]
    fn lookup(&self, kind: u8, a: &str, b: &str) -> Option<f32> {
        let key = Self::hash_pair(kind, a, b);
        self.entries
            .binary_search_by_key(&key, |&(k, _)| k)
            .ok()
            .map(|i| self.entries[i].1 as f32 / 16.0)
    }

    #[inline]
    fn tail_chars(w: &str, k: usize) -> &str {
        let n = w.chars().count();
        if n <= k {
            return w;
        }
        let byte_start = w.char_indices().nth(n - k).map_or(0, |(i, _)| i);
        &w[byte_start..]
    }

    #[inline]
    fn head_chars(w: &str, k: usize) -> &str {
        match w.char_indices().nth(k) {
            Some((i, _)) => &w[..i],
            None => w,
        }
    }

    pub fn build_from_corpus(path: &Path, max_lines: usize) -> io::Result<Self> {
        let mut w_uni: HashMap<String, u64> = HashMap::new();
        let mut t_uni: HashMap<String, u64> = HashMap::new();
        let mut h_uni: HashMap<String, u64> = HashMap::new();
        let mut ww_cnt: HashMap<(String, String), u32> = HashMap::new();
        let mut tw_cnt: HashMap<(String, String), u32> = HashMap::new();
        let mut th_cnt: HashMap<(String, String), u32> = HashMap::new();
        let mut total_pairs = 0u64;

        let f = File::open(path)?;
        for (idx, line) in BufReader::new(f).lines().enumerate() {
            if idx >= max_lines {
                break;
            }
            let line = line?;
            let (wt, sent) = match line.split_once('\t') {
                Some((ws, rest)) => (ws.parse::<u32>().unwrap_or(1), rest),
                None => (1u32, line.as_str()),
            };
            let words: Vec<String> = sent
                .split_whitespace()
                .map(|t| t.chars().filter(|c| ('가'..='힣').contains(c)).collect::<String>())
                .filter(|w| !w.is_empty() && w.chars().count() <= 10)
                .collect();
            for w in &words {
                *w_uni.entry(w.clone()).or_insert(0) += wt as u64;
                let t1 = Self::tail_chars(w, 1);
                *t_uni.entry(t1.to_string()).or_insert(0) += wt as u64;
                if w.chars().count() >= 2 {
                    let t2 = Self::tail_chars(w, 2);
                    *t_uni.entry(t2.to_string()).or_insert(0) += wt as u64;
                    let h2 = Self::head_chars(w, 2);
                    *h_uni.entry(h2.to_string()).or_insert(0) += wt as u64;
                }
                let h1 = Self::head_chars(w, 1);
                *h_uni.entry(h1.to_string()).or_insert(0) += wt as u64;
            }
            for i in 1..words.len() {
                let p = &words[i - 1];
                let c = &words[i];
                total_pairs += wt as u64;
                *ww_cnt.entry((p.clone(), c.clone())).or_insert(0) += wt;

                let pt1 = Self::tail_chars(p, 1);
                let pt2 = if p.chars().count() >= 2 { Some(Self::tail_chars(p, 2)) } else { None };
                let ch1 = Self::head_chars(c, 1);
                let ch2 = if c.chars().count() >= 2 { Some(Self::head_chars(c, 2)) } else { None };

                *tw_cnt.entry((pt1.to_string(), c.clone())).or_insert(0) += wt;
                if let Some(t2) = pt2 {
                    *tw_cnt.entry((t2.to_string(), c.clone())).or_insert(0) += wt;
                    if let Some(h2) = ch2 {
                        *th_cnt.entry((t2.to_string(), h2.to_string())).or_insert(0) += wt;
                    }
                    *th_cnt.entry((t2.to_string(), ch1.to_string())).or_insert(0) += wt;
                }
                if let Some(h2) = ch2 {
                    *th_cnt.entry((pt1.to_string(), h2.to_string())).or_insert(0) += wt;
                }
            }
        }

        let tot = total_pairs.max(1) as f64;
        let mut entries: Vec<(u64, i8)> = Vec::with_capacity(180_000);
        let mut push_map = |kind: u8,
                            m: HashMap<(String, String), u32>,
                            lu: &HashMap<String, u64>,
                            ru: &HashMap<String, u64>,
                            min_c: u32,
                            lim: usize|
         -> usize {
            let mut v: Vec<_> = m.into_iter().filter(|(_, c)| *c >= min_c).collect();
            if v.len() > lim {
                v.select_nth_unstable_by(lim, |a, b| b.1.cmp(&a.1));
                v.truncate(lim);
            }
            let n = v.len();
            for ((a, b), c) in v {
                let ca = *lu.get(&a).unwrap_or(&1) as f64;
                let cb = *ru.get(&b).unwrap_or(&1) as f64;
                let pmi = ((c as f64 * tot) / (ca * cb)).ln().clamp(-8.0, 8.0) as f32;
                let q = (pmi * 16.0).round().clamp(-127.0, 127.0) as i8;
                entries.push((Self::hash_pair(kind, &a, &b), q));
            }
            n
        };

        let n_ww = push_map(1, ww_cnt, &w_uni, &w_uni, 8, 70_000);
        let n_tw = push_map(2, tw_cnt, &t_uni, &w_uni, 12, 55_000);
        let n_th = push_map(3, th_cnt, &t_uni, &h_uni, 15, 55_000);
        entries.sort_unstable_by_key(|&(k, _)| k);
        entries.dedup_by_key(|x| x.0);
        Ok(Self { entries, n_ww, n_tw, n_th })
    }

    /// 앞 단어 `prev`가 주어졌을 때 현재 단어 `cur`의 재정규화 보간 브릿지 로그우도비 (힙 할당 0회).
    #[inline]
    pub fn delta(&self, prev: &str, cur: &str) -> f32 {
        let renorm = |pmi: f32, mu: f32| -> f32 {
            (mu + (1.0 - mu) * pmi.clamp(-6.0, 6.0).exp()).max(1e-5).ln()
        };
        if let Some(pmi) = self.lookup(1, prev, cur) {
            return renorm(pmi, 0.20);
        }
        let pt2 = if prev.chars().count() >= 2 { Some(Self::tail_chars(prev, 2)) } else { None };
        let pt1 = Self::tail_chars(prev, 1);
        if let Some(t2) = pt2 {
            if let Some(pmi) = self.lookup(2, t2, cur) {
                return 0.80 * renorm(pmi, 0.25);
            }
        }
        if let Some(pmi) = self.lookup(2, pt1, cur) {
            return 0.60 * renorm(pmi, 0.30);
        }
        let ch2 = if cur.chars().count() >= 2 { Some(Self::head_chars(cur, 2)) } else { None };
        let ch1 = Self::head_chars(cur, 1);
        if let (Some(t2), Some(h2)) = (pt2, ch2) {
            if let Some(pmi) = self.lookup(3, t2, h2) {
                return 0.55 * renorm(pmi, 0.30);
            }
        }
        if let Some(h2) = ch2 {
            if let Some(pmi) = self.lookup(3, pt1, h2) {
                return 0.40 * renorm(pmi, 0.35);
            }
        }
        if let Some(t2) = pt2 {
            if let Some(pmi) = self.lookup(3, t2, ch1) {
                return 0.35 * renorm(pmi, 0.35);
            }
        }
        0.0
    }

    pub fn stats(&self) -> (usize, usize, usize, usize) {
        (self.n_ww, self.n_tw, self.n_th, self.entries.len() * 9)
    }

    /// `OPACK_EXTRA` (`BRDG`) 저장용 정렬 64비트 해시 바이너리 (엔트리당 9바이트, 제로 파싱).
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(4 + self.entries.len() * 9);
        out.extend_from_slice(&(self.entries.len() as u32).to_le_bytes());
        for &(k, q) in &self.entries {
            out.extend_from_slice(&k.to_le_bytes());
            out.push(q as u8);
        }
        out
    }

    pub fn from_bytes(data: &[u8]) -> io::Result<Self> {
        if data.len() < 4 {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "bridge header"));
        }
        let n = u32::from_le_bytes(data[0..4].try_into().unwrap()) as usize;
        if data.len() < 4 + n * 9 {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "bridge eof"));
        }
        let mut entries = Vec::with_capacity(n);
        let mut cur = 4usize;
        for _ in 0..n {
            let k = u64::from_le_bytes(data[cur..cur + 8].try_into().unwrap());
            let q = data[cur + 8] as i8;
            cur += 9;
            entries.push((k, q));
        }
        Ok(Self { entries, n_ww: n, n_tw: 0, n_th: 0 })
    }
}

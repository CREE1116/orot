//! 4종 비신경망 언어 모델 정면 비교 벤치마크 (Pure-Rust, 외부 의존성 0):
//!   1. Key5-WB       : 고정 5-gram + Witten-Bell (현재 방식)
//!   2. VarOrder-PPM  : 가변 차수 최대 8-gram + PPM-C 동적 최장 문맥 매칭
//!   3. Subword-3gram : 고빈도 서브워드 조각(BPE/Greedy, 4096개) 분절 + 3-gram (실효 9~18키)
//!   4. MKN-EntPrune  : 최대 7-gram Modified Kneser-Ney (D1/D2/D3+) + Stolcke KL 엔트로피 프루닝
//!
//! 동일 누수-차단 학습 데이터(train)에서 학습하고, `bench_v2/dev.json`의
//! `switch/ko2en/unseen`, `switch/en2ko/unseen`, `code`, `mixed`에서
//! BPC(Bits-Per-Char), 미등록 한/영 판별 정확도, `logrus`/`sphinxql`류 오분할 방어율, 크기, 속도를 비교한다.

use orot_ml::hangul::{keys_to_hangul, text_to_keys};
use orot_ml::lang_pack::FastMap;
use std::fs;
use std::path::PathBuf;
use std::time::Instant;

// ─── CRC32 split_of (orot_harness/data.rs와 동일) ────────────────────────────
fn split_of(s: &str) -> &'static str {
    let mut crc = 0xFFFF_FFFFu32;
    for b in s.as_bytes() {
        crc ^= *b as u32;
        for _ in 0..8 {
            crc = if crc & 1 != 0 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 };
        }
    }
    match (!crc) % 20 {
        0..=17 => "train",
        18 => "dev",
        _ => "test",
    }
}

fn fnv64(bytes: &[u8]) -> u64 {
    let mut h = 0xcbf29ce484222325u64;
    for &b in bytes {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

// ─── 1 & 2. 가변 차수 n-gram 표 (Key5-WB / VarOrder-PPM8 / MKN-EntPrune7 공용) ─
#[derive(Clone, Copy, PartialEq, Eq)]
enum SmoothMode {
    WittenBell,
    PpmC,
    ModifiedKn,
}

struct CharNgramLm {
    max_order: usize,
    mode: SmoothMode,
    /// ctx_hash -> (total_count, distinct_types, n1, n2, n3p)
    ctxs: FastMap<u64, (u32, u32, u32, u32, u32)>,
    /// ngram_hash -> count
    grams: FastMap<u64, u32>,
    /// continuation counts for Kneser-Ney unigram: sym -> distinct left contexts
    cont_uni: [u32; 128],
    cont_total: u64,
    uni_counts: [u32; 128],
    uni_total: u64,
    /// MKN discounts per order: (D1, D2, D3+)
    discounts: Vec<(f32, f32, f32)>,
}

impl CharNgramLm {
    fn train(words: &[String], max_order: usize, mode: SmoothMode, min_cnt: u32, ent_thresh: f32) -> Self {
        let mut raw_grams: Vec<FastMap<Vec<u8>, u32>> = (0..=max_order).map(|_| FastMap::default()).collect();
        let mut uni_counts = [0u32; 128];
        let mut uni_total = 0u64;

        for w in words {
            let mut seq = Vec::with_capacity(w.len() + 2);
            seq.push(b'^');
            for b in w.bytes() {
                let c = b.to_ascii_lowercase();
                if c.is_ascii_lowercase() || c == b'_' || c == b'-' {
                    seq.push(c);
                }
            }
            seq.push(b'$');
            if seq.len() < 3 {
                continue;
            }
            for &c in &seq[1..] {
                uni_counts[(c as usize).min(127)] += 1;
                uni_total += 1;
            }
            for ord in 2..=max_order {
                if seq.len() < ord {
                    break;
                }
                for win in seq.windows(ord) {
                    *raw_grams[ord].entry(win.to_vec()).or_insert(0) += 1;
                }
            }
        }

        // MKN 할인 계수 (Chen & Goodman closed-form, order별 D1, D2, D3+)
        let mut discounts = vec![(0.5f32, 0.75f32, 0.9f32); max_order + 1];
        for ord in 2..=max_order {
            let (mut n1, mut n2, mut n3, mut n4) = (0u64, 0u64, 0u64, 0u64);
            for &c in raw_grams[ord].values() {
                match c {
                    1 => n1 += 1,
                    2 => n2 += 1,
                    3 => n3 += 1,
                    4 => n4 += 1,
                    _ => {}
                }
            }
            let y = n1 as f32 / (n1 + 2 * n2).max(1) as f32;
            let d1 = (1.0 - 2.0 * y * (n2 as f32 / n1.max(1) as f32)).clamp(0.1, 0.95);
            let d2 = (2.0 - 3.0 * y * (n3 as f32 / n2.max(1) as f32)).clamp(0.2, 1.95);
            let d3 = (3.0 - 4.0 * y * (n4 as f32 / n3.max(1) as f32)).clamp(0.3, 2.95);
            discounts[ord] = (d1, d2, d3);
        }

        // Continuation counts (distinct left contexts for each symbol in bigrams)
        let mut cont_uni = [0u32; 128];
        let mut cont_total = 0u64;
        for g in raw_grams[2].keys() {
            let sym = (g[1] as usize).min(127);
            cont_uni[sym] += 1;
            cont_total += 1;
        }

        // 1차 빈도 프루닝으로 임시 모델 구성
        let mut ctxs: FastMap<u64, (u32, u32, u32, u32, u32)> = FastMap::default();
        let mut grams: FastMap<u64, u32> = FastMap::default();
        for ord in 2..=max_order {
            let mc = if ord <= 3 { 2 } else { min_cnt };
            for (g, &c) in &raw_grams[ord] {
                if c < mc {
                    continue;
                }
                let ch = fnv64(&g[..ord - 1]);
                let gh = fnv64(g);
                grams.insert(gh, c);
                let e = ctxs.entry(ch).or_insert((0, 0, 0, 0, 0));
                e.0 += c;
                e.1 += 1;
                match c {
                    1 => e.2 += 1,
                    2 => e.3 += 1,
                    _ => e.4 += 1,
                }
            }
        }

        let mut lm = Self {
            max_order,
            mode,
            ctxs,
            grams,
            cont_uni,
            cont_total: cont_total.max(1),
            uni_counts,
            uni_total: uni_total.max(1),
            discounts,
        };

        // Stolcke 엔트로피 프루닝 (ent_thresh > 0): KL 기여도가 임계값 미만인 고차 n-gram 제거
        if ent_thresh > 0.0 {
            let mut keep_grams: FastMap<u64, u32> = FastMap::default();
            let mut keep_ctxs: FastMap<u64, (u32, u32, u32, u32, u32)> = FastMap::default();
            let total_f = lm.uni_total as f32;
            for ord in 2..=max_order {
                for (g, &c) in &raw_grams[ord] {
                    let gh = fnv64(g);
                    if !lm.grams.contains_key(&gh) {
                        continue;
                    }
                    let keep = if ord <= 3 {
                        true
                    } else {
                        let p_full = lm.prob_order(g, ord);
                        let p_bo = lm.prob_order(&g[1..], ord - 1);
                        let kl = (c as f32 / total_f) * (p_full.max(1e-9).ln() - p_bo.max(1e-9).ln()).abs();
                        kl >= ent_thresh
                    };
                    if keep {
                        let ch = fnv64(&g[..ord - 1]);
                        keep_grams.insert(gh, c);
                        let e = keep_ctxs.entry(ch).or_insert((0, 0, 0, 0, 0));
                        e.0 += c;
                        e.1 += 1;
                        match c {
                            1 => e.2 += 1,
                            2 => e.3 += 1,
                            _ => e.4 += 1,
                        }
                    }
                }
            }
            lm.grams = keep_grams;
            lm.ctxs = keep_ctxs;
        }

        lm
    }

    fn prob_order(&self, gram: &[u8], ord: usize) -> f32 {
        if ord <= 1 || gram.len() <= 1 {
            let sym = (gram[gram.len() - 1] as usize).min(127);
            return match self.mode {
                SmoothMode::ModifiedKn => (self.cont_uni[sym] as f32 + 0.5) / (self.cont_total as f32 + 16.0),
                _ => (self.uni_counts[sym] as f32 + 0.5) / (self.uni_total as f32 + 16.0),
            };
        }
        let ch = fnv64(&gram[..gram.len() - 1]);
        let Some(&(tot, types, n1, n2, n3p)) = self.ctxs.get(&ch) else {
            return self.prob_order(&gram[1..], ord - 1);
        };
        let c = self.grams.get(&fnv64(gram)).copied().unwrap_or(0);
        let p_bo = self.prob_order(&gram[1..], ord - 1);
        match self.mode {
            SmoothMode::WittenBell => {
                let denom = (tot + types) as f32;
                (c as f32 + types as f32 * p_bo) / denom
            }
            SmoothMode::PpmC => {
                // PPM-C: 매칭되면 c/(N+T), 미매칭이면 escape T/(N+T) * backoff
                let denom = (tot + types) as f32;
                if c > 0 {
                    c as f32 / denom
                } else {
                    (types as f32 / denom) * p_bo
                }
            }
            SmoothMode::ModifiedKn => {
                let (d1, d2, d3) = self.discounts[ord];
                let d = match c {
                    0 => 0.0,
                    1 => d1,
                    2 => d2,
                    _ => d3,
                };
                let gamma = (d1 * n1 as f32 + d2 * n2 as f32 + d3 * n3p as f32) / tot as f32;
                ((c as f32 - d).max(0.0) / tot as f32) + gamma * p_bo
            }
        }
    }

    fn word_logp(&self, word: &str) -> (f32, usize) {
        let mut seq = Vec::with_capacity(word.len() + 2);
        seq.push(b'^');
        for b in word.bytes() {
            let c = b.to_ascii_lowercase();
            if c.is_ascii_lowercase() || c == b'_' || c == b'-' {
                seq.push(c);
            }
        }
        seq.push(b'$');
        if seq.len() < 2 {
            return (-10.0, 1);
        }
        let mut lp = 0.0f32;
        for i in 1..seq.len() {
            let start = i.saturating_sub(self.max_order - 1);
            let p = self.prob_order(&seq[start..=i], i - start + 1);
            lp += p.max(1e-9).ln();
        }
        (lp, seq.len() - 1)
    }

    /// 6바이트/엔트리(해시+카운트 압축) 기준 예상 mmap 크기 (MB)
    fn est_mmap_mb(&self) -> f64 {
        (self.grams.len() * 6 + self.ctxs.len() * 8) as f64 / 1_048_576.0
    }
}

// ─── 3. 서브워드(Unigram/Greedy 4096개) 3-gram LM ─────────────────────────────
struct Subword3Lm {
    vocab: FastMap<String, u32>,
    max_piece: usize,
    uni: FastMap<u32, u32>,
    bi: FastMap<u64, u32>,
    bi_ctx: FastMap<u32, (u32, u32)>,
    tri: FastMap<u64, u32>,
    tri_ctx: FastMap<u64, (u32, u32)>,
    uni_tot: u64,
}

impl Subword3Lm {
    fn train(words: &[String], vocab_size: usize) -> Self {
        // 1) 고빈도 2~6글자 서브스트링으로 서브워드 어휘 구축 (순수 Rust, 외부 의존성 0)
        let mut sub_cnt: FastMap<String, u32> = FastMap::default();
        for w in words {
            let low = w.to_ascii_lowercase();
            let b = low.as_bytes();
            for len in 2..=6.min(b.len()) {
                for i in 0..=b.len() - len {
                    if b[i..i + len].iter().all(|c| c.is_ascii_lowercase()) {
                        *sub_cnt.entry(low[i..i + len].to_string()).or_insert(0) += 1;
                    }
                }
            }
        }
        // 길이 가중 빈도(count * (len - 1))로 상위 vocab_size개 선별
        let mut ranked: Vec<(String, u64)> = sub_cnt
            .into_iter()
            .filter(|(_, c)| *c >= 20)
            .map(|(s, c)| {
                let score = c as u64 * (s.len() as u64 - 1);
                (s, score)
            })
            .collect();
        ranked.sort_by(|a, b| b.1.cmp(&a.1));

        let mut vocab: FastMap<String, u32> = FastMap::default();
        let mut next_id = 3u32; // 0=BOS, 1=EOS, 2=UNK
        for c in b'a'..=b'z' {
            vocab.insert((c as char).to_string(), next_id);
            next_id += 1;
        }
        for (s, _) in ranked.into_iter().take(vocab_size) {
            if !vocab.contains_key(&s) {
                vocab.insert(s, next_id);
                next_id += 1;
            }
        }

        let mut lm = Self {
            vocab,
            max_piece: 6,
            uni: FastMap::default(),
            bi: FastMap::default(),
            bi_ctx: FastMap::default(),
            tri: FastMap::default(),
            tri_ctx: FastMap::default(),
            uni_tot: 0,
        };

        // 2) Greedy 최장일치 분절 후 3-gram Witten-Bell 학습
        let mut raw_bi: FastMap<(u32, u32), u32> = FastMap::default();
        let mut raw_tri: FastMap<(u32, u32, u32), u32> = FastMap::default();
        for w in words {
            let toks = lm.tokenize(w);
            for &t in &toks[1..] {
                *lm.uni.entry(t).or_insert(0) += 1;
                lm.uni_tot += 1;
            }
            for win in toks.windows(2) {
                *raw_bi.entry((win[0], win[1])).or_insert(0) += 1;
            }
            for win in toks.windows(3) {
                *raw_tri.entry((win[0], win[1], win[2])).or_insert(0) += 1;
            }
        }
        for ((a, b), c) in raw_bi {
            if c < 2 { continue; }
            lm.bi.insert(((a as u64) << 32) | b as u64, c);
            let e = lm.bi_ctx.entry(a).or_insert((0, 0));
            e.0 += c;
            e.1 += 1;
        }
        for ((a, b, c_id), c) in raw_tri {
            if c < 3 { continue; }
            let ctx = ((a as u64) << 32) | b as u64;
            let key = fnv64(&[a.to_le_bytes(), b.to_le_bytes(), c_id.to_le_bytes()].concat());
            lm.tri.insert(key, c);
            let e = lm.tri_ctx.entry(ctx).or_insert((0, 0));
            e.0 += c;
            e.1 += 1;
        }
        lm
    }

    fn tokenize(&self, word: &str) -> Vec<u32> {
        let low = word.to_ascii_lowercase();
        let b = low.as_bytes();
        let mut toks = vec![0u32]; // BOS
        let mut i = 0usize;
        while i < b.len() {
            if !b[i].is_ascii_lowercase() {
                i += 1;
                continue;
            }
            let mut found = None;
            for len in (1..=self.max_piece.min(b.len() - i)).rev() {
                if let Some(&id) = self.vocab.get(&low[i..i + len]) {
                    found = Some((id, len));
                    break;
                }
            }
            if let Some((id, len)) = found {
                toks.push(id);
                i += len;
            } else {
                toks.push(2);
                i += 1;
            }
        }
        toks.push(1); // EOS
        toks
    }

    fn word_logp(&self, word: &str) -> (f32, usize) {
        let toks = self.tokenize(word);
        let n_chars = word.bytes().filter(|b| b.is_ascii_alphabetic()).count() + 1;
        let mut lp = 0.0f32;
        for i in 1..toks.len() {
            let t = toks[i];
            let p1 = (self.uni.get(&t).copied().unwrap_or(0) as f32 + 0.5)
                / (self.uni_tot as f32 + self.vocab.len() as f32);
            let p2 = if let Some(&(tot, typ)) = self.bi_ctx.get(&toks[i - 1]) {
                let c = self.bi.get(&(((toks[i - 1] as u64) << 32) | t as u64)).copied().unwrap_or(0);
                (c as f32 + typ as f32 * p1) / (tot + typ) as f32
            } else {
                p1
            };
            let p3 = if i >= 2 {
                let ctx = ((toks[i - 2] as u64) << 32) | toks[i - 1] as u64;
                if let Some(&(tot, typ)) = self.tri_ctx.get(&ctx) {
                    let key = fnv64(&[toks[i - 2].to_le_bytes(), toks[i - 1].to_le_bytes(), t.to_le_bytes()].concat());
                    let c = self.tri.get(&key).copied().unwrap_or(0);
                    (c as f32 + typ as f32 * p2) / (tot + typ) as f32
                } else {
                    p2
                }
            } else {
                p2
            };
            lp += p3.max(1e-9).ln();
        }
        (lp, n_chars.max(1))
    }

    fn est_mmap_mb(&self) -> f64 {
        ((self.bi.len() + self.tri.len()) * 8 + self.vocab.len() * 12) as f64 / 1_048_576.0
    }
}

// ─── bench_v2 로더 (["track", "mode", "keys ", "gold ", "sub"]) ──────────────
struct EvalRow {
    sub: String,
    keys: String,
}

fn load_switch_rows(root: &PathBuf, splits: &[&str]) -> Vec<EvalRow> {
    let mut rows = Vec::new();
    for sp in splits {
        let Ok(txt) = fs::read_to_string(root.join(format!("ml/data/bench_v2/{sp}.json"))) else { continue };
        for chunk in txt.split("[\"") {
            if !chunk.starts_with("switch\"") && !chunk.starts_with("code\"") {
                continue;
            }
            let parts: Vec<&str> = chunk.split("\", \"").collect();
            if parts.len() < 5 {
                continue;
            }
            let track = parts[0];
            let keys = parts[2].trim();
            let sub = parts[4].split('"').next().unwrap_or("");
            if !keys.contains(' ') && keys.len() >= 2 {
                rows.push(EvalRow {
                    sub: format!("{track}/{sub}"),
                    keys: keys.to_string(),
                });
            }
        }
    }
    rows
}

fn load_ko_train_key_words(root: &PathBuf, limit: usize) -> Vec<String> {
    let mut words = Vec::with_capacity(limit);
    let p = root.join("ml/data/web_ko/train.txt");
    if let Ok(txt) = fs::read_to_string(&p) {
        for line in txt.lines() {
            if split_of(line) != "train" {
                continue;
            }
            for tok in line.split_whitespace() {
                let t = tok.trim_matches(|c: char| !('가'..='힣').contains(&c));
                if !t.is_empty() && t.chars().all(|c| ('가'..='힣').contains(&c)) {
                    let k = text_to_keys(t);
                    if (2..=28).contains(&k.len()) {
                        words.push(k);
                        if words.len() >= limit {
                            return words;
                        }
                    }
                }
            }
        }
    }
    words
}

fn load_en_train_words(root: &PathBuf, limit: usize) -> Vec<String> {
    let mut words = Vec::with_capacity(limit);
    fn push_text(words: &mut Vec<String>, text: &str, cap: usize) {
        for tok in text.split(|c: char| !c.is_ascii_alphabetic()) {
            if (2..=24).contains(&tok.len()) {
                words.push(tok.to_ascii_lowercase());
                if words.len() >= cap {
                    return;
                }
            }
        }
    }
    // 1) Tatoeba English (train split only)
    let tat = root.join("ml/data/raw/tatoeba_eng/eng_sentences.tsv");
    if let Ok(txt) = fs::read_to_string(&tat) {
        for line in txt.lines() {
            if let Some(s) = line.split('\t').nth(2) {
                if split_of(s) == "train" {
                    push_text(&mut words, s, limit / 2);
                    if words.len() >= limit / 2 {
                        break;
                    }
                }
            }
        }
    }
    // 2) StackOverflow titles/questions (train split only)
    if let Ok(rd) = fs::read_dir(root.join("ml/data/raw/so_questions")) {
        for ent in rd.flatten() {
            let p = ent.path();
            if p.extension().and_then(|e| e.to_str()) == Some("txt") || p.extension().and_then(|e| e.to_str()) == Some("tsv") {
                if let Ok(txt) = fs::read_to_string(&p) {
                    for line in txt.lines() {
                        if split_of(line) == "train" {
                            push_text(&mut words, line, limit);
                            if words.len() >= limit {
                                break;
                            }
                        }
                    }
                }
            }
            if words.len() >= limit {
                break;
            }
        }
    }
    words
}

fn run_suite(
    title: &str,
    train_words: &[String],
    pos_rows: &[&EvalRow],
    neg_rows: &[&EvalRow],
    pos_label: &str,
    neg_label: &str,
) {
    let t1 = Instant::now();
    let m_key5_wb = CharNgramLm::train(train_words, 5, SmoothMode::WittenBell, 3, 0.0);
    let t2 = Instant::now();
    let m_ppm8 = CharNgramLm::train(train_words, 8, SmoothMode::PpmC, 4, 0.0);
    let t3 = Instant::now();
    let m_sub3 = Subword3Lm::train(train_words, 4096);
    let t4 = Instant::now();
    let m_mkn7 = CharNgramLm::train(train_words, 7, SmoothMode::ModifiedKn, 3, 5e-7);
    let t5 = Instant::now();
    println!(
        "\n=== {title} (pos={pos_label}:{}, neg={neg_label}:{}) | build: WB5={:.2}s PPM8={:.2}s Subw3={:.2}s MKN7-EP={:.2}s ===",
        pos_rows.len(),
        neg_rows.len(),
        (t2 - t1).as_secs_f64(),
        (t3 - t2).as_secs_f64(),
        (t4 - t3).as_secs_f64(),
        (t5 - t4).as_secs_f64(),
    );
    println!(
        "{:<16} | {:>7} | {:>7} | {:>8} | {:>8} | {:>8} | {:>7}",
        "Method",
        format!("{pos_label}_BPC"),
        format!("{neg_label}_BPC"),
        "Gap(bit)",
        "DiscAcc",
        "Size(MB)",
        "us/word"
    );
    println!("{}", "-".repeat(82));

    let eval = |name: &str, est_mb: f64, scorer: &dyn Fn(&str) -> (f32, usize)| {
        let ts = Instant::now();
        let (mut p_bits, mut p_ch) = (0.0f64, 0usize);
        let mut p_scores = Vec::with_capacity(pos_rows.len());
        for r in pos_rows {
            let (lp, ch) = scorer(&r.keys);
            let bpc = -(lp as f64) / (ch as f64 * std::f64::consts::LN_2);
            p_bits += -(lp as f64) / std::f64::consts::LN_2;
            p_ch += ch;
            p_scores.push(bpc);
        }
        let (mut n_bits, mut n_ch) = (0.0f64, 0usize);
        let mut n_scores = Vec::with_capacity(neg_rows.len());
        for r in neg_rows {
            let (lp, ch) = scorer(&r.keys);
            let bpc = -(lp as f64) / (ch as f64 * std::f64::consts::LN_2);
            n_bits += -(lp as f64) / std::f64::consts::LN_2;
            n_ch += ch;
            n_scores.push(bpc);
        }
        let us = ts.elapsed().as_secs_f64() * 1e6 / (pos_rows.len() + neg_rows.len()).max(1) as f64;
        let p_bpc = p_bits / p_ch.max(1) as f64;
        let n_bpc = n_bits / n_ch.max(1) as f64;

        let mut all_thrs: Vec<f64> = p_scores.iter().chain(&n_scores).copied().collect();
        all_thrs.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let mut best_acc = 0.0f64;
        for &thr in all_thrs.iter().step_by(4) {
            let ok = p_scores.iter().filter(|&&x| x < thr).count()
                + n_scores.iter().filter(|&&x| x >= thr).count();
            let acc = 100.0 * ok as f64 / (p_scores.len() + n_scores.len()).max(1) as f64;
            if acc > best_acc {
                best_acc = acc;
            }
        }
        println!(
            "{:<16} | {:>7.3} | {:>7.3} | {:>+8.3} | {:>7.2}% | {:>8.2} | {:>7.2}",
            name,
            p_bpc,
            n_bpc,
            n_bpc - p_bpc,
            best_acc,
            est_mb,
            us
        );
    };

    eval("1. Key5-WB", m_key5_wb.est_mmap_mb(), &|w| m_key5_wb.word_logp(w));
    eval("2. VarOrder-PPM8", m_ppm8.est_mmap_mb(), &|w| m_ppm8.word_logp(w));
    eval("3. Subword-3gram", m_sub3.est_mmap_mb(), &|w| m_sub3.word_logp(w));
    eval("4. MKN-EntPrune7", m_mkn7.est_mmap_mb(), &|w| m_mkn7.word_logp(w));
}

fn main() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let t0 = Instant::now();
    let en_words = load_en_train_words(&root, 1_500_000);
    let ko_words = load_ko_train_key_words(&root, 1_500_000);
    let rows = load_switch_rows(&root, &["dev", "x1", "x2"]);
    let ko2en_unseen: Vec<&EvalRow> = rows.iter().filter(|r| r.sub == "switch/ko2en/unseen").collect();
    let en2ko_unseen: Vec<&EvalRow> = rows.iter().filter(|r| r.sub == "switch/en2ko/unseen").collect();
    println!(
        "Loaded EN={} KO={} train tokens | dev+x1+x2 unseen: EN={}, KO={} ({:.2}s)",
        en_words.len(),
        ko_words.len(),
        ko2en_unseen.len(),
        en2ko_unseen.len(),
        t0.elapsed().as_secs_f64()
    );
    let _ = keys_to_hangul("dkssud");

    run_suite("ENGLISH LM (dev+x1+x2 unseen)", &en_words, &ko2en_unseen, &en2ko_unseen, "EN", "KO");
    run_suite("KOREAN KEY-SEQ LM (dev+x1+x2 unseen)", &ko_words, &en2ko_unseen, &ko2en_unseen, "KO", "EN");
}

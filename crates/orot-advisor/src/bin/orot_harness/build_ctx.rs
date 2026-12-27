//! Pure-Rust leakage-free multi-order statistical context builder (`OROTCTX1`).
//!
//! Strictly excludes:
//!   - `splits/dev.jsonl`, `splits/test.jsonl` (`cor_sentence`)
//!   - `web_ko/x1.txt` .. `x5.txt`
//!   - `bench_v1/*`
//!   - `bench_v2/{dev,x1,x2,x3,x4,x5}.json`
//!   - Any sentence where `split_of(s) != "train"`
//! And checks 4-word shingle overlap against held-out sentences before accepting web/AIHub text.
use crate::data::{load_bench_v1, load_bench_v2, load_splits_jsonl, split_of};
use orot_ml::context_lm::{hash_tagged_one, hash_tagged_pair, ko_gram_sig, ContextLm, XSyllRows};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::hash::{Hash, Hasher};
use std::path::Path;
use std::time::Instant;

const BOS_CH: u16 = b'^' as u16;
const EOS_CH: u16 = b'$' as u16;
const SPC_CH: u16 = b' ' as u16;

const KO_SUFFIXES: &[&str] = &[
    "은", "는", "이", "가", "을", "를", "의", "에", "에서", "에게", "에게서",
    "에다가", "에다", "로", "으로", "와", "과", "도", "만", "까지", "부터",
    "처럼", "보다", "마다", "조차", "밖에", "뿐", "이나", "나", "이랑", "랑",
    "하고", "이고", "고", "며", "하면서", "해서", "해", "해요", "했다", "했어",
    "했지", "했는데", "했던", "했으면", "했잖아", "한다", "하면", "할게", "할래",
    "하게", "하니", "하는", "할", "함", "입니다", "이에요", "예요", "이다", "다",
    "요", "네요", "군요", "지요", "죠", "네", "지", "게", "기", "는데", "인데",
    "인데요", "인지", "인가", "거든", "든", "지만", "지만요", "까지도", "에서도",
    "으로는", "으로도", "에서는", "에게는", "한테", "한테서", "께", "께서", "야",
    "이야", "아", "어", "된", "되는", "된다", "됐다", "됐어", "됨", "되고",
    "되어", "잖아", "니까", "만큼", "들", "들이", "들을", "들의", "들도", "들에",
];

#[inline]
fn is_hangul_syll(c: char) -> bool {
    ('가'..='힣').contains(&c)
}

#[inline]
fn norm_key(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if c.is_alphanumeric() {
            for lc in c.to_lowercase() {
                out.push(lc);
            }
        }
    }
    out
}

#[inline]
fn hash_str64(s: &str) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    s.hash(&mut h);
    h.finish()
}

fn add_shingles(s: &str, out: &mut HashSet<u64>) {
    let ws: Vec<&str> = s.split_whitespace().collect();
    if ws.len() < 4 {
        return;
    }
    let mut buf = String::with_capacity(64);
    for w in ws.windows(4) {
        buf.clear();
        for (i, t) in w.iter().enumerate() {
            if i > 0 {
                buf.push(' ');
            }
            for c in t.chars() {
                if c.is_alphanumeric() {
                    for lc in c.to_lowercase() {
                        buf.push(lc);
                    }
                }
            }
        }
        if buf.len() >= 8 {
            out.insert(hash_str64(&buf));
        }
    }
}

fn has_shingle_overlap(s: &str, held: &HashSet<u64>) -> bool {
    let ws: Vec<&str> = s.split_whitespace().collect();
    if ws.len() < 4 {
        return false;
    }
    let mut buf = String::with_capacity(64);
    for w in ws.windows(4) {
        buf.clear();
        for (i, t) in w.iter().enumerate() {
            if i > 0 {
                buf.push(' ');
            }
            for c in t.chars() {
                if c.is_alphanumeric() {
                    for lc in c.to_lowercase() {
                        buf.push(lc);
                    }
                }
            }
        }
        if buf.len() >= 8 && held.contains(&hash_str64(&buf)) {
            return true;
        }
    }
    false
}

/// Fast zero-dependency extractor for `"cor_sentence": "..."` from AI Hub JSON files.
fn extract_cor_sentences(json_text: &str) -> Vec<String> {
    let needle = "\"cor_sentence\"";
    let mut out = Vec::new();
    let bytes = json_text.as_bytes();
    let mut pos = 0usize;
    while let Some(rel) = json_text[pos..].find(needle) {
        let mut i = pos + rel + needle.len();
        while i < bytes.len() && matches!(bytes[i], b' ' | b'\t' | b'\r' | b'\n') {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] != b':' {
            pos = i;
            continue;
        }
        i += 1;
        while i < bytes.len() && matches!(bytes[i], b' ' | b'\t' | b'\r' | b'\n') {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] != b'"' {
            pos = i;
            continue;
        }
        i += 1;
        let mut s = String::new();
        while i < bytes.len() {
            let b = bytes[i];
            if b == b'"' {
                i += 1;
                break;
            }
            if b == b'\\' && i + 1 < bytes.len() {
                i += 1;
                match bytes[i] {
                    b'"' => s.push('"'),
                    b'\\' => s.push('\\'),
                    b'/' => s.push('/'),
                    b'n' => s.push(' '),
                    b'r' => s.push(' '),
                    b't' => s.push(' '),
                    b'u' if i + 4 < bytes.len() => {
                        if let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 5]) {
                            if let Ok(cp) = u32::from_str_radix(hex, 16) {
                                if let Some(ch) = char::from_u32(cp) {
                                    s.push(ch);
                                }
                            }
                        }
                        i += 4;
                    }
                    other => s.push(other as char),
                }
                i += 1;
            } else {
                let ch = json_text[i..].chars().next().unwrap();
                s.push(ch);
                i += ch.len_utf8();
            }
        }
        let tr = s.trim();
        if !tr.is_empty() {
            out.push(tr.to_string());
        }
        pos = i;
    }
    out
}

fn ko_stem<'a>(w: &'a str, sufs: &HashSet<&str>) -> String {
    let chars: Vec<(usize, char)> = w.char_indices().collect();
    let n = chars.len();
    let mut end = w.len();
    for sl in (1..=4.min(n.saturating_sub(1))).rev() {
        let cut = chars[n - sl].0;
        if sufs.contains(&w[cut..]) {
            end = cut;
            break;
        }
    }
    let st = &w[..end];
    let mut it = st.char_indices().skip(2);
    match it.next() {
        Some((cut, _)) => st[..cut].to_string(),
        None => st.to_string(),
    }
}

#[inline]
fn pack4(a: u16, b: u16, c: u16, d: u16) -> u64 {
    ((a as u64) << 48) | ((b as u64) << 32) | ((c as u64) << 16) | (d as u64)
}

#[inline]
fn pack3(a: u16, b: u16, c: u16) -> u64 {
    ((a as u64) << 32) | ((b as u64) << 16) | (c as u64)
}

#[inline]
fn pack2(a: u16, b: u16) -> u64 {
    ((a as u64) << 16) | (b as u64)
}

pub fn run_build_ctx(root: &Path, out_path: &Path) -> Result<(), String> {
    let t0 = Instant::now();
    let mut forbidden_norm: HashSet<u64> = HashSet::new();
    let mut held_shingles: HashSet<u64> = HashSet::new();

    let mut ban = |s: &str| {
        let nk = norm_key(s);
        if nk.len() >= 4 {
            forbidden_norm.insert(hash_str64(&nk));
        }
        add_shingles(s, &mut held_shingles);
    };

    // 1. Strict exclusion sets
    for sp in ["dev.jsonl", "test.jsonl"] {
        let p = root.join("ml/data/splits").join(sp);
        if p.exists() {
            for it in load_splits_jsonl(&p)? {
                ban(&it.cor_sentence);
            }
        }
    }
    for sp in ["x1", "x2", "x3", "x4", "x5"] {
        let p = root.join("ml/data/web_ko").join(format!("{sp}.txt"));
        if p.exists() {
            for line in fs::read_to_string(&p).map_err(|e| e.to_string())?.lines() {
                ban(line.trim());
            }
        }
    }
    if let Ok(rows) = load_bench_v1(&root.join("ml/data/bench_v1")) {
        for r in rows {
            for g in r.gold.split('\t') {
                ban(g);
            }
        }
    }
    let all_v2: Vec<String> = ["dev", "x1", "x2", "x3", "x4", "x5"].into_iter().map(String::from).collect();
    if let Ok(rows) = load_bench_v2(&root.join("ml/data/bench_v2"), &all_v2) {
        for r in rows {
            for g in r.gold.split('\t') {
                ban(g);
            }
        }
    }
    eprintln!(
        "[{:5.1}s] leakage guard: {} banned sentences, {} held-out 4-word shingles",
        t0.elapsed().as_secs_f64(),
        forbidden_norm.len(),
        held_shingles.len()
    );

    let sufs: HashSet<&str> = KO_SUFFIXES.iter().copied().collect();

    // Counters
    let mut x1: HashMap<u64, f32> = HashMap::new();
    let mut x2: HashMap<u64, f32> = HashMap::new();
    let mut x3: HashMap<u64, f32> = HashMap::new();
    let mut x4: HashMap<u64, f32> = HashMap::new();

    let mut ko_us: HashMap<String, f32> = HashMap::new();
    let mut ko_u2: HashMap<String, f32> = HashMap::new();
    let mut ko_u1: HashMap<String, f32> = HashMap::new();
    let mut ko_ust: HashMap<String, f32> = HashMap::new();
    let mut ko_umg: HashMap<&'static str, f32> = HashMap::new();
    let mut ko_umg_r: HashMap<&'static str, f32> = HashMap::new();
    let mut ko_ks: HashMap<(String, String), f32> = HashMap::new();
    let mut ko_k2: HashMap<(String, String), f32> = HashMap::new();
    let mut ko_k1: HashMap<(String, String), f32> = HashMap::new();
    let mut ko_k2w: HashMap<(String, String), f32> = HashMap::new();
    let mut ko_mg: HashMap<(&'static str, String), f32> = HashMap::new();
    let mut ko_gg: HashMap<(&'static str, &'static str), f32> = HashMap::new();
    let mut total_ko = 0.0f64;
    let mut total_ko_skip = 0.0f64;

    let mut ko_kept = 0usize;
    let mut ko_banned = 0usize;

    let mut add_ko_sent = |s: &str, wt: f32, include_xsyll: bool| {
        let mut ws: Vec<&str> = Vec::with_capacity(24);
        for raw in s.split_whitespace() {
            let t = raw.trim_matches(|c: char| !is_hangul_syll(c));
            if !t.is_empty() && t.len() <= 36 && t.chars().all(is_hangul_syll) {
                ws.push(t);
            }
        }
        if ws.len() < 2 {
            return;
        }
        let stems: Vec<String> = ws.iter().map(|w| ko_stem(w, &sufs)).collect();
        for i in 0..ws.len() {
            let cur = ws[i];
            if i == 0 {
                continue;
            }
            let prev = ws[i - 1];
            *ko_us.entry(cur.to_string()).or_default() += wt;
            *ko_us.entry(prev.to_string()).or_default() += wt; // count pairs
            total_ko += wt as f64;

            let mut p_it = prev.chars().rev();
            let p1 = p_it.next().unwrap();
            let p2_opt = p_it.next();
            let t1 = &prev[prev.len() - p1.len_utf8()..];
            *ko_u1.entry(t1.to_string()).or_default() += wt;
            *ko_k1.entry((t1.to_string(), cur.to_string())).or_default() += wt;

            if let Some(p2) = p2_opt {
                let tail_len = p1.len_utf8() + p2.len_utf8();
                let t2 = &prev[prev.len() - tail_len..];
                *ko_u2.entry(t2.to_string()).or_default() += wt;
                *ko_k2.entry((t2.to_string(), cur.to_string())).or_default() += wt;
            }
            *ko_ks.entry((prev.to_string(), cur.to_string())).or_default() += wt;

            let gp = ko_gram_sig(prev);
            let gc = ko_gram_sig(cur);
            if !gp.is_empty() && !gc.is_empty() {
                *ko_umg.entry(gp).or_default() += wt;
                *ko_umg_r.entry(gc).or_default() += wt;
                *ko_mg.entry((gp, cur.to_string())).or_default() += wt;
                *ko_gg.entry((gp, gc)).or_default() += wt;
            }

            if i >= 2 {
                *ko_ust.entry(stems[i - 2].clone()).or_default() += wt;
                *ko_ust.entry(stems[i].clone()).or_default() += wt;
                *ko_k2w.entry((stems[i - 2].clone(), stems[i].clone())).or_default() += wt;
                total_ko_skip += wt as f64;
            }

            if include_xsyll {
                let p1u = p1 as u16;
                let p2u = p2_opt.map_or(BOS_CH, |c| c as u16);
                let mut c = [p2u, p1u, SPC_CH];
                for ch in cur.chars().chain(['$']).take(3) {
                    let cu = if ch == '$' { EOS_CH } else { ch as u16 };
                    *x1.entry(cu as u64).or_default() += wt;
                    *x2.entry(pack2(c[2], cu)).or_default() += wt;
                    *x3.entry(pack3(c[1], c[2], cu)).or_default() += wt;
                    *x4.entry(pack4(c[0], c[1], c[2], cu)).or_default() += wt;
                    c = [c[1], c[2], cu];
                }
                // BOS baseline counts for the exact same word
                let mut cb = [BOS_CH, BOS_CH, SPC_CH];
                for ch in cur.chars().chain(['$']).take(3) {
                    let cu = if ch == '$' { EOS_CH } else { ch as u16 };
                    *x1.entry(cu as u64).or_default() += wt * 0.5;
                    *x2.entry(pack2(cb[2], cu)).or_default() += wt * 0.5;
                    *x3.entry(pack3(cb[1], cb[2], cu)).or_default() += wt * 0.5;
                    *x4.entry(pack4(cb[0], cb[1], cb[2], cu)).or_default() += wt * 0.5;
                    cb = [cb[1], cb[2], cu];
                }
                // Ensure context chars exist in x1
                *x1.entry(p2u as u64).or_default() += wt * 0.25;
                *x1.entry(p1u as u64).or_default() += wt * 0.25;
                *x1.entry(SPC_CH as u64).or_default() += wt;
                *x1.entry(BOS_CH as u64).or_default() += wt * 0.5;
            }
        }
    };

    let is_ok_ko = |s: &str, forbidden_norm: &HashSet<u64>, held_shingles: &HashSet<u64>| -> bool {
        if split_of(s) != "train" {
            return false;
        }
        let nk = norm_key(s);
        if nk.len() < 4 || forbidden_norm.contains(&hash_str64(&nk)) {
            return false;
        }
        !has_shingle_overlap(s, held_shingles)
    };

    // 2. Korean clean edited corpora (web_ko/train.txt, weight 1.0, xsyll=true)
    let web_train = root.join("ml/data/web_ko/train.txt");
    if web_train.exists() {
        let txt = fs::read_to_string(&web_train).map_err(|e| e.to_string())?;
        for line in txt.lines() {
            let s = line.trim();
            if is_ok_ko(s, &forbidden_norm, &held_shingles) {
                add_ko_sent(s, 1.0, true);
                ko_kept += 1;
            } else {
                ko_banned += 1;
            }
        }
        eprintln!("[{:5.1}s] web_ko/train: kept={ko_kept}, skipped={ko_banned}", t0.elapsed().as_secs_f64());
    }

    // 3. AI Hub clean cor_sentence (TL_spacing, TL_spell, TL_typo — high quality edited Korean, weight 2.0)
    let mut aihub_kept = 0usize;
    let mut aihub_seen: HashSet<u64> = HashSet::new();
    for rel in [
        "ml/data/extracted/TL_spacing/띄어쓰기문장부호오류.json",
        "ml/data/extracted/TL_spell/맞춤법오류_SNS.json",
        "ml/data/extracted/TL_spell/맞춤법오류_자유게시판.json",
        "ml/data/extracted/TL_spell/맞춤법오류_질문게시판.json",
        "ml/data/extracted/TL_typo/오탈자.json",
    ] {
        let p = root.join(rel);
        if !p.exists() {
            continue;
        }
        let txt = fs::read_to_string(&p).map_err(|e| e.to_string())?;
        for s in extract_cor_sentences(&txt) {
            let h = hash_str64(&norm_key(&s));
            if !aihub_seen.insert(h) {
                continue;
            }
            if is_ok_ko(&s, &forbidden_norm, &held_shingles) {
                add_ko_sent(&s, 2.0, true);
                aihub_kept += 1;
            } else {
                ko_banned += 1;
            }
        }
    }
    eprintln!("[{:5.1}s] AI Hub TL_*: kept={aihub_kept} unique clean sents (total skipped={ko_banned})", t0.elapsed().as_secs_f64());

    // 3b. Extra clean edited Korean prose (Korean Wikipedia, weight 0.6, xsyll=true, strict leakage guard)
    let wiki_ko = root.join("ml/data/ko_extra/wiki_ko.txt");
    let mut wiki_kept = 0usize;
    if wiki_ko.exists() {
        let txt = fs::read_to_string(&wiki_ko).map_err(|e| e.to_string())?;
        for line in txt.lines() {
            let s = line.trim();
            if is_ok_ko(s, &forbidden_norm, &held_shingles) {
                add_ko_sent(s, 0.6, true);
                wiki_kept += 1;
            } else {
                ko_banned += 1;
            }
        }
        eprintln!("[{:5.1}s] ko_extra/wiki_ko: kept={wiki_kept} clean sents (total skipped={ko_banned})", t0.elapsed().as_secs_f64());
    }

    // 4. Colloquial corpora (ONLY bigram counts with low weight 0.25, NOT xsyll so unedited Shift typos don't pollute xsyll!)
    let mut col_kept = 0usize;
    for (rel, col_idx) in [
        ("ml/data/colloquial/nsmc.txt", 1usize),
        ("ml/data/colloquial/shopping.txt", 1usize),
        ("ml/data/colloquial/steam.txt", 1usize),
    ] {
        let p = root.join(rel);
        if !p.exists() {
            continue;
        }
        let txt = fs::read_to_string(&p).map_err(|e| e.to_string())?;
        for line in txt.lines() {
            let Some(s) = line.split('\t').nth(col_idx) else { continue };
            let s = s.trim();
            if is_ok_ko(s, &forbidden_norm, &held_shingles) {
                add_ko_sent(s, 0.25, false);
                col_kept += 1;
            }
        }
    }
    eprintln!("[{:5.1}s] colloquial (lexical only, wt=0.25): kept={col_kept}", t0.elapsed().as_secs_f64());

    // 5. English & Code surface bigrams (tatoeba_eng + so_questions/titles train splits)
    let mut en_u: HashMap<String, f32> = HashMap::new();
    let mut en_bi: HashMap<(String, String), f32> = HashMap::new();
    let mut total_en = 0.0f64;
    let mut en_kept = 0usize;
    let mut add_en_sent = |s: &str, wt: f32| {
        let toks: Vec<String> = s
            .split_whitespace()
            .filter_map(|raw| {
                let t = raw.trim_matches(|c: char| !c.is_ascii_alphanumeric()).to_ascii_lowercase();
                (!t.is_empty() && t.len() <= 24).then_some(t)
            })
            .collect();
        if toks.len() < 2 {
            return;
        }
        for w in toks.windows(2) {
            *en_u.entry(w[0].clone()).or_default() += wt;
            *en_u.entry(w[1].clone()).or_default() += wt;
            *en_bi.entry((w[0].clone(), w[1].clone())).or_default() += wt;
            total_en += wt as f64;
        }
    };
    let tat = root.join("ml/data/raw/tatoeba_eng/eng_sentences.tsv");
    if tat.exists() {
        let txt = fs::read_to_string(&tat).map_err(|e| e.to_string())?;
        for line in txt.lines() {
            let Some(s) = line.split('\t').nth(2) else { continue };
            let s = s.trim();
            if split_of(s) == "train" && !forbidden_norm.contains(&hash_str64(&norm_key(s))) {
                add_en_sent(s, 1.0);
                en_kept += 1;
            }
        }
    }
    let so = root.join("ml/data/raw/so_questions/titles.txt");
    if so.exists() {
        let txt = fs::read_to_string(&so).map_err(|e| e.to_string())?;
        for line in txt.lines() {
            let s = line.trim();
            if split_of(s) == "train" && !forbidden_norm.contains(&hash_str64(&norm_key(s))) {
                add_en_sent(s, 2.0); // boost coding/dev bigrams
                en_kept += 1;
            }
        }
    }
    eprintln!("[{:5.1}s] EN/SO train: kept={en_kept} sents, en_bi_raw={}", t0.elapsed().as_secs_f64(), en_bi.len());

    // 6. Prune & serialize OROTCTX1 (compact pruning keeps ko.opack ~15-17MB while preserving high-frequency context)
    let x3_min = if wiki_kept > 0 { 8.0 } else { 4.0 };
    let x4_min = if wiki_kept > 0 { 10.0 } else { 4.0 };
    let ks_min = if wiki_kept > 0 { 7.0 } else { 3.0 };
    let k2_min = if wiki_kept > 0 { 8.0 } else { 4.0 };
    let k1_min = if wiki_kept > 0 { 10.0 } else { 5.0 };
    let k2w_min = if wiki_kept > 0 { 12.0 } else { 6.0 };
    let mg_min = if wiki_kept > 0 { 8.0 } else { 4.0 };
    let mut x1v: Vec<(u64, f32)> = x1.into_iter().filter(|&(_, c)| c >= 2.0).collect();
    let mut x2v: Vec<(u64, f32)> = x2.into_iter().filter(|&(_, c)| c >= 4.0).collect();
    let mut x3v: Vec<(u64, f32)> = x3.into_iter().filter(|&(_, c)| c >= x3_min).collect();
    let mut x4v: Vec<(u64, f32)> = x4.into_iter().filter(|&(_, c)| c >= x4_min).collect();
    eprintln!(
        "[{:5.1}s] XSyll pruned: x1={} x2={} x3={} x4={}",
        t0.elapsed().as_secs_f64(),
        x1v.len(), x2v.len(), x3v.len(), x4v.len()
    );
    let xsyll_bytes = XSyllRows::build_bytes([
        std::mem::take(&mut x1v),
        std::mem::take(&mut x2v),
        std::mem::take(&mut x3v),
        std::mem::take(&mut x4v),
    ]);

    // Note: in add_ko_sent we incremented ko_us twice per bigram for prev & cur -> normalize total_ko*2
    let ko_u_tot = (total_ko * 2.0).max(1.0) as f32;
    let ko_ust_tot = (total_ko_skip * 2.0).max(1.0) as f32;
    let en_u_tot = (total_en * 2.0).max(1.0) as f32;

    let mut uni_entries: Vec<(u64, f32)> = Vec::new();
    for (k, c) in &ko_us {
        if *c >= 10.0 {
            uni_entries.push((hash_tagged_one(b"US", k), (*c / ko_u_tot).ln()));
        }
    }
    for (k, c) in &ko_u2 {
        if *c >= 10.0 {
            uni_entries.push((hash_tagged_one(b"U2", k), (*c / total_ko.max(1.0) as f32).ln()));
        }
    }
    for (k, c) in &ko_u1 {
        if *c >= 10.0 {
            uni_entries.push((hash_tagged_one(b"U1", k), (*c / total_ko.max(1.0) as f32).ln()));
        }
    }
    for (k, c) in &ko_ust {
        if *c >= 20.0 {
            uni_entries.push((hash_tagged_one(b"UST", k), (*c / ko_ust_tot).ln()));
        }
    }
    let ko_p_tot = total_ko.max(1.0) as f32;
    for (k, c) in &ko_umg {
        if *c >= 10.0 {
            uni_entries.push((hash_tagged_one(b"UMG", k), (*c / ko_p_tot).ln()));
        }
    }
    for (k, c) in &ko_umg_r {
        if *c >= 10.0 {
            uni_entries.push((hash_tagged_one(b"UMGR", k), (*c / ko_p_tot).ln()));
        }
    }
    for (k, c) in &en_u {
        if *c >= 10.0 {
            uni_entries.push((hash_tagged_one(b"UE", k), (*c / en_u_tot).ln()));
        }
    }

    let mut bi_entries: Vec<(u64, f32)> = Vec::new();
    for ((a, b), c) in ko_ks {
        if c >= ks_min && ko_us.get(&a).copied().unwrap_or(0.0) >= 10.0 && ko_us.get(&b).copied().unwrap_or(0.0) >= 10.0 {
            bi_entries.push((hash_tagged_pair(b"KS", &a, &b), c.ln()));
        }
    }
    for ((a, b), c) in ko_k2 {
        if c >= k2_min && ko_u2.get(&a).copied().unwrap_or(0.0) >= 10.0 && ko_us.get(&b).copied().unwrap_or(0.0) >= 10.0 {
            bi_entries.push((hash_tagged_pair(b"K2", &a, &b), c.ln()));
        }
    }
    for ((a, b), c) in ko_k1 {
        if c >= k1_min && ko_u1.get(&a).copied().unwrap_or(0.0) >= 10.0 && ko_us.get(&b).copied().unwrap_or(0.0) >= 10.0 {
            bi_entries.push((hash_tagged_pair(b"K1", &a, &b), c.ln()));
        }
    }
    for ((a, b), c) in ko_k2w {
        if c >= k2w_min && ko_ust.get(&a).copied().unwrap_or(0.0) >= 20.0 && ko_ust.get(&b).copied().unwrap_or(0.0) >= 20.0 {
            bi_entries.push((hash_tagged_pair(b"K2W", &a, &b), c.ln()));
        }
    }
    for ((a, b), c) in ko_mg {
        if c >= mg_min && ko_umg.get(a).copied().unwrap_or(0.0) >= 10.0 && ko_us.get(&b).copied().unwrap_or(0.0) >= 10.0 {
            bi_entries.push((hash_tagged_pair(b"MG", a, &b), c.ln()));
        }
    }
    for ((a, b), c) in ko_gg {
        if c >= 4.0 && ko_umg.get(a).copied().unwrap_or(0.0) >= 10.0 && ko_umg_r.get(b).copied().unwrap_or(0.0) >= 10.0 {
            bi_entries.push((hash_tagged_pair(b"GG", a, b), c.ln()));
        }
    }
    for ((a, b), c) in en_bi {
        if c >= 3.0 && en_u.get(&a).copied().unwrap_or(0.0) >= 10.0 && en_u.get(&b).copied().unwrap_or(0.0) >= 10.0 {
            bi_entries.push((hash_tagged_pair(b"E", &a, &b), c.ln()));
        }
    }

    let blob = ContextLm::build_bytes(
        &xsyll_bytes,
        &bi_entries,
        &uni_entries,
        total_ko as f32,
        total_en as f32,
        total_ko_skip as f32,
    );
    let mb = blob.len() as f64 / (1024.0 * 1024.0);
    fs::write(out_path, &blob).map_err(|e| format!("write {}: {e}", out_path.display()))?;
    eprintln!(
        "[{:5.1}s] saved {} ({mb:.2} MB) | xsyll={:.2} MB, bi={}, uni={}",
        t0.elapsed().as_secs_f64(),
        out_path.display(),
        xsyll_bytes.len() as f64 / (1024.0 * 1024.0),
        bi_entries.len(),
        uni_entries.len()
    );
    Ok(())
}

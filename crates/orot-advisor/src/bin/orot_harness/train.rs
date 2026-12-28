//! Pure-Rust Bayes-MBR weight trainer (replaces `fit_word.py` + `train_word.rs` completely).
use crate::data::{is_hangul, is_syll_word, load_bench_v2, load_splits_jsonl};
use orot_ml::hangul::text_to_keys;
use orot_ml::v6::{bayes::*, V6Decoder};
use orot_ml::{Mode, PrevWord};
use std::collections::HashMap;
use std::path::Path;
use std::time::Instant;

const PUNCT_TRIM: &[char] = &['.', ',', '!', '?', '~', '"', '\'', '(', ')', ':', ';'];
const LEFT_HAND: &[u8] = b"qwertasdfgzxcvb";

fn slip_kind(e: &str, g: &str) -> &'static str {
    let eb = e.as_bytes();
    let gb = g.as_bytes();
    if eb.len() == gb.len() {
        let diffs: Vec<usize> = (0..eb.len()).filter(|&i| eb[i] != gb[i]).collect();
        if !diffs.is_empty() && diffs.iter().all(|&i| eb[i].eq_ignore_ascii_case(&gb[i])) {
            return if diffs.iter().any(|&i| gb[i].is_ascii_uppercase()) { "LOST" } else { "GAIN" };
        }
        if diffs.len() == 2
            && diffs[1] == diffs[0] + 1
            && eb[diffs[0]] == gb[diffs[1]]
            && eb[diffs[1]] == gb[diffs[0]]
        {
            let l0 = LEFT_HAND.contains(&eb[diffs[0]].to_ascii_lowercase());
            let l1 = LEFT_HAND.contains(&eb[diffs[1]].to_ascii_lowercase());
            return if l0 == l1 { "SAME" } else { "CROSS" };
        }
    } else if eb.len() == gb.len() + 1 {
        for i in 0..eb.len() {
            let matches_del = eb[..i].iter().chain(&eb[i + 1..]).eq(gb.iter());
            if matches_del {
                let c = eb[i].to_ascii_lowercase();
                let prev = i.checked_sub(1).map(|j| eb[j].to_ascii_lowercase());
                let next = eb.get(i + 1).map(|&b| b.to_ascii_lowercase());
                if prev == Some(c) || next == Some(c) {
                    return "DUP";
                }
            }
        }
    }
    ""
}

fn lang_char(t: &str) -> &'static str {
    if t.chars().last().is_some_and(is_hangul) { "K" } else { "E" }
}

fn is_ok_key_tok(s: &str) -> bool {
    let n = s.len();
    (1..=30).contains(&n) && s.bytes().all(|b| b.is_ascii_alphabetic() || b == b'_' || b == b'-')
}

fn is_ok_gold_tok(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| c.is_ascii_alphabetic() || is_hangul(c) || c == '_' || c == '-')
}

struct TrainRow {
    group: String,
    mode: Mode,
    prev: Option<PrevWord>,
    prev2: Option<PrevWord>,
    keys: String,
    gold: String,
    odds: f64,
}

fn build_dev_cases(bench_dir: &Path, train_jsonl: &Path, rare: f64, include_ctx_order: bool) -> Result<Vec<TrainRow>, String> {
    let dev = load_bench_v2(bench_dir, &["dev".to_string()])?;
    let mut raw: Vec<(String, Mode, Option<PrevWord>, Option<PrevWord>, String, String)> = Vec::with_capacity(110_000);

    for r in &dev {
        if !include_ctx_order && matches!(r.cat.as_str(), "맥락 순서" | "맥락 원형 순서") {
            continue;
        }
        let ks: Vec<&str> = r.keys.split_whitespace().collect();
        let g0 = r.gold.split('\t').next().unwrap_or("");
        let gs: Vec<&str> = g0.split_whitespace().collect();
        if ks.len() != gs.len() {
            continue;
        }
        let mut mode_s = if r.mode == "KO" { "K" } else { "E" };
        let grp = format!("{}/{}", r.track, r.cat);
        for (i, (&a, &b)) in ks.iter().zip(&gs).enumerate() {
            let a2 = a.trim_matches(PUNCT_TRIM);
            let b2 = b.trim_matches(PUNCT_TRIM);
            let mk_pv = |idx: usize| -> Option<PrevWord> {
                let p = gs[idx].trim_matches(PUNCT_TRIM);
                if p.chars().last().is_some_and(|c| c.is_ascii_alphabetic() || is_hangul(c)) {
                    Some(PrevWord {
                        text: p.to_string(),
                        mode: if p.chars().last().is_some_and(is_hangul) { Mode::Korean } else { Mode::English },
                    })
                } else {
                    None
                }
            };
            let pv = if i > 0 { mk_pv(i - 1) } else { None };
            let pv2 = if i > 1 { mk_pv(i - 2) } else { None };
            let m = if mode_s == "K" { Mode::Korean } else { Mode::English };
            if is_ok_key_tok(a2) && is_ok_gold_tok(b2) {
                raw.push((grp.clone(), m, pv.clone(), pv2.clone(), a2.to_string(), b2.to_string()));
            }
            if i + 1 < ks.len() {
                let a_next = ks[i + 1].trim_matches(PUNCT_TRIM);
                let b_next = gs[i + 1].trim_matches(PUNCT_TRIM);
                if is_ok_key_tok(a) && is_ok_gold_tok(b) && is_ok_key_tok(a_next) && is_ok_gold_tok(b_next) {
                    raw.push((grp.clone(), m, pv, pv2, format!("{a} {a_next}"), format!("{b} {b_next}")));
                }
            }
            if !b2.is_empty() {
                mode_s = lang_char(b2);
            }
        }
    }

    // Compute real-world slip odds from splits/train.jsonl & harvest real 1-key substitution typos
    let splits = load_splits_jsonl(train_jsonl)?;
    let mut real_cnt: HashMap<&'static str, usize> = HashMap::new();
    let mut real_words = 0usize;
    let mut prox_added = 0usize;
    for s in &splits {
        let cor_toks: Vec<&str> = s.cor_sentence.split_whitespace().collect();
        real_words += cor_toks.len();
        for (e, c) in &s.token_errors {
            if is_syll_word(c) {
                let ek = text_to_keys(e);
                let ck = text_to_keys(c);
                let k = slip_kind(&ek, &ck);
                if !k.is_empty() {
                    *real_cnt.entry(k).or_default() += 1;
                } else if prox_added < 3000 && ek.len() == ck.len() && is_ok_key_tok(&ek) && is_ok_gold_tok(c) {
                    let diffs: Vec<usize> = ek.bytes().zip(ck.bytes()).enumerate().filter_map(|(i, (a, b))| (a != b).then_some(i)).collect();
                    if diffs.len() == 1 {
                        let d = orot_ml::key_channel::physical_distance(
                            ek.as_bytes()[diffs[0]] as char,
                            ck.as_bytes()[diffs[0]] as char,
                        );
                        if d.is_some_and(|dist| dist <= 2.2) {
                            let pv = cor_toks.iter().position(|&t| t.trim_matches(PUNCT_TRIM) == c.as_str()).and_then(|idx| {
                                if idx > 0 {
                                    let p = cor_toks[idx - 1].trim_matches(PUNCT_TRIM);
                                    (!p.is_empty()).then(|| PrevWord {
                                        text: p.to_string(),
                                        mode: if p.chars().last().is_some_and(is_hangul) { Mode::Korean } else { Mode::English },
                                    })
                                } else {
                                    None
                                }
                            });
                            raw.push(("typo/real_prox".to_string(), Mode::Korean, pv, None, ek, c.clone()));
                            prox_added += 1;
                        }
                    }
                }
            }
        }
    }
    eprintln!("harvested {prox_added} real 1-key physical-proximity typos from splits/train.jsonl");

    let mut grp_size: HashMap<&str, usize> = HashMap::new();
    for (g, _, _, _, _, _) in &raw {
        *grp_size.entry(g.as_str()).or_default() += 1;
    }

    let mut row_kinds: Vec<Vec<&'static str>> = Vec::with_capacity(raw.len());
    let mut mass: HashMap<&'static str, f64> = HashMap::new();
    let mut total_mass = 0.0f64;
    for (g, _, _, _, ks, gs) in &raw {
        let w = (grp_size[g.as_str()] as f64).powf(-rare);
        let k_toks: Vec<&str> = ks.split(' ').collect();
        let g_toks: Vec<&str> = gs.split(' ').collect();
        total_mass += w * k_toks.len() as f64;
        let mut rks = Vec::new();
        for (a, b) in k_toks.into_iter().zip(g_toks) {
            if is_syll_word(b) {
                let sk = slip_kind(a, &text_to_keys(b));
                if !sk.is_empty() {
                    *mass.entry(sk).or_default() += w;
                    rks.push(sk);
                }
            }
        }
        row_kinds.push(rks);
    }

    let mut odds_map: HashMap<&'static str, f64> = HashMap::new();
    for (&k, &m) in &mass {
        let r = *real_cnt.get(k).unwrap_or(&0) as f64 / real_words.max(1) as f64;
        let p = m / total_mass.max(1e-9);
        if p > 0.0 {
            odds_map.insert(k, r / p);
        }
    }
    eprintln!("real/dev slip odds: {:?}", {
        let mut v: Vec<_> = odds_map.iter().map(|(&k, &v)| (k, (v * 1000.0).round() / 1000.0)).collect();
        v.sort_by_key(|x| x.0);
        v
    });

    Ok(raw
        .into_iter()
        .zip(row_kinds)
        .map(|((group, mode, prev, prev2, keys, gold), rks)| {
            let mut odds = 1.0f64;
            for k in rks {
                odds *= odds_map.get(k).copied().unwrap_or(1.0);
            }
            TrainRow { group, mode, prev, prev2, keys, gold, odds }
        })
        .collect())
}

struct CompiledCase {
    w: f64,
    gold: usize,
    f: Vec<BFeats>,
}

fn compile_case(dec: &V6Decoder, r: &TrainRow, w: &BFeats) -> Option<(Vec<BFeats>, usize)> {
    let gold: Vec<&str> = r.gold.split(' ').collect();
    let mut picks = Vec::with_capacity(gold.len());
    let words: Vec<Vec<BHyp>> = r
        .keys
        .split(' ')
        .zip(&gold)
        .map(|(k, g)| {
            let mut v = dec.bayes_word_hyps(k, w);
            let at = v.iter().position(|h| h.text == *g);
            if let Some(i) = at.filter(|&i| i >= 32) {
                v.swap(31, i);
            }
            picks.push(at.map(|i| i.min(31)));
            v.truncate(32);
            v
        })
        .collect();
    let mut paths = dec.bayes_paths_ctx(&words, r.mode, r.prev.as_ref(), r.prev2.as_ref(), w, 24);
    let picks: Vec<usize> = picks.into_iter().collect::<Option<Vec<_>>>()?;
    let at = paths.iter().position(|p| p.picks == picks).unwrap_or_else(|| {
        let only: Vec<Vec<BHyp>> = picks.iter().zip(&words).map(|(&i, h)| vec![h[i].clone()]).collect();
        paths.extend(dec.bayes_paths_ctx(&only, r.mode, r.prev.as_ref(), r.prev2.as_ref(), w, 1));
        paths.len() - 1
    });
    Some((paths.into_iter().map(|p| p.feats).collect(), at))
}

fn fit_rounds(
    dec: &V6Decoder,
    rows: &[TrainRow],
    w: &mut BFeats,
    th: usize,
    rare: f64,
    l2: f64,
    rounds: usize,
    iters: usize,
    active_feats: Option<&[usize]>,
    tag: &str,
) {
    let mut cnt: HashMap<&str, usize> = HashMap::new();
    for r in rows {
        *cnt.entry(r.group.as_str()).or_default() += 1;
    }
    for round in 0..rounds {
        let rt = Instant::now();
        let mut miss = 0usize;
        let cases: Vec<CompiledCase> = std::thread::scope(|s| {
            let hs: Vec<_> = rows
                .chunks(rows.len() / th + 1)
                .map(|ch| {
                    let (dec, cnt, w_ref) = (dec, &cnt, &*w);
                    s.spawn(move || {
                        let mut v = Vec::new();
                        let mut miss = 0usize;
                        for r in ch {
                            let Some((f, gold)) = compile_case(dec, r, w_ref) else {
                                miss += 1;
                                continue;
                            };
                            v.push(CompiledCase {
                                w: r.odds / (cnt[r.group.as_str()] as f64).powf(rare),
                                gold,
                                f,
                            });
                        }
                        (v, miss)
                    })
                })
                .collect();
            hs.into_iter()
                .flat_map(|h| {
                    let (v, m) = h.join().unwrap();
                    miss += m;
                    v
                })
                .collect()
        });
        let tot: f64 = cases.iter().map(|c| c.w).sum();
        let acc = |wt: &BFeats| {
            cases
                .iter()
                .filter(|c| {
                    let sc: Vec<f32> = c.f.iter().map(|f| f.iter().zip(wt).map(|(a, b)| a * b).sum()).collect();
                    sc.iter().enumerate().all(|(i, s)| i == c.gold || *s < sc[c.gold])
                })
                .count() as f64
                / cases.len().max(1) as f64
        };
        eprintln!("{tag} round {round}: {} cases, miss {miss}, {:.1}s, acc {:.4}", cases.len(), rt.elapsed().as_secs_f64(), acc(w));

        let (mut m, mut v) = ([0f64; BNF], [0f64; BNF]);
        let mut x: Vec<f64> = w.iter().map(|&a| a as f64).collect();
        let mut last_nll = 0.0;
        for it in 1..=iters {
            let xs = &x;
            let (loss, g) = std::thread::scope(|s| {
                let hs: Vec<_> = cases
                    .chunks(cases.len() / th + 1)
                    .map(|ch| {
                        s.spawn(move || {
                            let mut g = [0f64; BNF];
                            let mut loss = 0.0;
                            let mut p = Vec::new();
                            for c in ch {
                                p.clear();
                                p.extend(c.f.iter().map(|f| f.iter().zip(xs).map(|(&a, b)| a as f64 * b).sum::<f64>()));
                                let mx = p.iter().cloned().fold(f64::MIN, f64::max);
                                let z: f64 = p.iter_mut().map(|s| { *s = (*s - mx).exp(); *s }).sum();
                                loss -= c.w * (p[c.gold] / z).max(1e-300).ln();
                                for (i, f) in c.f.iter().enumerate() {
                                    let d = c.w * (p[i] / z - (i == c.gold) as u8 as f64);
                                    for (gj, &fj) in g.iter_mut().zip(f) {
                                        *gj += d * fj as f64;
                                    }
                                }
                            }
                            (loss, g)
                        })
                    })
                    .collect();
                hs.into_iter().map(|h| h.join().unwrap()).fold((0.0, [0f64; BNF]), |(l, mut a), (l2, b)| {
                    for (x, y) in a.iter_mut().zip(b) {
                        *x += y;
                    }
                    (l + l2, a)
                })
            });
            last_nll = loss / tot.max(1e-9);
            for j in 0..BNF {
                if active_feats.is_some_and(|idxs| !idxs.contains(&j)) {
                    continue;
                }
                let gj = g[j] / tot.max(1e-9) + l2 * x[j];
                m[j] = 0.9 * m[j] + 0.1 * gj;
                v[j] = 0.999 * v[j] + 0.001 * gj * gj;
                let lr = 0.1 * (1.0 - it as f64 / (iters + 1) as f64);
                let it_i = it as i32;
                x[j] -= lr * (m[j] / (1.0 - 0.9f64.powi(it_i))) / ((v[j] / (1.0 - 0.999f64.powi(it_i))).sqrt() + 1e-9);
            }
        }
        for (a, b) in w.iter_mut().zip(&x) {
            *a = *b as f32;
        }
        eprintln!("  {tag} end round {round}: nll={last_nll:.5} acc={:.4}", acc(w));
    }
}

pub fn run_train(
    model_path: &Path,
    ctx_lm_path: Option<&Path>,
    bench_dir: &Path,
    train_jsonl: &Path,
    out_path: &Path,
    cfg: MbrConfig,
    rare: f64,
    l2: f64,
    stage2_ctx: bool,
) -> Result<(), String> {
    let t0 = Instant::now();
    let mut dec = V6Decoder::load_from_path(model_path).map_err(|e| format!("load model: {e}"))?;
    if let Some(cp) = ctx_lm_path {
        dec.load_context_lm(cp).map_err(|e| format!("load ctx-lm {}: {e}", cp.display()))?;
        eprintln!("loaded context_lm: {}", cp.display());
    }
    dec.set_mbr_config(cfg);
    dec.set_decode_mode(DecodeMode::BayesMbr);

    let rows = build_dev_cases(bench_dir, train_jsonl, rare, false)?;
    eprintln!("built {} stage1 dev training cases in {:.1}s", rows.len(), t0.elapsed().as_secs_f64());

    let th = std::thread::available_parallelism().map_or(4, |n| n.get().min(8));
    let mut w: BFeats = DEFAULT_BWEIGHTS;
    fit_rounds(&dec, &rows, &mut w, th, rare, l2, 3, 400, None, "s1");

    if stage2_ctx {
        let lex_idx = BF::KO_CTX_LEX as usize;
        let cls_idx = BF::KO_CTX_CLS as usize;
        let xsyll_idx = BF::KO_CTX_XSYLL as usize;
        let surf_idx = BF::KO_CTX_SURF as usize;
        let morph_idx = BF::KO_CTX_MORPH as usize;
        let en_mix_idx = BF::EN_CTX_MIX as usize;
        let en_surf_idx = BF::EN_CTX_SURF as usize;
        let before = (w[lex_idx], w[cls_idx], w[xsyll_idx], w[surf_idx], w[morph_idx], w[en_mix_idx], w[en_surf_idx]);
        let mut rows2 = build_dev_cases(bench_dir, train_jsonl, rare, true)?;
        rows2.retain(|r| r.prev.is_some() || r.keys.contains(' '));
        let mut active: Vec<usize> = vec![lex_idx];
        if dec.has_ko_class() {
            active.push(cls_idx);
        }
        if dec.has_context_lm() {
            active.push(xsyll_idx);
            active.push(surf_idx);
            active.push(morph_idx);
        }
        eprintln!(
            "stage2-ctx: {} dev cases with prev/2w (has_ko_class={}, has_ctx_lm={}) active={active:?}",
            rows2.len(),
            dec.has_ko_class(),
            dec.has_context_lm()
        );
        fit_rounds(&dec, &rows2, &mut w, th, rare, l2.max(1e-3), 2, 300, Some(&active), "s2");
        eprintln!(
            "stage2-ctx: LEX {:.4}->{:.4} CLS {:.4}->{:.4} XSYLL {:.4}->{:.4} SURF {:.4}->{:.4} MORPH {:.4}->{:.4} EN_MIX {:.4}->{:.4} EN_SURF {:.4}->{:.4}",
            before.0, w[lex_idx],
            before.1, w[cls_idx],
            before.2, w[xsyll_idx],
            before.3, w[surf_idx],
            before.4, w[morph_idx],
            before.5, w[en_mix_idx],
            before.6, w[en_surf_idx],
        );
    }

    let mut out = String::new();
    for (n, v) in BFEATURE_NAMES.iter().zip(w) {
        let line = format!("b.{n}\t{v:.4}\n");
        print!("{line}");
        out.push_str(&line);
    }
    std::fs::write(out_path, out).map_err(|e| format!("write {}: {e}", out_path.display()))?;
    eprintln!("saved weights -> {} ({:.1}s total)", out_path.display(), t0.elapsed().as_secs_f64());
    Ok(())
}

/// `splits/train.jsonl`의 실측 오타로부터 47×47 물리 키 치환·도치 전이행렬(`KCM1`, 17.6 KB)을 자동 학습한다.
pub fn run_build_key_matrix(train_jsonl: &Path, out_path: &Path) -> Result<(), String> {
    use orot_ml::key_channel::{key_idx, KeyChannelMatrix, NUM_KEYS};

    let t0 = Instant::now();
    let splits = load_splits_jsonl(train_jsonl)?;
    let mut key_cnt = [0.0f64; NUM_KEYS];
    let mut sub_cnt = vec![0.0f64; NUM_KEYS * NUM_KEYS];
    let mut bigram_cnt = vec![0.0f64; NUM_KEYS * NUM_KEYS];
    let mut trans_cnt = vec![0.0f64; NUM_KEYS * NUM_KEYS];
    let (mut n_sub, mut n_trans) = (0usize, 0usize);

    for s in &splits {
        // 정답 문장에서 키·바이그램 출현 빈도 집계 (조건부 오타율 분모)
        for tok in s.cor_sentence.split_whitespace() {
            let ck = text_to_keys(tok);
            let bytes = ck.as_bytes();
            for i in 0..bytes.len() {
                if let Some(a) = key_idx(bytes[i] as char) {
                    key_cnt[a] += 1.0;
                    if i + 1 < bytes.len() {
                        if let Some(b) = key_idx(bytes[i + 1] as char) {
                            bigram_cnt[a * NUM_KEYS + b] += 1.0;
                        }
                    }
                }
            }
        }
        // 실측 오타 쌍에서 치환·도치 빈도 집계 (분자)
        for (e, c) in &s.token_errors {
            let ek = text_to_keys(e);
            let ck = text_to_keys(c);
            if ek.len() != ck.len() || ek == ck || ek.len() < 2 {
                continue;
            }
            let eb = ek.as_bytes();
            let cb = ck.as_bytes();
            let diffs: Vec<usize> = (0..eb.len()).filter(|&i| eb[i] != cb[i]).collect();
            if diffs.len() == 1 {
                let i = diffs[0];
                let (ca, ea) = (cb[i] as char, eb[i] as char);
                if ca.eq_ignore_ascii_case(&ea) {
                    continue; // pure Shift slip
                }
                if let (Some(a), Some(b)) = (key_idx(ca), key_idx(ea)) {
                    if a != b {
                        sub_cnt[a * NUM_KEYS + b] += 1.0;
                        n_sub += 1;
                    }
                }
            } else if diffs.len() == 2 && diffs[1] == diffs[0] + 1 {
                let i = diffs[0];
                if eb[i] == cb[i + 1] && eb[i + 1] == cb[i] {
                    if let (Some(a), Some(b)) = (key_idx(cb[i] as char), key_idx(cb[i + 1] as char)) {
                        if a != b {
                            trans_cnt[a * NUM_KEYS + b] += 1.0;
                            n_trans += 1;
                        }
                    }
                }
            }
        }
    }

    let mat = KeyChannelMatrix::from_counts(&key_cnt, &sub_cnt, &bigram_cnt, &trans_cnt);
    let bytes = mat.to_bytes();
    std::fs::write(out_path, &bytes).map_err(|e| format!("write {}: {e}", out_path.display()))?;

    // 상위 치환·도치 쌍 리포트
    let mut top_tr: Vec<(f32, usize, usize, f64, f64)> = Vec::new();
    let mut top_su: Vec<(f32, usize, usize, f64)> = Vec::new();
    for a in 0..NUM_KEYS {
        for b in 0..NUM_KEYS {
            if a == b {
                continue;
            }
            let idx = a * NUM_KEYS + b;
            if trans_cnt[idx] >= 5.0 {
                top_tr.push((mat.trans_logp[idx], a, b, trans_cnt[idx], bigram_cnt[idx]));
            }
            if sub_cnt[idx] >= 5.0 {
                top_su.push((mat.sub_logp[idx], a, b, sub_cnt[idx]));
            }
        }
    }
    top_tr.sort_by(|x, y| y.0.total_cmp(&x.0));
    top_su.sort_by(|x, y| y.0.total_cmp(&x.0));

    let keys_lo = "`1234567890-=qwertyuiop[]\\asdfghjkl;'zxcvbnm,./";
    let kch = |i: usize| keys_lo.as_bytes().get(i).copied().unwrap_or(b'?') as char;
    println!(
        "Built KeyChannelMatrix -> {} ({} bytes) from {} sentences (sub={}, trans={}) in {:.2}s",
        out_path.display(),
        bytes.len(),
        splits.len(),
        n_sub,
        n_trans,
        t0.elapsed().as_secs_f64()
    );
    println!("Top 10 empirical transposition pairs (intended ab -> ba):");
    for (lp, a, b, tc, bc) in top_tr.iter().take(10) {
        println!("  {}{:<2} -> {:+.2} (trans={:.0} / bigram={:.0}, rate={:.4}%)", kch(*a), kch(*b), lp, tc, bc, 100.0 * tc / bc.max(1.0));
    }
    println!("Top 10 empirical substitution pairs (intended a -> b):");
    for (lp, a, b, sc) in top_su.iter().take(10) {
        println!("  {} -> {} : {:+.2} (sub={:.0})", kch(*a), kch(*b), lp, sc);
    }
    Ok(())
}

/// 원형 코어 v3 (가시 키 Shift HMM + 전역 온도 T + 커넥터 + 무차별 경계 Hold + CleanFP=0.17% 등가선) 벤치마크.
pub fn run_pure_bench(root: &Path, model_path: &Path) -> Result<(), String> {
    use orot_ml::key_channel::{key_idx, Hand, NUM_KEYS};
    use orot_ml::v6::pure_stream::{shift_changes_char_ko, PureAction, PureChannel};
    use std::collections::BTreeMap;

    let t0 = Instant::now();
    let splits = load_splits_jsonl(&root.join("ml/data/splits/train.jsonl"))?;
    let mut key_cnt = [0.0f64; NUM_KEYS];
    let mut sub_cnt = vec![0.0f64; NUM_KEYS * NUM_KEYS];
    let mut bigram_cnt = vec![0.0f64; NUM_KEYS * NUM_KEYS];
    let mut trans_cnt = vec![0.0f64; NUM_KEYS * NUM_KEYS];
    let mut dup_cnt = [0.0f64; NUM_KEYS];
    let mut shift_cnt = [0.0f64; 32];

    for s in &splits {
        for tok in s.cor_sentence.split_whitespace() {
            let ck = text_to_keys(tok);
            let bytes = ck.as_bytes();
            let (mut po, mut pt) = (false, false);
            for i in 0..bytes.len() {
                let sh = bytes[i].is_ascii_uppercase();
                let nt = i + 1 < bytes.len() && bytes[i + 1].is_ascii_uppercase();
                // ④ 가시 키 분모 제한: 두벌식에서 Shift가 실제 글자를 바꾸는 qwertop만 집계!
                if shift_changes_char_ko(bytes[i]) {
                    shift_cnt[PureChannel::shift_idx(po, pt, sh, nt, sh)] += 1.0;
                }
                po = sh;
                pt = sh;
                if let Some(a) = key_idx(bytes[i] as char) {
                    key_cnt[a] += 1.0;
                    if i + 1 < bytes.len() {
                        if let Some(b) = key_idx(bytes[i + 1] as char) {
                            bigram_cnt[a * NUM_KEYS + b] += 1.0;
                        }
                    }
                }
            }
        }
        for (e, c) in &s.token_errors {
            let ek = text_to_keys(e);
            let ck = text_to_keys(c);
            let eb = ek.as_bytes();
            let cb = ck.as_bytes();
            if eb.len() == cb.len() && eb != cb && eb.len() >= 2 {
                let (mut po, mut pt) = (false, false);
                for i in 0..eb.len() {
                    let osh = eb[i].is_ascii_uppercase();
                    let tsh = cb[i].is_ascii_uppercase();
                    let nt = i + 1 < cb.len() && cb[i + 1].is_ascii_uppercase();
                    if shift_changes_char_ko(cb[i]) && eb[i].eq_ignore_ascii_case(&cb[i]) && osh != tsh {
                        shift_cnt[PureChannel::shift_idx(po, pt, tsh, nt, osh)] += 1.0;
                    }
                    po = osh;
                    pt = tsh;
                }
                let diffs: Vec<usize> = (0..eb.len()).filter(|&i| eb[i] != cb[i]).collect();
                if diffs.len() == 1 {
                    let i = diffs[0];
                    if !eb[i].eq_ignore_ascii_case(&cb[i]) {
                        if let (Some(a), Some(b)) = (key_idx(cb[i] as char), key_idx(eb[i] as char)) {
                            if a != b {
                                sub_cnt[a * NUM_KEYS + b] += 1.0;
                            }
                        }
                    }
                } else if diffs.len() == 2 && diffs[1] == diffs[0] + 1 {
                    let i = diffs[0];
                    if eb[i] == cb[i + 1] && eb[i + 1] == cb[i] {
                        if let (Some(a), Some(b)) = (key_idx(cb[i] as char), key_idx(cb[i + 1] as char)) {
                            if a != b {
                                trans_cnt[a * NUM_KEYS + b] += 1.0;
                            }
                        }
                    }
                }
            } else if eb.len() == cb.len() + 1 && cb.len() >= 2 {
                for i in 0..eb.len() - 1 {
                    if eb[i].eq_ignore_ascii_case(&eb[i + 1]) {
                        let mut cand = Vec::with_capacity(cb.len());
                        cand.extend_from_slice(&eb[..i]);
                        cand.extend_from_slice(&eb[i + 1..]);
                        if cand == cb {
                            if let Some(a) = key_idx(eb[i] as char) {
                                dup_cnt[a] += 1.0;
                            }
                            break;
                        }
                    }
                }
            }
        }
    }

    let ko_ch = PureChannel::from_counts(&key_cnt, &sub_cnt, &bigram_cnt, &trans_cnt, &dup_cnt, &shift_cnt, Hand::Ambi, 0.05);
    let en_ch = PureChannel::english_prior();

    println!("=== Observable-Key (qwertop) 32-entry Shift HMM (err_scale=0.05, {:.2}s) ===", t0.elapsed().as_secs_f64());
    for (label, po, pt, ct, nt, co) in [
        ("Normal stay  (0,0,0,0 -> 0)", false, false, false, false, false),
        ("Stray press  (0,0,0,0 -> 1)", false, false, false, false, true),
        ("Early press  (0,0,0,1 -> 1)", false, false, false, true, true),
        ("Release lag  (1,1,0,0 -> 1)", true, true, false, false, true),
        ("Shift drop   (0,0,1,0 -> 0)", false, false, true, false, false),
        ("Early->drop  (1,0,1,0 -> 0)", true, false, true, false, false),
    ] {
        let lp = ko_ch.log_shift(po, pt, ct, nt, co);
        let cnt = shift_cnt[PureChannel::shift_idx(po, pt, ct, nt, co)];
        println!("  {label:<28}: P={:7.4}% (ln={:+.3}, raw_cnt={:.0})", lp.exp() * 100.0, lp, cnt);
    }

    let dec = V6Decoder::load_from_path(model_path).map_err(|e| format!("load model: {e}"))?;
    let mut sw_alpha: orot_ml::lang_pack::FastMap<String, f32> = Default::default();
    if let Ok(raw_sw) = std::fs::read_to_string(root.join("ml/ko_sw_alpha.tsv")) {
        for line in raw_sw.lines() {
            let mut it = line.split('\t');
            if let (Some(w), Some(lp)) = (it.next(), it.next().and_then(|s| s.parse::<f32>().ok())) {
                sw_alpha.insert(w.to_string(), lp);
            }
        }
    }
    println!("Loaded {} entries from ml/ko_sw_alpha.tsv", sw_alpha.len());
    let rows = crate::data::load_bench_v2(&root.join("ml/data/bench_v2"), &["x4".to_string()])?;
    println!("\n=== Keystroke 4-Lane Streaming State Machine on x4 (N={}) ===", rows.len());

    let n_threads = std::thread::available_parallelism().map_or(4, usize::from);
    // (label, T, lam_lm, alpha_sw, alpha_ty, alpha_real, [Stay, Shift, Trans, Dup, Sub])
    for &(label, temp, lam_lm, a_sw, a_ty, a_rl, lane_bias) in &[
        ("base-0",       2.2f32, 0.90f32, 4.5f32, 2.0f32, 7.5f32, [0.0f32, 0.0, 0.0, 0.0, 0.0]),
        ("boost-sh+tr",  2.2,    0.90,    4.5,    2.0,    7.5,    [0.0,    1.5, 1.5, 0.5, 0.0]),
        ("boost-sh2+tr2",2.2,    0.90,    4.5,    2.0,    7.5,    [0.0,    2.5, 2.5, 1.0, 0.5]),
        ("tight-cfp",    2.2,    0.90,    5.0,    2.2,    9.5,    [0.0,    2.5, 2.5, 1.0, 0.5]),
        ("strong-tr3",   2.2,    0.90,    5.0,    2.2,    9.5,    [0.0,    2.5, 3.5, 1.0, 0.5]),
    ] {
        let t1 = Instant::now();
        let chunk = (rows.len() + n_threads - 1) / n_threads;
        let preds: Vec<(String, PureAction)> = std::thread::scope(|s| {
            let hs: Vec<_> = rows
                .chunks(chunk)
                .map(|part| {
                    let dec_r = &dec;
                    let kc = &ko_ch;
                    let ec = &en_ch;
                    let swa = &sw_alpha;
                    s.spawn(move || {
                        part.iter()
                            .map(|r| {
                                let m = if r.mode == "EN" { Mode::English } else { Mode::Korean };
                                let cfg = orot_ml::v6::pure_stream::KeyStreamConfig {
                                    temp,
                                    lam_lm,
                                    alpha_sw: a_sw,
                                    alpha_ty: a_ty,
                                    alpha_real: a_rl,
                                    lane_bias,
                                };
                                orot_ml::v6::pure_stream::pure_decode_key_stream(dec_r, kc, ec, swa, &r.keys, m, cfg)
                            })
                            .collect::<Vec<_>>()
                    })
                })
                .collect();
            hs.into_iter().flat_map(|h| h.join().unwrap()).collect()
        });
        let total_words: usize = rows.iter().map(|r| r.keys.split(' ').filter(|w| !w.is_empty()).count()).sum();
        let us_per_w = t1.elapsed().as_secs_f64() * 1e6 / total_words.max(1) as f64;

        let mut tr_ok: BTreeMap<String, usize> = BTreeMap::new();
        let mut tr_tot: BTreeMap<String, usize> = BTreeMap::new();
        let (mut c_fp, mut c_tot, mut k_fp, mut k_tot) = (0, 0, 0, 0);
        let (mut fp_sw, mut fp_code, mut fp_real) = (0usize, 0usize, 0usize);
        for (r, (p, act)) in rows.iter().zip(&preds) {
            let ok = crate::data::is_ok(&r.gold, p);
            *tr_tot.entry(r.track.clone()).or_default() += 1;
            *tr_ok.entry(r.track.clone()).or_default() += ok as usize;
            if crate::is_clean_track(&r.track) {
                c_tot += 1;
                if !ok {
                    c_fp += 1;
                    if *act == PureAction::Switch {
                        fp_sw += 1;
                    } else if r.track == "code" {
                        fp_code += 1;
                    } else {
                        fp_real += 1;
                    }
                }
                if r.track == "guard" && r.cat == "ko_sent" {
                    k_tot += 1;
                    k_fp += (!ok) as usize;
                }
            }
        }
        let tmean = 100.0
            * tr_tot
                .iter()
                .map(|(t, &tot)| *tr_ok.get(t).unwrap_or(&0) as f64 / tot as f64)
                .sum::<f64>()
            / tr_tot.len().max(1) as f64;
        let tag = format!("{label:<13}");
        let pct = |k: &str| {
            let tot = *tr_tot.get(k).unwrap_or(&1) as f64;
            100.0 * *tr_ok.get(k).unwrap_or(&0) as f64 / tot
        };
        println!(
            "[{tag:<19}] TM={tmean:5.2}% | CFP={:4.2}% ({c_fp:3}: sw={fp_sw:2} cd={fp_code:2} rl={fp_real:2}) | koFP={:4.2}% | {us_per_w:4.1}us\n  tracks: code={:5.2}% guard={:5.2}% hard={:5.2}% keep={:5.2}% mixed={:5.2}% phrase={:5.2}% switch={:5.2}% typo={:5.2}%",
            100.0 * c_fp as f64 / c_tot.max(1) as f64,
            100.0 * k_fp as f64 / k_tot.max(1) as f64,
            pct("code"),
            pct("guard"),
            pct("hard"),
            pct("keep"),
            pct("mixed"),
            pct("phrase"),
            pct("switch"),
            pct("typo"),
        );
        if label == "boost-sh2+tr2" {
            let mut by_cat: BTreeMap<(String, String), (usize, usize, Vec<(String, String, String, String)>)> = BTreeMap::new();
            for (r, (p, _act)) in rows.iter().zip(&preds) {
                let e = by_cat.entry((r.track.clone(), r.cat.clone())).or_insert((0, 0, Vec::new()));
                e.0 += 1;
                if !crate::data::is_ok(&r.gold, p) {
                    e.1 += 1;
                    if e.2.len() < 3 {
                        e.2.push((r.mode.clone(), r.keys.clone(), p.clone(), r.gold.clone()));
                    }
                }
            }
            let mut ranked: Vec<_> = by_cat.into_iter().filter(|(_, (_, m, _))| *m > 0).collect();
            ranked.sort_by(|a, b| b.1 .1.cmp(&a.1 .1));
            let tot_m: usize = ranked.iter().map(|(_, (_, m, _))| *m).sum();
            println!("  === Pure Math Error Taxonomy ({tot_m} misses / {}) ===", rows.len());
            for ((tr, cat), (tot, miss, exs)) in ranked.into_iter().take(18) {
                println!(
                    "    [{tr:<7}/{cat:<18}] miss={miss:4}/{tot:4} ({:5.1}%) share={:4.1}%",
                    100.0 * miss as f64 / tot as f64,
                    100.0 * miss as f64 / tot_m.max(1) as f64
                );
                for (m, k, p, g) in exs {
                    println!("        ({m}) {k:?} -> {p:?} | gold={g:?}");
                }
            }
        }
        if label == "base-0" {
            let _ = ();
        }
        if (temp - 2.5).abs() < 0.01 && (lam_lm - 0.85).abs() < 0.01 {
            let mut shown: BTreeMap<&str, usize> = BTreeMap::new();
            for (r, (p, act)) in rows.iter().zip(&preds) {
                if !crate::data::is_ok(&r.gold, p) {
                    let k = match r.track.as_str() {
                        "code" => "code",
                        "mixed" => "mixed",
                        "guard" if r.cat == "ko_sent" => "ko_sent",
                        "switch" => "switch",
                        _ => continue,
                    };
                    let c = shown.entry(k).or_default();
                    if *c < 5 {
                        *c += 1;
                        println!("    MISS [{k:<7}] ({:?}) keys={:?} -> pred={:?} (gold={:?})", act, r.keys, p, r.gold);
                    }
                }
            }
        }
    }
    Ok(())
}

/// 정제된 `ml/data/curated/` 코퍼스로부터 공백 연속 `Key5Lm` + 정제 `VocabTable`(유니그램 + 바이그램 PMI)을
/// 순수 Rust로 빌드하여 `OROT3` 및 선택적 `OPACK1` 팩을 생성한다.
pub fn run_rebuild_curated(
    base_model: &Path,
    curated_dir: &Path,
    out_path: &Path,
    pack_dir: Option<&Path>,
) -> std::io::Result<()> {
    use orot_ml::hangul::text_to_keys;
    use orot_ml::v6::pack_key5_gram;
    use std::fs;
    use std::io::{self, BufRead, BufReader};

    let t0 = Instant::now();
    println!("=== rebuild-curated: base={} curated={} ===", base_model.display(), curated_dir.display());

    // 1. Vocab TSV 로드 (word \t count \t logp)
    let load_vocab = |p: &Path| -> io::Result<(Vec<(String, f32)>, HashMap<String, u64>, u64)> {
        let f = fs::File::open(p)?;
        let mut out = Vec::new();
        let mut cnts: HashMap<String, u64> = HashMap::new();
        let mut tot = 0u64;
        for line in BufReader::new(f).lines() {
            let line = line?;
            let mut it = line.split('\t');
            let Some(w) = it.next().filter(|s| !s.is_empty()) else { continue };
            let Some(c) = it.next().and_then(|s| s.parse::<u64>().ok()) else { continue };
            let Some(lp) = it.next().and_then(|s| s.parse::<f32>().ok()) else { continue };
            out.push((w.to_string(), lp));
            cnts.insert(w.to_string(), c);
            tot += c;
        }
        Ok((out, cnts, tot))
    };

    let (ko_vocab, ko_uni_cnt, ko_uni_tot) = load_vocab(&curated_dir.join("ko_vocab.tsv"))?;
    let (en_vocab, en_uni_cnt, en_uni_tot) = load_vocab(&curated_dir.join("en_vocab.tsv"))?;
    println!("  Loaded vocab: ko={} en={}", ko_vocab.len(), en_vocab.len());

    // n-gram 카운트 헬퍼 (1..=5-gram, 키열 바이트열에서 가중치 누적)
    let count_seq = |seq: &[u8], w: u32, grams: &mut HashMap<u32, u32>| {
        let n = seq.len();
        for i in 4..n {
            for k in 1..=5 {
                let g = pack_key5_gram(&seq[i + 1 - k..=i]);
                *grams.entry(g).or_insert(0) += w;
            }
        }
    };

    let prune_grams = |grams: HashMap<u32, u32>, max_hi: usize| -> Vec<(u32, f32)> {
        let mut lo: Vec<(u32, f32)> = Vec::new();
        let mut hi: Vec<(u32, u32)> = Vec::new();
        for (g, c) in grams {
            if g >> 12 == 0 {
                lo.push((g, c as f32));
            } else if c >= 3 {
                hi.push((g, c));
            }
        }
        if hi.len() > max_hi {
            hi.select_nth_unstable_by(max_hi, |a, b| b.1.cmp(&a.1));
            hi.truncate(max_hi);
        }
        let min_kept = hi.iter().map(|x| x.1).min().unwrap_or(0);
        println!("    grams kept: 1..2g={}, 3..5g={} (min_cnt={})", lo.len(), hi.len(), min_kept);
        lo.extend(hi.into_iter().map(|(g, c)| (g, c as f32)));
        lo
    };

    let build_pairs = |pair_cnt: HashMap<(String, String), u32>,
                       uni_cnt: &HashMap<String, u64>,
                       uni_tot: u64,
                       max_pairs: usize,
                       min_cnt: u32| -> Vec<(String, f32)> {
        let mut items: Vec<((String, String), u32)> = pair_cnt
            .into_iter()
            .filter(|(_, c)| *c >= min_cnt)
            .collect();
        if items.len() > max_pairs {
            items.select_nth_unstable_by(max_pairs, |a, b| b.1.cmp(&a.1));
            items.truncate(max_pairs);
        }
        let n_tot = uni_tot.max(1) as f64;
        let mut out = Vec::with_capacity(items.len());
        for ((w1, w2), c) in items {
            let c1 = if w1 == "#" {
                (n_tot * 0.03).max(1.0)
            } else {
                *uni_cnt.get(&w1).unwrap_or(&1) as f64
            };
            let c2 = *uni_cnt.get(&w2).unwrap_or(&1) as f64;
            let pmi = ((c as f64 * n_tot) / (c1 * c2)).ln().clamp(-12.0, 12.0) as f32;
            out.push((format!("{w1} {w2}"), pmi));
        }
        out
    };

    // 2. 한국어 Key5Lm + 단어 바이그램 PMI 빌드
    println!("  [KO] Scanning ko_clean.txt ...");
    let mut ko_grams_map: HashMap<u32, u32> = HashMap::with_capacity(2_500_000);
    let mut ko_pairs_map: HashMap<(String, String), u32> = HashMap::with_capacity(1_000_000);
    let mut seq: Vec<u8> = Vec::with_capacity(256);
    let mut ko_lines = 0usize;
    {
        let f = fs::File::open(curated_dir.join("ko_clean.txt"))?;
        for line in BufReader::new(f).lines() {
            let line = line?;
            let (wt, sent) = match line.split_once('\t') {
                Some((ws, rest)) => (ws.parse::<u32>().unwrap_or(1), rest),
                None => (1u32, line.as_str()),
            };
            ko_lines += 1;
            seq.clear();
            seq.extend_from_slice(b"^^^^");
            let mut prev_word: Option<String> = None;
            let mut prev_was_foreign = false;
            for raw_tok in sent.split_whitespace() {
                let tok = raw_tok.trim_matches(|c: char| !c.is_alphanumeric() && !(c >= '가' && c <= '힣'));
                if tok.is_empty() {
                    continue;
                }
                let has_ko = tok.chars().any(|c| ('가'..='힣').contains(&c));
                let has_non_ko = tok.chars().any(|c| c.is_ascii_alphanumeric());
                if has_ko {
                    let ko_only: String = tok.chars().filter(|c| ('가'..='힣').contains(&c)).collect();
                    if ko_only.is_empty() || ko_only.chars().count() > 12 {
                        prev_word = None;
                        continue;
                    }
                    let keys = text_to_keys(&ko_only);
                    if keys.is_empty() || !keys.is_ascii() {
                        prev_word = None;
                        continue;
                    }
                    if seq.len() > 4 {
                        seq.push(b' ');
                    }
                    if has_non_ko && tok.chars().next().map_or(false, |c| c.is_ascii_alphanumeric()) {
                        // 예: Rust에서, API를 -> #dptj, #dmf
                        seq.push(b'#');
                        if ko_uni_cnt.contains_key(&ko_only) {
                            *ko_pairs_map.entry(("#".to_string(), ko_only.clone())).or_insert(0) += wt;
                        }
                    } else if let Some(ref pw) = prev_word {
                        if ko_uni_cnt.contains_key(&ko_only) && (pw == "#" || ko_uni_cnt.contains_key(pw)) {
                            *ko_pairs_map.entry((pw.clone(), ko_only.clone())).or_insert(0) += wt;
                        }
                    }
                    seq.extend_from_slice(keys.as_bytes());
                    prev_word = Some(ko_only);
                    prev_was_foreign = false;
                } else if has_non_ko {
                    if !prev_was_foreign {
                        if seq.len() > 4 {
                            seq.push(b' ');
                        }
                        seq.push(b'#');
                        prev_word = Some("#".to_string());
                        prev_was_foreign = true;
                    }
                }
            }
            if seq.len() > 4 {
                seq.push(b'$');
                count_seq(&seq, wt, &mut ko_grams_map);
            }
        }
    }
    println!("  [KO] lines={ko_lines}, raw_grams={}, raw_pairs={}", ko_grams_map.len(), ko_pairs_map.len());
    let ko_grams = prune_grams(ko_grams_map, 750_000);
    let ko_pairs = build_pairs(ko_pairs_map, &ko_uni_cnt, ko_uni_tot, 180_000, 6);
    println!("  [KO] pairs kept={}", ko_pairs.len());

    // 3. 영어 Key5Lm + 단어 바이그램 PMI 빌드
    println!("  [EN] Scanning en_clean.txt ...");
    let mut en_grams_map: HashMap<u32, u32> = HashMap::with_capacity(1_000_000);
    let mut en_pairs_map: HashMap<(String, String), u32> = HashMap::with_capacity(500_000);
    let mut en_lines = 0usize;
    {
        let f = fs::File::open(curated_dir.join("en_clean.txt"))?;
        for line in BufReader::new(f).lines() {
            let line = line?;
            let (wt, sent) = match line.split_once('\t') {
                Some((ws, rest)) => (ws.parse::<u32>().unwrap_or(1), rest),
                None => (1u32, line.as_str()),
            };
            en_lines += 1;
            seq.clear();
            seq.extend_from_slice(b"^^^^");
            let mut prev_word: Option<String> = None;
            let mut prev_was_foreign = false;
            for raw_tok in sent.split_whitespace() {
                let tok = raw_tok.trim_matches(|c: char| !c.is_alphanumeric() && !(c >= '가' && c <= '힣'));
                if tok.is_empty() {
                    continue;
                }
                let en_only: String = tok.chars().filter(|c| c.is_ascii_alphabetic()).collect();
                let has_ko = tok.chars().any(|c| ('가'..='힣').contains(&c));
                if !en_only.is_empty() && en_only.len() <= 24 {
                    let low = en_only.to_ascii_lowercase();
                    if seq.len() > 4 {
                        seq.push(b' ');
                    }
                    seq.extend_from_slice(low.as_bytes());
                    if has_ko {
                        // 예: API를 -> api#
                        seq.push(b'#');
                    }
                    if let Some(ref pw) = prev_word {
                        if en_uni_cnt.contains_key(&low) && (pw == "#" || en_uni_cnt.contains_key(pw)) {
                            *en_pairs_map.entry((pw.clone(), low.clone())).or_insert(0) += wt;
                        }
                    }
                    prev_word = Some(if has_ko { "#".to_string() } else { low });
                    prev_was_foreign = has_ko;
                } else if has_ko {
                    if !prev_was_foreign {
                        if seq.len() > 4 {
                            seq.push(b' ');
                        }
                        seq.push(b'#');
                        prev_word = Some("#".to_string());
                        prev_was_foreign = true;
                    }
                } else {
                    prev_word = None;
                    prev_was_foreign = false;
                }
            }
            if seq.len() > 4 {
                seq.push(b'$');
                count_seq(&seq, wt, &mut en_grams_map);
            }
        }
    }
    println!("  [EN] lines={en_lines}, raw_grams={}, raw_pairs={}", en_grams_map.len(), en_pairs_map.len());
    let en_grams = prune_grams(en_grams_map, 260_000);
    let en_pairs = build_pairs(en_pairs_map, &en_uni_cnt, en_uni_tot, 60_000, 6);
    println!("  [EN] pairs kept={}", en_pairs.len());

    // 4. 모델 교체 및 저장
    let mut dec = V6Decoder::load_from_path(base_model)?;
    dec.replace_curated_ko_en(ko_grams, en_grams, ko_vocab, ko_pairs, en_vocab, en_pairs);
    dec.save_orot3(out_path)?;
    let sz_mb = fs::metadata(out_path)?.len() as f64 / (1024.0 * 1024.0);
    println!("  Saved curated OROT3 -> {} ({sz_mb:.2} MB) in {:.1}s", out_path.display(), t0.elapsed().as_secs_f64());

    if let Some(pdir) = pack_dir {
        fs::create_dir_all(pdir)?;
        let (ko_p, en_p) = dec.save_opacks(pdir)?;
        println!(
            "  Saved OPACK1 -> {} ({:.2} MB), {} ({:.2} MB)",
            ko_p.display(),
            fs::metadata(&ko_p)?.len() as f64 / (1024.0 * 1024.0),
            en_p.display(),
            fs::metadata(&en_p)?.len() as f64 / (1024.0 * 1024.0),
        );
    }
    Ok(())
}

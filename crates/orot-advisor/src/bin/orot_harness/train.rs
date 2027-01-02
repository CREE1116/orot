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

    let mut dec = V6Decoder::load_from_path(model_path).map_err(|e| format!("load model: {e}"))?;
    if let Ok(pr) = std::env::var("OROT_PURE_PRUNE") {
        if let Ok(r) = pr.parse::<f32>() {
            if r > 0.0 && r < 1.0 {
                let (kb, eb) = dec.prune_key5_inplace(r);
                println!("  [KL-Prune {:.0}%] ko5={:.0}KB, en5={:.0}KB", r * 100.0, kb as f64 / 1024.0, eb as f64 / 1024.0);
            }
        }
    }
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
    let splits_env = std::env::var("OROT_PURE_SPLITS").unwrap_or_else(|_| "x4".to_string());
    let splits_vec: Vec<String> = splits_env.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
    let rows = crate::data::load_bench_v2(&root.join("ml/data/bench_v2"), &splits_vec)?;
    println!("\n=== Keystroke 4-Lane Streaming State Machine (Pure 3-Layer Graph) on {splits_env} (N={}) ===", rows.len());

    let n_threads = std::thread::available_parallelism().map_or(4, usize::from);
    // (label, T, alpha_sw, alpha_ty, alpha_real) — 모든 그래프 계층 가중치 = 1.0!
    for &(label, temp, a_sw, a_ty, a_rl) in &[
        ("pure-T1.5-safe", 1.5f32, 8.0f32, 5.5f32, 16.0f32),
        ("pure-T1.5-bal",  1.5,    7.0,    4.5,    14.0),
        ("pure-T1.3-bal",  1.3,    8.5,    5.0,    16.0),
        ("pure-T1.3-rec",  1.3,    7.5,    4.0,    13.0),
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
                                    alpha_sw: a_sw,
                                    alpha_ty: a_ty,
                                    alpha_real: a_rl,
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
        if label == "pure-S1" {
            println!("  === ALL CleanFP Dump ({c_fp} cases) ===");
            for (r, (p, act)) in rows.iter().zip(&preds) {
                if crate::is_clean_track(&r.track) && !crate::data::is_ok(&r.gold, p) {
                    println!("    [{act:?}] [{}/{:<14}] ({}) {:?} -> {:?} | gold={:?}",
                        r.track, r.cat, r.mode, r.keys, p, r.gold);
                }
            }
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
        if false {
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


/// Stolcke 정보량 가중 프루닝(100% -> 50% -> 25% -> 12%) 압축률 vs x4 성능 벤치마크.
pub fn run_prune_bench(root: &Path, model_path: &Path) -> std::io::Result<()> {
    use std::collections::BTreeMap;
    let rows = crate::data::load_bench_v2(&root.join("ml/data/bench_v2"), &["x4".to_string()])
        .map_err(std::io::Error::other)?;
    println!("=== Stolcke Entropy-Weighted Key5 Pruning on x4 (N={}) ===", rows.len());
    for &ratio in &[1.00f32, 0.50, 0.25, 0.12] {
        let mut dec = V6Decoder::load_from_path(model_path)?;
        let tmp_path = std::env::temp_dir().join(format!("orot_pruned_{}.orot", (ratio * 100.0) as u32));
        let (ko_kb, en_kb) = if ratio < 0.99 {
            let (_, kb, _, eb) = dec.prune_key5_by_entropy(ratio);
            (kb as f64 / 1024.0, eb as f64 / 1024.0)
        } else {
            let (_, kb, _, eb) = dec.prune_key5_by_entropy(1.0);
            (kb as f64 / 1024.0, eb as f64 / 1024.0)
        };
        dec.save_orot3(&tmp_path)?;
        let tot_mb = std::fs::metadata(&tmp_path)?.len() as f64 / (1024.0 * 1024.0);
        let spec = crate::parse_spec(&format!("p{:03}=auto:{}", (ratio * 100.0) as u32, tmp_path.display()))
            .map_err(std::io::Error::other)?;
        let (preds, us, held) = crate::run_engine(&spec, &rows);
        let _ = std::fs::remove_file(&tmp_path);

        let mut tr_ok: BTreeMap<String, usize> = BTreeMap::new();
        let mut tr_tot: BTreeMap<String, usize> = BTreeMap::new();
        let (mut c_fp, mut c_tot, mut k_fp, mut k_tot) = (0usize, 0usize, 0usize, 0usize);
        for (r, p) in rows.iter().zip(&preds) {
            let ok = crate::data::is_ok(&r.gold, p);
            *tr_tot.entry(r.track.clone()).or_default() += 1;
            *tr_ok.entry(r.track.clone()).or_default() += ok as usize;
            if crate::is_clean_track(&r.track) {
                c_tot += 1;
                c_fp += (!ok) as usize;
                if r.track == "guard" && r.cat == "ko_sent" {
                    k_tot += 1;
                    k_fp += (!ok) as usize;
                }
            }
        }
        let tm = 100.0 * tr_tot.iter().map(|(t, &tot)| *tr_ok.get(t).unwrap_or(&0) as f64 / tot as f64).sum::<f64>()
            / tr_tot.len().max(1) as f64;
        let pct = |k: &str| 100.0 * *tr_ok.get(k).unwrap_or(&0) as f64 / (*tr_tot.get(k).unwrap_or(&1) as f64);
        println!(
            "[keep={:3.0}% | model={tot_mb:4.2}MB (ko5={ko_kb:5.0}KB en5={en_kb:3.0}KB)] TM={tm:5.2}% | CFP={:4.2}%({c_fp:2}) koFP={:4.2}% | sw={:5.1}% mx={:5.1}% ty={:5.1}% cd={:5.1}% | {us:4.1}us held={held:.1}%",
            ratio * 100.0,
            100.0 * c_fp as f64 / c_tot.max(1) as f64,
            100.0 * k_fp as f64 / k_tot.max(1) as f64,
            pct("switch"),
            pct("mixed"),
            pct("typo"),
            pct("code"),
        );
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


/// 차세대 자료구조 3종 (PrefixTrie · VarOrderTrie 10-gram · SkipBigram) 정면 벤치마크.
pub fn run_ds_bench(root: &Path, model_path: &Path) -> std::io::Result<()> {
    use orot_ml::hangul::{keys_to_hangul, text_to_keys};
    use orot_ml::v6::ds_lab::{PrefixTrie, VarOrderTrie};

    let _dec = V6Decoder::load_from_path(model_path)?;
    let curated = root.join("ml/data/curated");

    println!("=== [1/3] PrefixTrie (2-piece compound, 해시 OOV 절벽 해소) ===");
    let t0 = Instant::now();
    let ko_trie = PrefixTrie::from_vocab_tsv(&curated.join("ko_vocab.tsv"), 150_000)?;
    println!(
        "  Built KO PrefixTrie: words={}, approx_size={:.2} MB in {:.2}s",
        ko_trie.n_words,
        ko_trie.approx_bytes() as f64 / (1024.0 * 1024.0),
        t0.elapsed().as_secs_f64()
    );
    // 실제 OOV 정상 교착어 vs 비단어 오타 분리력 테스트 (PrefixTrie + sw_alpha 실측 후행어)
    let mut sw_alpha_set: HashMap<String, f32> = HashMap::new();
    if let Ok(raw_sw) = std::fs::read_to_string(root.join("ml/ko_sw_alpha.tsv")) {
        for line in raw_sw.lines() {
            let mut it = line.split('\t');
            if let (Some(w), Some(lp)) = (it.next(), it.next().and_then(|s| s.parse::<f32>().ok())) {
                sw_alpha_set.insert(w.to_string(), lp);
            }
        }
    }
    let trie_split_check = |w: &str| -> Option<(String, String, f32)> {
        if let Some(lp) = ko_trie.compound2_logp(w, 2, 1) {
            return Some((w.to_string(), "vocab+vocab".to_string(), lp));
        }
        // Prefix(ko_vocab >= 2음절) + Suffix(ko_sw_alpha 실측 후행어)
        let chars: Vec<(usize, char)> = w.char_indices().collect();
        for i in 2..chars.len() {
            let pre = &w[..chars[i].0];
            let suf = &w[chars[i].0..];
            if let (Some(lp1), Some(&lp2)) = (ko_trie.get(pre), sw_alpha_set.get(suf)) {
                return Some((pre.to_string(), suf.to_string(), lp1 + lp2));
            }
        }
        None
    };
    let probe_good = ["어텐션이", "어텐션을", "과학기술계에서", "숨어있을", "관람해왔던", "떨어졌었고", "미워한", "강남노안라식"];
    let probe_typo = ["숨어잇을", "개우친", "과햇던", "생각햇는데", "어떻개", "필요하닥고", "무역합니가", "태워먹엇다"];
    let mut good_hit = 0usize;
    let mut typo_hit = 0usize;
    for w in probe_good {
        let iv = ko_trie.get(w).is_some();
        let c2 = trie_split_check(w);
        if iv || c2.is_some() {
            good_hit += 1;
        }
        println!("    [정상] {w:<10} trie_IV={iv:<5} | trie_2piece={c2:?}");
    }
    for w in probe_typo {
        let iv = ko_trie.get(w).is_some();
        let c2 = trie_split_check(w);
        if iv || c2.is_some() {
            typo_hit += 1;
        }
        println!("    [오타] {w:<10} trie_IV={iv:<5} | trie_2piece={c2:?}");
    }
    println!("  => 정상 복구={good_hit}/{}, 오타 통과={typo_hit}/{}", probe_good.len(), probe_typo.len());

    println!("\n=== [2/3] VarOrderTrie (가변 차수 1..=10-gram, ~3 MB 압축 버전) ===");
    let t1 = Instant::now();
    let vmm = VarOrderTrie::build_ko_from_clean(&curated.join("ko_clean.txt"), 500_000, 35)?;
    let (n_nodes, n_nexts, approx_b) = vmm.stats();
    println!(
        "  Built VMM 10-gram (min_cnt=35): nodes={n_nodes}, nexts={n_nexts}, approx_size={:.2} MB in {:.2}s",
        approx_b as f64 / (1024.0 * 1024.0),
        t1.elapsed().as_secs_f64()
    );

    println!("\n=== [3/3] 기존 고정 5-gram (Key5Lm, 1.8 MB) vs VMM 10-gram ({:.2} MB) 정면 대결 ===", approx_b as f64 / (1024.0 * 1024.0));
    let rows = crate::data::load_bench_v2(&root.join("ml/data/bench_v2"), &["x4".to_string()])
        .map_err(std::io::Error::other)?;
    let ctx_rows: Vec<_> = rows
        .iter()
        .filter(|r| r.track == "typo" && (r.cat == "맥락 순서" || r.cat == "맥락 Shift"))
        .collect();

    let mut win_k5_bos = 0usize;
    let mut win_k5_cont = 0usize;
    let mut win_vmm = 0usize;
    let mut win_vmm_3 = 0usize;
    let mut win_k5_3 = 0usize;
    let mut sum_m_k5 = 0.0f64;
    let mut sum_m_vmm = 0.0f64;
    let mut tot = 0usize;

    let t_eval = Instant::now();
    for r in &ctx_rows {
        let obs_ws: Vec<&str> = r.keys.split_whitespace().collect();
        let gold_ws: Vec<&str> = r.gold.split_whitespace().collect();
        if obs_ws.len() < 2 || obs_ws.len() != gold_ws.len() {
            continue;
        }
        let mut target_i = None;
        for i in 0..obs_ws.len() {
            if !gold_ws[i].chars().any(|c| ('가'..='힣').contains(&c)) {
                continue;
            }
            let lit = keys_to_hangul(obs_ws[i]).0;
            if lit != gold_ws[i] {
                target_i = Some(i);
            }
        }
        let Some(ti) = target_i else { continue };
        if ti == 0 {
            continue;
        }
        let lit_k = obs_ws[ti].as_bytes();
        let gold_k_str = text_to_keys(gold_ws[ti]);
        if gold_k_str.is_empty() || !gold_k_str.is_ascii() {
            continue;
        }
        let gold_k = gold_k_str.as_bytes();

        let mut hist: Vec<u8> = vec![b'^'];
        for &gw in &gold_ws[..ti] {
            let k = text_to_keys(gw);
            if !k.is_empty() && k.is_ascii() {
                if hist.len() > 1 {
                    hist.push(b' ');
                }
                hist.extend_from_slice(k.as_bytes());
            }
        }
        hist.push(b' ');

        // A) 기존 고정 5-gram (BOS 리셋 = 1.8 MB)
        let k5_bos_lit = vmm.seq_logp(b"^", lit_k);
        let k5_bos_gold = vmm.seq_logp(b"^", gold_k);
        if k5_bos_gold > k5_bos_lit {
            win_k5_bos += 1;
        }

        // B) 공백 연속 4키 창 (5-gram 시야 제한)
        let h4 = &hist[hist.len().saturating_sub(4)..];
        let k5_lit = vmm.seq_logp(h4, lit_k);
        let k5_gold = vmm.seq_logp(h4, gold_k);
        let m_k5 = (k5_gold - k5_lit) as f64;
        sum_m_k5 += m_k5;
        if m_k5 > 0.0 {
            win_k5_cont += 1;
        }
        if m_k5 > 3.0 {
            win_k5_3 += 1;
        }

        // C) 가변 차수 VMM 10-gram (공백 너머 최대 9키 문맥)
        let v_lit = vmm.seq_logp(&hist, lit_k);
        let v_gold = vmm.seq_logp(&hist, gold_k);
        let m_vmm = (v_gold - v_lit) as f64;
        sum_m_vmm += m_vmm;
        if m_vmm > 0.0 {
            win_vmm += 1;
        }
        if m_vmm > 3.0 {
            win_vmm_3 += 1;
        }
        tot += 1;
    }
    let us_per_case = t_eval.elapsed().as_secs_f64() * 1e6 / tot.max(1) as f64;
    println!("  Evaluated N={tot} real-word context typo pairs ({us_per_case:.1} us/pair):");
    println!("    [A] BOS 리셋 (문맥 X)                : win={:5.1}% ({win_k5_bos}/{tot})", 100.0 * win_k5_bos as f64 / tot as f64);
    println!("    [B] 공백 연속 5-gram (4키 창)        : win={:5.1}% ({win_k5_cont}/{tot}) | margin>3nat={:5.1}% | avg_margin={:+.2} nat",
        100.0 * win_k5_cont as f64 / tot as f64, 100.0 * win_k5_3 as f64 / tot as f64, sum_m_k5 / tot as f64);
    println!("    [C] VMM 10-gram (공백 너머 9키 창)   : win={:5.1}% ({win_vmm}/{tot}) | margin>3nat={:5.1}% | avg_margin={:+.2} nat",
        100.0 * win_vmm as f64 / tot as f64, 100.0 * win_vmm_3 as f64 / tot as f64, sum_m_vmm / tot as f64);
    Ok(())
}


/// 정방향 5-gram + 역방향 5-gram (Bidirectional Key5Lm) 어절 내부 & 보류(오른쪽 문맥) 정면 벤치마크.
pub fn run_bidir_bench(root: &Path, _model_path: &Path) -> std::io::Result<()> {
    use orot_ml::hangul::{keys_to_hangul, text_to_keys};
    use orot_ml::v6::{pack_key5_gram, Key5Lm};
    use std::io::{BufRead, BufReader};

    let t0 = Instant::now();
    let curated = root.join("ml/data/curated/ko_clean.txt");
    println!("=== Building Forward + Reverse Key5Lm from ko_clean.txt ===");

    let mut fwd_map: HashMap<u32, u32> = HashMap::with_capacity(1_500_000);
    let mut rev_map: HashMap<u32, u32> = HashMap::with_capacity(1_500_000);
    let count_seq = |seq: &[u8], wt: u32, map: &mut HashMap<u32, u32>| {
        for i in 4..seq.len() {
            for k in 1..=5 {
                let g = pack_key5_gram(&seq[i + 1 - k..=i]);
                *map.entry(g).or_insert(0) += wt;
            }
        }
    };

    let f = std::fs::File::open(&curated)?;
    let mut raw_seq: Vec<u8> = Vec::with_capacity(256);
    let mut seq_buf: Vec<u8> = Vec::with_capacity(264);
    for (idx, line) in BufReader::new(f).lines().enumerate() {
        if idx >= 800_000 {
            break;
        }
        let line = line?;
        let (wt, sent) = match line.split_once('\t') {
            Some((ws, rest)) => (ws.parse::<u32>().unwrap_or(1), rest),
            None => (1u32, line.as_str()),
        };
        raw_seq.clear();
        for raw_tok in sent.split_whitespace() {
            let tok = raw_tok.trim_matches(|c: char| !('가'..='힣').contains(&c));
            if tok.is_empty() || tok.chars().count() > 12 {
                continue;
            }
            let k = text_to_keys(tok);
            if k.is_empty() || !k.is_ascii() {
                continue;
            }
            if !raw_seq.is_empty() {
                raw_seq.push(b' ');
            }
            raw_seq.extend_from_slice(k.as_bytes());
        }
        if raw_seq.len() < 3 {
            continue;
        }
        // 정방향: ^^^^ + raw_seq + $
        seq_buf.clear();
        seq_buf.extend_from_slice(b"^^^^");
        seq_buf.extend_from_slice(&raw_seq);
        seq_buf.push(b'$');
        count_seq(&seq_buf, wt, &mut fwd_map);

        // 역방향: ^^^^ + reverse(raw_seq) + $
        seq_buf.clear();
        seq_buf.extend_from_slice(b"^^^^");
        seq_buf.extend(raw_seq.iter().rev().copied());
        seq_buf.push(b'$');
        count_seq(&seq_buf, wt, &mut rev_map);
    }

    let prune = |m: HashMap<u32, u32>, lim: usize| -> Vec<(u32, f32)> {
        let mut lo = Vec::new();
        let mut hi = Vec::new();
        for (g, c) in m {
            if g >> 12 == 0 {
                lo.push((g, c as f32));
            } else if c >= 3 {
                hi.push((g, c));
            }
        }
        if hi.len() > lim {
            hi.select_nth_unstable_by(lim, |a, b| b.1.cmp(&a.1));
            hi.truncate(lim);
        }
        lo.extend(hi.into_iter().map(|(g, c)| (g, c as f32)));
        lo
    };

    let fwd_lm = Key5Lm::build_public(prune(fwd_map, 750_000), 38.0);
    let rev_lm = Key5Lm::build_public(prune(rev_map, 750_000), 38.0);
    println!("  Built fwd_lm + rev_lm (750k 3..5-grams each) in {:.1}s", t0.elapsed().as_secs_f64());

    let score_fwd = |lm: &Key5Lm, left_keys: Option<&[u8]>, word_keys: &[u8]| -> f32 {
        let mut ctx = [b'^'; 4];
        if let Some(lk) = left_keys {
            for &b in &lk[lk.len().saturating_sub(3)..] {
                ctx = [ctx[1], ctx[2], ctx[3], b];
            }
            ctx = [ctx[1], ctx[2], ctx[3], b' '];
        }
        let mut s = 0.0f32;
        for &b in word_keys {
            s += lm.logp_with_ctx(b, ctx);
            ctx = [ctx[1], ctx[2], ctx[3], b];
        }
        s + lm.word_end_with_ctx(ctx)
    };

    let score_rev = |lm: &Key5Lm, right_keys: Option<&[u8]>, word_keys: &[u8]| -> f32 {
        let mut ctx = [b'^'; 4];
        if let Some(rk) = right_keys {
            // 역방향 문맥: 오른쪽 어절의 앞 3키를 거꾸로 + 공백
            let take = rk.len().min(3);
            for &b in rk[..take].iter().rev() {
                ctx = [ctx[1], ctx[2], ctx[3], b];
            }
            ctx = [ctx[1], ctx[2], ctx[3], b' '];
        }
        let mut s = 0.0f32;
        for &b in word_keys.iter().rev() {
            s += lm.logp_with_ctx(b, ctx);
            ctx = [ctx[1], ctx[2], ctx[3], b];
        }
        s + lm.word_end_with_ctx(ctx)
    };

    let rows = crate::data::load_bench_v2(&root.join("ml/data/bench_v2"), &["x4".to_string()])
        .map_err(std::io::Error::other)?;

    for &(cat_name, require_right) in &[
        ("밀린 Shift", false),
        ("맥락 순서", false),
        ("맥락 Shift", false),
        ("ALL_WITH_RIGHT_CTX", true),
    ] {
        let mut tot = 0usize;
        let (mut w_fwd, mut w_rev, mut w_bi) = (0usize, 0usize, 0usize);
        let (mut w_fwd3, mut w_bi3) = (0usize, 0usize);
        let (mut m_fwd, mut m_rev, mut m_bi) = (0.0f64, 0.0f64, 0.0f64);

        for r in &rows {
            if r.track != "typo" && r.track != "hard" {
                continue;
            }
            if !require_right && r.cat != cat_name {
                continue;
            }
            let obs_ws: Vec<&str> = r.keys.split_whitespace().collect();
            let gold_ws: Vec<&str> = r.gold.split_whitespace().collect();
            if obs_ws.len() != gold_ws.len() {
                continue;
            }
            for i in 0..obs_ws.len() {
                let lit = keys_to_hangul(obs_ws[i]).0;
                if lit == gold_ws[i] {
                    continue;
                }
                if require_right && i + 1 >= obs_ws.len() {
                    continue;
                }
                let lk = if i > 0 {
                    let s = text_to_keys(gold_ws[i - 1]);
                    if !s.is_empty() && s.is_ascii() { Some(s) } else { None }
                } else {
                    None
                };
                let rk = if i + 1 < gold_ws.len() {
                    let s = text_to_keys(gold_ws[i + 1]);
                    if !s.is_empty() && s.is_ascii() { Some(s) } else { None }
                } else {
                    None
                };
                let gk = text_to_keys(gold_ws[i]);
                if gk.is_empty() || !gk.is_ascii() || !obs_ws[i].is_ascii() {
                    continue;
                }
                let df = (score_fwd(&fwd_lm, lk.as_deref().map(|s| s.as_bytes()), gk.as_bytes())
                    - score_fwd(&fwd_lm, lk.as_deref().map(|s| s.as_bytes()), obs_ws[i].as_bytes())) as f64;
                let dr = (score_rev(&rev_lm, rk.as_deref().map(|s| s.as_bytes()), gk.as_bytes())
                    - score_rev(&rev_lm, rk.as_deref().map(|s| s.as_bytes()), obs_ws[i].as_bytes())) as f64;
                let db = 0.5 * (df + dr);
                m_fwd += df;
                m_rev += dr;
                m_bi += db;
                if df > 0.0 { w_fwd += 1; }
                if dr > 0.0 { w_rev += 1; }
                if db > 0.0 { w_bi += 1; }
                if df > 3.0 { w_fwd3 += 1; }
                if db > 3.0 { w_bi3 += 1; }
                tot += 1;
            }
        }
        if tot > 0 {
            println!(
                "\n=== [{cat_name}] N={tot} ===\n  정방향 단독 (Fwd)        : win={:5.1}% ({w_fwd}/{tot}) | >3nat={:5.1}% | avg={:+.2} nat\n  역방향 단독 (Rev)        : win={:5.1}% ({w_rev}/{tot}) | avg={:+.2} nat\n  양방향 결합 0.5(Fwd+Rev) : win={:5.1}% ({w_bi}/{tot}) | >3nat={:5.1}% | avg={:+.2} nat",
                100.0 * w_fwd as f64 / tot as f64,
                100.0 * w_fwd3 as f64 / tot as f64,
                m_fwd / tot as f64,
                100.0 * w_rev as f64 / tot as f64,
                m_rev / tot as f64,
                100.0 * w_bi as f64 / tot as f64,
                100.0 * w_bi3 as f64 / tot as f64,
                m_bi / tot as f64,
            );
        }
    }
    Ok(())
}


/// 순수 그래프 이론 3종 벤치마크 (`graph-bench`):
///   1) Bisimulation 수평 노드 병합 vs KL 수직 프루닝 (압축률 · Perplexity · 오타 판별)
///   2) 단일 그래프 양방향 Belief Propagation (0바이트 추가, 뒤→앞 메시지 전파)
///   3) Unitig 경로 축약 슈퍼 엣지 3-gram (6~8키 문맥, 초경량)
pub fn run_graph_bench(root: &Path, model_path: &Path) -> std::io::Result<()> {
    use orot_ml::hangul::{keys_to_hangul, text_to_keys};
    use orot_ml::v6::ds_lab::{BisimGraph, UnitigGraph};
    use orot_ml::v6::Key5Lm;

    let t0 = Instant::now();
    let dec = V6Decoder::load_from_path(model_path).map_err(std::io::Error::other)?;
    let ko_lm = dec.ko_key5();
    let rows = crate::data::load_bench_v2(&root.join("ml/data/bench_v2"), &["x4".to_string()])
        .map_err(std::io::Error::other)?;

    // x4에서 한국어 오타 쌍 (cat, left_keys, gold_keys, obs_keys, right_keys) 추출
    struct Case {
        cat: String,
        lk: Option<Vec<u8>>,
        gk: Vec<u8>,
        ok: Vec<u8>,
        rk: Option<Vec<u8>>,
    }
    let mut cases: Vec<Case> = Vec::new();
    let mut clean_ko_seqs: Vec<Vec<u8>> = Vec::new();

    for r in &rows {
        if r.gold.chars().any(|c| ('가'..='힣').contains(&c)) && (r.track == "clean" || r.track == "guard" || r.track == "switch") {
            let mut seq = Vec::new();
            for w in r.gold.split_whitespace() {
                let ko: String = w.chars().filter(|c| ('가'..='힣').contains(c)).collect();
                if ko.is_empty() { continue; }
                let k = text_to_keys(&ko);
                if k.is_empty() || !k.is_ascii() { continue; }
                if !seq.is_empty() { seq.push(b' '); }
                seq.extend_from_slice(k.as_bytes());
            }
            if seq.len() >= 10 && clean_ko_seqs.len() < 800 {
                clean_ko_seqs.push(seq);
            }
        }
        if r.track != "typo" && r.track != "hard" {
            continue;
        }
        let obs_ws: Vec<&str> = r.keys.split_whitespace().collect();
        let gold_ws: Vec<&str> = r.gold.split_whitespace().collect();
        if obs_ws.len() != gold_ws.len() {
            continue;
        }
        for i in 0..obs_ws.len() {
            if !gold_ws[i].chars().any(|c| ('가'..='힣').contains(&c)) {
                continue;
            }
            let lit = keys_to_hangul(obs_ws[i]).0;
            if lit == gold_ws[i] {
                continue;
            }
            let gk = text_to_keys(gold_ws[i]);
            if gk.is_empty() || !gk.is_ascii() || !obs_ws[i].is_ascii() {
                continue;
            }
            let lk = if i > 0 {
                let s = text_to_keys(gold_ws[i - 1]);
                if !s.is_empty() && s.is_ascii() { Some(s.into_bytes()) } else { None }
            } else {
                None
            };
            let rk = if i + 1 < gold_ws.len() {
                let s = text_to_keys(gold_ws[i + 1]);
                if !s.is_empty() && s.is_ascii() { Some(s.into_bytes()) } else { None }
            } else {
                None
            };
            cases.push(Case {
                cat: r.cat.clone(),
                lk,
                gk: gk.into_bytes(),
                ok: obs_ws[i].as_bytes().to_vec(),
                rk,
            });
        }
    }

    let score_fwd_lm = |lm: &Key5Lm, lk: Option<&[u8]>, wk: &[u8]| -> f32 {
        let mut ctx = [b'^'; 4];
        if let Some(l) = lk {
            for &b in &l[l.len().saturating_sub(3)..] {
                ctx = [ctx[1], ctx[2], ctx[3], b];
            }
            ctx = [ctx[1], ctx[2], ctx[3], b' '];
        }
        let mut s = 0.0f32;
        for &b in wk {
            s += lm.logp_with_ctx(b, ctx);
            ctx = [ctx[1], ctx[2], ctx[3], b];
        }
        s + lm.word_end_with_ctx(ctx)
    };

    // 단일 그래프 양방향 Belief Propagation: cand 끝 상태 -> ' ' -> next[0..4] (0바이트 추가!)
    let score_bp_lm = |lm: &Key5Lm, lk: Option<&[u8]>, wk: &[u8], rk: Option<&[u8]>| -> f32 {
        let mut ctx = [b'^'; 4];
        if let Some(l) = lk {
            for &b in &l[l.len().saturating_sub(3)..] {
                ctx = [ctx[1], ctx[2], ctx[3], b];
            }
            ctx = [ctx[1], ctx[2], ctx[3], b' '];
        }
        let mut s = 0.0f32;
        for &b in wk {
            s += lm.logp_with_ctx(b, ctx);
            ctx = [ctx[1], ctx[2], ctx[3], b];
        }
        if let Some(r) = rk {
            // 뒤 어절로 넘어가는 공백 간선 + 뒤 어절 앞 4키의 역방향 메시지 전파
            s += lm.logp_with_ctx(b' ', ctx);
            ctx = [ctx[1], ctx[2], ctx[3], b' '];
            for &b in &r[..r.len().min(4)] {
                s += lm.logp_with_ctx(b, ctx);
                ctx = [ctx[1], ctx[2], ctx[3], b];
            }
        } else {
            s += lm.word_end_with_ctx(ctx);
        }
        s
    };

    let score_bisim = |bg: &BisimGraph, lk: Option<&[u8]>, wk: &[u8]| -> f32 {
        let mut ctx = [b'^'; 4];
        if let Some(l) = lk {
            for &b in &l[l.len().saturating_sub(3)..] {
                ctx = [ctx[1], ctx[2], ctx[3], b];
            }
            ctx = [ctx[1], ctx[2], ctx[3], b' '];
        }
        let mut s = 0.0f32;
        for &b in wk {
            s += bg.logp_with_ctx(ko_lm, b, ctx);
            ctx = [ctx[1], ctx[2], ctx[3], b];
        }
        s + bg.logp_with_ctx(ko_lm, b'$', ctx)
    };

    let bpk_key5 = |lm: &Key5Lm| -> f64 {
        let (mut nll, mut n) = (0.0f64, 0usize);
        for seq in &clean_ko_seqs {
            let mut ctx = [b'^'; 4];
            for &b in seq {
                nll -= lm.logp_with_ctx(b, ctx) as f64;
                ctx = [ctx[1], ctx[2], ctx[3], b];
                n += 1;
            }
        }
        (nll / n.max(1) as f64) / std::f64::consts::LN_2
    };

    let bpk_bisim = |bg: &BisimGraph| -> f64 {
        let (mut nll, mut n) = (0.0f64, 0usize);
        for seq in &clean_ko_seqs {
            let mut ctx = [b'^'; 4];
            for &b in seq {
                nll -= bg.logp_with_ctx(ko_lm, b, ctx) as f64;
                ctx = [ctx[1], ctx[2], ctx[3], b];
                n += 1;
            }
        }
        (nll / n.max(1) as f64) / std::f64::consts::LN_2
    };

    println!("\n======================================================================");
    println!("  [실험 1] 그래프 상태 병합(Bisimulation) vs 수직 프루닝(KL Contraction)");
    println!("  평가: x4 오타 판별 N={} + 깨끗한 한국어 {}문장 Bits/Key", cases.len(), clean_ko_seqs.len());
    println!("======================================================================");
    println!("{:<28} | {:>9} | {:>9} | {:>8} | {:>7} | {:>7} | {:>7}",
        "그래프 변형", "노드수", "간선수", "크기KB", "Bits/Key", "오타승률", "평균Δnat");

    let eval_k5 = |label: &str, lm: &Key5Lm, nodes: usize, edges: usize, bytes: usize| {
        let bpk = bpk_key5(lm);
        let (mut win, mut sum_d) = (0usize, 0.0f64);
        for c in &cases {
            let d = (score_fwd_lm(lm, c.lk.as_deref(), &c.gk) - score_fwd_lm(lm, c.lk.as_deref(), &c.ok)) as f64;
            if d > 0.0 { win += 1; }
            sum_d += d;
        }
        println!("{:<28} | {:>9} | {:>9} | {:>7.0}K | {:>8.3} | {:>6.2}% | {:>+7.2}",
            label, nodes, edges, bytes as f64 / 1024.0, bpk,
            100.0 * win as f64 / cases.len().max(1) as f64, sum_d / cases.len().max(1) as f64);
    };

    let bg0 = BisimGraph::from_key5(ko_lm, 0.0);
    eval_k5("원본 De Bruijn 5-gram (100%)", ko_lm, bg0.orig_nodes, bg0.orig_edges, bg0.orig_edges * 4);
    for &ratio in &[0.50f32, 0.25f32] {
        let (pruned, _, bytes) = ko_lm.prune_by_entropy(ratio);
        let bgp = BisimGraph::from_key5(&pruned, 0.0);
        eval_k5(&format!("수직 KL 프루닝 ({:.0}%)", ratio * 100.0), &pruned, bgp.orig_nodes, bgp.orig_edges, bytes);
    }
    for &tau in &[0.05f32, 0.15f32, 0.30f32] {
        let bg = BisimGraph::from_key5(ko_lm, tau);
        let bpk = bpk_bisim(&bg);
        let (mut win, mut sum_d) = (0usize, 0.0f64);
        for c in &cases {
            let d = (score_bisim(&bg, c.lk.as_deref(), &c.gk) - score_bisim(&bg, c.lk.as_deref(), &c.ok)) as f64;
            if d > 0.0 { win += 1; }
            sum_d += d;
        }
        println!("{:<28} | {:>9} | {:>9} | {:>7.0}K | {:>8.3} | {:>6.2}% | {:>+7.2}",
            format!("수평 Bisim 병합 (JSD≤{:.2})", tau),
            bg.merged_nodes, bg.merged_edges, bg.approx_bytes() as f64 / 1024.0, bpk,
            100.0 * win as f64 / cases.len().max(1) as f64, sum_d / cases.len().max(1) as f64);
    }

    println!("\n======================================================================");
    println!("  [실험 2 & 3] 단일 그래프 양방향 BP (+0B) & Unitig 슈퍼엣지 3-gram");
    println!("======================================================================");
    let unitig = UnitigGraph::build_from_corpus(&root.join("ml/data/curated/ko_clean.txt"), 250_000, 512, 120_000)?;
    let (nm, nb, nt, u_bytes) = unitig.stats();
    // 평균 압축률(슈퍼 노드당 키 수) 측정
    let (mut tot_k, mut tot_n) = (0usize, 0usize);
    let mut tmp = Vec::new();
    for seq in &clean_ko_seqs {
        tmp.clear();
        unitig.encode_into(seq, &mut tmp);
        tot_k += seq.len();
        tot_n += tmp.len();
    }
    println!(
        "  UnitigGraph 빌드 완료: motifs={nm}, 2g={nb}, 3g={nt}, 추정크기={:.0} KB | 평균 {:.2}키/슈퍼노드 (3-gram 유효창 ≈ {:.1}키)",
        u_bytes as f64 / 1024.0,
        tot_k as f64 / tot_n.max(1) as f64,
        3.0 * tot_k as f64 / tot_n.max(1) as f64
    );

    for &(cat_name, req_right) in &[
        ("밀린 Shift", false),
        ("맥락 순서", false),
        ("맥락 Shift", false),
        ("ALL_WITH_RIGHT_CTX", true),
    ] {
        let mut tot = 0usize;
        let (mut w_fwd, mut w_bp, mut w_uni, mut w_hyb) = (0usize, 0usize, 0usize, 0usize);
        let (mut w_fwd3, mut w_bp3, mut w_hyb3) = (0usize, 0usize, 0usize);
        let (mut m_fwd, mut m_bp, mut m_uni, mut m_hyb) = (0.0f64, 0.0f64, 0.0f64, 0.0f64);
        for c in &cases {
            if !req_right && c.cat != cat_name { continue; }
            if req_right && c.rk.is_none() { continue; }
            let df = (score_fwd_lm(ko_lm, c.lk.as_deref(), &c.gk) - score_fwd_lm(ko_lm, c.lk.as_deref(), &c.ok)) as f64;
            let dbp = (score_bp_lm(ko_lm, c.lk.as_deref(), &c.gk, c.rk.as_deref())
                - score_bp_lm(ko_lm, c.lk.as_deref(), &c.ok, c.rk.as_deref())) as f64;
            let du = (unitig.score_span(c.lk.as_deref(), &c.gk, c.rk.as_deref())
                - unitig.score_span(c.lk.as_deref(), &c.ok, c.rk.as_deref())) as f64;
            let dh = 0.7 * dbp + 0.3 * du;
            if df > 0.0 { w_fwd += 1; }
            if dbp > 0.0 { w_bp += 1; }
            if du > 0.0 { w_uni += 1; }
            if dh > 0.0 { w_hyb += 1; }
            if df > 3.0 { w_fwd3 += 1; }
            if dbp > 3.0 { w_bp3 += 1; }
            if dh > 3.0 { w_hyb3 += 1; }
            m_fwd += df; m_bp += dbp; m_uni += du; m_hyb += dh;
            tot += 1;
        }
        if tot > 0 {
            println!("\n  --- [{cat_name}] N={tot} ---");
            println!("    1) 정방향 5-gram 단독            : win={:5.1}% | >3nat={:5.1}% | avg={:+.2} nat",
                100.0 * w_fwd as f64 / tot as f64, 100.0 * w_fwd3 as f64 / tot as f64, m_fwd / tot as f64);
            println!("    2) 단일 그래프 양방향 BP (+0B)    : win={:5.1}% | >3nat={:5.1}% | avg={:+.2} nat",
                100.0 * w_bp as f64 / tot as f64, 100.0 * w_bp3 as f64 / tot as f64, m_bp / tot as f64);
            println!("    3) Unitig 슈퍼엣지 3-gram 단독    : win={:5.1}% |              | avg={:+.2} nat",
                100.0 * w_uni as f64 / tot as f64, m_uni / tot as f64);
            println!("    4) 단일 BP + Unitig 결합 (0.7/0.3): win={:5.1}% | >3nat={:5.1}% | avg={:+.2} nat",
                100.0 * w_hyb as f64 / tot as f64, 100.0 * w_hyb3 as f64 / tot as f64, m_hyb / tot as f64);
        }
    }
    println!("\nDone in {:.1}s", t0.elapsed().as_secs_f64());

    // [실험 4] 앞 단어 브릿지 그래프 (BridgeGraph: prev_tail -> cur_head / cur_word)
    println!("\n======================================================================");
    println!("  [실험 4] 앞 단어 브릿지 그래프 (BridgeGraph: tail(prev) -> head/word(cur))");
    println!("======================================================================");
    let t_bg = Instant::now();
    let bridge = orot_ml::v6::ds_lab::BridgeGraph::build_from_corpus(
        &root.join("ml/data/curated/ko_clean.txt"),
        300_000,
    )?;
    let (nw, ntw, nth, b_bytes) = bridge.stats();
    println!(
        "  BridgeGraph 빌드 완료 ({:.1}s): ww={nw}, tw={ntw}, th={nth}, 추정크기={:.0} KB",
        t_bg.elapsed().as_secs_f64(),
        b_bytes as f64 / 1024.0
    );

    for cat_name in ["맥락 순서", "맥락 Shift"] {
        let mut tot = 0usize;
        let (mut w_k5, mut w_br, mut w_comb) = (0usize, 0usize, 0usize);
        let (mut w_k5_3, mut w_comb_3) = (0usize, 0usize);
        let (mut m_k5, mut m_br, mut m_comb) = (0.0f64, 0.0f64, 0.0f64);
        for r in &rows {
            if r.cat != cat_name { continue; }
            let obs_ws: Vec<&str> = r.keys.split_whitespace().collect();
            let gold_ws: Vec<&str> = r.gold.split_whitespace().collect();
            if obs_ws.len() != gold_ws.len() || obs_ws.len() < 2 { continue; }
            for i in 1..obs_ws.len() {
                if !gold_ws[i].chars().any(|c| ('가'..='힣').contains(&c)) { continue; }
                let lit = keys_to_hangul(obs_ws[i]).0;
                if lit == gold_ws[i] { continue; }
                let prev = gold_ws[i - 1];
                let gk = text_to_keys(gold_ws[i]);
                let lk = text_to_keys(prev);
                if gk.is_empty() || !gk.is_ascii() || !obs_ws[i].is_ascii() { continue; }
                let lk_opt = if !lk.is_empty() && lk.is_ascii() { Some(lk.as_bytes()) } else { None };
                let d_k5 = (score_fwd_lm(ko_lm, lk_opt, gk.as_bytes())
                    - score_fwd_lm(ko_lm, lk_opt, obs_ws[i].as_bytes())) as f64;
                let d_br = (bridge.delta(prev, gold_ws[i]) - bridge.delta(prev, &lit)) as f64;
                let d_comb = d_k5 + d_br;
                if d_k5 > 0.0 { w_k5 += 1; }
                if d_br > 0.0 { w_br += 1; }
                if d_comb > 0.0 { w_comb += 1; }
                if d_k5 > 3.0 { w_k5_3 += 1; }
                if d_comb > 3.0 { w_comb_3 += 1; }
                m_k5 += d_k5; m_br += d_br; m_comb += d_comb;
                tot += 1;
            }
        }
        if tot > 0 {
            println!("\n  --- [{cat_name}] N={tot} ---");
            println!("    1) 정방향 5-gram 단독        : win={:5.1}% | >3nat={:5.1}% | avg={:+.2} nat",
                100.0 * w_k5 as f64 / tot as f64, 100.0 * w_k5_3 as f64 / tot as f64, m_k5 / tot as f64);
            println!("    2) BridgeGraph 단독 (앞 단어): win={:5.1}% |              | avg={:+.2} nat",
                100.0 * w_br as f64 / tot as f64, m_br / tot as f64);
            println!("    3) 5-gram + BridgeGraph 결합 : win={:5.1}% | >3nat={:5.1}% | avg={:+.2} nat",
                100.0 * w_comb as f64 / tot as f64, 100.0 * w_comb_3 as f64 / tot as f64, m_comb / tot as f64);
        }
    }
    Ok(())
}

/// 차기 순수 3-계층 그래프 언어팩(`models/packs_graph/{ko,en,ja,zh}.opack`)을 빌드한다.
/// - `ko.opack`: KL-50% 5-gram + `OPACK_EXTRA(GRPH1: UNTG + BRDG + PCHN + SWAL)` + `DecodeMode::PureGraph`
/// - `en.opack`: KL-50% 5-gram + `OPACK_EXTRA(GRPH1: UNTG + PCHN)`
/// - `ja.opack`, `zh.opack`: 기존 다국어 팩을 함께 배치해 4개 언어 즉시 스왑 가능!
pub fn run_build_graph_packs(root: &Path, src_model: &Path, curated_dir: &Path, out_dir: &Path) -> Result<(), Box<dyn std::error::Error>> {
    use orot_ml::hangul::text_to_keys;
    use orot_ml::key_channel::{key_idx, Hand, NUM_KEYS};
    use orot_ml::v6::ds_lab::{BridgeGraph, UnitigGraph};
    use orot_ml::v6::pure_stream::{shift_changes_char_ko, PureChannel};
    use orot_ml::v6::DecodeMode;

    let t0 = Instant::now();
    std::fs::create_dir_all(out_dir)?;

    // 1) 물리 채널 구축 (train.jsonl)
    let mut key_cnt = [0.0f64; NUM_KEYS];
    let mut sub_cnt = vec![0.0f64; NUM_KEYS * NUM_KEYS];
    let mut bigram_cnt = vec![0.0f64; NUM_KEYS * NUM_KEYS];
    let mut trans_cnt = vec![0.0f64; NUM_KEYS * NUM_KEYS];
    let mut dup_cnt = [0.0f64; NUM_KEYS];
    let mut shift_cnt = [0.0f64; 32];
    for s in load_splits_jsonl(&root.join("ml/data/splits/train.jsonl"))? {
        for tok in s.cor_sentence.split_whitespace() {
            let ck = text_to_keys(tok);
            let bytes = ck.as_bytes();
            let (mut po, mut pt) = (false, false);
            for i in 0..bytes.len() {
                let sh = bytes[i].is_ascii_uppercase();
                let nt = i + 1 < bytes.len() && bytes[i + 1].is_ascii_uppercase();
                if shift_changes_char_ko(bytes[i]) {
                    shift_cnt[PureChannel::shift_idx(po, pt, sh, nt, sh)] += 1.0;
                }
                po = sh; pt = sh;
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
            let (ek, ck) = (text_to_keys(e), text_to_keys(c));
            let (eb, cb) = (ek.as_bytes(), ck.as_bytes());
            if eb.len() == cb.len() && eb != cb && eb.len() >= 2 {
                let (mut po, mut pt) = (false, false);
                for i in 0..eb.len() {
                    let (osh, tsh) = (eb[i].is_ascii_uppercase(), cb[i].is_ascii_uppercase());
                    let nt = i + 1 < cb.len() && cb[i + 1].is_ascii_uppercase();
                    if shift_changes_char_ko(cb[i]) && eb[i].eq_ignore_ascii_case(&cb[i]) && osh != tsh {
                        shift_cnt[PureChannel::shift_idx(po, pt, tsh, nt, osh)] += 1.0;
                    }
                    po = osh; pt = tsh;
                }
                let diffs: Vec<usize> = (0..eb.len()).filter(|&i| eb[i] != cb[i]).collect();
                if diffs.len() == 1 && !eb[diffs[0]].eq_ignore_ascii_case(&cb[diffs[0]]) {
                    if let (Some(a), Some(b)) = (key_idx(cb[diffs[0]] as char), key_idx(eb[diffs[0]] as char)) {
                        if a != b { sub_cnt[a * NUM_KEYS + b] += 1.0; }
                    }
                } else if diffs.len() == 2 && diffs[1] == diffs[0] + 1 {
                    let i = diffs[0];
                    if eb[i] == cb[i + 1] && eb[i + 1] == cb[i] {
                        if let (Some(a), Some(b)) = (key_idx(cb[i] as char), key_idx(cb[i + 1] as char)) {
                            if a != b { trans_cnt[a * NUM_KEYS + b] += 1.0; }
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
                            if let Some(a) = key_idx(eb[i] as char) { dup_cnt[a] += 1.0; }
                            break;
                        }
                    }
                }
            }
        }
    }
    let ko_ch = PureChannel::from_counts(&key_cnt, &sub_cnt, &bigram_cnt, &trans_cnt, &dup_cnt, &shift_cnt, Hand::Ambi, 0.05);
    let en_ch = PureChannel::english_prior();

    // 2) ko/en Unitig + ko Bridge + sw_alpha 구축
    println!("  Building KO/EN UnitigGraph + KO BridgeGraph from {} ...", curated_dir.display());
    let ko_unitig = UnitigGraph::build_from_corpus(&curated_dir.join("ko_clean.txt"), 250_000, 512, 120_000)?;
    let en_unitig = UnitigGraph::build_from_en_corpus(&curated_dir.join("en_clean.txt"), 1_000_000, 512, 100_000)?;
    let ko_bridge = BridgeGraph::build_from_corpus(&curated_dir.join("ko_clean.txt"), 350_000)?;
    let mut sw_alpha: orot_ml::lang_pack::FastMap<String, f32> = Default::default();
    if let Ok(raw_sw) = std::fs::read_to_string(root.join("ml/ko_sw_alpha.tsv")) {
        for line in raw_sw.lines() {
            let mut it = line.split('\t');
            if let (Some(w), Some(lp)) = (it.next(), it.next().and_then(|s| s.parse::<f32>().ok())) {
                sw_alpha.insert(w.to_string(), lp);
            }
        }
    }

    // 3) KL-50% 프루닝 + 정제 어휘 보강(en_vocab/ko_vocab 확장 + ko_vocab Shift 오타 제거) + PureGraph 모드 설정
    let mut dec = V6Decoder::load_from_path(src_model)?;
    if let Ok(en_raw) = std::fs::read_to_string(curated_dir.join("en_vocab.tsv")) {
        let mut extra_en: Vec<(String, f32)> = Vec::new();
        for line in en_raw.lines() {
            let mut it = line.split('\t');
            let Some(w) = it.next() else { continue };
            let _cnt = it.next();
            let Some(lp) = it.next().and_then(|s| s.parse::<f32>().ok()) else { continue };
            if w.len() >= 3 && w.bytes().all(|b| b.is_ascii_lowercase()) {
                extra_en.push((w.to_string(), lp.min(-11.5)));
            }
        }
        let added = dec.merge_en_vocab_entries(&extra_en)?;
        println!("  Merged +{added} clean EN vocab entries from {}", curated_dir.display());
    }
    let mut ko_shift_typos_owned: Vec<String> = Vec::new();
    if let Ok(raw_typos) = std::fs::read_to_string(curated_dir.join("removed_ko_typos.txt")) {
        for line in raw_typos.lines() {
            let w = line.trim();
            if !w.is_empty() {
                ko_shift_typos_owned.push(w.to_string());
            }
        }
    }
    let ko_shift_refs: Vec<&str> = ko_shift_typos_owned.iter().map(|s| s.as_str()).collect();
    let rm_ko = dec.remove_ko_vocab_words(&ko_shift_refs)?;
    println!("  Removed {rm_ko} contaminated KO shift-drop typos from ko_vocab (checked {})", ko_shift_refs.len());
    let (ko5_b, en5_b) = dec.prune_key5_inplace(0.50);
    dec.set_pure_graph_tables(Some(ko_unitig), Some(en_unitig), Some(ko_bridge), Some(ko_ch), Some(en_ch), Some(sw_alpha));
    dec.set_decode_mode(DecodeMode::PureGraph);
    let (ko_p, en_p) = dec.save_opacks(out_dir)?;

    // 4) 다국어 팩(ja.opack, zh.opack) 링크/복사로 4개 언어 완비
    for extra in ["ja.opack", "zh.opack"] {
        let src_extra = root.join("models/packs").join(extra);
        let dst_extra = out_dir.join(extra);
        if src_extra.exists() && !dst_extra.exists() {
            std::fs::copy(&src_extra, &dst_extra)?;
        }
    }

    // 5) 제로카피 재로드 & 다국어(ko/en/ja/zh) 스왑 스모크 테스트
    let t_load = Instant::now();
    let mut reloaded = V6Decoder::from_pack_dir(out_dir)?;
    let load_ms = t_load.elapsed().as_secs_f64() * 1000.0;
    reloaded.set_ja_options(true, true, true);
    reloaded.set_zh_options(true, true);
    let packs: Vec<&str> = reloaded.active_packs().iter().map(|p| p.lang_id.as_str()).collect();
    println!(
        "Built PureGraph packs in {:.1}s -> {} ({:.2} MB, ko5={:.0}KB) + {} ({:.2} MB, en5={:.0}KB)",
        t0.elapsed().as_secs_f64(),
        ko_p.display(),
        std::fs::metadata(&ko_p)?.len() as f64 / 1048576.0,
        ko5_b as f64 / 1024.0,
        en_p.display(),
        std::fs::metadata(&en_p)?.len() as f64 / 1048576.0,
        en5_b as f64 / 1024.0,
    );
    println!(
        "Reloaded in {:.1} ms | mode={:?} | has_pure_graph={} | active_packs={:?}",
        load_ms,
        reloaded.decode_mode,
        reloaded.has_pure_graph_pack(),
        packs
    );
    Ok(())
}


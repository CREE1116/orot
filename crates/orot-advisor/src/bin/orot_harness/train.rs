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

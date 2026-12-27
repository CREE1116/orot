//! Statistical helpers: overflow-free exact binomial McNemar p-value, NLL/Brier/ECE, T* calibration, MBR Pareto sweep.
use crate::data::Row;
use std::collections::BTreeMap;

/// Lanczos approximation for ln(Gamma(z)), accurate to ~1e-12 for z > 0.
fn lgamma(z: f64) -> f64 {
    const COEF: [f64; 9] = [
        0.999_999_999_999_809_9,
        676.520_368_121_885_1,
        -1_259.139_216_722_402_8,
        771.323_428_777_653_1,
        -176.615_029_162_140_6,
        12.507_343_278_686_905,
        -0.138_571_095_265_720_12,
        9.984_369_578_019_572e-6,
        1.505_632_735_149_311_6e-7,
    ];
    if z < 0.5 {
        std::f64::consts::PI.ln() - (std::f64::consts::PI * z).sin().ln() - lgamma(1.0 - z)
    } else {
        let z = z - 1.0;
        let mut x = COEF[0];
        for (i, &c) in COEF.iter().enumerate().skip(1) {
            x += c / (z + i as f64);
        }
        let t = z + 7.5;
        0.5 * (2.0 * std::f64::consts::PI).ln() + (z + 0.5) * t.ln() - t + x.ln()
    }
}

/// Exact two-sided binomial McNemar p-value (works for arbitrary n without overflow).
pub fn exact_mcnemar_p(wins: usize, losses: usize) -> f64 {
    let n = wins + losses;
    if n == 0 {
        return 1.0;
    }
    let k = wins.max(losses);
    let ln2n = n as f64 * std::f64::consts::LN_2;
    let ln_n_fact = lgamma(n as f64 + 1.0);
    let mut tail = 0.0f64;
    for j in k..=n {
        let ln_p = ln_n_fact - lgamma(j as f64 + 1.0) - lgamma((n - j) as f64 + 1.0) - ln2n;
        tail += ln_p.exp();
    }
    (2.0 * tail).min(1.0)
}

#[derive(Clone)]
pub struct PostCase {
    pub track: String,
    pub cat: String,
    pub gold_words: Vec<String>,
    pub scores: Vec<f32>,
    /// `paths[word_idx][path_idx] = (text, is_lit, is_typo)`
    pub paths: Vec<Vec<(String, bool, bool)>>,
}

pub struct CalMetrics {
    pub nll: f64,
    pub brier: f64,
    pub top1: f64,
    pub recall_at_k: f64,
    pub ece: f64,
    pub bins: Vec<(f64, f64, usize)>,
}

pub fn eval_calibration(cases: &[PostCase], temp: f64, pure_only: bool) -> CalMetrics {
    let inv_t = 1.0 / temp.max(1e-3);
    let mut nll = 0.0;
    let mut brier = 0.0;
    let mut top1_ok = 0usize;
    let mut recall_ok = 0usize;
    let mut n_tok = 0usize;
    let mut confs = Vec::with_capacity(cases.len() * 2);
    let mut hits = Vec::with_capacity(cases.len() * 2);

    for c in cases {
        if c.scores.is_empty() || c.gold_words.len() != c.paths.len() {
            continue;
        }
        let max_s = c.scores.iter().copied().fold(f32::NEG_INFINITY, f32::max) as f64;
        let mut q: Vec<f64> = c.scores.iter().map(|&s| ((s as f64 - max_s) * inv_t).exp()).collect();
        let z: f64 = q.iter().sum();
        if z <= 0.0 || !z.is_finite() {
            continue;
        }
        for v in &mut q {
            *v /= z;
        }
        for (wi, gw) in c.gold_words.iter().enumerate() {
            let mut probs: BTreeMap<&str, f64> = BTreeMap::new();
            for (pi, (txt, _, _)) in c.paths[wi].iter().enumerate() {
                *probs.entry(txt.as_str()).or_default() += q[pi];
            }
            if probs.is_empty() {
                continue;
            }
            let pg = probs.get(gw.as_str()).copied().unwrap_or(0.0);
            if pg > 0.0 {
                recall_ok += 1;
            }
            if pure_only && pg == 0.0 {
                continue;
            }
            n_tok += 1;
            nll -= pg.max(1e-12).ln();
            let (mut best_t, mut best_p) = ("", -1.0f64);
            for (&t, &pv) in &probs {
                let target = if t == gw.as_str() { 1.0 } else { 0.0 };
                brier += (pv - target) * (pv - target);
                if pv > best_p {
                    best_p = pv;
                    best_t = t;
                }
            }
            let hit = (best_t == gw.as_str()) as u8 as f64;
            top1_ok += hit as usize;
            confs.push(best_p);
            hits.push(hit);
        }
    }
    if n_tok == 0 {
        return CalMetrics { nll: 0.0, brier: 0.0, top1: 0.0, recall_at_k: 0.0, ece: 0.0, bins: Vec::new() };
    }
    let edges = [0.0, 0.5, 0.7, 0.85, 0.95, 0.99, 1.0001];
    let mut bins = Vec::new();
    let mut ece = 0.0;
    for w in edges.windows(2) {
        let (lo, hi) = (w[0], w[1]);
        let (mut sc, mut sh, mut cnt) = (0.0, 0.0, 0usize);
        for (&cf, &ht) in confs.iter().zip(&hits) {
            if cf >= lo && cf < hi {
                sc += cf;
                sh += ht;
                cnt += 1;
            }
        }
        if cnt > 0 {
            let mc = sc / cnt as f64;
            let mh = sh / cnt as f64;
            ece += (mc - mh).abs() * cnt as f64 / n_tok as f64;
            bins.push((mc, mh, cnt));
        }
    }
    CalMetrics {
        nll: nll / n_tok as f64,
        brier: brier / n_tok as f64,
        top1: top1_ok as f64 / n_tok as f64,
        recall_at_k: recall_ok as f64 / n_tok as f64,
        ece,
        bins,
    }
}

pub fn fit_temperature(cases: &[PostCase]) -> f64 {
    let (mut lo, mut hi) = (0.15f64, 5.0f64);
    let phi = (5.0f64.sqrt() - 1.0) / 2.0;
    let mut x1 = hi - phi * (hi - lo);
    let mut x2 = lo + phi * (hi - lo);
    let mut f1 = eval_calibration(cases, x1, true).nll;
    let mut f2 = eval_calibration(cases, x2, true).nll;
    for _ in 0..24 {
        if f1 < f2 {
            hi = x2;
            x2 = x1;
            f2 = f1;
            x1 = hi - phi * (hi - lo);
            f1 = eval_calibration(cases, x1, true).nll;
        } else {
            lo = x1;
            x1 = x2;
            f1 = f2;
            x2 = lo + phi * (hi - lo);
            f2 = eval_calibration(cases, x2, true).nll;
        }
    }
    0.5 * (lo + hi)
}

#[inline]
pub fn is_clean_track(tr: &str) -> bool {
    matches!(tr, "guard" | "slang" | "keep")
}

#[inline]
pub fn is_interv_track(tr: &str) -> bool {
    matches!(tr, "switch" | "phrase" | "mixed" | "typo" | "code" | "hard")
}

pub struct PreMarg {
    pub track: String,
    pub cat: String,
    /// `(p_lit, lit_ok, p_alt, alt_ok, is_typo)`
    pub words: Vec<(f64, bool, f64, bool, bool)>,
}

pub fn precompute_marginals(cases: &[PostCase], temp: f64) -> Vec<PreMarg> {
    let inv_t = 1.0 / temp.max(1e-3);
    let mut out = Vec::with_capacity(cases.len());
    for c in cases {
        if c.scores.is_empty() || c.gold_words.len() != c.paths.len() {
            continue;
        }
        let max_s = c.scores.iter().copied().fold(f32::NEG_INFINITY, f32::max) as f64;
        let mut q: Vec<f64> = c.scores.iter().map(|&s| ((s as f64 - max_s) * inv_t).exp()).collect();
        let z: f64 = q.iter().sum();
        if z <= 0.0 || !z.is_finite() {
            continue;
        }
        for v in &mut q {
            *v /= z;
        }
        let mut words = Vec::with_capacity(c.gold_words.len());
        for (wi, gw) in c.gold_words.iter().enumerate() {
            let mut probs: BTreeMap<&str, (f64, bool, bool)> = BTreeMap::new();
            for (pi, (txt, is_lit, is_typo)) in c.paths[wi].iter().enumerate() {
                let e = probs.entry(txt.as_str()).or_insert((0.0, false, *is_typo));
                e.0 += q[pi];
                e.1 |= *is_lit;
            }
            let mut p_lit = 0.0;
            let mut lit_txt = "";
            let mut best_alt = ("", 0.0f64, false);
            for (&txt, &(pv, is_lit, is_typo)) in &probs {
                if is_lit {
                    p_lit += pv;
                    lit_txt = txt;
                } else if pv > best_alt.1 {
                    best_alt = (txt, pv, is_typo);
                }
            }
            words.push((p_lit, lit_txt == gw.as_str(), best_alt.1, best_alt.0 == gw.as_str(), best_alt.2));
        }
        out.push(PreMarg { track: c.track.clone(), cat: c.cat.clone(), words });
    }
    out
}

pub fn eval_mbr_point(pre: &[PreMarg], alpha: f64, alpha_typo: f64, beta: f64) -> (f64, f64, f64, f64) {
    let mut tr_ok: BTreeMap<&str, usize> = BTreeMap::new();
    let mut tr_tot: BTreeMap<&str, usize> = BTreeMap::new();
    let (mut clean_fp, mut clean_tot, mut ko_fp, mut ko_tot, mut int_ok, mut int_tot) = (0, 0, 0, 0, 0, 0);
    for m in pre {
        let mut all_ok = true;
        for &(p_lit, lit_ok, p_alt, alt_ok, is_typo) in &m.words {
            let ae = if is_typo { alpha_typo } else { alpha };
            let pick_alt = (1.0 + beta) * p_alt > ae * p_lit + beta * (1.0 - p_lit);
            if !(if pick_alt { alt_ok } else { lit_ok }) {
                all_ok = false;
            }
        }
        *tr_tot.entry(m.track.as_str()).or_default() += 1;
        *tr_ok.entry(m.track.as_str()).or_default() += all_ok as usize;
        if is_clean_track(&m.track) {
            clean_tot += 1;
            clean_fp += (!all_ok) as usize;
            if m.track == "guard" && m.cat == "ko_sent" {
                ko_tot += 1;
                ko_fp += (!all_ok) as usize;
            }
        } else if is_interv_track(&m.track) {
            int_tot += 1;
            int_ok += all_ok as usize;
        }
    }
    let tmean = if tr_tot.is_empty() {
        0.0
    } else {
        100.0 * tr_tot.iter().map(|(&t, &tot)| *tr_ok.get(t).unwrap_or(&0) as f64 / tot as f64).sum::<f64>()
            / tr_tot.len() as f64
    };
    (
        100.0 * clean_fp as f64 / clean_tot.max(1) as f64,
        100.0 * ko_fp as f64 / ko_tot.max(1) as f64,
        100.0 * int_ok as f64 / int_tot.max(1) as f64,
        tmean,
    )
}

pub fn print_pareto(label: &str, temp: f64, pre: &[PreMarg], targets: &[f64]) {
    let alphas = [1.0, 1.5, 2.0, 2.24, 2.72, 3.5, 4.5, 6.0, 8.0, 12.0, 18.0];
    let a_typos = [2.0, 3.5, 4.5, 5.02, 6.0, 7.39, 10.0, 15.0, 22.0, 32.0, 48.0];
    let betas = [0.0, 0.25, 0.5, 1.0, 2.0, 4.0];
    let mut pts = Vec::new();
    for &a in &alphas {
        for &at in &a_typos {
            if at < a {
                continue;
            }
            for &b in &betas {
                let (fp, ko_fp, irec, tmean) = eval_mbr_point(pre, a, at, b);
                pts.push((fp, ko_fp, irec, tmean, a, at, b));
            }
        }
    }
    println!("\n=== Pareto Frontier: {label} (T={temp:.3}, grid={} pts) ===", pts.len());
    println!("{:>10} {:>10} {:>11} {:>9} {:>10}  params(a, a_typo, beta)", "FP_tgt%", "actual_FP%", "ko_sentFP%", "IntvRec%", "TrackMean%");
    for &tgt in targets {
        let best = pts
            .iter()
            .filter(|p| p.0 <= tgt)
            .max_by(|x, y| x.3.total_cmp(&y.3).then_with(|| x.2.total_cmp(&y.2)))
            .or_else(|| pts.iter().min_by(|x, y| x.0.total_cmp(&y.0)));
        if let Some(b) = best {
            let tag = if b.0 <= tgt { "" } else { " [minFP]" };
            println!("{tgt:10.2} {:10.2} {:11.2} {:9.2} {:10.2}  ({}, {}, {}){tag}", b.0, b.1, b.2, b.3, b.4, b.5, b.6);
        }
    }
}

pub fn summarize_mcnemar(rows: &[Row], base_preds: &[String], cand_preds: &[String], base_label: &str, show_diffs: usize) -> (usize, usize, usize, usize) {
    let mut seen = std::collections::HashSet::with_capacity(rows.len());
    let mut wins_by: BTreeMap<String, usize> = BTreeMap::new();
    let mut loss_by: BTreeMap<String, usize> = BTreeMap::new();
    let mut reg_examples: BTreeMap<String, Vec<(&Row, &str, &str)>> = BTreeMap::new();
    for ((r, bp), cp) in rows.iter().zip(base_preds).zip(cand_preds) {
        let sig = (&r.mode, &r.keys, &r.gold);
        if !seen.insert(sig) {
            continue;
        }
        let bok = crate::data::is_ok(&r.gold, bp);
        let cok = crate::data::is_ok(&r.gold, cp);
        if bok != cok {
            let gc = format!("{}/{}", r.track, r.cat);
            if cok {
                *wins_by.entry(gc).or_default() += 1;
            } else {
                *loss_by.entry(gc.clone()).or_default() += 1;
                if show_diffs > 0 {
                    let v = reg_examples.entry(gc).or_default();
                    if v.len() < show_diffs {
                        v.push((r, bp.as_str(), cp.as_str()));
                    }
                }
            }
        }
    }
    let tot_w: usize = wins_by.values().sum();
    let tot_l: usize = loss_by.values().sum();
    let mut all_keys: Vec<String> = wins_by.keys().chain(loss_by.keys()).cloned().collect();
    all_keys.sort();
    all_keys.dedup();
    let mut regs = Vec::new();
    let mut gains = Vec::new();
    for gc in all_keys {
        let w = *wins_by.get(&gc).unwrap_or(&0);
        let l = *loss_by.get(&gc).unwrap_or(&0);
        let p = exact_mcnemar_p(w, l);
        if p < 0.05 {
            if l > w {
                regs.push((gc, w, l, p));
            } else {
                gains.push((gc, w, l, p));
            }
        }
    }
    println!("  vs {base_label} (dedup N={}): +{tot_w} / -{tot_l} | sig_gains={} sig_regs={}", seen.len(), gains.len(), regs.len());
    for (gc, w, l, p) in &regs {
        println!("    REG  {gc:<28} +{w:3}/-{l:3}  p={p:.4}");
        if show_diffs > 0 {
            if let Some(exs) = reg_examples.get(gc) {
                for (r, bp, cp) in exs {
                    let g0 = r.gold.split('\t').next().unwrap_or("").trim();
                    println!("         [{}] keys={:?} gold={:?} base={:?} cand={:?}", r.mode, r.keys.trim(), g0, bp.trim(), cp.trim());
                }
            }
        }
    }
    for (gc, w, l, p) in gains.iter().take(10) {
        println!("    GAIN {gc:<28} +{w:3}/-{l:3}  p={p:.4}");
    }
    (tot_w, tot_l, gains.len(), regs.len())
}

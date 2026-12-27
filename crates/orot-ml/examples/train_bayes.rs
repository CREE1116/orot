//! Bayes-MBR 인자화 생성 모델(BF 24개) 가중치 학습기.
//! 사용: train_bayes model.orot cases.tsv [--oov-ko=0.12] [--oov-en=0.06] [--ctx-lam0=0.15] [--all] [--rare=0.25] [--keep=1.0] [--out=weights.tsv]
use orot_ml::v6::{bayes::*, V6Decoder};
use orot_ml::{Mode, PrevWord};

struct Case {
    w: f64,
    gold: usize,
    f: Vec<BFeats>,
}

fn mode(s: &str) -> Mode {
    if s == "K" { Mode::Korean } else { Mode::English }
}

fn word(s: &str) -> Option<PrevWord> {
    let last = s.chars().last()?;
    Some(PrevWord { text: s.to_string(), mode: if last.is_ascii() { Mode::English } else { Mode::Korean } })
}

fn read(dec: &V6Decoder, r: &[String], w: &BFeats) -> (Vec<BFeats>, Option<usize>, String, bool) {
    let gold: Vec<&str> = r[4].split(' ').collect();
    let m = mode(&r[1]);
    let prev = word(&r[2]);
    let mut picks = Vec::new();
    let words: Vec<Vec<BHyp>> = r[3]
        .split(' ')
        .zip(&gold)
        .map(|(k, g)| {
            let mut v = dec.bayes_word_hyps(k, w);
            let at = v.iter().position(|h| h.text == *g);
            if let Some(i) = at.filter(|&i| i >= 24) {
                v.swap(23, i);
            }
            picks.push(at.map(|i| i.min(23)));
            v.truncate(24);
            v
        })
        .collect();
    let mut paths = dec.bayes_paths(&words, m, prev.as_ref(), w, 24);
    let top = paths
        .first()
        .map_or(String::new(), |p| p.picks.iter().zip(&words).map(|(&i, h)| h[i].text.as_str()).collect::<Vec<_>>().join(" "));
    let Some(picks) = picks.into_iter().collect::<Option<Vec<_>>>() else {
        return (Vec::new(), None, top, false);
    };
    let kept = picks.iter().zip(&words).all(|(&i, h)| h[i].literal == Some(m));
    let at = paths.iter().position(|p| p.picks == picks).unwrap_or_else(|| {
        let only: Vec<Vec<BHyp>> = picks.iter().zip(&words).map(|(&i, h)| vec![h[i].clone()]).collect();
        paths.extend(dec.bayes_paths(&only, m, prev.as_ref(), w, 1));
        paths.len() - 1
    });
    (paths.into_iter().map(|p| p.feats).collect(), Some(at), top, kept)
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let mut dec = V6Decoder::load_from_path(&a[1]).expect("load model");
    let mut cfg = MbrConfig::default();
    if let Some(v) = a.iter().find_map(|x| x.strip_prefix("--oov-ko=")?.parse().ok()) {
        cfg.oov_ko = v;
    }
    if let Some(v) = a.iter().find_map(|x| x.strip_prefix("--oov-en=")?.parse().ok()) {
        cfg.oov_en = v;
    }
    if let Some(v) = a.iter().find_map(|x| x.strip_prefix("--ctx-lam0=")?.parse().ok()) {
        cfg.ctx_lambda0 = v;
    }
    dec.set_mbr_config(cfg);
    dec.set_decode_mode(DecodeMode::BayesMbr);

    let rows: Vec<Vec<String>> = std::fs::read_to_string(&a[2])
        .expect("read cases")
        .lines()
        .map(|l| l.split('\t').map(String::from).collect())
        .collect();
    let all = a.iter().any(|x| x == "--all");
    let (rows, held): (Vec<_>, Vec<_>) = rows.into_iter().enumerate().partition(|(i, _)| all || i / 200 % 2 == 0);
    let rows: Vec<_> = rows.into_iter().map(|x| x.1).collect();
    let held: Vec<_> = held.into_iter().map(|x| x.1).collect();
    let keep_cost: f64 = a.iter().find_map(|x| x.strip_prefix("--keep=")?.parse().ok()).unwrap_or(1.0);
    let rare: f64 = a.iter().find_map(|x| x.strip_prefix("--rare=")?.parse().ok()).unwrap_or(0.25);
    let l2: f64 = a.iter().find_map(|x| x.strip_prefix("--l2=")?.parse().ok()).unwrap_or(1e-5);
    let out_path = a.iter().find_map(|x| x.strip_prefix("--out="));

    let mut cnt = std::collections::HashMap::new();
    rows.iter().for_each(|r| *cnt.entry(r[0].as_str()).or_insert(0usize) += 1);
    let th = std::thread::available_parallelism().map_or(4, |n| n.get().min(8));
    let mut w: BFeats = DEFAULT_BWEIGHTS;

    for round in 0..3 {
        let t = std::time::Instant::now();
        let mut miss = 0usize;
        let cases: Vec<Case> = std::thread::scope(|s| {
            let hs: Vec<_> = rows
                .chunks(rows.len() / th + 1)
                .map(|ch| {
                    let (dec, cnt) = (&dec, &cnt);
                    s.spawn(move || {
                        let mut v = Vec::new();
                        let mut miss = 0usize;
                        for r in ch {
                            let (f, Some(gold), _, kept) = read(dec, r, &w) else {
                                miss += 1;
                                continue;
                            };
                            let odds = r.get(5).map_or(1.0, |x| x.parse::<f64>().unwrap_or(1.0));
                            v.push(Case {
                                w: odds * if kept { keep_cost } else { 1.0 } / (cnt[r[0].as_str()] as f64).powf(rare),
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
        let hit = |w: &BFeats| {
            cases
                .iter()
                .filter(|c| {
                    let sc: Vec<f32> = c.f.iter().map(|f| f.iter().zip(w).map(|(a, b)| a * b).sum()).collect();
                    sc.iter().enumerate().all(|(i, s)| i == c.gold || *s < sc[c.gold])
                })
                .count() as f64
                / cases.len().max(1) as f64
        };
        eprintln!("round {round}: {} cases, miss {miss}, {:.0?}, acc {:.4}", cases.len(), t.elapsed(), hit(&w));

        let (mut m, mut v) = ([0f64; BNF], [0f64; BNF]);
        let mut x: Vec<f64> = w.iter().map(|&a| a as f64).collect();
        let iters = 400;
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
            for j in 0..BNF {
                let gj = g[j] / tot + l2 * x[j];
                m[j] = 0.9 * m[j] + 0.1 * gj;
                v[j] = 0.999 * v[j] + 0.001 * gj * gj;
                let lr = 0.1 * (1.0 - it as f64 / (iters + 1) as f64);
                x[j] -= lr * (m[j] / (1.0 - 0.9f64.powi(it))) / ((v[j] / (1.0 - 0.999f64.powi(it))).sqrt() + 1e-9);
            }
            if it % 200 == 0 {
                eprintln!("  it {it} nll {:.5}", loss / tot);
            }
        }
        for (a, b) in w.iter_mut().zip(&x) {
            *a = *b as f32;
        }
        eprintln!("  acc {:.4}", hit(&w));
    }

    if !held.is_empty() {
        let mut by: std::collections::BTreeMap<&str, (usize, usize, usize)> = Default::default();
        for r in &held {
            let (_, gold, top, _) = read(&dec, r, &w);
            let e = by.entry(&r[0]).or_default();
            e.0 += 1;
            e.1 += (top == r[4]) as usize;
            e.2 += gold.is_none() as usize;
        }
        for (g, (n, ok, none)) in by {
            eprintln!("{g:<28} {:6.2}%  {n:>5}  miss {none}", 100.0 * ok as f64 / n as f64);
        }
    }

    let mut out = String::new();
    for (n, v) in BFEATURE_NAMES.iter().zip(w) {
        let line = format!("b.{n}\t{v:.4}\n");
        print!("{line}");
        out.push_str(&line);
    }
    if let Some(p) = out_path {
        std::fs::write(p, out).expect("write weights");
        eprintln!("saved -> {p}");
    }
}

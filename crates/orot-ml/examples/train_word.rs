//! 통합 단어 모델의 가중치 학습: softmax 회귀 (후보 = `word_hyps`, 정답 = 글자가 맞는 해석).
//! 사용: train_word model.orot cases.tsv   (줄 = 묶음\t모드 K|E\t앞말\t키들\t정답들, 이어진 어절은 빈칸으로 나눈다)
use orot_ml::v6::{word::*, V6Decoder};
use orot_ml::{Mode, PrevWord};

struct Case {
    w: f64,
    gold: usize,
    f: Vec<Feats>,
}

fn mode(s: &str) -> Mode {
    if s == "K" { Mode::Korean } else { Mode::English }
}

fn word(s: &str) -> Option<PrevWord> {
    let last = s.chars().last()?;
    Some(PrevWord { text: s.to_string(), mode: if last.is_ascii() { Mode::English } else { Mode::Korean } })
}

/// (해석들의 특징, 정답 번호, 1등의 글자). 정답이 빔 밖이면 끝에 붙인다.
fn read(dec: &V6Decoder, r: &[String], w: &Feats) -> (Vec<Feats>, Option<usize>, String, bool) {
    let gold: Vec<&str> = r[4].split(' ').collect();
    let m = mode(&r[1]);
    let prev = word(&r[2]);
    let mut picks = Vec::new();
    let words: Vec<Vec<Hyp>> = r[3]
        .split(' ')
        .zip(&gold)
        .map(|(k, g)| {
            let mut v = dec.word_hyps(k, w);
            let at = v.iter().position(|h| h.text == *g);
            if let Some(i) = at.filter(|&i| i >= 20) {
                v.swap(19, i);
            }
            picks.push(at.map(|i| i.min(19)));
            v.truncate(20);
            v
        })
        .collect();
    let mut paths = dec.paths(&words, m, prev.as_ref(), w, 24);
    let top = paths.first().map_or(String::new(), |p| p.picks.iter().zip(&words).map(|(&i, h)| h[i].text.as_str()).collect::<Vec<_>>().join(" "));
    let Some(picks) = picks.into_iter().collect::<Option<Vec<_>>>() else { return (Vec::new(), None, top, false) };
    let kept = picks.iter().zip(&words).all(|(&i, h)| h[i].literal == Some(m));
    let at = paths.iter().position(|p| p.picks == picks).unwrap_or_else(|| {
        let only: Vec<Vec<Hyp>> = picks.iter().zip(&words).map(|(&i, h)| vec![h[i].clone()]).collect();
        paths.extend(dec.paths(&only, m, prev.as_ref(), w, 1));
        paths.len() - 1
    });
    (paths.into_iter().map(|p| p.feats).collect(), Some(at), top, kept)
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let dec = V6Decoder::load_from_path(&a[1]).unwrap();
    let rows: Vec<Vec<String>> = std::fs::read_to_string(&a[2]).unwrap().lines().map(|l| l.split('\t').map(String::from).collect()).collect();
    // 200줄씩 번갈아 절반은 학습, 절반은 채점 (문장이 양쪽에 걸치지 않게 묶음으로 나눈다)
    let all = a.iter().any(|x| x == "--all");
    let (rows, held): (Vec<_>, Vec<_>) = rows.into_iter().enumerate().partition(|(i, _)| all || i / 200 % 2 == 0);
    let (rows, held): (Vec<_>, Vec<_>) = (rows.into_iter().map(|x| x.1).collect(), held.into_iter().map(|x| x.1).collect());
    // 맞게 친 어절을 바꾸는 실수는 못 고친 실수보다 이만큼 나쁘다. 1이면 확률만 배운다(결정의 값은 word.rs CHANGE_COST)
    let keep_cost: f64 = a.iter().find_map(|x| x.strip_prefix("--keep=")?.parse().ok()).unwrap_or(1.0);
    // 드문 묶음이 묻히지 않게 묶음 크기의 --rare 제곱으로 나눈다 (0이면 사례마다 같은 무게)
    let rare: f64 = a.iter().find_map(|x| x.strip_prefix("--rare=")?.parse().ok()).unwrap_or(0.25);
    let mut cnt = std::collections::HashMap::new();
    rows.iter().for_each(|r| *cnt.entry(r[0].as_str()).or_insert(0usize) += 1);
    let th = std::thread::available_parallelism().map_or(4, |n| n.get().min(8));
    let mut w: Feats = [0.0; NF];
    for (n, v) in FEATURE_NAMES.iter().zip(w.iter_mut()) {
        *v = match *n { "KO_LM" | "EN_LM" => 0.5, "KO_KEY" | "EN_KEY" => 0.5, "KO_SLANG" => 2.0, _ => -2.0 };
    }
    for round in 0..3 {
        let t = std::time::Instant::now();
        let mut miss = 0;
        let cases: Vec<Case> = std::thread::scope(|s| {
            let hs: Vec<_> = rows.chunks(rows.len() / th + 1).map(|ch| {
                let (dec, cnt) = (&dec, &cnt);
                s.spawn(move || {
                    let mut v = Vec::new();
                    let mut miss = 0;
                    for r in ch {
                        let (f, Some(gold), _, kept) = read(dec, r, &w) else { miss += 1; continue };
                        let odds = r.get(5).map_or(1.0, |x| x.parse::<f64>().unwrap()); // 그 실수가 실제로 나오는 비율 / 문제집에 든 비율
                        v.push(Case { w: odds * if kept { keep_cost } else { 1.0 } / (cnt[r[0].as_str()] as f64).powf(rare), gold, f });
                    }
                    (v, miss)
                })
            }).collect();
            hs.into_iter().flat_map(|h| { let (v, m) = h.join().unwrap(); miss += m; v }).collect()
        });
        let tot: f64 = cases.iter().map(|c| c.w).sum();
        let hit = |w: &Feats| cases.iter().filter(|c| {
            let sc: Vec<f32> = c.f.iter().map(|f| f.iter().zip(w).map(|(a, b)| a * b).sum()).collect();
            sc.iter().enumerate().all(|(i, s)| i == c.gold || *s < sc[c.gold])
        }).count() as f64 / cases.len() as f64;
        eprintln!("round {round}: {} 어절, 후보에 정답 없음 {miss}, {:.0?}, 맞음 {:.4}", cases.len(), t.elapsed(), hit(&w));
        let (mut m, mut v) = ([0f64; NF], [0f64; NF]);
        let mut x: Vec<f64> = w.iter().map(|&a| a as f64).collect();
        let iters = 400;
        for it in 1..=iters {
            let xs = &x;
            let (loss, g) = std::thread::scope(|s| {
                let hs: Vec<_> = cases.chunks(cases.len() / th + 1).map(|ch| s.spawn(move || {
                    let mut g = [0f64; NF];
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
                            for (gj, &fj) in g.iter_mut().zip(f) { *gj += d * fj as f64; }
                        }
                    }
                    (loss, g)
                })).collect();
                hs.into_iter().map(|h| h.join().unwrap()).fold((0.0, [0f64; NF]), |(l, mut a), (l2, b)| { for (x, y) in a.iter_mut().zip(b) { *x += y; } (l + l2, a) })
            });
            for j in 0..NF {
                let gj = g[j] / tot + 1e-5 * x[j];
                m[j] = 0.9 * m[j] + 0.1 * gj;
                v[j] = 0.999 * v[j] + 0.001 * gj * gj;
                let lr = 0.1 * (1.0 - it as f64 / (iters + 1) as f64);
                x[j] -= lr * (m[j] / (1.0 - 0.9f64.powi(it))) / ((v[j] / (1.0 - 0.999f64.powi(it))).sqrt() + 1e-9);
            }
            if it % 200 == 0 { eprintln!("  it {it} loss {:.5}", loss / tot); }
        }
        for (a, b) in w.iter_mut().zip(&x) { *a = *b as f32; }
        eprintln!("  맞음 {:.4}", hit(&w));
    }
    let mut by: std::collections::BTreeMap<&str, (usize, usize, usize)> = Default::default();
    let res: Vec<(usize, Option<usize>, String)> = std::thread::scope(|s| {
        let hs: Vec<_> = held.chunks(held.len() / th + 1).enumerate().map(|(c, ch)| {
            let (dec, base) = (&dec, c * (held.len() / th + 1));
            s.spawn(move || ch.iter().enumerate().map(|(i, r)| {
                let (_, gold, top, _) = read(dec, r, &w);
                (base + i, gold.map(|g| if top == r[4] { 0 } else { g.max(1) }), top)
            }).collect::<Vec<_>>())
        }).collect();
        hs.into_iter().flat_map(|h| h.join().unwrap()).collect()
    });
    for (i, pos, top) in &res {
        let r = &held[*i];
        let e = by.entry(&r[0]).or_default();
        e.0 += 1;
        e.1 += (*pos == Some(0)) as usize;
        e.2 += pos.is_none() as usize;
        if *pos != Some(0) { println!("X\t{}\t{top}\t{pos:?}", r.join("\t")); }
    }
    for (g, (n, ok, none)) in by { eprintln!("{g:<28} {:6.2}%  {n:>5}  후보없음 {none}", 100.0 * ok as f64 / n as f64); }
    for (n, v) in FEATURE_NAMES.iter().zip(w) { println!("w.{n}\t{v:.4}"); }
}

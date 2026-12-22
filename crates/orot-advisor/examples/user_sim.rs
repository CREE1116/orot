//! 한 사람의 글을 순서대로 치며 쓴 낱말을 배우면 나아지는지 잰다.
//! user_sim 모델 입력.tsv(사이트\t시작모드\t키\t정답) 고칠확률 자동으로 바뀐 말도 배울지(0|1) [show]
use orot_advisor::{Model, ModelAdvisor};
use orot_core::{Advisor, AdvisorContext, Feedback, KeyEvent, KeyStroke, Mode, OrotEngine, Suggestion};
use std::collections::{BTreeMap, HashMap};

/// 배우는 때와 고친 결과를 시험이 직접 정하려고 엔진의 자동 학습만 막는다
struct Manual(ModelAdvisor);
impl Advisor for Manual {
    fn wants_english_preedit(&self) -> bool { self.0.wants_english_preedit() }
    fn needs_word_preedit(&self) -> bool { self.0.needs_word_preedit() }
    fn is_ambiguous(&mut self, w: &[Vec<KeyStroke>], c: &AdvisorContext) -> bool { self.0.is_ambiguous(w, c) }
    fn on_words_end(&mut self, w: &[Vec<KeyStroke>], c: &AdvisorContext) -> Vec<Option<Suggestion>> { self.0.on_words_end(w, c) }
    fn identifier_tail(&mut self, k: &str) -> Option<String> { self.0.identifier_tail(k) }
    fn on_key(&mut self, c: &AdvisorContext) -> Option<Suggestion> { self.0.on_key(c) }
    fn on_word_end(&mut self, c: &AdvisorContext) -> Option<Suggestion> { self.0.on_word_end(c) }
    fn feedback(&mut self, _: Feedback) {}
}

fn type_line(e: &mut OrotEngine<Manual>, mode: &str, keys: &str) -> String {
    e.set_mode(if mode == "EN" { Mode::English } else { Mode::Korean });
    e.force_commit(); // 방금 한/영 키를 누른 것으로 치지 않게 한다
    let mut out = String::new();
    for c in keys.chars().chain(['\n']) {
        let r = e.handle_key(match c {
            ' ' => KeyEvent::Space,
            '\n' => KeyEvent::Enter,
            c if c.is_ascii_alphabetic() => KeyEvent::Letter(KeyStroke::new(c.to_ascii_lowercase(), c.is_ascii_uppercase())),
            c => KeyEvent::Punct(c),
        });
        out.push_str(&r.commit.unwrap_or_default());
        if !r.consume_key { out.push(c) }
    }
    out
}
fn v6(e: &mut OrotEngine<Manual>) -> &mut orot_ml::V6Decoder {
    match e.advisor_mut().0.model.as_mut() { Some(Model::V6(m)) => m, _ => panic!("v6") }
}
type Tally = BTreeMap<(String, usize), [usize; 5]>; // 전체, 전 맞음, 후 맞음, 새로 맞음, 새로 틀림

fn last_run(w: &str) -> &str {
    w.split(|c: char| !c.is_alphabetic()).filter(|r| !r.is_empty()).next_back().unwrap_or("")
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let (fix, auto): (f64, u8) = (a[3].parse().unwrap(), a[4].parse().unwrap());
    let show = a.get(5).is_some();
    let text = std::fs::read_to_string(&a[2]).unwrap();
    let mut sites: Vec<(&str, Vec<[&str; 3]>)> = Vec::new();
    for l in text.lines() {
        let p: Vec<&str> = l.split('\t').collect();
        if sites.last().map(|s| s.0) != Some(p[0]) { sites.push((p[0], vec![])) }
        sites.last_mut().unwrap().1.push([p[1], p[2], p[3]]);
    }
    const T: usize = 8;
    let parts: Vec<(Tally, Vec<String>)> = std::thread::scope(|sc| {
        let hs: Vec<_> = (0..T).map(|t| {
            let (sites, path) = (&sites, &a[1]);
            sc.spawn(move || {
                let new = || OrotEngine::with_advisor(Manual(ModelAdvisor::new(Some(Model::load_from_path(path).unwrap()))));
                let (mut base, mut user) = (new(), new());
                v6(&mut user).set_learning(true);
                let (mut tally, mut log) = (Tally::new(), vec![]);
                let mut took = (std::time::Duration::ZERO, std::time::Duration::ZERO);
                let mut rng = 0x9E3779B97F4A7C15u64 ^ t as u64;
                for (_, lines) in sites.iter().skip(t).step_by(T) {
                    v6(&mut user).clear_personal();
                    let mut used: HashMap<String, usize> = HashMap::new();
                    for [mode, keys, gold] in lines {
                        let t0 = std::time::Instant::now();
                        let b = type_line(&mut base, mode, keys);
                        let t1 = std::time::Instant::now();
                        let u = type_line(&mut user, mode, keys);
                        took.0 += t1 - t0;
                        took.1 += t1.elapsed();
                        let g: Vec<&str> = gold.split_whitespace().collect();
                        let (b, u): (Vec<&str>, Vec<&str>) = (b.split_whitespace().collect(), u.split_whitespace().collect());
                        let ks: Vec<&str> = keys.split_whitespace().collect();
                        for (i, w) in g.iter().enumerate() {
                            let (ob, ou) = (b.get(i) == Some(w), u.get(i) == Some(w));
                            let units: Vec<String> = w.split(|c: char| !c.is_alphabetic()).filter(|r| !r.is_empty()).flat_map(|r| [r.to_lowercase(), r.chars().take(2).collect()]).collect();
                            let n = units.iter().map(|x| used.get(x).copied().unwrap_or(0)).max().unwrap_or(0);
                            let kind = if w.bytes().any(|c| c.is_ascii_alphabetic()) { "영어 든 말" }
                                else if ks.get(i) == Some(&orot_keys(w).as_str()) { if *mode == "EN" && i == 0 { "한글(영어 모드 첫 말)" } else { "한글" } } else { "한글 오타" };
                            for k in [kind, "전체"] {
                                let t = tally.entry((k.into(), n.min(3))).or_default();
                                t[0] += 1; t[1] += ob as usize; t[2] += ou as usize; t[3] += (!ob && ou) as usize; t[4] += (ob && !ou) as usize;
                            }
                            if show && ob != ou { log.push(format!("{} {n}회 {} | {} | {}", if ou { "+" } else { "-" }, w, b.get(i).unwrap_or(&""), u.get(i).unwrap_or(&""))) }
                            if show && !ob && !ou && n >= 3 { log.push(format!("= {n}회 {} | {}", w, u.get(i).unwrap_or(&""))) }
                            for x in units { *used.entry(x).or_default() += 1 }
                            rng = rng.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                            let fixed = (rng >> 33) as f64 / (1u64 << 31) as f64 <= fix;
let got = u.get(i).copied().unwrap_or("");
                            let retyped = !ou && fixed;
                            // 그 말을 그 언어 모드에서 그대로 쳤는지. 앞말의 언어가 지금 모드다
                            let en = if i == 0 { *mode == "EN" } else { g[i - 1].ends_with(|c: char| c.is_ascii_alphabetic()) };
                            let plain = |s: &str| s.chars().filter(|c| c.is_alphabetic()).collect::<String>();
                            let k = plain(ks.get(i).unwrap_or(&""));
                            let changed = plain(got) != if en { k } else { orot_ml::hangul::keys_to_hangul(&k).0 };
                            if retyped || !changed || auto > 0 {
                                let prev = if i > 0 { Some(last_run(g[i - 1])) } else { None };
                                v6(&mut user).learn(prev, if retyped { w } else { got });
                            }
                        }
                    }
                }
                eprintln!("시간 전 {:?} 후 {:?}", took.0, took.1);
                (tally, log)
            })
        }).collect();
        hs.into_iter().map(|h| h.join().unwrap()).collect()
    });
    let mut all = Tally::new();
    for (t, log) in parts {
        for (k, v) in t { let e = all.entry(k).or_default(); for i in 0..5 { e[i] += v[i] } }
        log.iter().for_each(|l| println!("{l}"));
    }
    println!("고침={fix} 자동={auto}\n{:16}{:>6}{:>9}{:>9}{:>9}{:>7}{:>7}", "종류", "앞서", "낱말", "지금%", "학습%", "+", "-");
    for ((k, n), v) in &all {
        println!("{k:16}{:>6}{:>9}{:>9.2}{:>9.2}{:>7}{:>7}", if *n == 3 { "3+".into() } else { n.to_string() }, v[0], 100.0 * v[1] as f64 / v[0] as f64, 100.0 * v[2] as f64 / v[0] as f64, v[3], v[4]);
    }
}
fn orot_keys(w: &str) -> String { KEYS.with(|m| m.borrow_mut().entry(w.into()).or_insert_with(|| orot_ml::hangul::text_to_keys(w)).clone()) }
thread_local!(static KEYS: std::cell::RefCell<HashMap<String, String>> = Default::default());

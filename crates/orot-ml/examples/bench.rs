use std::fs;
use std::path::PathBuf;
use std::time::Instant;

use orot_ml::{Advisor, AdvisorContext, AppProfile, KeyStroke, Mode, OrotAdvisor, PrevWord};

fn to_ks(s: &str) -> Vec<KeyStroke> {
    s.chars()
        .map(|c| KeyStroke::new(c.to_ascii_lowercase(), c.is_ascii_uppercase()))
        .collect()
}

fn main() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..");
    let model_path = root.join("models").join("orot_v1.dat");

    let t_load = Instant::now();
    let mut advisor = OrotAdvisor::load_from_path(&model_path).expect("load model");
    println!(
        "Model loaded in {:.2} ms",
        t_load.elapsed().as_secs_f64() * 1000.0
    );

    // 1. cases.tsv 정확도 + on_key / on_word_end 속도 벤치마크
    let cases_text = fs::read_to_string(root.join("ark/eval/cases.tsv")).expect("read cases.tsv");
    let cases: Vec<(&str, &str, &str)> = cases_text
        .lines()
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .filter_map(|l| {
            let mut it = l.split('\t');
            Some((it.next()?, it.next()?, it.next()?))
        })
        .collect();

    let mut pass_en = 0usize;
    let mut pass_ko = 0usize;
    for &(src, exp, _) in &cases {
        for start_mode in [Mode::Korean, Mode::English] {
            let mut cur_mode = start_mode;
            let mut prev: Vec<PrevWord> = Vec::new();
            let mut outs = Vec::new();
            for tok in src.split_whitespace() {
                let ks = to_ks(tok);
                let ctx = AdvisorContext {
                    keys: &ks,
                    mode: cur_mode,
                    manual_switch: false,
                    prev_words: &prev,
                    app_profile: AppProfile::Normal,
                };
                let (txt, nm) = if let Some(sug) = advisor.on_word_end(&ctx) {
                    (sug.text, sug.mode)
                } else {
                    let def = match cur_mode {
                        Mode::Korean => orot_ml::hangul::keys_to_hangul(tok).0,
                        Mode::English => tok.to_string(),
                    };
                    (def, cur_mode)
                };
                prev.push(PrevWord {
                    text: txt.clone(),
                    mode: nm,
                });
                outs.push(txt);
                cur_mode = nm;
            }
            if outs.join(" ") == exp {
                match start_mode {
                    Mode::Korean => pass_ko += 1,
                    Mode::English => pass_en += 1,
                }
            }
        }
    }
    println!(
        "cases.tsv ({} cases): KO-start {}/{} ({:.1}%), EN-start {}/{} ({:.1}%)",
        cases.len(),
        pass_ko,
        cases.len(),
        pass_ko as f64 / cases.len() as f64 * 100.0,
        pass_en,
        cases.len(),
        pass_en as f64 / cases.len() as f64 * 100.0
    );

    // 2. 속도 벤치마크 (10,000 word_end + 매 키 on_key 호출)
    let sample_words = [
        "dkssudgktpdy",
        "shiftrk",
        "github",
        "commitgoTek",
        "tkfkaefm",
        "rpthr",
        "hello",
        "gksrmf",
        "APIfmf",
        "dlrjgit",
    ];
    let ks_list: Vec<Vec<KeyStroke>> = sample_words.iter().map(|s| to_ks(s)).collect();
    let iters = 1_000;

    let t_key = Instant::now();
    let mut key_calls = 0usize;
    for _ in 0..iters {
        for ks in &ks_list {
            for len in 1..=ks.len() {
                let ctx = AdvisorContext {
                    keys: &ks[..len],
                    mode: Mode::Korean,
                    manual_switch: false,
                    prev_words: &[],
                    app_profile: AppProfile::Normal,
                };
                let _ = advisor.on_key(&ctx);
                key_calls += 1;
            }
        }
    }
    let key_us = t_key.elapsed().as_secs_f64() * 1e6 / key_calls as f64;

    let t_word = Instant::now();
    let mut word_calls = 0usize;
    for _ in 0..iters {
        for ks in &ks_list {
            let ctx = AdvisorContext {
                keys: ks,
                mode: Mode::Korean,
                manual_switch: false,
                prev_words: &[],
                app_profile: AppProfile::Normal,
            };
            let _ = advisor.on_word_end(&ctx);
            word_calls += 1;
        }
    }
    let word_us = t_word.elapsed().as_secs_f64() * 1e6 / word_calls as f64;

    println!("Latency (release):");
    println!("  on_key      : {:.2} µs / key   (budget: < 1000 µs)", key_us);
    println!("  on_word_end : {:.2} µs / word  (budget: < 1000 µs)", word_us);
}

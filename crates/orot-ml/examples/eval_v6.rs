//! 오롯 v6 Rust 코어 벤치마크 & 정확도 검증 (`eval_v6`).
use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::time::Instant;

use orot_ml::{Mode, V6Decoder};

fn main() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let model_path = root.join("models/model_v6_eval.orot");

    let t0 = Instant::now();
    let dec = V6Decoder::load_from_path(&model_path).expect("load model_v6_eval.orot");
    let load_ms = t0.elapsed().as_secs_f64() * 1000.0;
    println!("모델 로드 완료: {} ({:.1} ms)", dec.model_label(), load_ms);

    // 1) ark/eval/cases.tsv (EN-start)
    let cases_txt = fs::read_to_string(root.join("ark/eval/cases.tsv")).expect("cases.tsv");
    let mut c_ok = 0usize;
    let mut c_tot = 0usize;
    let t_c = Instant::now();
    for line in cases_txt.lines() {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let parts: Vec<&str> = line.split('\t').collect();
        if parts.len() < 2 {
            continue;
        }
        c_tot += 1;
        let res = dec.decode_window(parts[0], Some(Mode::English), true);
        if res.text == parts[1] {
            c_ok += 1;
        } else {
            println!("  [cases X] {} -> {} (기대: {})", parts[0], res.text, parts[1]);
        }
    }
    let c_us = t_c.elapsed().as_secs_f64() * 1e6 / c_tot.max(1) as f64;
    println!(
        "\n[1] cases.tsv: {}/{} ({:.1}%), 평균 {:.1} µs/case",
        c_ok,
        c_tot,
        100.0 * c_ok as f64 / c_tot.max(1) as f64,
        c_us
    );

    // 2) ml/data/mixed_eval.tsv (test split)
    let mixed_txt = fs::read_to_string(root.join("ml/data/mixed_eval.tsv")).expect("mixed_eval.tsv");
    let mut m_ok = 0usize;
    let mut m_tot = 0usize;
    let mut by_cat: HashMap<String, (usize, usize)> = HashMap::new();
    let t_m = Instant::now();
    for line in mixed_txt.lines() {
        let p: Vec<&str> = line.split('\t').collect();
        if p.len() < 5 || p[0] != "test" {
            continue;
        }
        let mode = if p[2] == "EN" { Mode::English } else { Mode::Korean };
        let res = dec.decode_window(p[1], Some(mode), true);
        let ok = res.text == p[3];
        m_tot += 1;
        if ok {
            m_ok += 1;
        }
        let e = by_cat.entry(p[4].to_string()).or_insert((0, 0));
        e.1 += 1;
        if ok {
            e.0 += 1;
        }
    }
    let m_us = t_m.elapsed().as_secs_f64() * 1e6 / m_tot.max(1) as f64;
    println!(
        "\n[2] mixed_eval.tsv (test): {}/{} ({:.1}%), 평균 {:.1} µs/item",
        m_ok,
        m_tot,
        100.0 * m_ok as f64 / m_tot.max(1) as f64,
        m_us
    );
    let mut cats: Vec<_> = by_cat.into_iter().collect();
    cats.sort_by(|a, b| a.0.cmp(&b.0));
    for (cat, (ok, tot)) in cats {
        println!("    {:12}: {:3}/{:3} ({:5.1}%)", cat, ok, tot, 100.0 * ok as f64 / tot as f64);
    }

    // 3) 실사용 난제 스트레스 테스트 (pure3 + 혼합어 + 스페이스 오타)
    let spot = [
        (Mode::Korean, "prdmf dhffuTek", "pr을 올렸다"),
        (Mode::Korean, "prdhffuTsmsep ghkrdls qnxkremfudy", "pr올렸는데 확인 부탁드려요"),
        (Mode::Korean, "rmsep githubrktj qhkTdj", "근데 github가서 봤어"),
        (Mode::Korean, "ipfmf ckwdkTek", "ip를 찾았다"),
        (Mode::Korean, "APIfmfcommit", "API를commit"),
        (Mode::Korean, "gkwla ks", "하지만"),
        (Mode::Korean, "rRhcrlsms", "꽃기는"),
        (Mode::Korean, "rRhcrh", "꽃고"),
        (Mode::Korean, "todrkrogqhk", "생각해봐"),
        (Mode::Korean, "alfemsrprp", "믿은게"),
        (Mode::Korean, "cnfrmsgotTwl", "출근했지"),
        (Mode::Korean, "dltdjTdj", "있었어"),
    ];
    let mut s_ok = 0usize;
    let t_s = Instant::now();
    println!("\n[3] 실사용 난제 ({}건):", spot.len());
    for (m, k, want) in spot {
        let res = dec.decode_window(k, Some(m), true);
        let ok = res.text == want;
        if ok {
            s_ok += 1;
        }
        println!(
            "  {} {:34} -> {:24} (기대: {})",
            if ok { "O" } else { "X" },
            k,
            res.text,
            want
        );
    }
    let s_us = t_s.elapsed().as_secs_f64() * 1e6 / spot.len() as f64;
    println!("  합계: {}/{}, 평균 {:.1} µs/window", s_ok, spot.len(), s_us);
}

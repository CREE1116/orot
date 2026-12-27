//! `KeyProximityChannel` 대규모 실측 검증:
//! 1) 세벌식 390 / 세벌식 최종 물리 인접키·Shift·도치 교정률 및 정상어 오탐률
//! 2) `dev` 셋(실제 한국어 문장 + 영문 + 코드 어절) 대규모 오탐률(FP) 및 지연시간(µs/w)

use std::path::PathBuf;
use std::time::Instant;

use orot_core::{EnLayout, Layout};
use orot_ml::key_channel::{suggest_en_proximity, suggest_ko_proximity, KeyProximityConfig};
use orot_ml::V6Decoder;

fn compose_390(k: &str) -> (String, usize) {
    let text = Layout::Sebeolsik390.compose(k);
    let broken = text.chars().filter(|c| ('ㄱ'..='ㅣ').contains(c)).count();
    (text, broken)
}

fn compose_391(k: &str) -> (String, usize) {
    let text = Layout::Sebeolsik.compose(k);
    let broken = text.chars().filter(|c| ('ㄱ'..='ㅣ').contains(c)).count();
    (text, broken)
}

fn main() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let dec = V6Decoder::from_pack_dir(root.join("models/packs")).expect("load packs");
    let cfg = KeyProximityConfig::default();

    // -----------------------------------------------------------------------
    // 1) 세벌식 390 / 최종 (Shift 실수 + 물리 인접키 + 도치)
    // -----------------------------------------------------------------------
    // 세벌식 390:
    //   안녕 = jfshea, 한글 = mfskgw, 값이 = kfXjd, 닭 = ufD, 삶 = nfC, 컴퓨터 = 0tzk5't, 프로그램 = pgy;vkgz? (직접 keys()로 생성!)
    let words = [
        "안녕", "한글", "값이", "닭", "삶", "컴퓨터", "프로그램", "감사합니다", "대한민국", "우리나라",
    ];
    for (name, layout, comp) in [
        ("세벌식 390", Layout::Sebeolsik390, compose_390 as fn(&str) -> (String, usize)),
        ("세벌식 최종", Layout::Sebeolsik, compose_391 as fn(&str) -> (String, usize)),
    ] {
        let mut ok = 0usize;
        let mut total = 0usize;
        let mut fp = 0usize;
        let t0 = Instant::now();

        for &w in &words {
            let clean_k = layout.keys(w);
            // 정상어 오탐 체크
            if let Some(s) = suggest_ko_proximity(&dec, &clean_k, Some(comp), &cfg, -13.0) {
                fp += 1;
                println!("  [{name} FP] {w} ({clean_k}) -> {}", s.text);
            }
            // Shift 실수 (대문자 종성/모음 키에서 Shift 누락)
            if let Some(pos) = clean_k.bytes().position(|b| b.is_ascii_uppercase()) {
                let mut mutated = clean_k.as_bytes().to_vec();
                mutated[pos] = mutated[pos].to_ascii_lowercase();
                let mk = String::from_utf8(mutated).unwrap();
                total += 1;
                let got = suggest_ko_proximity(&dec, &mk, Some(comp), &cfg, -13.0).map(|s| s.text);
                if got.as_deref() == Some(w) {
                    ok += 1;
                } else {
                    println!("  [{name} SHIFT MISS] {w} ({clean_k} -> {mk}) => {got:?}");
                }
            }
            // 물리 인접키 1칸 미끄러짐 (첫 알파벳 키를 오른쪽 이웃 키로 치환)
            let bytes = clean_k.as_bytes();
            if bytes.len() >= 4 {
                let mid = bytes.len() / 2;
                let orig = bytes[mid] as char;
                if let Some((nb, _)) = orot_ml::key_channel::physical_neighbors(orig, &cfg).into_iter().next() {
                    let mut mutated = bytes.to_vec();
                    mutated[mid] = nb as u8;
                    let mk = String::from_utf8(mutated).unwrap();
                    if comp(&mk).0 != w {
                        total += 1;
                        let got = suggest_ko_proximity(&dec, &mk, Some(comp), &cfg, -13.0).map(|s| s.text);
                        if got.as_deref() == Some(w) {
                            ok += 1;
                        } else {
                            println!("  [{name} ADJ MISS] {w} ({clean_k} -> {mk}, {}) => {got:?}", comp(&mk).0);
                        }
                    }
                }
            }
        }
        let us = t0.elapsed().as_micros() as f64 / (total + words.len()).max(1) as f64;
        println!(
            "[{name}] 교정={ok}/{total} ({:.1}%) | 정상어 오탐(FP)={fp}/{} | 평균 {us:.1} µs/w",
            100.0 * ok as f64 / total.max(1) as f64,
            words.len()
        );
    }

    // -----------------------------------------------------------------------
    // 2) 대규모 실측 오탐률(FP): dev.json의 clean 한국어 / 영문 / 코드 어절
    // -----------------------------------------------------------------------
    let dev_path = root.join("ml/data/bench_v2/dev.json");
    if let Ok(content) = std::fs::read_to_string(&dev_path) {
        let mut ko_tot = 0usize;
        let mut ko_fp = 0usize;
        let mut en_tot = 0usize;
        let mut en_fp = 0usize;
        let mut code_tot = 0usize;
        let mut code_fp = 0usize;
        let mut ko_fp_samples = Vec::new();
        let mut en_fp_samples = Vec::new();
        let mut code_fp_samples = Vec::new();
        let t1 = Instant::now();

        for row in parse_json_tuples(&content) {
            if row.len() < 5 {
                continue;
            }
            let track = row[0].as_str();
            let keys = row[2].trim();
            let gold = row[3].trim();
            if keys.is_empty() || keys.contains(' ') {
                continue;
            }
            if (track == "guard" || track == "keep") && gold.chars().all(|c| ('가'..='힣').contains(&c)) && ko_tot < 4000 {
                ko_tot += 1;
                if let Some(s) = suggest_ko_proximity(&dec, keys, None, &cfg, -12.5) {
                    ko_fp += 1;
                    if ko_fp_samples.len() < 5 {
                        ko_fp_samples.push(format!("{gold}({keys})->{}", s.text));
                    }
                }
            } else if (track == "keep" || (track == "switch" && row[4].contains("ko2en")))
                && gold.bytes().all(|b| b.is_ascii_lowercase())
                && en_tot < 4000
            {
                en_tot += 1;
                if let Some(s) = suggest_en_proximity(&dec, gold, |c| EnLayout::Qwerty.map_char(c), &cfg, -11.5) {
                    en_fp += 1;
                    if en_fp_samples.len() < 5 {
                        en_fp_samples.push(format!("{gold}->{}", s.text));
                    }
                }
            } else if track == "code" && gold == keys && code_tot < 4000 {
                code_tot += 1;
                if let Some(s) = suggest_en_proximity(&dec, keys, |c| EnLayout::Qwerty.map_char(c), &cfg, -11.5) {
                    code_fp += 1;
                    if code_fp_samples.len() < 5 {
                        code_fp_samples.push(format!("{keys}->{}", s.text));
                    }
                }
            }
        }
        let us = t1.elapsed().as_micros() as f64 / (ko_tot + en_tot + code_tot).max(1) as f64;
        println!(
            "[dev.json 대규모 오탐률] KO FP={ko_fp}/{ko_tot} ({:.2}%) | EN(+unseen) FP={en_fp}/{en_tot} ({:.2}%) | CODE FP={code_fp}/{code_tot} ({:.2}%) | 평균 {us:.1} µs/w",
            100.0 * ko_fp as f64 / ko_tot.max(1) as f64,
            100.0 * en_fp as f64 / en_tot.max(1) as f64,
            100.0 * code_fp as f64 / code_tot.max(1) as f64,
        );
        if !ko_fp_samples.is_empty() { println!("  KO FP 예시: {}", ko_fp_samples.join(", ")); }
        if !en_fp_samples.is_empty() { println!("  EN FP 예시: {}", en_fp_samples.join(", ")); }
        if !code_fp_samples.is_empty() { println!("  CODE FP 예시: {}", code_fp_samples.join(", ")); }
    }
}

fn parse_json_tuples(s: &str) -> Vec<Vec<String>> {
    let bytes = s.as_bytes();
    let mut i = 0;
    let mut rows = Vec::new();
    let mut cur_row: Option<Vec<String>> = None;
    let mut depth = 0usize;
    while i < bytes.len() {
        match bytes[i] {
            b'[' => {
                depth += 1;
                if depth == 2 {
                    cur_row = Some(Vec::with_capacity(5));
                }
                i += 1;
            }
            b']' => {
                if depth == 2 {
                    if let Some(r) = cur_row.take() {
                        rows.push(r);
                    }
                }
                depth = depth.saturating_sub(1);
                i += 1;
            }
            b'"' if depth == 2 => {
                i += 1;
                let mut out = String::new();
                while i < bytes.len() {
                    if bytes[i] == b'\\' && i + 1 < bytes.len() {
                        let esc = bytes[i + 1];
                        match esc {
                            b'"' => out.push('"'),
                            b'\\' => out.push('\\'),
                            b'n' => out.push('\n'),
                            b't' => out.push('\t'),
                            b'u' if i + 5 < bytes.len() => {
                                if let Ok(hex) = std::str::from_utf8(&bytes[i + 2..i + 6]) {
                                    if let Ok(cp) = u32::from_str_radix(hex, 16) {
                                        if let Some(ch) = char::from_u32(cp) {
                                            out.push(ch);
                                        }
                                    }
                                }
                                i += 4;
                            }
                            _ => out.push(esc as char),
                        }
                        i += 2;
                    } else if bytes[i] == b'"' {
                        i += 1;
                        break;
                    } else {
                        let ch = s[i..].chars().next().unwrap();
                        out.push(ch);
                        i += ch.len_utf8();
                    }
                }
                if let Some(ref mut r) = cur_row {
                    r.push(out);
                }
            }
            _ => i += 1,
        }
    }
    rows
}

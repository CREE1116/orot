use std::collections::HashSet;
use std::fs;
use std::path::PathBuf;
use std::time::Instant;

use orot_ml::hangul::{jamo_to_key, keys_to_hangul};
use orot_ml::{Advisor, AdvisorContext, AppProfile, KeyStroke, Mode, OrotAdvisor, PrevWord};

const CHO: [char; 19] = [
    'ㄱ', 'ㄲ', 'ㄴ', 'ㄷ', 'ㄸ', 'ㄹ', 'ㅁ', 'ㅂ', 'ㅃ', 'ㅅ',
    'ㅆ', 'ㅇ', 'ㅈ', 'ㅉ', 'ㅊ', 'ㅋ', 'ㅌ', 'ㅍ', 'ㅎ',
];
const JUNG: [char; 21] = [
    'ㅏ', 'ㅐ', 'ㅑ', 'ㅒ', 'ㅓ', 'ㅔ', 'ㅕ', 'ㅖ', 'ㅗ', 'ㅘ',
    'ㅙ', 'ㅚ', 'ㅛ', 'ㅜ', 'ㅝ', 'ㅞ', 'ㅟ', 'ㅠ', 'ㅡ', 'ㅢ', 'ㅣ',
];
const JONG: [char; 28] = [
    '\0', 'ㄱ', 'ㄲ', 'ㄳ', 'ㄴ', 'ㄵ', 'ㄶ', 'ㄷ', 'ㄹ', 'ㄺ',
    'ㄻ', 'ㄼ', 'ㄽ', 'ㄾ', 'ㄿ', 'ㅀ', 'ㅁ', 'ㅂ', 'ㅄ', 'ㅅ',
    'ㅆ', 'ㅇ', 'ㅈ', 'ㅊ', 'ㅋ', 'ㅌ', 'ㅍ', 'ㅎ',
];

fn split_jamo(j: char) -> &'static str {
    match j {
        'ㅘ' => "ㅗㅏ", 'ㅙ' => "ㅗㅐ", 'ㅚ' => "ㅗㅣ", 'ㅝ' => "ㅜㅓ", 'ㅞ' => "ㅜㅔ",
        'ㅟ' => "ㅜㅣ", 'ㅢ' => "ㅡㅣ",
        'ㄳ' => "ㄱㅅ", 'ㄵ' => "ㄴㅈ", 'ㄶ' => "ㄴㅎ", 'ㄺ' => "ㄹㄱ", 'ㄻ' => "ㄹㅁ",
        'ㄼ' => "ㄹㅂ", 'ㄽ' => "ㄹㅅ", 'ㄾ' => "ㄹㅌ", 'ㄿ' => "ㄹㅍ", 'ㅀ' => "ㄹㅎ",
        'ㅄ' => "ㅂㅅ",
        _ => "",
    }
}

fn text_to_keys(text: &str) -> String {
    if text.bytes().all(|b| b.is_ascii_alphabetic()) {
        return text.to_string();
    }
    let mut out = String::new();
    for ch in text.chars() {
        if ('가'..='힣').contains(&ch) {
            let code = (ch as u32 - 0xAC00) as usize;
            let cho = CHO[code / 588];
            let jung = JUNG[(code % 588) / 28];
            let jong = JONG[code % 28];
            if let Some(k) = jamo_to_key(cho) { out.push(k); }
            let sj = split_jamo(jung);
            if !sj.is_empty() {
                for c in sj.chars() { if let Some(k) = jamo_to_key(c) { out.push(k); } }
            } else if let Some(k) = jamo_to_key(jung) { out.push(k); }
            if jong != '\0' {
                let sjg = split_jamo(jong);
                if !sjg.is_empty() {
                    for c in sjg.chars() { if let Some(k) = jamo_to_key(c) { out.push(k); } }
                } else if let Some(k) = jamo_to_key(jong) { out.push(k); }
            }
        } else {
            let sj = split_jamo(ch);
            if !sj.is_empty() {
                for c in sj.chars() { if let Some(k) = jamo_to_key(c) { out.push(k); } }
            } else if let Some(k) = jamo_to_key(ch) {
                out.push(k);
            } else {
                out.push(ch);
            }
        }
    }
    out
}

fn to_ks(s: &str) -> Vec<KeyStroke> {
    s.chars()
        .map(|c| KeyStroke::new(c.to_ascii_lowercase(), c.is_ascii_uppercase()))
        .collect()
}

fn word_hash(w: &str) -> u32 {
    let mut h = 0u32;
    for ch in w.chars() {
        h = h.wrapping_mul(31).wrapping_add(ch as u32);
    }
    h
}

/// 아주 단순한 JSON 문자열 필드 추출 (외부 의존성 없이 splits/*.jsonl 파싱)
fn extract_json_str<'a>(s: &'a str, key: &str) -> Option<&'a str> {
    let pat = format!("\"{}\": \"", key);
    let start = s.find(&pat)? + pat.len();
    let rest = &s[start..];
    let end = rest.find('"')?;
    Some(&rest[..end])
}

fn eval_split(advisor: &mut OrotAdvisor, root: &PathBuf, split: &str) {
    let t0 = Instant::now();
    let split_text = fs::read_to_string(root.join(format!("ml/data/splits/{}.jsonl", split))).unwrap();

    let mut seen_cor: HashSet<String> = HashSet::new();
    let mut cor_fp = 0usize;
    let mut cor_tot = 0usize;
    let mut t1_fix = 0usize;
    let mut t1_wrong = 0usize;
    let mut t1_tot = 0usize;
    let mut t2_fix = 0usize;
    let mut t2_wrong = 0usize;
    let mut t2_tot = 0usize;

    let punct = |c: char| ".,!?;:\"'()[]{}<>~·…-—–/\\".contains(c);

    for line in split_text.lines() {
        if let Some(cs) = extract_json_str(line, "cor_sentence") {
            if seen_cor.insert(cs.to_string()) {
                let mut prev: Vec<PrevWord> = Vec::new();
                for raw_tok in cs.split_whitespace() {
                    let tok = raw_tok.trim_matches(punct);
                    if tok.is_empty() || !tok.chars().all(|c| ('가'..='힣').contains(&c)) {
                        continue;
                    }
                    let ks = to_ks(&text_to_keys(tok));
                    let ctx = AdvisorContext {
                        keys: &ks,
                        mode: Mode::Korean,
                        manual_switch: false,
                        prev_words: &prev,
                        app_profile: AppProfile::Normal,
                    };
                    cor_tot += 1;
                    if let Some(sug) = advisor.on_word_end(&ctx) {
                        if sug.text != tok {
                            cor_fp += 1;
                        }
                    }
                    prev.push(PrevWord { text: tok.to_string(), mode: Mode::Korean });
                }
            }
        }

        // token_errors 배열 항목 파싱
        if let Some(te_pos) = line.find("\"token_errors\": [") {
            let arr = &line[te_pos..];
            let mut cursor = 0usize;
            while let Some(ep) = arr[cursor..].find("{\"err\": \"") {
                let sub = &arr[cursor + ep..];
                let end_obj = sub.find('}').unwrap_or(sub.len());
                let obj = &sub[..end_obj];
                if let (Some(et), Some(ct)) = (extract_json_str(obj, "err"), extract_json_str(obj, "cor")) {
                    let ek = text_to_keys(et);
                    let (raw, viol) = keys_to_hangul(&ek);
                    if raw != ct {
                        // prev_words 배열에서 직전 단어 추출
                        let mut prev_vec: Vec<PrevWord> = Vec::new();
                        if let Some(p_start) = obj.find("\"prev_words\": [") {
                            let p_rest = &obj[p_start + 15..];
                            if let Some(p_end) = p_rest.find(']') {
                                for piece in p_rest[..p_end].split(',') {
                                    let w = piece.trim().trim_matches('"');
                                    if !w.is_empty() {
                                        prev_vec.push(PrevWord { text: w.to_string(), mode: Mode::Korean });
                                    }
                                }
                            }
                        }
                        let ks = to_ks(&ek);
                        let ctx = AdvisorContext {
                            keys: &ks,
                            mode: Mode::Korean,
                            manual_switch: false,
                            prev_words: &prev_vec,
                            app_profile: AppProfile::Normal,
                        };
                        let pred = advisor
                            .on_word_end(&ctx)
                            .map(|s| s.text)
                            .unwrap_or_else(|| raw.clone());
                        if !viol.is_empty() {
                            t1_tot += 1;
                            if pred == ct { t1_fix += 1; } else if pred != raw { t1_wrong += 1; }
                        } else {
                            t2_tot += 1;
                            if pred == ct { t2_fix += 1; } else if pred != raw { t2_wrong += 1; }
                        }
                    }
                }
                cursor += ep + end_obj.max(1);
            }
        }
    }

    let fa = t1_fix + t2_fix;
    let wa = t1_wrong + t2_wrong;
    let na = t1_tot + t2_tot;
    println!("\n=== Rust v2 BeamLattice ({}) — {:.2}s ===", split, t0.elapsed().as_secs_f64());
    println!(
        "  AI Hub 정답 KO 어절 오탐률 : {:.3}% ({}/{})",
        cor_fp as f64 / cor_tot.max(1) as f64 * 100.0, cor_fp, cor_tot
    );
    println!(
        "  Tier1 (조합 깨짐)          : 교정 {:5.1}% ({}/{}) | 오교정 {:4.1}%",
        t1_fix as f64 / t1_tot.max(1) as f64 * 100.0, t1_fix, t1_tot,
        t1_wrong as f64 / t1_tot.max(1) as f64 * 100.0
    );
    println!(
        "  Tier2 (완성형)             : 교정 {:5.1}% ({}/{}) | 오교정 {:4.1}%",
        t2_fix as f64 / t2_tot.max(1) as f64 * 100.0, t2_fix, t2_tot,
        t2_wrong as f64 / t2_tot.max(1) as f64 * 100.0
    );
    println!(
        "  전체 두벌식 오타           : 교정 {:5.1}% ({}/{}) | 오교정 {:4.1}%",
        fa as f64 / na.max(1) as f64 * 100.0, fa, na,
        wa as f64 / na.max(1) as f64 * 100.0
    );
}

fn main() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..").join("..");
    let mut advisor = OrotAdvisor::load_from_path(root.join("models/orot_v2.dat")).unwrap();

    // 50k holdout FP 측정
    let mut ko_fp = 0u64;
    let mut ko_tot = 0u64;
    for line in fs::read_to_string(root.join("ark/data/ko_50k.txt")).unwrap().lines() {
        let mut it = line.split_whitespace();
        let (Some(w), Some(fs)) = (it.next(), it.next()) else { continue };
        let Ok(freq) = fs.parse::<u64>() else { continue };
        if !w.chars().all(|c| ('가'..='힣').contains(&c)) || word_hash(w) % 10 != 0 { continue; }
        let ks = to_ks(&text_to_keys(w));
        let ctx = AdvisorContext { keys: &ks, mode: Mode::Korean, manual_switch: false, prev_words: &[], app_profile: AppProfile::Normal };
        ko_tot += freq;
        if let Some(sug) = advisor.on_word_end(&ctx) {
            if sug.text != w { ko_fp += freq; }
        }
    }

    let mut en_fp = 0u64;
    let mut en_tot = 0u64;
    for line in fs::read_to_string(root.join("ark/data/en_50k.txt")).unwrap().lines() {
        let mut it = line.split_whitespace();
        let (Some(w), Some(fs)) = (it.next(), it.next()) else { continue };
        let Ok(freq) = fs.parse::<u64>() else { continue };
        if !w.bytes().all(|b| b.is_ascii_lowercase()) || word_hash(w) % 10 != 0 { continue; }
        let ks = to_ks(w);
        let ctx = AdvisorContext { keys: &ks, mode: Mode::English, manual_switch: false, prev_words: &[], app_profile: AppProfile::Normal };
        en_tot += freq;
        if let Some(sug) = advisor.on_word_end(&ctx) {
            if sug.text != w { en_fp += freq; }
        }
    }

    println!("=== 50k Holdout (10%, freq-weighted) ===");
    println!("  ko_50k holdout FP : {:.3}%", ko_fp as f64 / ko_tot.max(1) as f64 * 100.0);
    println!("  en_50k holdout FP : {:.3}%", en_fp as f64 / en_tot.max(1) as f64 * 100.0);

    eval_split(&mut advisor, &root, "dev");
    eval_split(&mut advisor, &root, "test");
}

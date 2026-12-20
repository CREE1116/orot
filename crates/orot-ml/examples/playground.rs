//! 오롯(Orot) v2 인터랙티브 CLI 플레이그라운드.
//!
//! 실행:
//!   cd crates/orot-ml && cargo run --release --example playground

use std::io::{self, BufRead, Write};
use std::path::PathBuf;
use std::time::Instant;

use orot_ml::hangul::{jamo_to_key, keys_to_hangul};
use orot_ml::{
    Advisor, AdvisorContext, AppProfile, Feedback, KeyStroke, Mode, OrotAdvisor, PrevWord,
};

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

/// 영문/한글 어떤 형태로 입력해도 두벌식 원시 키열로 정규화.
fn to_raw_keys(token: &str) -> String {
    if token.bytes().all(|b| b.is_ascii()) {
        return token.to_string();
    }
    let mut out = String::new();
    for ch in token.chars() {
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

fn to_keystrokes(keys: &str) -> Vec<KeyStroke> {
    keys.chars()
        .map(|c| KeyStroke::new(c.to_ascii_lowercase(), c.is_ascii_uppercase()))
        .collect()
}

fn mode_label(m: Mode) -> &'static str {
    match m {
        Mode::Korean => "KO",
        Mode::English => "EN",
    }
}

fn main() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..").join("..");
    let model_path = root.join("models").join("orot_v2.dat");

    let t0 = Instant::now();
    let mut advisor = OrotAdvisor::load_from_path(&model_path).expect("load models/orot_v2.dat");
    println!(
        "\x1b[1;36m=== 오롯(Orot) v2 플레이그라운드 ===\x1b[0m (모델 로드 {:.1} ms)",
        t0.elapsed().as_secs_f64() * 1000.0
    );
    println!("아무 문장이나 쳐보세요 (한글/영문/오타/섞어쓰기 모두 가능).");
    println!("명령어: /ko (한글모드)  /en (영문모드)  /term (터미널)  /normal (일반앱)");
    println!("        /undo (방금 단어 되돌리기 학습)  /reset (문맥 초기화)  /quit (종료)\n");

    let mut cur_mode = Mode::Korean;
    let mut app_profile = AppProfile::Normal;
    let mut prev_words: Vec<PrevWord> = Vec::new();
    let mut last_word: Option<(String, Mode)> = None; // (raw_keys, original_mode)

    let stdin = io::stdin();
    let mut stdout = io::stdout();

    loop {
        print!(
            "\x1b[1;33m[{}:{:?}]\x1b[0m > ",
            mode_label(cur_mode),
            app_profile
        );
        let _ = stdout.flush();

        let mut line = String::new();
        let bytes = stdin.lock().read_line(&mut line).unwrap_or(0);
        if bytes == 0 {
            break;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }

        match trimmed {
            "/quit" | "/q" | "/exit" => break,
            "/ko" => {
                cur_mode = Mode::Korean;
                println!("  -> 입력 모드: KO");
                continue;
            }
            "/en" => {
                cur_mode = Mode::English;
                println!("  -> 입력 모드: EN");
                continue;
            }
            "/term" => {
                app_profile = AppProfile::Terminal;
                println!("  -> 앱 프로파일: Terminal");
                continue;
            }
            "/normal" => {
                app_profile = AppProfile::Normal;
                println!("  -> 앱 프로파일: Normal");
                continue;
            }
            "/reset" => {
                prev_words.clear();
                last_word = None;
                println!("  -> 문맥 초기화 완료");
                continue;
            }
            "/undo" => {
                if let Some((keys, orig_mode)) = last_word.take() {
                    advisor.feedback(Feedback::Reverted {
                        keys: keys.clone(),
                        intended_mode: orig_mode,
                    });
                    cur_mode = orig_mode;
                    println!(
                        "  \x1b[35m[개인화 학습]\x1b[0m '{}' -> {} 쪽으로 강한 되돌리기 피드백 반영!",
                        keys,
                        mode_label(orig_mode)
                    );
                } else {
                    println!("  -> 되돌릴 직전 단어가 없습니다.");
                }
                continue;
            }
            _ => {}
        }

        let mut rendered_sentence = Vec::new();
        for tok in trimmed.split_whitespace() {
            let raw_keys = to_raw_keys(tok);
            let ks = to_keystrokes(&raw_keys);
            let input_mode = cur_mode;
            let raw_display = match input_mode {
                Mode::Korean => keys_to_hangul(&raw_keys).0,
                Mode::English => raw_keys.clone(),
            };

            let ctx = AdvisorContext {
                keys: &ks,
                mode: input_mode,
                manual_switch: false,
                prev_words: &prev_words,
                app_profile,
            };

            let t_start = Instant::now();
            let sug = advisor.on_word_end(&ctx);
            let us = t_start.elapsed().as_secs_f64() * 1e6;

            if let Some(s) = sug {
                println!(
                    "  \x1b[1;32m{}\x1b[0m -> \x1b[1;36m{}\x1b[0m  [{:?} | {} | {:.0} µs]",
                    raw_display, s.text, s.reason, s.breakdown.detail, us
                );
                println!(
                    "     \x1b[90mkeys='{}' score={:.2} (lm={:.2}, ch={:.2}, lex={:.2}, ctx={:.2}, pers={:.2})\x1b[0m",
                    raw_keys,
                    s.score,
                    s.breakdown.lm_score,
                    s.breakdown.channel_score,
                    s.breakdown.lexical_score,
                    s.breakdown.context_score,
                    s.breakdown.personal_score,
                );
                rendered_sentence.push(s.text.clone());
                prev_words.push(PrevWord {
                    text: s.text,
                    mode: s.mode,
                });
                cur_mode = s.mode;
                last_word = Some((raw_keys, input_mode));
            } else {
                println!(
                    "  {}  \x1b[90m[Keep | {:.0} µs | keys='{}']\x1b[0m",
                    raw_display, us, raw_keys
                );
                rendered_sentence.push(raw_display.clone());
                prev_words.push(PrevWord {
                    text: raw_display,
                    mode: input_mode,
                });
                last_word = Some((raw_keys, input_mode));
            }
        }
        println!("  \x1b[1m=> {}\x1b[0m\n", rendered_sentence.join(" "));
    }
}

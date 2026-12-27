//! 6-track ceiling-breaking stress benchmark (pure Rust, zero Python):
//!   1. `coding_so`    : Held-out StackOverflow titles (EN preserve + KO auto-switch)
//!   2. `code_ko_mix`  : Diverse coding+Korean sentences (camelCase, parseJSON, snake_case, kebab-case,
//!                       file.rs에, dir/file.ts에서, std::io::Result를, async/await를, CLI flags, typos)
//!   3. `dev_acronyms` : Common 2-4 char lowercase dev acronyms in KO mode (standalone + particles)
//!   4. `consist`      : Suffix consistency & wobble rate across 8 particle forms (EN & KO words)
//!   5. `context_hard` : Hardest bench_v2 context subsets + real human typos from splits/(dev|test).jsonl
//!   6. `clean_web_fp` : Clean flowing web sentences FP per 10,000 words
use crate::data::{is_hangul, is_ok, is_syll_word, load_bench_v2, load_splits_jsonl, split_of, to_keys_text, Row};
use orot_ml::hangul::{keys_to_hangul, shift_pair, text_to_keys};
use orot_ml::V6Decoder;
use std::collections::HashMap;
use std::fs;
use std::path::Path;

const FORMS: [&str; 8] = ["", "이", "은", "을", "에", "의", "도", "에서"];

fn is_ascii_typeable(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| (0x20..=0x7E).contains(&b)) && s.bytes().any(|b| b.is_ascii_alphabetic())
}

fn build_coding_so(raw_dir: &Path, limit_each: usize) -> Vec<Row> {
    let p = raw_dir.join("so_questions/titles.txt");
    let Ok(txt) = fs::read_to_string(&p) else { return Vec::new() };
    let mut out = Vec::new();
    let mut cnt = 0usize;
    for line in txt.lines() {
        let t = line.trim();
        if t.len() < 12 || t.len() > 70 || !is_ascii_typeable(t) {
            continue;
        }
        if split_of(t) == "train" {
            continue;
        }
        // Keep clean prose-ish coding titles with >= 3 words
        if t.split_whitespace().count() < 3 {
            continue;
        }
        out.push(Row {
            split: "so".into(),
            track: "coding_so".into(),
            mode: "EN".into(),
            keys: format!("{t} "),
            gold: format!("{t} "),
            cat: "so_en_keep".into(),
        });
        out.push(Row {
            split: "so".into(),
            track: "coding_so".into(),
            mode: "KO".into(),
            keys: format!("{t} "),
            gold: format!("{t} "),
            cat: "so_ko_switch".into(),
        });
        cnt += 1;
        if cnt >= limit_each {
            break;
        }
    }
    out
}

fn build_code_ko_mix() -> Vec<Row> {
    // Diverse coding + Korean sentences (identifiers, paths, namespaces, CLI flags, typos)
    let samples: &[(&str, &str, &str, &str)] = &[
        // (mode, keys_raw_with_korean_converted, gold, cat)
        ("KO", "useState로 상태를 바꿨어 ", "useState로 상태를 바꿨어 ", "camelCase+ko"),
        ("KO", "useEffect에서 API를 호출했어 ", "useEffect에서 API를 호출했어 ", "camelCase+ko"),
        ("KO", "parseJSON으로 응답을 파싱해 ", "parseJSON으로 응답을 파싱해 ", "camelUpper+ko"),
        ("KO", "HTMLParser를 새로 만들었어 ", "HTMLParser를 새로 만들었어 ", "upperCamel+ko"),
        ("KO", "getAPIKey가 비어 있어 ", "getAPIKey가 비어 있어 ", "upperCamel+ko"),
        ("KO", "OptionSet은 구조체로 둬 ", "OptionSet은 구조체로 둬 ", "PascalCase+ko"),
        ("KO", "HashMap에서 꺼내면 돼 ", "HashMap에서 꺼내면 돼 ", "PascalCase+ko"),
        ("KO", "StringBuilder로 이어 붙여 ", "StringBuilder로 이어 붙여 ", "PascalCase+ko"),
        ("EN", "setState를 호출하면 렌더링돼 ", "setState를 호출하면 렌더링돼 ", "camelCase+ko"),
        ("EN", "onClick에 핸들러를 넘겨줘 ", "onClick에 핸들러를 넘겨줘 ", "camelCase+ko"),
        ("KO", "user_id가 중복되면 에러야 ", "user_id가 중복되면 에러야 ", "snake_case+ko"),
        ("KO", "max_retry_count를 올렸어 ", "max_retry_count를 올렸어 ", "snake_case+ko"),
        ("KO", "created_at으로 정렬해줘 ", "created_at으로 정렬해줘 ", "snake_case+ko"),
        ("KO", "prev_words를 초기화했어 ", "prev_words를 초기화했어 ", "snake_case+ko"),
        ("KO", "front-end에서 버그가 났어 ", "front-end에서 버그가 났어 ", "kebab-case+ko"),
        ("KO", "zero-copy로 읽으니 빨라 ", "zero-copy로 읽으니 빨라 ", "kebab-case+ko"),
        ("KO", "pull-request를 올렸어 ", "pull-request를 올렸어 ", "kebab-case+ko"),
        ("EN", "word-wrap을 끄고 확인해 ", "word-wrap을 끄고 확인해 ", "kebab-case+ko"),
        ("KO", "main.rs에 코드를 넣었어 ", "main.rs에 코드를 넣었어 ", "file_ext+ko"),
        ("KO", "lib.rs에서 모듈을 내보내 ", "lib.rs에서 모듈을 내보내 ", "file_ext+ko"),
        ("KO", "config.json을 먼저 읽어봐 ", "config.json을 먼저 읽어봐 ", "file_ext+ko"),
        ("KO", "model.orot을 다시 만들었어 ", "model.orot을 다시 만들었어 ", "file_ext+ko"),
        ("KO", "src/main.rs에 추가했어 ", "src/main.rs에 추가했어 ", "path+ko"),
        ("KO", "Cargo.toml을 수정해야 해 ", "Cargo.toml을 수정해야 해 ", "file_ext+ko"),
        ("KO", "README.md를 업데이트했어 ", "README.md를 업데이트했어 ", "file_ext+ko"),
        ("KO", "std::io::Result를 반환해 ", "std::io::Result를 반환해 ", "namespace+ko"),
        ("KO", "std::sync::Mutex로 감쌌어 ", "std::sync::Mutex로 감쌌어 ", "namespace+ko"),
        ("KO", "async/await로 비동기를 처리해 ", "async/await로 비동기를 처리해 ", "slash+ko"),
        ("KO", "git commit하고 push했어 ", "git commit하고 push했어 ", "cmd+ko"),
        ("KO", "cargo build --release로 돌려 ", "cargo build --release로 돌려 ", "cli+ko"),
        ("KO", "cargo test를 전부 통과했어 ", "cargo test를 전부 통과했어 ", "cmd+ko"),
        ("KO", "docker compose로 띄웠어 ", "docker compose로 띄웠어 ", "cmd+ko"),
        ("KO", "npm install을 먼저 실행해 ", "npm install을 먼저 실행해 ", "cmd+ko"),
        ("KO", "python3 script.py를 돌려봐 ", "python3 script.py를 돌려봐 ", "cli+ko"),
        ("KO", "pr을 머지하고 배포했어 ", "pr을 머지하고 배포했어 ", "acronym+ko"),
        ("KO", "pr이 아직 열려 있어 ", "pr이 아직 열려 있어 ", "acronym+ko"),
        ("KO", "api를 호출할 때 토큰을 넣어 ", "api를 호출할 때 토큰을 넣어 ", "acronym+ko"),
        ("KO", "db에서 쿼리를 최적화했어 ", "db에서 쿼리를 최적화했어 ", "acronym+ko"),
        ("KO", "ui가 깨져서 수정했어 ", "ui가 깨져서 수정했어 ", "acronym+ko"),
        ("KO", "sql에서 join을 잘못 썼어 ", "sql에서 join을 잘못 썼어 ", "acronym+ko"),
        ("KO", "jwt를 헤더에 담아 보내 ", "jwt를 헤더에 담아 보내 ", "acronym+ko"),
        ("KO", "rpc로 데몬과 통신해 ", "rpc로 데몬과 통신해 ", "acronym+ko"),
        ("KO", "cpu 사용량이 많이 줄었어 ", "cpu 사용량이 많이 줄었어 ", "acronym+ko"),
        ("KO", "gpu 메모리가 부족하대 ", "gpu 메모리가 부족하대 ", "acronym+ko"),
        ("KO", "ssh로 서버에 접속했어 ", "ssh로 서버에 접속했어 ", "acronym+ko"),
        ("KO", "ci가 통과하면 배포해 ", "ci가 통과하면 배포해 ", "acronym+ko"),
        ("KO", "PR을 올렸는데 확인해줘 ", "PR을 올렸는데 확인해줘 ", "ACRONYM+ko"),
        ("KO", "API의 응답 속도가 빨라졌어 ", "API의 응답 속도가 빨라졌어 ", "ACRONYM+ko"),
        ("KO", "DB를 백업해 두었어 ", "DB를 백업해 두었어 ", "ACRONYM+ko"),
        ("KO", "HTTP 요청을 다시 보냈어 ", "HTTP 요청을 다시 보냈어 ", "ACRONYM+ko"),
        ("KO", "JSON으로 직렬화해서 저장해 ", "JSON으로 직렬화해서 저장해 ", "ACRONYM+ko"),
        ("KO", "SQL을 튜닝해서 속도를 올렸어 ", "SQL을 튜닝해서 속도를 올렸어 ", "ACRONYM+ko"),
        ("KO", "WASM으로 빌드해서 올렸어 ", "WASM으로 빌드해서 올렸어 ", "ACRONYM+ko"),
        // Code + Korean with Dubeolsik typos
        ("KO", "git commit햇어 ", "git commit했어 ", "code+typo"),
        ("KO", "pr을 올렷어 ", "pr을 올렸어 ", "code+typo"),
        ("KO", "useState로 바꿧어 ", "useState로 바꿨어 ", "code+typo"),
        ("KO", "cargo test가 되엇어 ", "cargo test가 되었어 ", "code+typo"),
        ("KO", "user_id가 없엇어 ", "user_id가 없었어 ", "code+typo"),
        ("KO", "main.rs를 고쳣어 ", "main.rs를 고쳤어 ", "code+typo"),
        ("KO", "api를 호출햇는데 안돼 ", "api를 호출했는데 안돼 ", "code+typo"),
        // Pure coding phrases in EN mode (must NOT get mangled)
        ("EN", "fn main() -> Result<(), Error> ", "fn main() -> Result<(), Error> ", "en_code_keep"),
        ("EN", "let mut map = HashMap::new(); ", "let mut map = HashMap::new(); ", "en_code_keep"),
        ("EN", "git rebase -i origin/main ", "git rebase -i origin/main ", "en_code_keep"),
        ("EN", "curl -sS https://example.com/api ", "curl -sS https://example.com/api ", "en_code_keep"),
        ("EN", "select count(*) from users; ", "select count(*) from users; ", "en_code_keep"),
        ("EN", "async fn fetch_user(id: u64) ", "async fn fetch_user(id: u64) ", "en_code_keep"),
        ("EN", "parseJSON(req.body) ", "parseJSON(req.body) ", "en_code_keep"),
        ("EN", "useCallback(() => setCount(c), [c]) ", "useCallback(() => setCount(c), [c]) ", "en_code_keep"),
    ];

    samples
        .iter()
        .map(|&(m, text, gold, cat)| Row {
            split: "code_ko".into(),
            track: "code_ko_mix".into(),
            mode: m.into(),
            keys: to_keys_text(text),
            gold: gold.into(),
            cat: cat.into(),
        })
        .collect()
}

fn build_dev_acronyms() -> Vec<Row> {
    // 2-4 char lowercase dev acronyms; skip ones that form complete common Korean syllables (like "go"->"해", "id"->"양")
    let acronyms = [
        "pr", "api", "db", "ui", "ux", "ci", "cd", "os", "io", "ip", "ts", "js", "py", "rs",
        "sh", "sql", "ssh", "cli", "sdk", "css", "dom", "jwt", "orm", "rpc", "tcp", "udp",
        "dns", "tls", "vpn", "git", "vim", "npm", "pip", "cpu", "gpu", "ram", "ssd", "csv",
        "xml", "yml", "png", "svg", "pdf", "url", "uri", "env", "log", "src", "bin", "lib",
        "pkg", "var", "let", "def", "pub", "mut", "err",
    ];
    let particles = ["", "을", "이", "은", "에", "의", "도"];
    let mut out = Vec::new();
    for &ac in &acronyms {
        let (_, viols) = keys_to_hangul(ac);
        let cat = if viols.is_empty() { "acr_clash" } else { "acr_clean" };
        for &j in &particles {
            let gold = format!("{ac}{j} ");
            let keys = format!("{ac}{} ", to_keys_text(j));
            out.push(Row {
                split: "acr".into(),
                track: "dev_acronyms".into(),
                mode: "KO".into(),
                keys,
                gold,
                cat: cat.into(),
            });
        }
    }
    out
}

fn build_consist(web_dir: &Path, splits: &[String]) -> (Vec<Row>, Vec<(String, String, usize, usize)>) {
    // Returns (rows, groups: (kind_label, word, start_idx, len))
    let mut en_cnt: HashMap<String, usize> = HashMap::new();
    let mut ko_cnt: HashMap<String, usize> = HashMap::new();

    for sp in splits {
        let p = web_dir.join(format!("{sp}.txt"));
        let Ok(txt) = fs::read_to_string(&p) else { continue };
        for line in txt.lines() {
            // English tokens (2..=8 ascii letters bounded by non-alnum)
            let bytes = line.as_bytes();
            let mut i = 0;
            while i < bytes.len() {
                if bytes[i].is_ascii_alphabetic() {
                    let start = i;
                    while i < bytes.len() && bytes[i].is_ascii_alphabetic() {
                        i += 1;
                    }
                    let left_ok = start == 0 || !bytes[start - 1].is_ascii_alphanumeric();
                    let right_ok = i == bytes.len() || !bytes[i].is_ascii_alphanumeric();
                    let len = i - start;
                    if left_ok && right_ok && (2..=8).contains(&len) {
                        let w = line[start..i].to_ascii_lowercase();
                        *en_cnt.entry(w).or_default() += 1;
                    }
                } else {
                    i += 1;
                }
            }
            // Korean stems before common particles
            for tok in line.split_whitespace() {
                let cs: Vec<char> = tok.chars().collect();
                if (3..=6).contains(&cs.len()) && cs.iter().all(|c| ('가'..='힣').contains(c)) {
                    let last = cs[cs.len() - 1];
                    if matches!(last, '은' | '는' | '을' | '를' | '에' | '의' | '도') {
                        let stem: String = cs[..cs.len() - 1].iter().collect();
                        let sl = stem.chars().count();
                        if (2..=4).contains(&sl) {
                            *ko_cnt.entry(stem).or_default() += 1;
                        }
                    }
                }
            }
        }
    }

    let mut en_words: Vec<(String, usize)> = en_cnt.into_iter().filter(|(_, c)| *c >= 5).collect();
    en_words.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    en_words.truncate(400);

    let mut ko_words: Vec<(String, usize)> = ko_cnt.into_iter().collect();
    ko_words.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    let ko_sample: Vec<String> = ko_words.into_iter().take(3000).step_by(5).map(|x| x.0).collect();

    let mut rows = Vec::new();
    let mut groups = Vec::new();
    for (label, words) in [("EN", en_words.iter().map(|x| x.0.as_str()).collect::<Vec<_>>()), ("KO", ko_sample.iter().map(String::as_str).collect::<Vec<_>>())] {
        for mode in ["KO", "EN"] {
            let gname = format!("{label}_{mode}");
            for &w in &words {
                let start = rows.len();
                for &j in &FORMS {
                    let gold = format!("{w}{j} ");
                    rows.push(Row {
                        split: "consist".into(),
                        track: "consist".into(),
                        mode: mode.into(),
                        keys: to_keys_text(&gold),
                        gold,
                        cat: gname.clone(),
                    });
                }
                groups.push((gname.clone(), w.to_string(), start, FORMS.len()));
            }
        }
    }
    (rows, groups)
}

fn build_context_hard(bench_dir: &Path, bench_splits: &[String], human_jsonl: &Path) -> Vec<Row> {
    let mut out = Vec::new();
    if let Ok(rows) = load_bench_v2(bench_dir, bench_splits) {
        for r in rows {
            let gc = format!("{}/{}", r.track, r.cat);
            if matches!(
                gc.as_str(),
                "typo/맥락 Shift"
                    | "typo/맥락 순서"
                    | "typo/밀린 Shift"
                    | "mixed/짧은 약어"
                    | "hard/새+영어 낱말"
                    | "guard/맥락 원형"
                    | "guard/맥락 원형 순서"
            ) {
                out.push(Row { track: "context_hard".into(), cat: gc, ..r });
            }
        }
    }
    // Add real human Pure3 token-level errors from splits/(dev|test).jsonl
    // (evaluated directly on the erroneous word so multi-typo sentences don't zero out accuracy).
    if let Ok(items) = load_splits_jsonl(human_jsonl) {
        let mut added = 0usize;
        let mut seen = std::collections::HashSet::new();
        for it in items {
            for (e, c) in it.token_errors {
                if !is_syll_word(&c) || e == c {
                    continue;
                }
                let ek = to_keys_text(&e);
                let ck = to_keys_text(&c);
                let is_pure3 = if ek.len() == ck.len() {
                    let diffs: Vec<usize> = ek.bytes().zip(ck.bytes()).enumerate().filter_map(|(i, (a, b))| (a != b).then_some(i)).collect();
                    (!diffs.is_empty() && diffs.iter().all(|&i| ek.as_bytes()[i].eq_ignore_ascii_case(&ck.as_bytes()[i])))
                        || (diffs.len() == 2 && diffs[1] == diffs[0] + 1 && ek.as_bytes()[diffs[0]] == ck.as_bytes()[diffs[1]] && ek.as_bytes()[diffs[1]] == ck.as_bytes()[diffs[0]])
                } else if ek.len() == ck.len() + 1 {
                    (0..ek.len()).any(|i| {
                        let ch = ek.as_bytes()[i].to_ascii_lowercase();
                        let adj = i.checked_sub(1).is_some_and(|j| ek.as_bytes()[j].to_ascii_lowercase() == ch)
                            || ek.as_bytes().get(i + 1).is_some_and(|b| b.to_ascii_lowercase() == ch);
                        adj && ek.bytes().take(i).chain(ek.bytes().skip(i + 1)).eq(ck.bytes())
                    })
                } else {
                    false
                };
                if !is_pure3 || !seen.insert((ek.clone(), c.clone())) {
                    continue;
                }
                out.push(Row {
                    split: "human".into(),
                    track: "context_hard".into(),
                    mode: "KO".into(),
                    keys: format!("{ek} "),
                    gold: format!("{c} "),
                    cat: "human_pure3_tok".into(),
                });
                added += 1;
                if added >= 800 {
                    break;
                }
            }
            if added >= 800 {
                break;
            }
        }
    }
    out
}

fn build_clean_web_fp(web_dir: &Path, splits: &[String], limit: usize) -> Vec<Row> {
    let mut out = Vec::new();
    for sp in splits {
        let p = web_dir.join(format!("{sp}.txt"));
        let Ok(txt) = fs::read_to_string(&p) else { continue };
        for line in txt.lines() {
            let s = line.trim();
            let wc = s.split_whitespace().count();
            if wc < 4 || wc > 18 || s.len() > 180 {
                continue;
            }
            // Only keep clean Korean+ASCII sentences
            if !s.chars().all(|c| is_hangul(c) || c.is_ascii()) {
                continue;
            }
            out.push(Row {
                split: sp.clone(),
                track: "clean_web_fp".into(),
                mode: "KO".into(),
                keys: format!("{} ", to_keys_text(s)),
                gold: format!("{s} "),
                cat: "web_ko_clean".into(),
            });
            if out.len() >= limit {
                return out;
            }
        }
    }
    out
}

fn real_shift_loss_variant(w: &str, oracle: &V6Decoder) -> Option<String> {
    let ks = text_to_keys(w);
    let b = ks.as_bytes();
    for i in 0..b.len() {
        if b[i].is_ascii_uppercase() {
            let mut nk = b.to_vec();
            nk[i] = b[i].to_ascii_lowercase();
            let s = std::str::from_utf8(&nk).ok()?;
            let (cand, viols) = keys_to_hangul(s);
            if viols.is_empty() && cand != w && is_syll_word(&cand) && oracle.morph_vocab_logp(&cand) > -14.0 {
                return Some(cand);
            }
        }
    }
    None
}

fn real_trans_variant(w: &str, oracle: &V6Decoder) -> Option<String> {
    let ks = text_to_keys(w);
    let b = ks.as_bytes();
    for i in 0..b.len().saturating_sub(1) {
        if b[i] == b[i + 1] {
            continue;
        }
        let mut nk = b.to_vec();
        nk.swap(i, i + 1);
        let s = std::str::from_utf8(&nk).ok()?;
        let (cand, viols) = keys_to_hangul(s);
        if viols.is_empty() && cand != w && is_syll_word(&cand) && oracle.morph_vocab_logp(&cand) > -14.0 {
            return Some(cand);
        }
    }
    None
}

fn is_confusable_clean(w: &str, oracle: &V6Decoder) -> bool {
    let ks = text_to_keys(w);
    let b = ks.as_bytes();
    // Can be produced by shift loss from a real word (e.g. 대<-때, 분<-뿐, 산<-싼)
    for i in 0..b.len() {
        if let Some(sp) = shift_pair(b[i]) {
            if sp.is_ascii_uppercase() {
                let mut nk = b.to_vec();
                nk[i] = sp;
                if let Ok(s) = std::str::from_utf8(&nk) {
                    let (cand, viols) = keys_to_hangul(s);
                    if viols.is_empty() && cand != w && is_syll_word(&cand) && oracle.morph_vocab_logp(&cand) > -13.0 {
                        return true;
                    }
                }
            }
        }
    }
    real_trans_variant(w, oracle).is_some()
}

fn is_pure3_pair(e: &str, c: &str) -> bool {
    let ek = to_keys_text(e);
    let ck = to_keys_text(c);
    if ek.len() == ck.len() {
        let diffs: Vec<usize> = ek.bytes().zip(ck.bytes()).enumerate().filter_map(|(i, (a, b))| (a != b).then_some(i)).collect();
        (!diffs.is_empty() && diffs.iter().all(|&i| ek.as_bytes()[i].eq_ignore_ascii_case(&ck.as_bytes()[i])))
            || (diffs.len() == 2 && diffs[1] == diffs[0] + 1 && ek.as_bytes()[diffs[0]] == ck.as_bytes()[diffs[1]] && ek.as_bytes()[diffs[1]] == ck.as_bytes()[diffs[0]])
    } else if ek.len() == ck.len() + 1 {
        (0..ek.len()).any(|i| {
            let ch = ek.as_bytes()[i].to_ascii_lowercase();
            let adj = i.checked_sub(1).is_some_and(|j| ek.as_bytes()[j].to_ascii_lowercase() == ch)
                || ek.as_bytes().get(i + 1).is_some_and(|b| b.to_ascii_lowercase() == ch);
            adj && ek.bytes().take(i).chain(ek.bytes().skip(i + 1)).eq(ck.bytes())
        })
    } else {
        false
    }
}

fn build_bidir_sent(root: &Path, web_dir: &Path, web_splits: &[String], human_jsonl: &Path) -> Vec<Row> {
    let Ok(oracle) = V6Decoder::load_from_path(root.join("models/model.orot")) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let (mut n_shift, mut n_trans, mut n_clean) = (0usize, 0usize, 0usize);
    let mut used = std::collections::HashSet::new();
    for sp in web_splits {
        let p = web_dir.join(format!("{sp}.txt"));
        let Ok(txt) = fs::read_to_string(&p) else { continue };
        for line in txt.lines() {
            if n_shift >= 400 && n_trans >= 400 && n_clean >= 400 {
                break;
            }
            let s = line.trim();
            let ws: Vec<&str> = s.split_whitespace().collect();
            if !(5..=14).contains(&ws.len()) || s.len() > 160 || !s.chars().all(|c| is_hangul(c) || c.is_ascii()) {
                continue;
            }
            if !used.insert(s.to_string()) {
                continue;
            }
            let mut matched = false;
            if n_shift < 400 {
                for i in 1..ws.len() - 1 {
                    let w = ws[i];
                    if !is_syll_word(w) || !(1..=4).contains(&w.chars().count()) {
                        continue;
                    }
                    if let Some(cor) = real_shift_loss_variant(w, &oracle) {
                        let mut toks = ws.clone();
                        toks[i] = &cor;
                        let err_s = toks.join(" ");
                        out.push(Row {
                            split: sp.clone(),
                            track: "bidir_sent".into(),
                            mode: "KO".into(),
                            keys: format!("{} ", to_keys_text(&err_s)),
                            gold: format!("{s} "),
                            cat: "sent_ctx_shift".into(),
                        });
                        n_shift += 1;
                        matched = true;
                        break;
                    }
                }
            }
            if !matched && n_trans < 400 {
                for i in 1..ws.len() - 1 {
                    let w = ws[i];
                    if !is_syll_word(w) || !(1..=4).contains(&w.chars().count()) {
                        continue;
                    }
                    if let Some(cor) = real_trans_variant(w, &oracle) {
                        let mut toks = ws.clone();
                        toks[i] = &cor;
                        let err_s = toks.join(" ");
                        out.push(Row {
                            split: sp.clone(),
                            track: "bidir_sent".into(),
                            mode: "KO".into(),
                            keys: format!("{} ", to_keys_text(&err_s)),
                            gold: format!("{s} "),
                            cat: "sent_ctx_trans".into(),
                        });
                        n_trans += 1;
                        matched = true;
                        break;
                    }
                }
            }
            if !matched && n_clean < 400 {
                for i in 1..ws.len() - 1 {
                    let w = ws[i];
                    if is_syll_word(w) && (1..=4).contains(&w.chars().count()) && is_confusable_clean(w, &oracle) {
                        out.push(Row {
                            split: sp.clone(),
                            track: "bidir_sent".into(),
                            mode: "KO".into(),
                            keys: format!("{} ", to_keys_text(s)),
                            gold: format!("{s} "),
                            cat: "sent_ctx_clean".into(),
                        });
                        n_clean += 1;
                        break;
                    }
                }
            }
        }
    }
    // Full-sentence real human pure3 single-error items
    if let Ok(items) = load_splits_jsonl(human_jsonl) {
        let mut n_hum = 0usize;
        for it in items {
            if n_hum >= 400 {
                break;
            }
            if it.token_errors.len() != 1 {
                continue;
            }
            let (ref e, ref c) = it.token_errors[0];
            if !is_syll_word(c) || e == c || !is_pure3_pair(e, c) {
                continue;
            }
            let s = it.cor_sentence.trim();
            if !s.chars().all(|ch| is_hangul(ch) || ch.is_ascii()) {
                continue;
            }
            let ws: Vec<&str> = s.split_whitespace().collect();
            if !(3..=18).contains(&ws.len()) {
                continue;
            }
            let Some(pos) = ws.iter().position(|&w| w == c) else { continue };
            let mut toks = ws.clone();
            toks[pos] = e;
            let err_s = toks.join(" ");
            out.push(Row {
                split: "human".into(),
                track: "bidir_sent".into(),
                mode: "KO".into(),
                keys: format!("{} ", to_keys_text(&err_s)),
                gold: format!("{s} "),
                cat: "human_pure3_sent".into(),
            });
            n_hum += 1;
        }
    }
    out
}

pub struct HardSuite {
    pub coding_so: Vec<Row>,
    pub code_ko_mix: Vec<Row>,
    pub dev_acronyms: Vec<Row>,
    pub consist: Vec<Row>,
    pub consist_groups: Vec<(String, String, usize, usize)>,
    pub context_hard: Vec<Row>,
    pub bidir_sent: Vec<Row>,
    pub clean_web_fp: Vec<Row>,
}

pub fn build_suite(root: &Path, web_splits: &[String], bench_splits: &[String], human_split: &str) -> HardSuite {
    let raw_dir = root.join("ml/data/raw");
    let web_dir = root.join("ml/data/web_ko");
    let bench_dir = root.join("ml/data/bench_v2");
    let human_jsonl = root.join(format!("ml/data/splits/{human_split}.jsonl"));
    let (consist, consist_groups) = build_consist(&web_dir, web_splits);
    HardSuite {
        coding_so: build_coding_so(&raw_dir, 500),
        code_ko_mix: build_code_ko_mix(),
        dev_acronyms: build_dev_acronyms(),
        consist,
        consist_groups,
        context_hard: build_context_hard(&bench_dir, bench_splits, &human_jsonl),
        bidir_sent: build_bidir_sent(root, &web_dir, web_splits, &human_jsonl),
        clean_web_fp: build_clean_web_fp(&web_dir, web_splits, 3000),
    }
}

pub fn print_hard_report(label: &str, suite: &HardSuite, run_fn: impl Fn(&[Row]) -> (Vec<String>, f64, f64)) {
    println!("\n=== Hard Stress Suite: {label} ===");
    let tracks: [(&str, &[Row]); 6] = [
        ("coding_so", &suite.coding_so),
        ("code_ko_mix", &suite.code_ko_mix),
        ("dev_acronyms", &suite.dev_acronyms),
        ("context_hard", &suite.context_hard),
        ("bidir_sent", &suite.bidir_sent),
        ("clean_web_fp", &suite.clean_web_fp),
    ];
    for (name, rows) in tracks {
        if rows.is_empty() {
            continue;
        }
        let (preds, us_per_w, held_pct) = run_fn(rows);
        let mut by_cat: HashMap<&str, (usize, usize)> = HashMap::new();
        let (mut ok_all, mut words_all, mut word_fp) = (0usize, 0usize, 0usize);
        for (r, p) in rows.iter().zip(&preds) {
            let ok = is_ok(&r.gold, p);
            ok_all += ok as usize;
            let e = by_cat.entry(r.cat.as_str()).or_default();
            e.0 += ok as usize;
            e.1 += 1;
            if name == "clean_web_fp" {
                let gw: Vec<&str> = r.gold.split_whitespace().collect();
                let pw: Vec<&str> = p.split_whitespace().collect();
                words_all += gw.len();
                for (i, g) in gw.iter().enumerate() {
                    if pw.get(i) != Some(g) {
                        word_fp += 1;
                    }
                }
            }
        }
        if name == "clean_web_fp" {
            let fp10k = 10_000.0 * word_fp as f64 / words_all.max(1) as f64;
            println!(
                "  {name:<14} sent_ok={:6.2}% ({ok_all}/{}) | word_FP={word_fp}/{words_all} ({fp10k:.1}/10k words) | {us_per_w:.1}us/w | held={held_pct:.2}%",
                100.0 * ok_all as f64 / rows.len() as f64,
                rows.len()
            );
        } else {
            println!(
                "  {name:<14} {:6.2}% ({ok_all}/{}) | {us_per_w:.1}us/w | held={held_pct:.2}%",
                100.0 * ok_all as f64 / rows.len() as f64,
                rows.len()
            );
            let mut cats: Vec<_> = by_cat.into_iter().collect();
            cats.sort_by_key(|x| x.0);
            for (c, (ok, tot)) in cats {
                println!("      {c:<28} {:6.2}% ({ok}/{tot})", 100.0 * ok as f64 / tot.max(1) as f64);
            }
        }
    }
    if !suite.consist.is_empty() {
        let (preds, us_per_w, held_pct) = run_fn(&suite.consist);
        let hits: Vec<bool> = suite.consist.iter().zip(&preds).map(|(r, p)| is_ok(&r.gold, p)).collect();
        let mut by_g: HashMap<&str, (usize, usize, usize)> = HashMap::new(); // (tot, all_ok, wobble)
        for (g, _, start, len) in &suite.consist_groups {
            let cnt = hits[*start..*start + *len].iter().filter(|&&h| h).count();
            let e = by_g.entry(g.as_str()).or_default();
            e.0 += 1;
            e.1 += (cnt == *len) as usize;
            e.2 += (cnt > 0 && cnt < *len) as usize;
        }
        println!("  {:<14} | {us_per_w:.1}us/w | held={held_pct:.2}%", "consist");
        let mut gs: Vec<_> = by_g.into_iter().collect();
        gs.sort_by_key(|x| x.0);
        for (g, (tot, all_ok, wob)) in gs {
            println!(
                "      {g:<10} all8_ok={:5.1}%  wobble={:5.1}%  ({tot} words)",
                100.0 * all_ok as f64 / tot.max(1) as f64,
                100.0 * wob as f64 / tot.max(1) as f64
            );
        }
    }
}

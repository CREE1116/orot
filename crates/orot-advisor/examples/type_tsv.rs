//! 한 자판으로 문장을 실제 엔진에 쳐 보고 맞힌 비율을 잰다 (`ml/scripts/bench_layout.py`).
//!   type_tsv 모델 dubeol|sebeol [틀린 것 보일 개수] < 종류\t시작모드\t화면에 남아야 할 글
use orot_advisor::{Model, ModelAdvisor};
use orot_core::{KeyEvent, KeyStroke, Layout, Mode, OrotEngine};
use std::collections::BTreeMap;
use std::io::BufRead;

/// 글자 하나를 치는 글쇠들: 그 글자가 나올 때까지 글쇠를 하나씩 붙여 본다
fn keys_of(layout: Layout, c: char, korean: bool, memo: &mut BTreeMap<char, Option<String>>) -> Option<String> {
    if c == ' ' || c.is_ascii_alphabetic() || c.is_ascii() && !korean {
        return Some(c.to_string());
    }
    memo.entry(c)
        .or_insert_with(|| {
            // 같은 글자면 Shift 없는 글쇠로 친다
            let mut singles: Vec<String> = ('!'..='~').map(String::from).collect();
            singles.sort_by_key(|k| k.bytes().any(|b| b.is_ascii_uppercase()));
            let mut from = vec![String::new()];
            // 자판에 없는 기호는 영문 글쇠로 친다
            if c.is_ascii() {
                return Some(singles.into_iter().find(|k| layout.compose(k) == c.to_string()).unwrap_or_else(|| c.to_string()));
            }
            for _ in 0..5 {
                let mut next = Vec::new();
                for f in &from {
                    for k in &singles {
                        let s = format!("{f}{k}");
                        let t = layout.compose(&s);
                        if t == c.to_string() {
                            return Some(s);
                        }
                        // 초성·중성이 이미 어긋났으면 버린다
                        let mut cs = t.chars();
                        let (Some(g), None) = (cs.next(), cs.next()) else { continue };
                        if toward(g, c) {
                            next.push(s);
                        }
                    }
                }
                from = next;
            }
            None
        })
        .clone()
}

fn toward(g: char, c: char) -> bool {
    const CHO: &str = "ㄱㄲㄴㄷㄸㄹㅁㅂㅃㅅㅆㅇㅈㅉㅊㅋㅌㅍㅎ";
    let Some(i) = (c as u32).checked_sub(0xAC00).filter(|&i| i < 11172) else { return true };
    let cho = CHO.chars().nth((i / 588) as usize);
    match (g as u32).checked_sub(0xAC00).filter(|&j| j < 11172) {
        Some(j) => j / 588 == i / 588 && (j / 28 == i / 28 || j % 28 == 0),
        None => Some(g) == cho || CHO.chars().position(|x| x == g).map(|p| p + 1) == cho.and_then(|c| CHO.chars().position(|x| x == c)),
    }
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let layout = if a[2] == "sebeol" { Layout::Sebeolsik } else { Layout::Dubeolsik };
    let mut model = Model::load_from_path(&a[1]).expect("모델");
    model.set_learning(false);
    let mut e = OrotEngine::with_advisor(ModelAdvisor::new(Some(model)));
    e.set_layout(layout);
    let mut show: usize = a.get(3).and_then(|n| n.parse().ok()).unwrap_or(0);
    let (mut memo, mut score) = (BTreeMap::new(), BTreeMap::<String, [usize; 3]>::new());
    for line in std::io::stdin().lock().lines().map_while(Result::ok) {
        let p: Vec<&str> = line.split('\t').collect();
        let s = score.entry(p[0].to_string()).or_default();
        // 숫자와 기호는 바로 앞(없으면 뒤) 글자의 말로 친다
        let is_ko = |c: char| !c.is_ascii() && c.is_alphabetic();
        let mut korean = p[2].chars().find(|c| c.is_alphabetic()).is_some_and(is_ko);
        let typed = p[2].chars().map(|c| {
            if c.is_alphabetic() {
                korean = is_ko(c);
            }
            keys_of(layout, c, korean, &mut memo)
        });
        let Some(keys) = typed.collect::<Option<String>>() else {
            s[2] += 1;
            continue;
        };
        e.force_commit();
        e.set_mode(if p[1] == "EN" { Mode::English } else { Mode::Korean });
        // 모드는 문장 앞에서 맞춰 둔 것이지 방금 누른 것이 아니다
        e.force_commit();
        let mut out = String::new();
        for c in keys.chars() {
            let r = e.handle_key(match c {
                ' ' => KeyEvent::Space,
                c if c.is_ascii_alphabetic() => KeyEvent::Letter(KeyStroke::new(c, c.is_ascii_uppercase())),
                c => KeyEvent::Punct(c),
            });
            out.push_str(&r.commit.unwrap_or_default());
            if !r.consume_key {
                out.push(c);
            }
        }
        out.push_str(&e.force_commit().commit.unwrap_or_default());
        let ok = out == p[2];
        s[0] += ok as usize;
        s[1] += 1;
        if !ok && show > 0 {
            show -= 1;
            eprintln!("{}\t{}\t{}\t{}\t{}", p[0], p[1], keys, p[2], out);
        }
    }
    for (k, [ok, n, skip]) in score {
        println!("{k}\t{ok}\t{n}\t{skip}");
    }
}

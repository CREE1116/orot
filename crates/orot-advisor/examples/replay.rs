//! 벤치용 키 재생기 (`ml/scripts/run_bench.py`). 표준 입력 한 줄에 요청 하나:
//!   K\t세션\t종류\t글자코드\tShift | M\t세션\t0|1 | C\t세션   →   R\t모드\t확정\t밑줄\t_\t소비
use orot_advisor::{Model, ModelAdvisor};
use orot_core::{KeyEvent, KeyStroke, Mode, OrotEngine};
use std::io::{BufRead, Write};

fn main() {
    let path = std::env::args().nth(1).expect("모델 경로");
    let mut model = Model::load_from_path(path).expect("모델");
    model.set_learning(false); // 앞 문제에서 배우면 문제 순서가 점수를 바꾼다
    let mut e = OrotEngine::with_advisor(ModelAdvisor::new(Some(model)));
    let mut out = std::io::BufWriter::new(std::io::stdout().lock());
    let mut session = String::new();
    for line in std::io::stdin().lock().lines().map_while(Result::ok) {
        let p: Vec<&str> = line.split('\t').collect();
        if p[1] != session {
            session = p[1].to_string();
            e.set_mode(Mode::Korean);
            e.force_commit();
        }
        let ch = p.get(3).and_then(|c| char::from_u32(c.parse().ok()?)).unwrap_or(' ');
        let r = match (p[0], p[2..].first().copied()) {
            ("M", Some(m)) => e.set_mode(if m == "1" { Mode::English } else { Mode::Korean }),
            ("K", Some("0")) => e.handle_key(KeyEvent::Letter(KeyStroke::new(ch, p[4] == "1"))),
            ("K", Some("1")) => e.handle_key(KeyEvent::Space),
            ("K", Some("2")) => e.handle_key(KeyEvent::Enter),
            ("K", Some("4")) => e.handle_key(KeyEvent::Backspace),
            ("K", Some("7")) => e.handle_key(KeyEvent::Punct(ch)),
            ("C", _) => e.force_commit(),
            _ => panic!("모르는 요청: {line}"),
        };
        writeln!(out, "R\t{}\t{}\t{}\t0\t{}", (r.mode == Mode::English) as u8, r.commit.unwrap_or_default(), r.preedit, r.consume_key as u8).unwrap();
    }
}

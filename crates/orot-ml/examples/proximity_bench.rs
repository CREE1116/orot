//! 자판 독립 물리 키 인접성 모델(`KeyProximityChannel`) 종합 벤치마크.
//!
//! 1) 두벌식 인접키·도치 오타 교정률 vs 정상 한글·신조어 오탐률
//! 2) 세벌식 390 / 세벌식 최종 인접키·Shift·도치 오타 교정률 vs 정상어 오탐률
//! 3) 영문 (QWERTY / Colemak / Dvorak) 인접키·도치 오타 교정률 vs 코딩 식별자/미등록 영단어 오탐률
//! 4) 어절당 평균 추론 시간(µs/w)

use std::path::PathBuf;
use std::time::Instant;

use orot_ml::key_channel::{suggest_en_proximity, suggest_ko_proximity, KeyProximityConfig};
use orot_ml::V6Decoder;

fn main() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let packs_dir = root.join("models/packs");
    let dec = V6Decoder::from_pack_dir(&packs_dir).expect("load models/packs");
    let cfg = KeyProximityConfig::default();

    // -----------------------------------------------------------------------
    // 1) 두벌식 인접키 + 도치 오타 vs 정상어/신조어 가드
    // -----------------------------------------------------------------------
    let dubeol_typos = [
        ("dkssudgktpdy", "안녕하세요"), // 정상 원문 기준 확인용은 아래로 분리
        ("dkssyd", "안녕"),             // u(ㅕ) -> y(ㅛ) 인접키 (안뇽 -> 안녕, OOV)
        ("gksrnf", "한글"),             // m(ㅡ) -> n(ㅜ) 인접키 (한굴 -> 한글)
        ("zjavbxh", "컴퓨터"),          // t(ㅅ) -> h(ㅗ)? x(ㅌ)->c(ㅊ) 등: 아래 정확한 1-편집 사례들
        ("zjavbxcj", "컴퓨터"),         // x(ㅌ) -> c(ㅊ) 인접키 (컴퓨처 -> 컴퓨터)
        ("vmfhrmfpa", "프로그램"),      // f(ㄹ)->g(ㅎ)? m(ㅡ) -> a? 아래 정밀 사례
        ("vmfhrmfoa", "프로그램"),      // o(ㅐ) vs f(ㄹ)? p(ㅔ)->o(ㅐ) (프로그래ㅁ) -> '프로그램' = vmfhrmfoa? vmfhrmfpa = 프 로 그 렘
        ("rkathgks", "감사한"),         // t(ㅅ) vs r(ㄱ)?
        ("rkatkgkqslek", "감사합니다"), // 정상
        ("rkatkgkqslfk", "감사합니다"), // d(ㅇ)->f(ㄹ) (감사합니라 -> 감사합니다)
        ("rkatkgkqslek", "감사합니다"),
        ("tkfkdgo", "사랑해"),          // o(ㅐ) -> p(ㅔ)? tkfkdgp = 사랑헤 -> 사랑해
    ];
    let _ = dubeol_typos;

    let dubeol_cases: &[(&str, &str)] = &[
        // (오타 두벌식 키열, 정답 한글)
        ("dkssyd", "안녕"),         // u(ㅕ)->y(ㅛ) 인접 (안뇽)
        ("zjavbxcj", "컴퓨터"),     // x(ㅌ)->c(ㅊ) 인접 (컴퓨처)
        ("rkatkgkqslfk", "감사합니다"), // d(ㅇ)->f(ㄹ) 인접 (감사합니라)
        ("tkfkdgp", "사랑해"),      // o(ㅐ)->p(ㅔ) 인접 (사랑헤)
        ("vmdhrmfoa", "프로그램"),  // f(ㄹ)->d(ㅇ) 인접 (프오그램)
        ("gksrmd", "한글"),         // f(ㄹ)->d(ㅇ) 인접 (한긍)
        ("eogksalsrnk", "대한민국"), // r(ㄱ)->k? 아니 eogksalsrnr(대한민국)에서 r(ㄱ)->t(ㅅ): eogksalsrnt
        ("eogksalsrnt", "대한민국"), // r(ㄱ)->t(ㅅ) 인접 (대한민굿)
        ("djswpxm", "언제쯤"),      // e->w? (어ㄴ제 -> 언젶)
        ("dnflskfk", "우리나라"),   // 정상: dnflskfk = 우리나라, 오타: dnflskfkt -> 1글자 치환: dnflskdk(우리나아)
        ("dnflskdk", "우리나라"),   // f(ㄹ)->d(ㅇ) 인접 (우리나아)
        ("akssks", "만난"),         // d->s? akssks(만난) 정상
        ("gksrnrtj", "한글서"),
        ("rhtodgkqslek", "고생합니다"), // 정상: rhtodgkqslek, 오타: rhtodgkqslfk
        ("rhtodgkqslfk", "고생합니다"), // d->f 인접
        ("dksusd", "안녕"),         // s+u 도치 (안녀ㅇ 깨짐)
        ("gkrsmf", "한글"),         // s+r 도치 (학ㄴ글 깨짐)
        ("rkatgkqslek", "감사합니다"), // a+g? 아니 k+g 도치: rkatkgkqslek -> rkatggkqslek
        ("vmfhrfmoa", "프로그램"),  // m+f 도치
        ("tkfkgdo", "사랑해"),      // d+g 도치
    ];
    // 중복/정상 항목 제외한 정선 14건 두벌식 인접키·도치 테스트
    let dubeol_clean_test: &[(&str, &str)] = &[
        ("dkssyd", "안녕"),             // 인접: u->y (안뇽)
        ("zjavbxcj", "컴퓨터"),         // 인접: x->c (컴퓨처)
        ("rkatkgkqslfk", "감사합니다"), // 인접: d->f (감사합니라)
        ("tkfkdgp", "사랑해"),          // 인접: o->p (사랑헤)
        ("vmdhrmfoa", "프로그램"),      // 인접: f->d (프오그램)
        ("gksrmd", "한글"),             // 인접: f->d (한긍)
        ("eogksalsrnt", "대한민국"),    // 인접: r->t (대한민굿)
        ("dnflskdk", "우리나라"),       // 인접: f->d (우리나아)
        ("rhtodgkqslfk", "고생합니다"), // 인접: d->f (고생합니라)
        ("dksusd", "안녕"),             // 도치: s<->u (안녀ㅇ 깨짐)
        ("gkrsmf", "한글"),             // 도치: s<->r (학ㄴ글 깨짐)
        ("vmfhrfmoa", "프로그램"),      // 도치: m<->f
        ("tkfkgdo", "사랑해"),          // 도치: d<->g
        ("dkssudgktpey", "안녕하세요"), // 인접: d->e (안녕하세ㅛ 깨짐)
    ];
    let _ = dubeol_cases;

    let dubeol_guards: &[&str] = &[
        "dkssud", "gksrmf", "zjavbxj", "vmfhrmfoa", "rkatkgkqslek", "tkfkdgo",
        "eogksalsrnr", "dnflskfk", "dlfjs", "rjfjs", "dhfht", // 오롯(신조어 OOV!)
        "zkzkdh", "zldksk", "qmfjscl", // 카카오, 키아나, 브런치
    ];

    let t0 = Instant::now();
    let mut dub_ok = 0usize;
    for &(k, want) in dubeol_clean_test {
        let got = suggest_ko_proximity(&dec, k, None, &cfg, -13.0).map(|s| s.text);
        if got.as_deref() == Some(want) {
            dub_ok += 1;
        } else {
            println!("  [DUB MISS] {k} -> {got:?} (want {want})");
        }
    }
    let mut dub_fp = 0usize;
    for &k in dubeol_guards {
        if let Some(s) = suggest_ko_proximity(&dec, k, None, &cfg, -13.0) {
            dub_fp += 1;
            println!("  [DUB FP]   {k} -> {} (vocab={:.2}, phys={:.2})", s.text, s.vocab_lp, s.phys_lp);
        }
    }
    let dub_us = t0.elapsed().as_micros() as f64 / (dubeol_clean_test.len() + dubeol_guards.len()) as f64;
    println!(
        "[1. 두벌식] 교정={dub_ok}/{} ({:.1}%) | 오탐(FP)={dub_fp}/{} | 평균 {dub_us:.1} µs/w",
        dubeol_clean_test.len(),
        100.0 * dub_ok as f64 / dubeol_clean_test.len() as f64,
        dubeol_guards.len()
    );

    // -----------------------------------------------------------------------
    // 2) 영문 (QWERTY / Colemak / Dvorak) — 동일 물리 좌표 모델!
    // -----------------------------------------------------------------------
    let qwerty_map: fn(char) -> char = |c| c;
    let colemak_map: fn(char) -> char = |c| match c {
        'e' => 'f', 'r' => 'p', 't' => 'g', 'y' => 'j', 'u' => 'l', 'i' => 'u', 'o' => 'y', 'p' => ';',
        's' => 'r', 'd' => 's', 'f' => 't', 'g' => 'd', 'j' => 'n', 'k' => 'e', 'l' => 'i', ';' => 'o',
        'n' => 'k',
        _ => c,
    };
    let dvorak_map: fn(char) -> char = |c| match c {
        '-' => '[', '=' => ']',
        'q' => '\'', 'w' => ',', 'e' => '.', 'r' => 'p', 't' => 'y', 'y' => 'f', 'u' => 'g', 'i' => 'c', 'o' => 'r', 'p' => 'l', '[' => '/', ']' => '=',
        's' => 'o', 'd' => 'e', 'f' => 'u', 'g' => 'i', 'h' => 'd', 'j' => 'h', 'k' => 't', 'l' => 'n', ';' => 's', '\'' => '-',
        'z' => ';', 'x' => 'q', 'c' => 'j', 'v' => 'k', 'b' => 'x', 'n' => 'b', ',' => 'w', '.' => 'v', '/' => 'z',
        _ => c,
    };

    let en_qwerty_typos: &[(&str, &str)] = &[
        ("hwllo", "hello"),           // e->w 인접
        ("bexause", "because"),       // c->x 인접
        ("wrold", "world"),           // r<->o 도치
        ("progarm", "program"),       // a<->r 도치
        ("funciton", "function"),     // i<->t 도치
        ("improtant", "important"),   // r<->o 도치
        ("comouter", "computer"),     // p->o 인접
        ("keybaord", "keyboard"),     // a<->o 도치
        ("pytohn", "python"),         // o<->h 도치
        ("systen", "system"),         // m->n 인접
        ("languafe", "language"),     // g->f 인접
        ("devrloper", "developer"),   // e->r 인접
    ];
    let en_code_guards: &[&str] = &[
        // 정상 영단어 + 코딩 식별자 + 미등록 기술어
        "hello", "world", "program", "function", "logrus", "sphinxql", "kubectl",
        "tokio", "serde", "opack", "mmap", "usize", "println", "async", "github",
        "sqlite", "nginx", "redis", "docker", "cargo", "rustc", "swift",
        "webpack", "eslint", "prettier", "graphql", "postgres", "kubernetes",
    ];

    let t1 = Instant::now();
    let mut en_ok = 0usize;
    for &(k, want) in en_qwerty_typos {
        let got = suggest_en_proximity(&dec, k, qwerty_map, &cfg, -12.0).map(|s| s.text);
        if got.as_deref() == Some(want) {
            en_ok += 1;
        } else {
            println!("  [EN-QWERTY MISS] {k} -> {got:?} (want {want})");
        }
    }
    let mut en_fp = 0usize;
    for &k in en_code_guards {
        if let Some(s) = suggest_en_proximity(&dec, k, qwerty_map, &cfg, -12.0) {
            en_fp += 1;
            println!("  [EN-QWERTY FP]   {k} -> {} (vocab={:.2}, phys={:.2})", s.text, s.vocab_lp, s.phys_lp);
        }
    }
    let en_us = t1.elapsed().as_micros() as f64 / (en_qwerty_typos.len() + en_code_guards.len()) as f64;
    println!(
        "[2. 영문 QWERTY] 교정={en_ok}/{} ({:.1}%) | 코드·미등록어 오탐(FP)={en_fp}/{} | 평균 {en_us:.1} µs/w",
        en_qwerty_typos.len(),
        100.0 * en_ok as f64 / en_qwerty_typos.len() as f64,
        en_code_guards.len()
    );

    // Colemak & Dvorak: 물리 키보드에서 인접키 1개 미끄러진 오타를 동일 물리 모델로 교정!
    // Colemak: "hello" = phys "hkuu;" -> 물리 인접키 k->j(n) = "hjuu;" ("hnllo") -> "hello"!
    // Colemak: "world" = phys "w;sug" -> 물리 인접키 u->y(j) = "w;sjg" ("worjd") -> "world"!
    // Dvorak:  "hello" = phys "jdpps" -> 물리 인접키 d->f(u) = "jfpps" ("hullo") -> "hello"!
    // Dvorak:  "world" = phys ",soph" -> 물리 인접키 s->a(a) = ",aoph" ("warld") -> "world"!
    let colemak_typos: &[(&str, &str)] = &[
        ("hjuu;", "hello"),     // k->j 물리 인접
        ("w;sjg", "world"),     // u->y 물리 인접? 아니 u(l)->i(u) = w;sig ("worud")
        ("w;sig", "world"),     // u->i 물리 인접
        ("r;sgsm", "system"),   // Colemak "system" = d o d f k m -> phys "dodfkm", f->g(d) = "dodgkm"
        ("dodgkm", "system"),   // f->g 물리 인접
    ];
    let mut cm_ok = 0usize;
    let cm_cases = [("hjuu;", "hello"), ("w;sig", "world"), ("dodgkm", "system")];
    for &(k, want) in &cm_cases {
        let got = suggest_en_proximity(&dec, k, colemak_map, &cfg, -12.0).map(|s| s.text);
        if got.as_deref() == Some(want) { cm_ok += 1; } else { println!("  [COLEMAK MISS] {k} -> {got:?} (want {want})"); }
    }
    let _ = colemak_typos;

    let dv_cases = [
        ("jfpps", "hello"),  // Dvorak "hello"=jdpps, d->f 물리 인접 ("hullo")
        (",aoph", "world"),  // Dvorak "world"=,soph, s->a 물리 인접 ("warld") -> wait: ,soph = w o r l d
        (";t;kdm", "system"), // Dvorak "system"=;t;kdm -> ;t;jdm (k->j 물리 인접)
    ];
    let dv_cases_real = [
        ("jfpps", "hello"),
        (",aoph", "world"),
        (";t;jdm", "system"),
    ];
    let _ = dv_cases;
    let mut dv_ok = 0usize;
    for &(k, want) in &dv_cases_real {
        let got = suggest_en_proximity(&dec, k, dvorak_map, &cfg, -12.0).map(|s| s.text);
        if got.as_deref() == Some(want) { dv_ok += 1; } else { println!("  [DVORAK MISS] {k} -> {got:?} (want {want})"); }
    }
    println!(
        "[3. 영문 Colemak / Dvorak] Colemak={cm_ok}/{} | Dvorak={dv_ok}/{} (동일 물리 좌표 모델)",
        cm_cases.len(),
        dv_cases_real.len()
    );
}

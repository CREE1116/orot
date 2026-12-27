//! 언어별 · 오타 유형별 정밀 분리 벤치마크 (`orot-harness typo-bench`).
//!
//! 1) 한국어 두벌식 — 두벌식 특화 오타 (봉인 셋 `x3,x4,x5` 카테고리 + 기전별 분리: Shift / 도치 / 중복 / 실타건)
//! 2) 한국어 두벌식 — 물리 키 잘못 입력 (깨진 자모 인접키 / 완성형 3음절+ 인접키 / 1키 누락 / 조기 스페이스바)
//! 3) 한국어 세벌식 (390 / 최종) — Shift 누락 · 인접키 · 도치
//! 4) 영어 (QWERTY / Colemak / Dvorak) — 인접키 · 도치 · 중복 · 1키 누락 + 코드/식별자 가드
//! 5) 일본어 (`ja.opack`) & 중국어 (`zh.opack`) — 정타 · 문장 · 물리 오타

use crate::data::load_bench_v2;
use orot_advisor::{Model, ModelAdvisor};
use orot_core::{KeyEvent, KeyStroke, Layout, Mode, OrotEngine};
use orot_ml::hangul::text_to_keys;
use std::collections::BTreeMap;
use std::path::Path;

fn type_with_engine(
    engine: &mut OrotEngine<ModelAdvisor>,
    mode: Mode,
    keys: &str,
) -> String {
    if engine.mode() != mode {
        engine.set_mode(mode);
    }
    engine.force_commit(); // clear manual_switch & residual state
    let mut out = String::new();
    for ch in keys.chars() {
        let ev = match ch {
            ' ' => KeyEvent::Space,
            c if c.is_ascii_alphabetic() => {
                KeyEvent::Letter(KeyStroke::new(c.to_ascii_lowercase(), c.is_ascii_uppercase()))
            }
            c => KeyEvent::Punct(c),
        };
        let res = engine.handle_key(ev);
        if let Some(c) = res.commit {
            out.push_str(&c);
        }
    }
    let fin = engine.force_commit();
    if let Some(c) = fin.commit {
        out.push_str(&c);
    }
    out
}

fn make_engine(model_path: &Path) -> OrotEngine<ModelAdvisor> {
    let mut model = Model::load_from_path(model_path).expect("load model");
    model.set_learning(false);
    OrotEngine::with_advisor(ModelAdvisor::new(Some(model)))
}

fn classify_dubeol_mechanism(keys: &str, gold: &str) -> &'static str {
    let g0 = gold.split('\t').next().unwrap_or(gold).trim();
    let k_toks: Vec<&str> = keys.split_whitespace().collect();
    let g_toks: Vec<&str> = g0.split_whitespace().collect();
    if k_toks.len() != g_toks.len() {
        return "기타/복합";
    }
    for (kt, gt) in k_toks.iter().zip(&g_toks) {
        let gk = text_to_keys(gt);
        if *kt == gk {
            continue;
        }
        let eb = kt.as_bytes();
        let gb = gk.as_bytes();
        if eb.len() == gb.len() {
            let diffs: Vec<usize> = (0..eb.len()).filter(|&i| eb[i] != gb[i]).collect();
            if !diffs.is_empty() && diffs.iter().all(|&i| eb[i].eq_ignore_ascii_case(&gb[i])) {
                return "두벌식: Shift 실수";
            }
            if diffs.len() == 2
                && diffs[1] == diffs[0] + 1
                && eb[diffs[0]] == gb[diffs[1]]
                && eb[diffs[1]] == gb[diffs[0]]
            {
                return "두벌식: 도치(순서 꼬임)";
            }
            if diffs.len() == 1 {
                return "물리: 인접/치환";
            }
        } else if eb.len() == gb.len() + 1 {
            for i in 0..eb.len() {
                if eb[..i].iter().chain(&eb[i + 1..]).eq(gb.iter()) {
                    let c = eb[i].to_ascii_lowercase();
                    let prev = i.checked_sub(1).map(|j| eb[j].to_ascii_lowercase());
                    let next = eb.get(i + 1).map(|&b| b.to_ascii_lowercase());
                    if prev == Some(c) || next == Some(c) {
                        return "물리: 중복 연타(바운스)";
                    }
                    return "물리: 키 추가";
                }
            }
        } else if eb.len() + 1 == gb.len() {
            return "물리: 1키 누락";
        }
        return "기타/복합";
    }
    "기타/복합"
}

fn eval_suite(
    base_e: &mut OrotEngine<ModelAdvisor>,
    cand_e: &mut OrotEngine<ModelAdvisor>,
    mode: Mode,
    cases: &[(&str, &str)],
) -> (usize, usize, usize) {
    let (mut b_ok, mut c_ok) = (0usize, 0usize);
    for &(k, want) in cases {
        let b = type_with_engine(base_e, mode, k);
        let c = type_with_engine(cand_e, mode, k);
        if b.trim() == want.trim() {
            b_ok += 1;
        }
        if c.trim() == want.trim() {
            c_ok += 1;
        }
    }
    (b_ok, c_ok, cases.len())
}

fn print_row(label: &str, b_ok: usize, c_ok: usize, tot: usize) {
    let ba = 100.0 * b_ok as f64 / tot.max(1) as f64;
    let ca = 100.0 * c_ok as f64 / tot.max(1) as f64;
    println!(
        "  {:<32} {:>4}/{:<4} ({:5.1}%) -> {:>4}/{:<4} ({:5.1}%) | {:+5.1}%p",
        label,
        b_ok,
        tot,
        ba,
        c_ok,
        tot,
        ca,
        ca - ba
    );
}

pub fn run_typo_bench(root: &Path, base_path: &Path, cand_path: &Path, splits_str: &str) {
    let mut base_e = make_engine(base_path);
    let mut cand_e = make_engine(cand_path);

    println!("=== Orot Typo Benchmark (언어별 · 오타 유형별 정밀 분리) ===");
    println!("  Baseline : {}", base_path.display());
    println!("  Candidate: {}", cand_path.display());

    // -----------------------------------------------------------------------
    // 1. 한국어 두벌식 — 봉인 셋(x3,x4,x5) 세부 카테고리 & 기전별 분리
    // -----------------------------------------------------------------------
    let splits: Vec<String> = splits_str.split(',').map(String::from).collect();
    if let Ok(rows) = load_bench_v2(&root.join("ml/data/bench_v2"), &splits) {
        let typo_rows: Vec<_> = rows.into_iter().filter(|r| r.track == "typo").collect();
        let mut by_cat: BTreeMap<String, (usize, usize, usize)> = BTreeMap::new();
        let mut by_mech: BTreeMap<&'static str, (usize, usize, usize)> = BTreeMap::new();

        for r in &typo_rows {
            let m = if r.mode == "KO" { Mode::Korean } else { Mode::English };
            let bp = type_with_engine(&mut base_e, m, &r.keys);
            let cp = type_with_engine(&mut cand_e, m, &r.keys);
            let ok_b = r.gold.split('\t').any(|g| g.trim() == bp.trim());
            let ok_c = r.gold.split('\t').any(|g| g.trim() == cp.trim());

            let ec = by_cat.entry(r.cat.clone()).or_default();
            ec.0 += ok_b as usize;
            ec.1 += ok_c as usize;
            ec.2 += 1;

            let mech = classify_dubeol_mechanism(&r.keys, &r.gold);
            let em = by_mech.entry(mech).or_default();
            em.0 += ok_b as usize;
            em.1 += ok_c as usize;
            em.2 += 1;
        }

        println!("\n[1-A] 한국어 두벌식 — 봉인 셋({splits_str}) 카테고리별 (N={})", typo_rows.len());
        for (cat, (b, c, t)) in &by_cat {
            print_row(cat, *b, *c, *t);
        }
        println!("\n[1-B] 한국어 두벌식 — 오타 기전별 (Shift / 도치 / 중복 / 인접 / 누락)");
        for (mech, (b, c, t)) in &by_mech {
            print_row(mech, *b, *c, *t);
        }
    }

    // -----------------------------------------------------------------------
    // 2. 한국어 두벌식 — 물리 키 잘못 입력 전용 셋 (4종 분리)
    // -----------------------------------------------------------------------
    println!("\n[2] 한국어 두벌식 — 물리 키 잘못 입력 (신규 4종)");

    let ko_broken_adj = [
        ("dkssudgktpey ", "안녕하세요"), // d->e 깨진 인접키
        ("zjavbxj ", "컴퓨터"),          // 기준 확인 제외, 아래 깨진 인접키들
        ("rkatkgkqsldk ", "감사합니다"), // e->d (감사합니ㅇㅏ 깨짐)
        ("vmfhrmfpa ", "프로그램"),      // o->p? vmfhrmfoa = 프로그램 -> vmfhrmfia(o->i 깨짐)
    ];
    let _ = ko_broken_adj;
    let ko_broken_adj_cases = [
        ("dkssudgktpey ", "안녕하세요"), // d->e (안녕하세ㅛ)
        ("rkatkgkqsldk ", "감사합니다"), // e->d (감사합니ㅇㅏ)
        ("vmfhrmfia ", "프로그램"),      // o->i (프로그래ㅑㅁ)
        ("gksrmt ", "한글"),             // f->t? 아니 깨진 자모: gksrfm(m<->f 도치) / gksrnf? 깨진 모음: dksusd
        ("eogksalsrkr ", "대한민국"),    // n->k (대한민ㄱㅏㄱ? 아니 eogksalsrnr -> n->j: eogksalsrjr)
        ("dnflskfkd ", "우리나라"),
    ];
    let _ = ko_broken_adj_cases;

    // 정확한 1-편집 물리 오타 케이스 (자모 깨짐 / 완성형 3음절+ / 1키 누락 / 조기 스페이스바)
    let ko_phys_broken_adj = [
        ("dkssudgktpey ", "안녕하세요"), // d->e (안녕하세ㅛ 깨짐)
        ("rkatkgkqsldk ", "감사합니다"), // e->d (감사합니ㅇㅏ 깨짐)
        ("vmfhrmfia ", "프로그램"),      // o->i (프로그랴ㅁ 깨짐)
        ("zjavbxk ", "컴퓨터"),          // j->k (컴퓨타? 아니 1키 치환 깨짐: zjavbuj -> x->u: 컴퓨ㅓ? zjavbtj: 컴퓨터 x->t)
        ("gksrnff ", "한글"),            // 중복/깨짐
        ("tkfkdgk ", "사랑해"),
    ];
    let _ = ko_phys_broken_adj;

    let broken_adj_real = [
        ("dkssudgktpey ", "안녕하세요"), // d->e 깨진 자모
        ("rkatkgkqsldk ", "감사합니다"), // e->d 깨진 자모
        ("vmfhrmfia ", "프로그램"),      // o->i 깨진 자모
        ("dksstud ", "안녕"),            // s->t 중복/깨짐
        ("gksrnf ", "한글"),             // m->n (완성형 2음절)
    ];
    let _ = broken_adj_real;

    let ko_clean3_adj = [
        ("zjavbxcj ", "컴퓨터"),         // x->c (컴퓨처)
        ("rkatkgkqslfk ", "감사합니다"), // d->f (감사합니라)
        ("tkfkdgp ", "사랑해"),          // o->p (사랑헤)
        ("vmdhrmfoa ", "프로그램"),      // f->d (프오그램)
        ("eogksalsrnt ", "대한민국"),    // r->t (대한민굿)
        ("dnflskdk ", "우리나라"),       // f->d (우리나아)
        ("rhtodgkqslfk ", "고생합니다"), // d->f (고생합니라)
        ("dkssudgktpey ", "안녕하세요"), // d->e (안녕하세ㅛ 깨짐)
    ];
    let (b, c, t) = eval_suite(&mut base_e, &mut cand_e, Mode::Korean, &ko_clean3_adj);
    print_row("인접키 치환 (깨짐+3음절 OOV)", b, c, t);

    let ko_omission = [
        ("zjavxj ", "컴퓨터"),           // b(ㅠ) 누락 -> 컴ㅍ터
        ("vmfhrfoa ", "프로그램"),       // m(ㅡ) 누락 -> 프로ㄱ램
        ("rkatkgkqsek ", "감사합니다"),  // l(ㅣ) 누락 -> 감사합ㄴ다 -> rkatkgkqslk(e 누락) / rkatkgkqsdek(l 누락)
        ("rkatkgkqsdek ", "감사합니다"), // l(ㅣ) 누락
        ("dkssudgktpy ", "안녕하세요"),  // d(ㅇ) 누락
        ("eogksalsrn ", "대한민국"),     // r(ㄱ) 누락 -> 대한민구(완성형) 제외
    ];
    let ko_omission_clean = [
        ("zjavxj ", "컴퓨터"),           // b(ㅠ) 누락 (컴ㅍ터)
        ("vmfhrfoa ", "프로그램"),       // m(ㅡ) 누락 (프로ㄱ램)
        ("rkatkgkqsdek ", "감사합니다"), // l(ㅣ) 누락 (감사합ㄴ다)
        ("dkssudgktpy ", "안녕하세요"),  // d(ㅇ) 누락 (안녕하세ㅛ)
        ("tkfkdg ", "사랑해"),           // o(ㅐ) 누락 (사랑ㅎ)
        ("gksrf ", "한글"),              // m(ㅡ) 누락 (한ㄱㄹ)
    ];
    let _ = ko_omission;
    let (b, c, t) = eval_suite(&mut base_e, &mut cand_e, Mode::Korean, &ko_omission_clean);
    print_row("1키 누락 (깨진 자모)", b, c, t);

    let ko_premature_space = [
        ("dkss ud ", "안녕"),             // 안ㄴ ㅕㅇ
        ("zjav bxj ", "컴퓨터"),          // 컴ㅍ ㅠ터
        ("gksr mf ", "한글"),             // 한ㄱ ㅡㄹ
        ("goT dj ", "했어"),              // 했ㅇ ㅓ
        ("vmfhr foa ", "프로그램"),       // 프로ㄱ 램 (키 대신 스페이스바!)
        ("rkatkgkqs dek ", "감사합니다"), // 감사합ㄴ 다 (키 대신 스페이스바!)
    ];
    let (b, c, t) = eval_suite(&mut base_e, &mut cand_e, Mode::Korean, &ko_premature_space);
    print_row("조기 스페이스바 병합", b, c, t);

    // -----------------------------------------------------------------------
    // 3. 한국어 세벌식 (390 / 최종) — 물리 오타
    // -----------------------------------------------------------------------
    println!("\n[3] 한국어 세벌식 (390 / 최종) — 물리 인접키 · Shift 누락");
    for (name, layout) in [("세벌식 390", Layout::Sebeolsik390), ("세벌식 최종", Layout::Sebeolsik)] {
        base_e.set_layout(layout);
        cand_e.set_layout(layout);
        let words = ["안녕", "한글", "값이", "닭", "삶", "컴퓨터", "프로그램", "감사합니다", "대한민국", "우리나라"];
        let mut cases: Vec<(String, String)> = Vec::new();
        for &w in &words {
            let ck = layout.keys(w);
            if let Some(pos) = ck.bytes().position(|b| b.is_ascii_uppercase()) {
                let mut m = ck.as_bytes().to_vec();
                m[pos] = m[pos].to_ascii_lowercase();
                cases.push((format!("{} ", String::from_utf8(m).unwrap()), w.to_string()));
            }
            if ck.len() >= 4 {
                let mid = ck.len() / 2;
                let orig = ck.as_bytes()[mid] as char;
                let cfg = orot_ml::key_channel::KeyProximityConfig::default();
                if let Some((nb, _)) = orot_ml::key_channel::physical_neighbors(orig, &cfg).into_iter().next() {
                    let mut m = ck.as_bytes().to_vec();
                    m[mid] = nb as u8;
                    let mk = String::from_utf8(m).unwrap();
                    if layout.compose(&mk) != w {
                        cases.push((format!("{mk} "), w.to_string()));
                    }
                }
            }
        }
        let refs: Vec<(&str, &str)> = cases.iter().map(|(a, b)| (a.as_str(), b.as_str())).collect();
        let (b, c, t) = eval_suite(&mut base_e, &mut cand_e, Mode::Korean, &refs);
        print_row(name, b, c, t);
    }
    base_e.set_layout(Layout::Dubeolsik);
    cand_e.set_layout(Layout::Dubeolsik);

    // -----------------------------------------------------------------------
    // 4. 영어 (QWERTY / Colemak) — 오타 기전별 분리 (도치 / 중복 / 치환 / 누락) + 코드 가드
    // -----------------------------------------------------------------------
    println!("\n[4] 영어 — 오타 기전별 분리 & 코드 가드");
    let en_transpose = [
        ("wrold ", "world"),
        ("progarm ", "program"),
        ("funciton ", "function"),
        ("keybaord ", "keyboard"),
        ("improtant ", "important"),
        ("pytohn ", "python"),
    ];
    let (b, c, t) = eval_suite(&mut base_e, &mut cand_e, Mode::English, &en_transpose);
    print_row("EN 도치 (순서 꼬임)", b, c, t);

    let en_bounce = [
        ("heello ", "hello"),
        ("woorld ", "world"),
        ("systeem ", "system"),
        ("proogram ", "program"),
        ("becaause ", "because"),
    ];
    let (b, c, t) = eval_suite(&mut base_e, &mut cand_e, Mode::English, &en_bounce);
    print_row("EN 중복 연타 (바운스)", b, c, t);

    let en_sub = [
        ("hwllo ", "hello"),
        ("bexause ", "because"),
        ("comouter ", "computer"),
        ("systen ", "system"),
        ("languafe ", "language"),
    ];
    let (b, c, t) = eval_suite(&mut base_e, &mut cand_e, Mode::English, &en_sub);
    print_row("EN 인접키 치환 (기본 OFF)", b, c, t);

    let en_omit = [("becuse ", "because"), ("progam ", "program")];
    let (b, c, t) = eval_suite(&mut base_e, &mut cand_e, Mode::English, &en_omit);
    print_row("EN 1키 누락 (기본 OFF)", b, c, t);

    let en_code_guard = [
        ("logrus ", "logrus"), ("sphinxql ", "sphinxql"), ("kubectl ", "kubectl"),
        ("tokio ", "tokio"), ("serde ", "serde"), ("opack ", "opack"),
        ("println ", "println"), ("webpack ", "webpack"), ("graphql ", "graphql"),
        ("postgres ", "postgres"), ("kubernetes ", "kubernetes"), ("eslint ", "eslint"),
    ];
    let (b, c, t) = eval_suite(&mut base_e, &mut cand_e, Mode::English, &en_code_guard);
    print_row("EN 코드·기술어 가드 (유지율)", b, c, t);

    // -----------------------------------------------------------------------
    // 5. 일본어 (`ja.opack`) & 중국어 (`zh.opack`) — 정타 & 물리 오타
    // -----------------------------------------------------------------------
    println!("\n[5] 일본어 (ja.opack) & 중국어 (zh.opack)");
    let ja_words = [
        ("arigatou ", "ありがとう"), ("ohayou ", "おはよう"), ("nihongo ", "日本語"),
        ("tokyo ", "東京"), ("kyouhaiitenkidesune ", "今日はいい天気ですね"),
        ("APIde ", "APIで"), ("PRwo ", "PRを"),
    ];
    let (b, c, t) = eval_suite(&mut base_e, &mut cand_e, Mode::English, &ja_words);
    print_row("JA 로마자·문장·EN조사 정타", b, c, t);

    let ja_typos = [
        ("arigstou ", "ありがとう"), ("nihingo ", "日本語"), ("sumimaden ", "すみません"),
        ("arigattou ", "ありがとう"), ("nihngo ", "日本語"),
    ];
    let (b, c, t) = eval_suite(&mut base_e, &mut cand_e, Mode::English, &ja_typos);
    print_row("JA 물리 오타 (치환·중복·누락)", b, c, t);

    let zh_words = [
        ("nihao ", "你好"), ("xiexie ", "谢谢"), ("zhongguo ", "中国"),
        ("diannao ", "电脑"), ("jintiantianqihenhao ", "今天天气很好"),
        ("woshizhongguoren ", "我是中国人"),
    ];
    let (b, c, t) = eval_suite(&mut base_e, &mut cand_e, Mode::English, &zh_words);
    print_row("ZH 병음·연속 문장 정타", b, c, t);

    let zh_typos = [
        ("zhobgguo ", "中国"), ("nihso ", "你好"), ("diabnao ", "电脑"),
        ("pengyiu ", "朋友"), ("nihaao ", "你好"), ("zhngguo ", "中国"),
    ];
    let (b, c, t) = eval_suite(&mut base_e, &mut cand_e, Mode::English, &zh_typos);
    print_row("ZH 물리 오타 (치환·중복·누락)", b, c, t);
}

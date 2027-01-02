//! 통합 단어 모델 (docs/PROBLEM_DEFINITION.md 5장): 언어 구간과 오타를 한 번에 푼다.
//!
//! 점수 = Σ 가중치·특징. 특징은 언어별 LM 로그확률, 편집 횟수, 구간 전환, 모드·앞말 관측뿐이고
//! 가중치는 `train_word` 예제가 softmax 회귀 하나로 함께 배운다. 경우마다 따로 두는 문턱값은 없다.

use super::*;
use crate::types::{AppProfile, PrevWord};

macro_rules! features {
    ($($name:ident),* $(,)?) => {
        #[allow(non_camel_case_types, clippy::upper_case_acronyms)]
        #[derive(Clone, Copy)]
        pub enum F { $($name),* }
        pub const FEATURE_NAMES: &[&str] = &[$(stringify!($name)),*];
    };
}
features! {
    KO_LM,      // 한글 낱말 로그확률 (사전·어간+조사 ⊕ 음절 LM)
    KO_KEY,     // 한글 키 LM (외래 토큰 옆이면 <X> 문맥에서)
    KO_OOV,     // 사전에도 어간+조사로도 없는 한글
    KO_BROKEN,  // 조합이 깨진 자모 수
    KO_SLANG,   // ㅋㅋ, ㅇㅈ 같은 초성·자모 낱말
    KO_CAPS,    // 쌍자음이 없는 자리의 대문자 수
    EN_LM,      // 영어 낱말 로그확률 (사전 ⊕ 키 LM)
    EN_KEY,     // 영어 키 LM
    EN_OOV,
    EN_ONE,     // a, I가 아닌 한 글자 영어
    EN_ACRONYM, // 두 글자 이상 모두 대문자
    EN_CASE,    // wOrk처럼 영어답지 않은 대소문자
    EN_KO_JOSA, // 영어 → 조사
    EN_KO_WORD, // 영어 → 조사가 아닌 한글
    EN_KO_SEEN, // 그 한글이 외래어 뒤에 붙는 정도 (PC방, PR을)
    KO_EN,      // 한글 → 영어
    ED_LOST,    // 밀린 Shift
    ED_GAIN,    // 남은 Shift
    ED_CROSS,   // 도치: 양손
    ED_SAME,    // 도치: 같은 손
    ED_DUP,     // 겹쳐 눌림
    ED_AGAIN,   // 한 어절에서 두 번째부터의 실수
    ED_OOV,     // 고친 끝이 처음 보는 한글
    MODE_KO,    // 한글 모드인데 통째로 영어
    MODE_EN,    // 영어 모드인데 통째로 한글
    EN_IDENT,   // user_id, front-end처럼 이음표가 든 영어
    KO_PAIR,    // 앞 어간과의 결합도 (서울 + 땅)
    KO_PAIR_NO, // 짝을 세어 둔 어간인데 본 적 없는 짝
    KO_TAIL,    // 앞말 끝 음절과의 결합도 (~될 + 때)
    KO_TAIL_NO,
    EN_PAIR,
    EN_PAIR_NO,
}
pub const NF: usize = FEATURE_NAMES.len();
pub type Feats = [f32; NF];

#[derive(Debug, Clone)]
pub struct Hyp {
    pub text: String,
    pub segs: Vec<(SegKind, String)>,
    pub feats: Feats,
    pub score: f32,
    /// 친 키 그대로 한 언어로만 읽은 것
    pub literal: Option<Mode>,
}

fn lang(seg: &(SegKind, String)) -> Mode {
    if seg.0 == SegKind::Ko { Mode::Korean } else { Mode::English }
}

impl Hyp {
    fn start(&self) -> Mode {
        lang(&self.segs[0])
    }
    pub fn end(&self) -> Mode {
        lang(&self.segs[self.segs.len() - 1])
    }
}

/// 이어진 어절들의 해석 하나.
#[derive(Clone)]
pub struct Path {
    /// 어절마다 고른 후보 번호
    pub picks: Vec<usize>,
    pub feats: Feats,
    pub score: f32,
}

struct Seg {
    text: String,
    feats: Feats,
}

/// 이보다 긴 어절은 URL·키 이름처럼 말이 아니다
const MAX_KEYS: usize = 32;
const CONNECTORS: [char; 2] = ['-', '_'];

/// 1등과 2등의 로그 확률비가 이보다 작으면 다음 어절을 기다린다.
const HOLD_MARGIN: f32 = 2.0;

/// 멀쩡한 말을 바꾸는 실수가 못 고친 실수보다 나쁜 만큼. 보이는 글자를 바꾸면 한 번, 친 키까지 고치면 한 번 더 문다.
/// 가중치는 실제 비율 그대로 배우고(`train_word --keep=1`), 손으로 정하는 값은 이것 하나다.
const CHANGE_COST: f32 = 1.0;

/// 말 속에 숫자나 기호가 한 번 나오는 값 (로그 확률). 글자 LM은 숫자와 기호를 배운 적이 없다.
/// `bench_layout.py`의 x2 일부로 정했다. 키우면 약어(BPO), 줄이면 숫자(20~25일)가 낫다.
const SYMBOL_COST: f32 = 10.0;

/// `train_word`가 배운 값. 모델 파일 `[META]`의 `w.이름`이 있으면 그것을 쓴다.
pub const DEFAULT_WEIGHTS: Feats = [
    0.3723, // KO_LM
    0.1493, // KO_KEY
    -0.6419, // KO_OOV
    -4.9093, // KO_BROKEN
    -0.6497, // KO_SLANG
    -4.7104, // KO_CAPS
    0.2148, // EN_LM
    0.1622, // EN_KEY
    -0.6906, // EN_OOV
    -0.0817, // EN_ONE
    2.2105, // EN_ACRONYM
    -1.4599, // EN_CASE
    -3.5505, // EN_KO_JOSA
    -5.7154, // EN_KO_WORD
    0.2467, // EN_KO_SEEN
    -4.9684, // KO_EN
    -1.5969, // ED_LOST
    -4.9538, // ED_GAIN
    -4.5621, // ED_CROSS
    -4.4868, // ED_SAME
    -4.5629, // ED_DUP
    -0.167, // ED_AGAIN
    -0.3548, // ED_OOV
    -3.5344, // MODE_KO
    -2.2946, // MODE_EN
    0.1691, // EN_IDENT
    0.3161, // KO_PAIR
    -0.657, // KO_PAIR_NO
    0.732, // KO_TAIL
    -0.659, // KO_TAIL_NO
    0.3831, // EN_PAIR
    -3.0951, // EN_PAIR_NO
];

fn add(a: &mut Feats, b: &Feats) {
    for (x, y) in a.iter_mut().zip(b) {
        *x += y;
    }
}

fn from_ctx(lm: &Key5Lm, keys: &[u8], foreign_left: bool, foreign_right: bool) -> f32 {
    let mut ctx = Ctx4::bos();
    if foreign_left {
        ctx = ctx.push(b'#');
    }
    let mut s = 0.0;
    for &b in keys {
        s += lm.logp(b, ctx);
        ctx = ctx.push(b);
    }
    s + if foreign_right { lm.logp(b'#', ctx) } else { lm.word_end_logp(ctx) }
}

/// `fixed`에서 `raw`와 달라진 구간. 지우기만 했으면 그 앞 글자.
fn changed_span(raw: &[u8], fixed: &[u8]) -> (usize, usize) {
    let pre = raw.iter().zip(fixed).take_while(|(a, b)| a == b).count();
    let left = raw.len().min(fixed.len()) - pre;
    let suf = raw.iter().rev().zip(fixed.iter().rev()).take(left).take_while(|(a, b)| a == b).count();
    let end = fixed.len() - suf;
    if pre >= end { (pre.saturating_sub(1), pre.max(1)) } else { (pre, end) }
}

impl V6Decoder {
    /// 이음표(`-`, `_`)로 나뉜 조각은 따로 읽어 더한다.
    fn seg(&self, ko: bool, keys: &str, left: bool, right: bool) -> Seg {
        if let Some(read) = self.reader {
            return self.mapped_seg(ko, &if ko { read(keys) } else { keys.to_string() }, left, right);
        }
        let n = keys.matches(CONNECTORS).count();
        if n == 0 {
            return if ko { self.ko_seg(keys, left, right) } else { self.en_seg(keys) };
        }
        let mut sum = Seg { text: String::new(), feats: [0.0; NF] };
        for (i, part) in keys.split_inclusive(CONNECTORS).chain(keys.ends_with(CONNECTORS).then_some("")).enumerate() {
            let word = part.trim_end_matches(CONNECTORS);
            if !word.is_empty() {
                let s = self.seg(ko, word, left && i == 0, right && i == n);
                add(&mut sum.feats, &s.feats);
                sum.text.push_str(&s.text);
            }
            sum.text.push_str(&part[word.len()..]);
        }
        sum.feats[F::EN_IDENT as usize] = !ko as u8 as f32;
        sum
    }

    /// 두벌식이 아닌 자판: 이미 읽은 글자에서 말과 기호를 나눠 더한다. 두 언어 LM 모두 숫자와 기호를 모르므로 같은 값을 문다.
    fn mapped_seg(&self, ko: bool, text: &str, left: bool, right: bool) -> Seg {
        let mut sum = Seg { text: text.to_string(), feats: [0.0; NF] };
        let is_letter = |c: char| if ko { ('ㄱ'..='힣').contains(&c) } else { c.is_ascii_alphabetic() };
        let lm = if ko { [F::KO_LM, F::KO_KEY] } else { [F::EN_LM, F::EN_KEY] };
        let mut rest = text;
        while let Some(c) = rest.chars().next() {
            let (run, tail) = rest.split_at(rest.find(|x| is_letter(x) != is_letter(c)).unwrap_or(rest.len()));
            if !is_letter(c) {
                // 숫자 열 가지, 기호 서른두 가지 가운데 하나
                let nums = run.split(|c: char| !c.is_ascii_digit()).filter(|r| !r.is_empty()).count();
                let digits = run.bytes().filter(u8::is_ascii_digit).count();
                let syms = run.chars().count() - digits;
                let cost = digits as f32 * 10f32.ln() + syms as f32 * 32f32.ln() + (nums + syms) as f32 * SYMBOL_COST;
                lm.iter().for_each(|&f| sum.feats[f as usize] -= cost);
            } else if ko {
                let loose = run.chars().filter(|c| ('ㄱ'..='ㅣ').contains(c)).count();
                let first = rest.len() == text.len();
                add(&mut sum.feats, &self.ko_read(text_to_keys(run), run.to_string(), loose, left && first, right && tail.is_empty()).feats);
            } else {
                add(&mut sum.feats, &self.en_seg(run).feats);
            }
            rest = tail;
        }
        sum
    }

    fn ko_seg(&self, keys: &str, left: bool, right: bool) -> Seg {
        let caps = keys.bytes().filter(|b| b.is_ascii_uppercase() && !b"QWERTOP".contains(b)).count();
        let norm: String = keys
            .chars()
            .map(|c| if c.is_ascii_uppercase() && !"QWERTOP".contains(c) { c.to_ascii_lowercase() } else { c })
            .collect();
        let (text, viols) = keys_to_hangul(&norm);
        let mut seg = self.ko_read(norm, text, viols.len(), left, right);
        seg.feats[F::KO_CAPS as usize] = caps as f32;
        seg
    }

    /// `norm`은 두벌식 글쇠로 적은 `text`이고 `loose`는 글자를 이루지 못한 자모 수다.
    fn ko_read(&self, norm: String, mut text: String, loose: usize, left: bool, right: bool) -> Seg {
        let mut f = [0.0; NF];
        f[F::KO_KEY as usize] = from_ctx(&self.ko_lm, norm.as_bytes(), left, right);
        if let Some(sl) = self.slang_keys.get(&norm.to_ascii_lowercase()) {
            text = sl.clone();
            f[F::KO_SLANG as usize] = 1.0;
        } else if loose > 0 {
            if is_slang_jamo(&text) {
                f[F::KO_SLANG as usize] = 1.0;
            } else {
                f[F::KO_BROKEN as usize] = loose as f32;
            }
        }
        if loose == 0 {
            // 센 것은 거기서 끝난 낱말이다. 바로 뒤에 영어가 이어지는 해석은 본 적이 없다
            let user = if right { f32::NEG_INFINITY } else { self.user_logp(&text) };
            let known = logaddexp(self.morph_vocab_logp(&text), user);
            let tail = if left && self.ko_suffixes.contains(&text) { self.suf_logp } else { f32::NEG_INFINITY };
            f[F::KO_OOV as usize] = (known == f32::NEG_INFINITY && tail == f32::NEG_INFINITY) as u8 as f32;
            f[F::KO_LM as usize] = logaddexp(known, self.syll_lm.seq_logp(&text)) - LN_2;
        } else {
            f[F::KO_LM as usize] = f[F::KO_KEY as usize];
        }
        if left {
            f[F::EN_KO_SEEN as usize] = self.ko_vocab.pair(&format!("# {}", self.pair_stem(&text))).unwrap_or(0.0);
        }
        Seg { text, feats: f }
    }

    fn en_seg(&self, keys: &str) -> Seg {
        let mut f = [0.0; NF];
        // prevState, OptionSet은 낱말 둘이다
        if let Some(i) = (2..keys.len().saturating_sub(1)).find(|&i| {
            let b = &keys.as_bytes()[i - 1..];
            b[0].is_ascii_lowercase() && b[1].is_ascii_uppercase() && b[2].is_ascii_lowercase()
        }) {
            let mut head = self.en_seg(&keys[..i]).feats;
            add(&mut head, &self.en_seg(&keys[i..]).feats);
            head[F::EN_IDENT as usize] = 1.0;
            return Seg { text: keys.to_string(), feats: head };
        }
        let low = keys.to_ascii_lowercase();
        let lp = from_ctx(&self.en_lm, low.as_bytes(), false, false);
        let known = logaddexp(self.en_vocab.get(&low).unwrap_or(f32::NEG_INFINITY), self.user_logp(&low));
        f[F::EN_KEY as usize] = lp;
        f[F::EN_LM as usize] = logaddexp(known, lp) - LN_2;
        f[F::EN_OOV as usize] = (known == f32::NEG_INFINITY) as u8 as f32;
        f[F::EN_ONE as usize] = (keys.len() == 1 && !matches!(low.as_str(), "a" | "i")) as u8 as f32;
        f[F::EN_ACRONYM as usize] = (keys.len() >= 2 && keys.bytes().all(|b| b.is_ascii_uppercase())) as u8 as f32;
        f[F::EN_CASE as usize] = !is_clean_en_case(keys) as u8 as f32;
        Seg { text: keys.to_string(), feats: f }
    }

    /// 조사를 뗀 앞 두 음절. 학습(`train_v7.py ko_stem`)과 같아야 한다.
    pub(super) fn pair_stem(&self, w: &str) -> String {
        let w = w.trim_matches(|c: char| !c.is_alphanumeric());
        let ch: Vec<char> = w.chars().collect();
        let cut = (1..=4.min(ch.len().saturating_sub(1)))
            .rev()
            .find(|&n| self.ko_suffixes.contains(&ch[ch.len() - n..].iter().collect::<String>()))
            .unwrap_or(0);
        ch[..ch.len() - cut].iter().take(2).collect()
    }

    /// 어절 하나의 모든 해석 (문맥 없이). 같은 글자가 되는 해석은 점수가 높은 것만 남긴다.
    pub fn word_hyps(&self, keys: &str, w: &Feats) -> Vec<Hyp> {
        self.word_hyps_opt(keys, w, CHANGE_COST)
    }

    pub fn word_hyps_unpenalized(&self, keys: &str, w: &Feats) -> Vec<Hyp> {
        self.word_hyps_opt(keys, w, 0.0)
    }

    fn word_hyps_opt(&self, keys: &str, w: &Feats, change_cost: f32) -> Vec<Hyp> {
        let mut out: FastMap<String, Hyp> = FastMap::default();
        if keys.is_empty() || keys.len() > MAX_KEYS || !keys.is_ascii() {
            return Vec::new();
        }
        let mut cache: FastMap<(bool, bool, bool, [u8; MAX_KEYS]), Seg> = FastMap::default();
        let mut push = |k: &str, cuts: &[usize], first_ko: bool, ed: &Feats, literal: bool, touched: Option<(usize, usize)>| {
            // 조각마다 (한글인가, 시작, 끝). 두 언어가 번갈아 나온다
            let spans = || {
                let ends = cuts.iter().copied().chain([k.len()]);
                [0].into_iter().chain(cuts.iter().copied()).zip(ends).enumerate().map(|(n, (a, b))| (first_ko == (n % 2 == 0), a, b))
            };
            // 오타 채널은 두벌식 타이밍 실수만 다룬다. 영어 구간만 고치면 처음 보는 영단어를 바꿔 버린다
            if touched.is_some_and(|(s, e)| !spans().any(|(ko, a, b)| ko && a < e && s < b)) {
                return f32::NEG_INFINITY;
            }
            let mut feats = *ed;
            let mut text = String::new();
            for (ko, a, b) in spans() {
                let (left, right) = (a > 0, b < k.len());
                let mut typed = [0; MAX_KEYS];
                typed[..b - a].copy_from_slice(&k.as_bytes()[a..b]);
                let seg = cache.entry((ko, left, right, typed)).or_insert_with(|| {
                    self.seg(ko, &k[a..b], left, right)
                });
                add(&mut feats, &seg.feats);
                text.push_str(&seg.text);
                if left {
                    let f = match (ko, self.ko_suffixes.contains(&seg.text)) {
                        (true, true) => F::EN_KO_JOSA,
                        (true, false) => F::EN_KO_WORD,
                        _ => F::KO_EN,
                    };
                    feats[f as usize] += 1.0;
                }
            }
            if touched.is_some() {
                feats[F::ED_OOV as usize] = feats[F::KO_OOV as usize];
            }
            // 갤럭시S처럼 사용자가 한 낱말로 쓰는 섞인 말은 사전에 실린 말과 같다: 전환값을 물지 않는다
            if first_ko && cuts.len() == 1 {
                let whole = self.user_logp(&text.to_ascii_lowercase()) - LN_2;
                if whole > f32::NEG_INFINITY {
                    for f in [F::EN_LM, F::KO_EN, F::EN_ONE, F::KO_OOV, F::EN_OOV] {
                        feats[f as usize] = 0.0;
                    }
                    feats[F::KO_LM as usize] = whole;
                }
            }
            let start = if first_ko { Mode::Korean } else { Mode::English };
            let score = feats.iter().zip(w).map(|(a, b)| a * b).sum::<f32>() - if touched.is_some() { change_cost } else { 0.0 };
            let literal = (literal && cuts.is_empty()).then_some(start);
            let segs = || spans().map(|(ko, a, b)| (if ko { SegKind::Ko } else { SegKind::En }, k[a..b].to_string())).collect();
            match out.get_mut(&text) {
                Some(h) if h.score >= score => h.literal = h.literal.or(literal),
                Some(h) => {
                    let literal = literal.or(h.literal);
                    *h = Hyp { text, segs: segs(), feats, score, literal };
                }
                None => {
                    out.insert(text.clone(), Hyp { text, segs: segs(), feats, score, literal });
                }
            }
            score
        };

        let zero = [0.0; NF];
        let n = keys.len();
        for first_ko in [true, false] {
            push(keys, &[], first_ko, &zero, true, None);
            for i in 1..n {
                push(keys, &[i], first_ko, &zero, false, None);
                for j in i + 1..n {
                    push(keys, &[i, j], first_ko, &zero, false, None);
                }
            }
        }
        // 한 번 고친 것 가운데 나은 것만 다시 고쳐 본다
        const TWICE: usize = 12;
        // shortcut: 오타 채널은 두벌식 손의 실수만 안다. 세벌식 실수를 모으면 자판마다 둔다
        let rounds = if self.reader.is_some() { 0 } else { 3 };
        let mut seen: FastSet<Vec<u8>> = FastSet::default();
        seen.insert(keys.as_bytes().to_vec());
        let mut from: Vec<(Vec<u8>, Feats)> = vec![(keys.as_bytes().to_vec(), zero)];
        for round in 0..rounds {
            let mut fixed: Vec<(f32, Vec<u8>, Feats)> = Vec::new();
            for (k, ed) in &from {
                for (nk, f) in Self::one_edit(k) {
                    if !seen.insert(nk.clone()) {
                        continue;
                    }
                    let mut ed = *ed;
                    add(&mut ed, &f);
                    ed[F::ED_AGAIN as usize] = round as f32;
                    let Ok(k) = std::str::from_utf8(&nk) else { continue };
                    let span = changed_span(keys.as_bytes(), &nk);
                    let score = push(k, &[], true, &ed, false, Some(span));
                    // shortcut: 두 번 틀린 어절은 통째 한글로만 본다. 영어가 섞인 이중 실수가 늘면 푼다
                    for i in 1..if round > 0 { 1 } else { k.len() } {
                        push(k, &[i], true, &ed, false, Some(span));
                        push(k, &[i], false, &ed, false, Some(span));
                    }
                    fixed.push((score, nk, ed));
                }
            }
            fixed.sort_by(|a, b| b.0.total_cmp(&a.0));
            fixed.truncate(TWICE);
            from = fixed.into_iter().map(|(_, k, ed)| (k, ed)).collect();
        }
        let mut v: Vec<Hyp> = out.into_values().collect();
        v.sort_by(|a, b| b.score.total_cmp(&a.score));
        v
    }

    /// 오타 채널이 되돌릴 수 있는 키 편집 하나씩.
    fn one_edit(k: &[u8]) -> impl Iterator<Item = (Vec<u8>, Feats)> + '_ {
        Self::one_step_pure3(k).into_iter().map(move |(nk, ed)| {
            let mut f = [0.0; NF];
            if ed[0] > 0.0 {
                let lost = nk.iter().zip(k).any(|(n, o)| n.is_ascii_uppercase() && o.is_ascii_lowercase());
                f[if lost { F::ED_LOST } else { F::ED_GAIN } as usize] = 1.0;
            }
            f[F::ED_CROSS as usize] = ed[1];
            f[F::ED_SAME as usize] = ed[2];
            f[F::ED_DUP as usize] = ed[3];
            (nk, f)
        })
    }

    /// 앞말과 모드를 보고서야 정해지는 특징.
    fn context(&self, h: &Hyp, mode: Mode, prev: Option<(&str, Mode)>) -> Vec<(F, f32)> {
        let mut out = Vec::with_capacity(3);
        let start = h.start();
        // 섞인 말(pr을)은 어느 모드에서 쳐도 반은 어긋난다. 지금 모드의 글자가 하나도 없을 때만 모드 착각이다
        if mode != start && h.segs.len() == 1 {
            out.push((if mode == Mode::Korean { F::MODE_KO } else { F::MODE_EN }, 1.0));
        }
        let Some((text, lang)) = prev else { return out };
        if lang == start && h.segs.len() == 1 {
            if lang == Mode::English {
                let (l, r) = (text.to_ascii_lowercase(), h.text.to_ascii_lowercase());
                let pmi = self.merged_pair(self.en_vocab.pair(&format!("{l} {r}")), &l, &r);
                if pmi.is_some() || self.en_vocab.contains_key(&format!("{text} ").to_ascii_lowercase()) {
                    out.push(pmi.map_or((F::EN_PAIR_NO, 1.0), |v| (F::EN_PAIR, v)));
                }
            } else {
                let keys = self.ko_pair_keys(text, &h.text);
                let counted = self.ko_vocab.contains_key(&format!("{} ", keys[0].1));
                for ((l, stem), (seen, unseen)) in keys.iter().zip([(F::KO_PAIR, F::KO_PAIR_NO), (F::KO_TAIL, F::KO_TAIL_NO)]) {
                    let corpus = if counted { self.ko_vocab.pair(&format!("{l} {stem}")) } else { None };
                    match self.merged_pair(corpus, l, stem) {
                        Some(v) => out.push((seen, v)),
                        None if counted => out.push((unseen, 1.0)),
                        None => {}
                    }
                }
            }
        }
        out
    }

    /// 이어진 어절들을 한 번에 푸는 빔 탐색. 앞 어절이 끝난 언어가 다음 어절의 모드다. 점수 순.
    pub fn paths(&self, words: &[Vec<Hyp>], mode: Mode, prev: Option<&PrevWord>, w: &Feats, beam: usize) -> Vec<Path> {
        self.paths_opt(words, mode, prev, w, beam, CHANGE_COST)
    }

    pub fn paths_unpenalized(&self, words: &[Vec<Hyp>], mode: Mode, prev: Option<&PrevWord>, w: &Feats, beam: usize) -> Vec<Path> {
        self.paths_opt(words, mode, prev, w, beam, 0.0)
    }

    fn paths_opt(&self, words: &[Vec<Hyp>], mode: Mode, prev: Option<&PrevWord>, w: &Feats, beam: usize, change_cost: f32) -> Vec<Path> {
        let mut cur = vec![Path { picks: Vec::new(), feats: [0.0; NF], score: 0.0 }];
        for (n, hyps) in words.iter().enumerate() {
            let mut next = Vec::with_capacity(cur.len() * hyps.len());
            for p in &cur {
                let last = p.picks.last().map(|&i| &words[n - 1][i]);
                let mode = last.map_or(mode, |h| h.end());
                let prev = last.map(|h| (h.text.as_str(), h.end())).or(prev.map(|p| (p.text.as_str(), p.mode)));
                for (i, h) in hyps.iter().enumerate() {
                    let ctx = self.context(h, mode, prev);
                    next.push((p, i, p.score + h.score - if h.literal == Some(mode) { 0.0 } else { change_cost } + ctx.iter().map(|&(f, v)| v * w[f as usize]).sum::<f32>(), ctx));
                }
            }
            next.sort_by(|a, b| b.2.total_cmp(&a.2));
            next.truncate(beam);
            cur = next
                .into_iter()
                .map(|(p, i, score, ctx)| {
                    let mut feats = p.feats;
                    add(&mut feats, &hyps[i].feats);
                    ctx.iter().for_each(|&(f, v)| feats[f as usize] += v);
                    Path { picks: p.picks.iter().copied().chain([i]).collect(), feats, score }
                })
                .collect();
        }
        cur
    }

    fn recent_hyps(&self, keys: &str) -> Vec<Hyp> {
        const PER_WORD: usize = 24;
        let mut recent = self.recent.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((_, v)) = recent.iter().find(|(k, _)| k == keys) {
            return v.clone();
        }
        let mut v = self.word_hyps(keys, &self.word_weights);
        v.truncate(PER_WORD);
        if recent.len() == 4 {
            recent.remove(0);
        }
        recent.push((keys.to_string(), v.clone()));
        v
    }

    fn solve(&self, words: &[&str], ctx: &AdvisorContext) -> (Vec<Vec<Hyp>>, Vec<Path>) {
        const BEAM: usize = 16;
        let hyps: Vec<Vec<Hyp>> = words.iter().map(|k| self.recent_hyps(k)).collect();
        let paths = self.paths(&hyps, ctx.mode, ctx.prev_words.last(), &self.word_weights, BEAM);
        (hyps, paths)
    }

    fn recent_unpen_hyps(&self, keys: &str) -> Vec<Hyp> {
        const PER_WORD: usize = 24;
        let mut recent = self.recent_unpen.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((_, v)) = recent.iter().find(|(k, _)| k == keys) {
            return v.clone();
        }
        let mut v = self.word_hyps_unpenalized(keys, &self.word_weights);
        v.truncate(PER_WORD);
        if recent.len() == 4 {
            recent.remove(0);
        }
        recent.push((keys.to_string(), v.clone()));
        v
    }

    pub(super) fn v6_solve_unpenalized(&self, words: &[&str], ctx: &AdvisorContext) -> (Vec<Vec<Hyp>>, Vec<Path>) {
        const BEAM: usize = 16;
        let hyps: Vec<Vec<Hyp>> = words.iter().map(|k| self.recent_unpen_hyps(k)).collect();
        let paths = self.paths_unpenalized(&hyps, ctx.mode, ctx.prev_words.last(), &self.word_weights, BEAM);
        (hyps, paths)
    }

    fn v6_is_typo(h: &Hyp) -> bool {
        h.feats[F::ED_LOST as usize] > 0.0
            || h.feats[F::ED_GAIN as usize] > 0.0
            || h.feats[F::ED_CROSS as usize] > 0.0
            || h.feats[F::ED_SAME as usize] > 0.0
            || h.feats[F::ED_DUP as usize] > 0.0
    }

    fn v6_mbr_decide(&self, words: &[&str], ctx: &AdvisorContext) -> Vec<Option<Suggestion>> {
        if words.len() == 1 && words[0].len() == 1 && (words[0] != "I" || self.reader.is_some()) {
            return vec![None];
        }
        let (hyps, paths) = self.v6_solve_unpenalized(words, ctx);
        if paths.is_empty() {
            return vec![None; words.len()];
        }
        let mut cur_mode = ctx.mode;
        words
            .iter()
            .enumerate()
            .map(|(n, keys)| {
                if self.is_bare_symbols(keys) || self.is_guarded(keys, ctx.mode) {
                    return None;
                }
                let Some(marg) = super::bayes::marginalize_word_ref(
                    paths.iter().map(|p| p.score),
                    |p_idx| {
                        let p = &paths[p_idx];
                        let h = &hyps[n][p.picks[n]];
                        (h.text.as_str(), p.score, h.literal == Some(ctx.mode), Self::v6_is_typo(h), h.segs.len() > 1, h.end())
                    },
                    self.mbr.temp,
                ) else {
                    return None;
                };
                let cont_mode = (n > 0 && cur_mode != ctx.mode).then_some(cur_mode);
                let (Some((text, prob, _is_typo, is_mixed, end_mode)), _) = super::bayes::mbr_decide_with_cont(marg, &self.mbr, cont_mode) else {
                    return None;
                };
                let against_user = ctx.manual_switch && n == 0 && !is_mixed && end_mode != ctx.mode;
                if against_user {
                    return None;
                }
                cur_mode = end_mode;
                let reason = if is_mixed {
                    SuggestionReason::MixedLang
                } else if end_mode != ctx.mode {
                    SuggestionReason::AutoLangSwitch
                } else {
                    SuggestionReason::TypoCorrection
                };
                Some(Suggestion {
                    text: text.to_string(),
                    mode: end_mode,
                    reason,
                    score: prob,
                    breakdown: ScoreBreakdown { detail: "OrotV6(v6-mbr)".to_string(), ..Default::default() },
                })
            })
            .collect()
    }

    fn v6_mbr_is_ambiguous(&self, words: &[&str], ctx: &AdvisorContext) -> bool {
        let Some(last) = words.last() else { return false };
        if self.is_guarded(last, ctx.mode) || self.is_bare_symbols(last) {
            return false;
        }
        let (hyps, paths) = self.v6_solve_unpenalized(words, ctx);
        if paths.is_empty() {
            return false;
        }
        let n = words.len() - 1;
        let Some(marg) = super::bayes::marginalize_word_ref(
            paths.iter().map(|p| p.score),
            |p_idx| {
                let p = &paths[p_idx];
                let h = &hyps[n][p.picks[n]];
                (h.text.as_str(), p.score, h.literal == Some(ctx.mode), Self::v6_is_typo(h), h.segs.len() > 1, h.end())
            },
            self.mbr.temp,
        ) else {
            return false;
        };
        if last.len() == 1 && marg.1.is_some_and(|b| b.1 > marg.0) {
            return true;
        }
        let (_, hold_margin) = super::bayes::mbr_decide_ref(marg, &self.mbr);
        hold_margin.is_finite() && hold_margin.abs() < self.mbr.hold_delta
    }

    /// 이어진 어절들의 최종 판단. 친 그대로가 최선인 어절은 `None`. `ctx`는 첫 어절의 문맥이다.
    /// (한국어·영어·일본어·중국어 후보 모두 `bayes_word_hyps` 안에서 단일 Bayes-MBR 사후확률로 경쟁한다.)
    pub fn decide(&self, words: &[&str], ctx: &AdvisorContext) -> Vec<Option<Suggestion>> {
        match self.decode_mode {
            DecodeMode::BayesMbr => self.bayes_decide(words, ctx),
            DecodeMode::PureGraph => self.pure_graph_decide(words, ctx),
            DecodeMode::V6Mbr => self.v6_mbr_decide(words, ctx),
            DecodeMode::Baseline => self.decide_baseline(words, ctx),
        }
    }

    fn decide_baseline(&self, words: &[&str], ctx: &AdvisorContext) -> Vec<Option<Suggestion>> {
        // 한 글자만으로는 관사 a인지 글머리 ㅁ인지 알 수 없다. 두벌식에 없는 Shift 키(I)는 영어다
        if words.len() == 1 && words[0].len() == 1 && (words[0] != "I" || self.reader.is_some()) {
            return vec![None];
        }
        let (hyps, paths) = self.solve(words, ctx);
        let Some(best) = paths.first() else { return vec![None; words.len()] };
        best.picks
            .iter()
            .zip(&hyps)
            .zip(words)
            .enumerate()
            .map(|(n, ((&i, hyps), keys))| {
                let h = &hyps[i];
                // 한영 키를 막 누른 사용자의 뜻이 모델보다 앞선다. 후보에서 미리 빼면 hello가 '되lo'가 된다
                let against_user = ctx.manual_switch && n == 0 && h.segs.len() == 1 && h.start() != ctx.mode;
                if against_user || h.literal == Some(ctx.mode) || self.is_bare_symbols(keys) || self.is_guarded(keys, ctx.mode) {
                    return None;
                }
                let reason = if h.segs.len() > 1 {
                    SuggestionReason::MixedLang
                } else if h.end() != ctx.mode {
                    SuggestionReason::AutoLangSwitch
                } else {
                    SuggestionReason::TypoCorrection
                };
                Some(Suggestion {
                    text: h.text.clone(),
                    mode: h.end(),
                    reason,
                    score: 1.0,
                    breakdown: ScoreBreakdown { detail: "OrotV6(word)".to_string(), ..Default::default() },
                })
            })
            .collect()
    }

    /// 마지막 어절을 달리 읽은 해석과의 로그 확률비가 `HOLD_MARGIN`보다 작으면 다음 어절을 보고 정할 만하다.
    pub fn is_ambiguous(&self, words: &[&str], ctx: &AdvisorContext) -> bool {
        match self.decode_mode {
            DecodeMode::BayesMbr => return self.bayes_is_ambiguous(words, ctx),
            DecodeMode::PureGraph => return self.pure_graph_is_ambiguous(words, ctx),
            DecodeMode::V6Mbr => return self.v6_mbr_is_ambiguous(words, ctx),
            DecodeMode::Baseline => {}
        }
        let Some(last) = words.last() else { return false };
        if self.is_guarded(last, ctx.mode) || self.is_bare_symbols(last) {
            return false;
        }
        let (hyps, paths) = self.solve(words, ctx);
        let Some(best) = paths.first() else { return false };
        if last.len() == 1 && hyps[words.len() - 1][best.picks[words.len() - 1]].literal != Some(ctx.mode) {
            return true;
        }
        paths
            .iter()
            .find(|p| p.picks.last() != best.picks.last())
            .is_some_and(|p| best.score - p.score < HOLD_MARGIN)
    }

    /// 점·빗금 뒤 영문 조각에 붙은 조사: `odp` → `o에`. 앞이 영어로 이어지고 있으므로 영어 + 한글인 해석만 받는다.
    pub fn identifier_tail(&self, keys: &str) -> Option<String> {
        if self.reader.is_none() && !keys.bytes().all(|b| b.is_ascii_alphabetic()) || self.is_guarded(keys, Mode::English) {
            return None;
        }
        match self.decode_mode {
            DecodeMode::BayesMbr | DecodeMode::PureGraph => {
                let words = [self.bayes_word_hyps(keys, &self.bayes_weights)];
                let best = self.bayes_paths(&words, Mode::English, None, &self.bayes_weights, 1).pop()?;
                let h = &words[0][best.picks[0]];
                matches!(h.segs.as_slice(), [(SegKind::En, _), (SegKind::Ko, _)]).then(|| h.text.clone())
            }
            DecodeMode::V6Mbr => {
                let words = [self.word_hyps_unpenalized(keys, &self.word_weights)];
                let best = self.paths_unpenalized(&words, Mode::English, None, &self.word_weights, 1).pop()?;
                let h = &words[0][best.picks[0]];
                matches!(h.segs.as_slice(), [(SegKind::En, _), (SegKind::Ko, _)]).then(|| h.text.clone())
            }
            DecodeMode::Baseline => {
                let words = [self.word_hyps(keys, &self.word_weights)];
                let best = self.paths(&words, Mode::English, None, &self.word_weights, 1).pop()?;
                let h = &words[0][best.picks[0]];
                matches!(h.segs.as_slice(), [(SegKind::En, _), (SegKind::Ko, _)]).then(|| h.text.clone())
            }
        }
    }

    /// 한국어 단어가 사전(또는 어간+조사 형태소·개인 학습 사전)에 등재되어 있으면 로그확률을 반환한다.
    pub fn ko_known_logp(&self, text: &str) -> Option<f32> {
        let lp = logaddexp(self.morph_vocab_logp(text), self.user_logp(text));
        lp.is_finite().then_some(lp)
    }

    /// 영문 소문자 단어가 영어 사전(또는 개인 학습 사전)에 등재되어 있으면 로그확률을 반환한다.
    pub fn en_known_logp(&self, word: &str) -> Option<f32> {
        let base = self.en_vocab.get(word).unwrap_or(f32::NEG_INFINITY);
        let lp = logaddexp(base, self.user_logp(word));
        lp.is_finite().then_some(lp)
    }

    /// 띄어 쓴 키열을 통째로 읽는다 (평가·시험용).
    pub fn read(&self, keys: &str, mode: Mode) -> String {
        let words: Vec<&str> = keys.split(' ').collect();
        let ctx = AdvisorContext { keys: &[], mode, manual_switch: false, prev_words: &[], app_profile: AppProfile::Normal };
        let ko = |k: &str| self.reader.map_or_else(|| keys_to_hangul(k).0, |read| read(k));
        let literal = |k: &str| if mode == Mode::Korean { ko(k) } else { k.to_string() };
        let read = self.decide(&words, &ctx);
        words.iter().zip(read).map(|(k, s)| s.map_or_else(|| literal(k), |s| s.text)).collect::<Vec<_>>().join(" ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edit_span_covers_what_changed() {
        assert_eq!(changed_span(b"gkTek", b"gkTEk"), (3, 4));
        assert_eq!(changed_span(b"dlqjss", b"dlqjs"), (4, 5)); // 지우기만 했으면 그 앞 글자
        assert_eq!(changed_span(b"gkgldms", b"gkrgldms"), (2, 3));
    }

    #[test]
    fn manual_switch_keeps_what_was_typed() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../models/model.orot");
        let d = V6Decoder::load_from_path(path).expect("배포 모델");
        let ctx = |mode| AdvisorContext { keys: &[], mode, manual_switch: true, prev_words: &[], app_profile: AppProfile::Normal };
        for keys in ["hello", "github", "please"] {
            assert!(d.decide(&[keys], &ctx(Mode::Korean))[0].is_none(), "{keys}");
        }
        assert!(d.decide(&["dkssudgktpdy"], &ctx(Mode::English))[0].is_none());
    }

    #[test]
    fn shipped_model_reads_both_problems_at_once() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../models/model.orot");
        let d = V6Decoder::load_from_path(path).expect("배포 모델");
        let (ko, en) = (Mode::Korean, Mode::English);
        for (mode, keys, want) in [
            (en, "dkssudgktpdy", "안녕하세요"),
            (ko, "hello", "hello"),
            (ko, "prdmf", "pr을"),
            (ko, "dltdjTdj", "있었어"),
            (ko, "dlTdjTdj", "있었어"),
            (en, "github", "github"),
            (en, "front-enddptj", "front-end에서"),
            (ko, "a new", "a new"),
        ] {
            assert_eq!(d.read(keys, mode), want, "{keys}");
        }
    }
}

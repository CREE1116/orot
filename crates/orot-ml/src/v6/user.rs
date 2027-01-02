//! 사용자가 쓴 말의 횟수. 코퍼스 횟수에 합쳐 읽으므로 판단하는 곳은 `word.rs` 하나뿐이다.
//!
//! 배우는 단위는 어절, 조사를 뗀 앞부분, 영어 낱말, 섞인 말(갤럭시S)이고 짝은 모델의 짝 표와 같은 열쇠로 센다.
use super::*;
use std::collections::hash_map::Entry;

/// 사용자의 한 번을 코퍼스 비율로 바꾸는 Dirichlet 사전강도.
/// 코퍼스 흔한 단어(ln P ≈ -6~-9)는 거의 흔들리지 않고, 미등록어(OOV)·혼합어만 자연스럽게 올라온다.
const PRIOR: f32 = 50_000.0;
/// 앞말 하나를 이만큼 봐야 그 뒤의 비율을 반쯤 믿는다
const PAIR_PRIOR: f32 = 20.0;
/// 한 번 쓴 말은 오타일 수 있다. 판단에도 쓰지 않고 파일에도 적지 않는다
const MIN_COUNT: f32 = 2.0;
/// 다 더해 이만큼 배우면 모두 반으로 줄인다. 오래 안 쓴 말은 이렇게 잊힌다
const HALVE_AT: f32 = 20_000.0;
const MAX_CHARS: usize = 40;
/// 사용자가 직접 넣은 말은 이만큼 쓴 것으로 친다
const ADDED: f32 = 30.0;
const MAX_SNIPPETS: usize = 1_000;
const MAX_SNIPPET_CHARS: usize = 1_000;

pub(super) struct UserCounts {
    pub on: bool,
    words: FastMap<String, f32>,
    total: f32,
    /// `앞말 뒷말`, `앞말 `, ` 뒷말` → 횟수
    pairs: FastMap<String, f32>,
    pair_total: f32,
    /// 상용구: 줄임말 → 풀어 쓸 글
    pub snippets: std::collections::BTreeMap<String, String>,
}

/// 어느 OS에서나 배우는 것이 기본이다. 셸은 끄는 스위치만 잇는다
impl Default for UserCounts {
    fn default() -> Self {
        Self { on: true, words: FastMap::default(), total: 0.0, pairs: FastMap::default(), pair_total: 0.0, snippets: Default::default() }
    }
}

fn is_word(w: &str) -> bool {
    (1..=MAX_CHARS).contains(&w.chars().count()) && w.chars().all(char::is_alphabetic)
}

fn is_tail(l: &str) -> bool {
    l.starts_with('~')
}

impl UserCounts {
    fn add_pair(&mut self, l: &str, r: &str, n: f32) {
        *self.pairs.entry(format!("{l} {r}")).or_default() += n;
        *self.pairs.entry(format!("{l} ")).or_default() += n;
        // 어간 짝과 끝 음절 짝이 함께 오므로 뒷말은 한쪽에서만 센다
        if !is_tail(l) {
            *self.pairs.entry(format!(" {r}")).or_default() += n;
            self.pair_total += n;
        }
    }

    /// 실제 짝만 (합계 줄은 뺀다)
    fn pair_rows(&self) -> impl Iterator<Item = (&str, &str, f32)> {
        self.pairs.iter().filter_map(|(k, &n)| {
            let (l, r) = k.split_once(' ')?;
            (!l.is_empty() && !r.is_empty()).then_some((l, r, n))
        })
    }

    /// 낱말과 짝을 골라 남기거나 줄이고 합계를 다시 센다
    fn rebuild(&mut self, word: impl Fn(&str, f32) -> f32, pair: impl Fn(&str, &str, f32) -> f32) {
        self.words.retain(|w, n| {
            *n = word(w, *n);
            *n > 0.0
        });
        self.total = self.words.values().sum();
        let kept: Vec<(String, String, f32)> =
            self.pair_rows().map(|(l, r, n)| (l.to_string(), r.to_string(), pair(l, r, n))).filter(|p| p.2 > 0.0).collect();
        self.pairs.clear();
        self.pair_total = 0.0;
        for (l, r, n) in kept {
            self.add_pair(&l, &r, n);
        }
    }

    /// 모델이 바뀌어도 배운 말은 그대로다
    fn known(&self, w: &str) -> Option<f32> {
        self.words.get(w).copied().filter(|&n| n >= MIN_COUNT)
    }

    pub fn rows(&self) -> Vec<(&str, f32)> {
        let mut v: Vec<(&str, f32)> = self.words.iter().filter(|w| *w.1 >= MIN_COUNT).map(|(w, &n)| (w.as_str(), n)).collect();
        v.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(b.0)));
        v
    }

    pub fn save(&self, f: &mut impl Write) -> io::Result<()> {
        for (w, n) in self.rows() {
            writeln!(f, "WORD\t{w}\t{n:.2}")?;
        }
        let mut pairs: Vec<_> = self.pair_rows().filter(|p| p.2 >= MIN_COUNT).collect();
        pairs.sort_by(|a, b| (a.0, a.1).cmp(&(b.0, b.1)));
        for (l, r, n) in pairs {
            writeln!(f, "PAIR\t{l} {r}\t{n:.2}")?;
        }
        for (k, v) in &self.snippets {
            writeln!(f, "SNIP\t{k}\t{}", v.replace('\\', "\\\\").replace('\n', "\\n").replace('\t', "\\t"))?;
        }
        Ok(())
    }

    /// 상용구를 넣는다. 줄임말은 한 번에 이어 치는 글자여야 한다.
    pub fn add_snippet(&mut self, key: &str, text: &str) -> bool {
        let ok = is_word(key) && !text.is_empty() && text.chars().count() <= MAX_SNIPPET_CHARS && !text.contains('\0');
        let key = key.to_lowercase();
        if !ok || self.snippets.len() >= MAX_SNIPPETS && !self.snippets.contains_key(&key) {
            return false;
        }
        self.snippets.insert(key, text.replace('\r', ""));
        true
    }

    /// 파일의 한 줄. 이미 아는 말은 건드리지 않으므로 다른 컴퓨터의 파일을 합칠 때도 쓴다.
    pub fn load_row(&mut self, parts: &[&str]) {
        if let ["SNIP", key, text] = parts {
            if !self.snippets.contains_key(&key.to_lowercase()) {
                let mut plain = String::new();
                let mut it = text.chars();
                while let Some(c) = it.next() {
                    plain.push(match if c == '\\' { it.next() } else { None } {
                        Some('n') => '\n',
                        Some('t') => '\t',
                        Some(e) => e,
                        None => c,
                    });
                }
                self.add_snippet(key, &plain);
            }
            return;
        }
        let [kind, key, n] = parts else { return };
        let Some(n) = n.parse::<f32>().ok().filter(|n| (MIN_COUNT..=HALVE_AT).contains(n)) else { return };
        if key.is_empty() || key.chars().count() > 2 * MAX_CHARS || self.total + n > 2.0 * HALVE_AT {
            return;
        }
        match (*kind, key.split_once(' ')) {
            ("WORD", None) => {
                if let Entry::Vacant(e) = self.words.entry(key.to_string()) {
                    e.insert(n);
                    self.total += n;
                }
            }
            ("PAIR", Some((l, r))) if !l.is_empty() && !r.is_empty() && !r.contains(' ') && !self.pairs.contains_key(*key) => self.add_pair(l, r, n),
            _ => {}
        }
    }

    /// 배운 말을 모두 잊는다. 상용구는 배운 것이 아니라 사용자가 쓴 글이라 남긴다.
    pub fn clear(&mut self) {
        *self = Self { on: self.on, snippets: std::mem::take(&mut self.snippets), ..Self::default() };
    }
}

impl V6Decoder {
    pub fn set_learning(&mut self, on: bool) {
        if self.user.on != on {
            self.user.on = on;
            self.forget_recent();
        }
    }

    pub(super) fn forget_recent(&mut self) {
        self.recent.get_mut().unwrap_or_else(|e| e.into_inner()).clear();
        self.recent_unpen.get_mut().unwrap_or_else(|e| e.into_inner()).clear();
        self.recent_bayes.get_mut().unwrap_or_else(|e| e.into_inner()).clear();
    }

    /// 조사를 떼고 남을 수 있는 앞부분들 (제도는 → 제|도는, 제도|는 / 듄이 → 듄|이)
    fn stems<'a>(&'a self, w: &'a str) -> impl Iterator<Item = &'a str> + 'a {
        w.char_indices().skip(1).filter(|&(i, _)| self.ko_suffixes.contains(&w[i..])).map(|(i, _)| &w[..i])
    }

    /// `word`이거나 거기에 조사가 (겹쳐서라도) 붙은 꼴 (서연 → 서연이가)
    fn is_form_of(&self, w: &str, word: &str) -> bool {
        w == word || self.stems(w).any(|s| self.is_form_of(s, word))
    }

    /// 어절에서 배울 말들. 영어 바로 뒤의 조사는 낱말로 치지 않는다.
    fn units(&self, text: &str) -> Vec<String> {
        let mut out = Vec::new();
        for run in text.split(|c: char| !c.is_alphabetic()).filter(|r| !r.is_empty() && r.chars().count() <= MAX_CHARS) {
            let ko_first = !run.starts_with(|c: char| c.is_ascii());
            let mut after_en = false;
            let mut a = 0;
            while a < run.len() {
                let en = run[a..].starts_with(|c: char| c.is_ascii());
                let end = run[a..].find(|c: char| c.is_ascii() != en).map_or(run.len(), |i| a + i);
                let part = &run[a..end];
                if en {
                    if part.len() >= 2 {
                        out.push(part.to_ascii_lowercase());
                    }
                    if ko_first {
                        out.push(run[..end].to_ascii_lowercase());
                    }
                } else if !(after_en && self.ko_suffixes.contains(part)) {
                    out.push(part.to_string());
                    out.extend(self.stems(part).map(str::to_string));
                }
                (after_en, a) = (en, end);
            }
        }
        out
    }

    /// 확정되어 다음 낱말까지 남은 말을 배운다.
    pub fn learn(&mut self, prev: Option<&str>, text: &str) {
        if !self.user.on {
            return;
        }
        for u in self.units(text) {
            *self.user.words.entry(u).or_default() += 1.0;
            self.user.total += 1.0;
        }
        let one_lang = |s: &str| !s.is_empty() && s.chars().count() <= MAX_CHARS && s.chars().all(char::is_alphabetic) && s.chars().all(|c| c.is_ascii() == s.starts_with(|c: char| c.is_ascii()));
        if let Some(prev) = prev.filter(|p| one_lang(p) && one_lang(text) && p.is_ascii() == text.is_ascii()) {
            if text.is_ascii() {
                self.user.add_pair(&prev.to_ascii_lowercase(), &text.to_ascii_lowercase(), 1.0);
            } else {
                for (l, r) in self.ko_pair_keys(prev, text) {
                    self.user.add_pair(&l, &r, 1.0);
                }
            }
        }
        if self.user.total > HALVE_AT {
            let half = |n: f32| if n >= 1.0 { n / 2.0 } else { 0.0 };
            self.user.rebuild(|_, n| half(n), |_, _, n| half(n));
        }
        self.forget_recent();
    }

    /// 사용자가 자동 변환을 되돌렸을 때의 양방향 개인화 업데이트:
    /// 1) 잘못 변환된 반대 모드 단어의 누적 학습 카운트를 제거(자기 중독 방지)
    /// 2) 사용자가 의도한 어간(예: `ebs` → `듄`, `ebsdl` → `듄`)을 강화해 조사 결합형까지 보호
    pub(super) fn learn_from_revert(&mut self, keys: &str, intended_mode: Mode) {
        if !self.user.on || keys.len() < 2 || keys.len() > MAX_CHARS {
            return;
        }
        const REVERT_BOOST: f32 = 8.0;
        let en_low = keys.to_ascii_lowercase();
        let (ko_text, viols) = keys_to_hangul(keys);
        match intended_mode {
            Mode::Korean => {
                // 잘못 학습됐을 수 있는 반대 모드 영문 단어 제거
                self.forget_word(&en_low);
                if viols.is_empty() && is_word(&ko_text) {
                    let mut targets: Vec<String> = self.stems(&ko_text).map(str::to_string).collect();
                    targets.push(ko_text);
                    for w in targets {
                        let e = self.user.words.entry(w).or_default();
                        let delta = (REVERT_BOOST - *e).max(2.0);
                        *e += delta;
                        self.user.total += delta;
                    }
                    self.forget_recent();
                }
            }
            Mode::English => {
                if viols.is_empty() && is_word(&ko_text) {
                    self.forget_word(&ko_text);
                }
                if is_word(&en_low) {
                    let e = self.user.words.entry(en_low).or_default();
                    let delta = (REVERT_BOOST - *e).max(2.0);
                    *e += delta;
                    self.user.total += delta;
                    self.forget_recent();
                }
            }
        }
    }

    /// 사용자가 직접 넣은 말. 많이 쓴 말과 똑같이 다룬다.
    pub fn add_word(&mut self, word: &str) -> bool {
        let word = word.to_lowercase();
        if !is_word(&word) {
            return false;
        }
        let n = self.user.words.entry(word).or_default();
        let more = (ADDED - *n).max(0.0);
        *n += more;
        self.user.total += more;
        self.forget_recent();
        true
    }

    /// 그 말과 그 말에 조사가 붙은 꼴, 그 말이 든 짝을 모두 지운다.
    pub(super) fn forget_word(&mut self, word: &str) -> bool {
        let mut user = std::mem::take(&mut self.user);
        let before = user.words.len();
        let stem = self.pair_stem(word);
        user.rebuild(
            |w, n| if self.is_form_of(w, word) { 0.0 } else { n },
            |l, r, n| if [l, r].iter().any(|s| *s == word || *s == stem) { 0.0 } else { n },
        );
        let found = user.words.len() < before;
        self.user = user;
        self.forget_recent();
        found
    }

    /// 사용자 몫의 낱말 로그확률. 쓴 적 없으면 -inf라 판단이 조금도 달라지지 않는다.
    pub(super) fn user_logp(&self, word: &str) -> f32 {
        if !self.user.on || self.user.total == 0.0 {
            return f32::NEG_INFINITY;
        }
        let of = |w: &str| Some((self.user.known(w)? / (self.user.total + PRIOR)).ln());
        self.stems(word).filter_map(|w| Some(of(w)? + self.suf_logp)).chain(of(word)).fold(f32::NEG_INFINITY, f32::max)
    }

    /// 한글 짝을 세는 두 앞말: 앞 어간, 앞말의 끝 음절
    pub(super) fn ko_pair_keys(&self, prev: &str, word: &str) -> [(String, String); 2] {
        let stem = self.pair_stem(word);
        let tail = prev.chars().rev().find(|c| c.is_alphanumeric()).map_or(String::new(), |c| format!("~{c}"));
        [(self.pair_stem(prev), stem.clone()), (tail, stem)]
    }

    /// 코퍼스의 결합도(PMI)에 사용자 횟수를 합친다. 코퍼스가 모르는 짝은 독립(0)에서 시작한다.
    pub(super) fn merged_pair(&self, corpus: Option<f32>, l: &str, r: &str) -> Option<f32> {
        if !self.user.on || self.user.pair_total == 0.0 {
            return corpus;
        }
        let get = |k: String| self.user.pairs.get(&k).copied();
        let mine = (|| Some((get(format!("{l} {r}"))? - 0.5, get(format!("{l} "))?, get(format!(" {r}")).filter(|&n| n >= MIN_COUNT)?)))();
        let Some((both, left, right)) = mine.filter(|m| m.0 > 0.0) else { return corpus };
        let share = left / (left + PAIR_PRIOR);
        Some(((1.0 - share) * corpus.unwrap_or(0.0).exp() + share * both * self.user.pair_total / (left * right)).ln())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn model() -> V6Decoder {
        V6Decoder::load_from_path(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../models/model.orot")).unwrap()
    }

    fn read(m: &V6Decoder, keys: &str, mode: Mode) -> String {
        let ctx = AdvisorContext { keys: &[], mode, manual_switch: false, prev_words: &[], app_profile: crate::types::AppProfile::Normal };
        let literal = if mode == Mode::Korean { keys_to_hangul(keys).0 } else { keys.to_string() };
        m.decide(&[keys], &ctx)[0].as_ref().map_or(literal, |s| s.text.clone())
    }

    #[test]
    fn learns_after_two_uses_and_forgets_on_request() {
        let mut m = model();
        let keys = "roffjrtlS";
        let before = read(&m, keys, Mode::Korean);
        assert_ne!(before, "갤럭시S");
        m.learn(None, "갤럭시S");
        assert_eq!(read(&m, keys, Mode::Korean), before, "한 번으로는 바뀌지 않는다");
        m.learn(None, "갤럭시S");
        assert_eq!(read(&m, keys, Mode::Korean), "갤럭시S");
        m.set_learning(false);
        assert_eq!(read(&m, keys, Mode::Korean), before, "끄면 배운 말을 쓰지 않는다");
        m.set_learning(true);
        assert!(m.remove_personal_word("갤럭시s"));
        assert_eq!(read(&m, keys, Mode::Korean), before);
    }

    #[test]
    fn saves_only_repeated_words_and_removes_every_trace() {
        let mut m = model();
        for _ in 0..3 {
            m.learn(Some("오늘"), "서연이가");
        }
        m.learn(Some("오늘"), "비밀번호열쇠");
        let path = std::env::temp_dir().join(format!("orot_user_{}.tsv", std::process::id()));
        m.save_personal(&path).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains("WORD\t서연이가\t3.00") && text.contains("PAIR\t") && !text.contains("비밀"), "{text}");
        #[cfg(unix)]
        assert_eq!(std::os::unix::fs::PermissionsExt::mode(&fs::metadata(&path).unwrap().permissions()) & 0o777, 0o600);

        let mut back = model();
        back.load_personal(&path).unwrap();
        assert_eq!(back.user_logp("서연이가"), {
            m.user.rebuild(|_, n| if n >= MIN_COUNT { n } else { 0.0 }, |_, _, n| n);
            m.user_logp("서연이가")
        });
        assert!(back.remove_personal_word("서연"));
        back.save_personal(&path).unwrap();
        assert!(!fs::read_to_string(&path).unwrap().contains("서연"));
        fs::write(&path, "WORD\t가나\tNaN\nWORD\t\t3\nPAIR\t다\t3\nWORD\t라마\t1e30\nWORD\n").unwrap();
        assert_eq!(back.load_personal(&path).unwrap(), 0, "망가진 줄은 버린다");
        fs::remove_file(&path).unwrap();
    }

    #[test]
    fn added_words_work_at_once_in_both_modes() {
        let mut m = model();
        for (keys, word) in [("dhfht", "오롯"), ("gkcpt", "gkcpt")] {
            assert!(m.add_word(word));
            for mode in [Mode::Korean, Mode::English] {
                assert_eq!(read(&m, keys, mode), word, "{mode:?}");
            }
        }
        // 아주 흔한 말과 글쇠가 같으면 지금 모드를 따른다. 한글 모드에서도 넣은 말이 이기면 "그래"를 칠 수 없다
        assert!(m.add_word("rmfo"));
        assert_eq!((read(&m, "rmfo", Mode::Korean), read(&m, "rmfo", Mode::English)), ("그래".into(), "rmfo".into()));
        assert!(!m.add_word("두 말") && !m.add_word("a1") && !m.add_word(""));
        assert!(m.remove_personal_word("rmfo"));
        assert_eq!(read(&m, "rmfo", Mode::English), "그래");
    }

    #[test]
    fn snippets_survive_files_and_merging() {
        let path = std::env::temp_dir().join(format!("orot_snip_{}.tsv", std::process::id()));
        let mut m = model();
        assert!(m.user.add_snippet("ㅈㅅ", "죄송합니다.\n\t\\끝") && !m.user.add_snippet("a b", "x") && !m.user.add_snippet("a", ""));
        for _ in 0..3 {
            m.learn(Some("오늘"), "서연이가");
        }
        m.save_personal(&path).unwrap();
        let mut other = model();
        other.user.add_snippet("ㄱㅅ", "감사합니다");
        for _ in 0..2 {
            other.merge_personal(&path).unwrap();
        }
        assert_eq!(other.snippet("ㅈㅅ"), Some("죄송합니다.\n\t\\끝"));
        assert_eq!(other.snippet("ㄱㅅ"), Some("감사합니다"), "가지고 있던 것은 그대로다");
        assert_eq!((other.user.total, other.user.pair_total), (m.user.total, m.user.pair_total), "두 번 가져와도 같다");
        other.clear_personal();
        assert!(other.user.words.is_empty() && other.snippet("ㅈㅅ").is_some());
        other.load_personal(&path).unwrap();
        assert!(other.snippet("ㄱㅅ").is_none(), "파일을 읽으면 그 파일과 같아진다");
        fs::remove_file(&path).unwrap();
    }

    #[test]
    fn old_words_fade_and_memory_stays_bounded() {
        let mut m = model();
        for _ in 0..4 {
            m.learn(None, "서연");
        }
        for i in 0..60_000u32 {
            let c = |n: u32| char::from_u32(0xAC00 + n % 11172).unwrap();
            m.learn(None, &format!("{}{}", c(i * 7), c(i / 3)));
        }
        assert!(m.user.total <= HALVE_AT && m.user.words.len() <= HALVE_AT as usize);
        assert_eq!(m.user_logp("서연"), f32::NEG_INFINITY, "오래 안 쓴 말은 잊는다");
    }

    #[test]
    fn no_self_poisoning_and_revert_protects_josa_variants() {
        let mut m = model();
        // 1) 모델이 자동으로 바꾼 결과(was_auto_changed=true)는 WORD에 자기 중독되지 않는다
        for _ in 0..10 {
            m.feedback(Feedback::Accepted {
                keys: "ebs".into(),
                mode: Mode::English,
                text: "ebs".into(),
                prev: None,
                was_auto_changed: true,
            });
        }
        assert!(m.user.known("ebs").is_none(), "자동 변환 오탐이 WORD에 학습되면 안 된다");

        // 2) 사용자가 ebs -> 듄으로 1회 되돌리면, ebs뿐 아니라 조사가 붙은 듄이/듄은/듄을까지 보호된다
        m.feedback(Feedback::Reverted {
            keys: "ebs".into(),
            intended_mode: Mode::Korean,
        });
        assert!(m.user.known("듄").is_some(), "되돌린 의도 단어(듄)가 학습되어야 한다");
        for (keys, want) in [("ebs", "듄"), ("ebsdl", "듄이"), ("ebsdms", "듄은"), ("ebsdmf", "듄을")] {
            assert_eq!(read(&m, keys, Mode::Korean), want, "keys={keys}");
        }
    }

    #[test]
    fn pure_graph_respects_personal_learning_and_revert() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../models/packs");
        if !dir.join("ko.opack").is_file() {
            return;
        }
        let mut m = V6Decoder::from_pack_dir(&dir).unwrap();
        assert_eq!(m.decode_mode, super::super::DecodeMode::PureGraph);
        m.feedback(Feedback::Reverted {
            keys: "ebs".into(),
            intended_mode: Mode::Korean,
        });
        assert!(m.ko_known_logp("듄").is_some());
        assert!(m.ko_known_logp("듄이").is_some());
        for (keys, want) in [("ebs", "듄"), ("ebsdl", "듄이"), ("ebsdms", "듄은"), ("ebsdmf", "듄을")] {
            assert_eq!(read(&m, keys, Mode::Korean), want, "PureGraph keys={keys}");
        }
        m.add_word("zqxj");
        assert!(m.en_known_logp("zqxj").is_some());
    }

    #[test]
    fn pure_graph_recovers_single_key_deletion() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../models/packs");
        if !dir.join("ko.opack").is_file() {
            return;
        }
        let m = V6Decoder::from_pack_dir(&dir).unwrap();
        // 깨진 자모 누락: 감ㅅ합니다 (rkatgkqslek -> 감사합니다)
        assert_eq!(read(&m, "rkatgkqslek", Mode::Korean), "감사합니다");
        // 비파손 OOV 누락: 안녀하세요 (dkssugktpdy -> 안녕하세요)
        assert_eq!(read(&m, "dkssugktpdy", Mode::Korean), "안녕하세요");
        // 정상 단어 보호: 감 (rka -> 감)
        assert_eq!(read(&m, "rka", Mode::Korean), "감");
    }
}

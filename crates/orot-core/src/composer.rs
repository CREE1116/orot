use crate::key::KeyStroke;
use crate::layout::{Layout, Unit};

const CHO_CHARS: [char; 19] = [
    'ㄱ', 'ㄲ', 'ㄴ', 'ㄷ', 'ㄸ', 'ㄹ', 'ㅁ', 'ㅂ', 'ㅃ', 'ㅅ', 'ㅆ', 'ㅇ', 'ㅈ', 'ㅉ', 'ㅊ', 'ㅋ',
    'ㅌ', 'ㅍ', 'ㅎ',
];

const JONG_CHARS: [char; 28] = [
    '\0', 'ㄱ', 'ㄲ', 'ㄳ', 'ㄴ', 'ㄵ', 'ㄶ', 'ㄷ', 'ㄹ', 'ㄺ', 'ㄻ', 'ㄼ', 'ㄽ', 'ㄾ', 'ㄿ', 'ㅀ',
    'ㅁ', 'ㅂ', 'ㅄ', 'ㅅ', 'ㅆ', 'ㅇ', 'ㅈ', 'ㅊ', 'ㅋ', 'ㅌ', 'ㅍ', 'ㅎ',
];

const JUNG_CHARS: [char; 21] = [
    'ㅏ', 'ㅐ', 'ㅑ', 'ㅒ', 'ㅓ', 'ㅔ', 'ㅕ', 'ㅖ', 'ㅗ', 'ㅘ', 'ㅙ', 'ㅚ', 'ㅛ', 'ㅜ', 'ㅝ', 'ㅞ',
    'ㅟ', 'ㅠ', 'ㅡ', 'ㅢ', 'ㅣ',
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Jamo {
    Consonant(u8), // choseong index 0..18
    Vowel(u8),     // jungseong index 0..20
}

fn key_to_jamo(ks: KeyStroke) -> Option<Jamo> {
    let k = ks.key.to_ascii_lowercase();
    match (k, ks.shift) {
        // Consonants (Shift gives double consonant for q, w, e, r, t)
        ('r', false) => Some(Jamo::Consonant(0)),  // ㄱ
        ('r', true) => Some(Jamo::Consonant(1)),   // ㄲ
        ('s', _) => Some(Jamo::Consonant(2)),      // ㄴ
        ('e', false) => Some(Jamo::Consonant(3)),  // ㄷ
        ('e', true) => Some(Jamo::Consonant(4)),   // ㄸ
        ('f', _) => Some(Jamo::Consonant(5)),      // ㄹ
        ('a', _) => Some(Jamo::Consonant(6)),      // ㅁ
        ('q', false) => Some(Jamo::Consonant(7)),  // ㅂ
        ('q', true) => Some(Jamo::Consonant(8)),   // ㅃ
        ('t', false) => Some(Jamo::Consonant(9)),  // ㅅ
        ('t', true) => Some(Jamo::Consonant(10)),  // ㅆ
        ('d', _) => Some(Jamo::Consonant(11)),     // ㅇ
        ('w', false) => Some(Jamo::Consonant(12)), // ㅈ
        ('w', true) => Some(Jamo::Consonant(13)),  // ㅉ
        ('c', _) => Some(Jamo::Consonant(14)),     // ㅊ
        ('z', _) => Some(Jamo::Consonant(15)),     // ㅋ
        ('x', _) => Some(Jamo::Consonant(16)),     // ㅌ
        ('v', _) => Some(Jamo::Consonant(17)),     // ㅍ
        ('g', _) => Some(Jamo::Consonant(18)),     // ㅎ

        // Vowels (Shift gives ㅒ/ㅖ for o/p)
        ('k', _) => Some(Jamo::Vowel(0)),     // ㅏ
        ('o', false) => Some(Jamo::Vowel(1)), // ㅐ
        ('o', true) => Some(Jamo::Vowel(3)),  // ㅒ
        ('i', _) => Some(Jamo::Vowel(2)),     // ㅑ
        ('j', _) => Some(Jamo::Vowel(4)),     // ㅓ
        ('p', false) => Some(Jamo::Vowel(5)), // ㅔ
        ('p', true) => Some(Jamo::Vowel(7)),  // ㅖ
        ('u', _) => Some(Jamo::Vowel(6)),     // ㅕ
        ('h', _) => Some(Jamo::Vowel(8)),     // ㅗ
        ('y', _) => Some(Jamo::Vowel(12)),    // ㅛ
        ('n', _) => Some(Jamo::Vowel(13)),    // ㅜ
        ('b', _) => Some(Jamo::Vowel(17)),    // ㅠ
        ('m', _) => Some(Jamo::Vowel(18)),    // ㅡ
        ('l', _) => Some(Jamo::Vowel(20)),    // ㅣ
        _ => None,
    }
}

fn cho_to_jong(cho: u8) -> Option<u8> {
    match cho {
        0 => Some(1),   // ㄱ
        1 => Some(2),   // ㄲ
        2 => Some(4),   // ㄴ
        3 => Some(7),   // ㄷ
        5 => Some(8),   // ㄹ
        6 => Some(16),  // ㅁ
        7 => Some(17),  // ㅂ
        9 => Some(19),  // ㅅ
        10 => Some(20), // ㅆ
        11 => Some(21), // ㅇ
        12 => Some(22), // ㅈ
        14 => Some(23), // ㅊ
        15 => Some(24), // ㅋ
        16 => Some(25), // ㅌ
        17 => Some(26), // ㅍ
        18 => Some(27), // ㅎ
        _ => None,      // ㄸ(4), ㅃ(8), ㅉ(13) cannot be jongseong
    }
}

fn jong_to_cho(jong: u8) -> Option<u8> {
    match jong {
        1 => Some(0),
        2 => Some(1),
        4 => Some(2),
        7 => Some(3),
        8 => Some(5),
        16 => Some(6),
        17 => Some(7),
        19 => Some(9),
        20 => Some(10),
        21 => Some(11),
        22 => Some(12),
        23 => Some(14),
        24 => Some(15),
        25 => Some(16),
        26 => Some(17),
        27 => Some(18),
        _ => None,
    }
}

fn combine_vowel(first: u8, second: u8) -> Option<u8> {
    match (first, second) {
        (8, 0) => Some(9),   // ㅗ + ㅏ = ㅘ
        (8, 1) => Some(10),  // ㅗ + ㅐ = ㅙ
        (8, 20) => Some(11), // ㅗ + ㅣ = ㅚ
        (13, 4) => Some(14), // ㅜ + ㅓ = ㅝ
        (13, 5) => Some(15), // ㅜ + ㅔ = ㅞ
        (13, 20) => Some(16), // ㅜ + ㅣ = ㅟ
        (18, 20) => Some(19), // ㅡ + ㅣ = ㅢ
        _ => None,
    }
}

fn split_vowel(jung: u8) -> Option<(u8, u8)> {
    match jung {
        9 => Some((8, 0)),
        10 => Some((8, 1)),
        11 => Some((8, 20)),
        14 => Some((13, 4)),
        15 => Some((13, 5)),
        16 => Some((13, 20)),
        19 => Some((18, 20)),
        _ => None,
    }
}

fn combine_jong(first_jong: u8, second_cho: u8) -> Option<u8> {
    match (first_jong, second_cho) {
        (1, 9) => Some(3),   // ㄱ + ㅅ = ㄳ
        (4, 12) => Some(5),  // ㄴ + ㅈ = ㄵ
        (4, 18) => Some(6),  // ㄴ + ㅎ = ㄶ
        (8, 0) => Some(9),   // ㄹ + ㄱ = ㄺ
        (8, 6) => Some(10),  // ㄹ + ㅁ = ㄻ
        (8, 7) => Some(11),  // ㄹ + ㅂ = ㄼ
        (8, 9) => Some(12),  // ㄹ + ㅅ = ㄽ
        (8, 16) => Some(13), // ㄹ + ㅌ = ㄾ
        (8, 17) => Some(14), // ㄹ + ㅍ = ㄿ
        (8, 18) => Some(15), // ㄹ + ㅎ = ㅀ
        (17, 9) => Some(18), // ㅂ + ㅅ = ㅄ
        _ => None,
    }
}

/// 겹받침을 (남는 종성, 다음 글자 초성)으로 분해
fn split_jong(jong: u8) -> Option<(u8, u8)> {
    match jong {
        3 => Some((1, 9)),
        5 => Some((4, 12)),
        6 => Some((4, 18)),
        9 => Some((8, 0)),
        10 => Some((8, 6)),
        11 => Some((8, 7)),
        12 => Some((8, 9)),
        13 => Some((8, 16)),
        14 => Some((8, 17)),
        15 => Some((8, 18)),
        18 => Some((17, 9)),
        _ => None,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Syllable {
    cho: Option<u8>,
    jung: Option<u8>,
    jong: u8, // 0 = 없음
}

impl Syllable {
    fn to_char(self) -> Option<char> {
        match (self.cho, self.jung) {
            (Some(c), Some(j)) => {
                let code = 0xAC00 + (c as u32) * 588 + (j as u32) * 28 + (self.jong as u32);
                char::from_u32(code)
            }
            (Some(c), None) => Some(CHO_CHARS[c as usize]),
            (None, Some(j)) => Some(JUNG_CHARS[j as usize]),
            (None, None) => None,
        }
    }

    /// 마지막 자모 하나를 지운다. 글자가 비면 false 반환.
    fn pop_jamo(&mut self) -> bool {
        if self.jong != 0 {
            if let Some((first, _)) = split_jong(self.jong) {
                self.jong = first;
            } else {
                self.jong = 0;
            }
            return true;
        }
        if let Some(j) = self.jung {
            if let Some((first, _)) = split_vowel(j) {
                self.jung = Some(first);
                return true;
            }
            self.jung = None;
            return self.cho.is_some();
        }
        if self.cho.is_some() {
            self.cho = None;
            return false;
        }
        false
    }
}

/// 한글 조합기 (맥 한글 입력기 방식 ⌫ 포함)
/// - `done`: 현재 단어 안에서 이미 완성된 앞 글자들 (⌫ 시 글자째 지워짐)
/// - `active`: 현재 조합 중인 마지막 글자 (⌫ 시 자모 단위로 지워짐)
#[derive(Debug, Default, Clone)]
pub struct HangulComposer {
    layout: Layout,
    done: Vec<char>,
    active: Option<Syllable>,
}

impl HangulComposer {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_layout(layout: Layout) -> Self {
        Self { layout, ..Self::default() }
    }

    pub fn layout(&self) -> Layout {
        self.layout
    }

    pub fn is_empty(&self) -> bool {
        self.done.is_empty() && self.active.is_none()
    }

    pub fn clear(&mut self) {
        self.done.clear();
        self.active = None;
    }

    /// 이미 완성되어 더 이상 변하지 않는 앞 음절들(`done`)만 꺼내 반환한다.
    /// 일렉트론 앱에서 `markedText`를 최대 1음절로 유지할 때 사용한다.
    pub fn take_done(&mut self) -> String {
        if self.done.is_empty() {
            return String::new();
        }
        self.done.drain(..).collect()
    }

    pub fn text(&self) -> String {
        let mut s = String::with_capacity(self.done.len() * 3 + 3);
        for &c in &self.done {
            s.push(c);
        }
        if let Some(a) = self.active {
            if let Some(c) = a.to_char() {
                s.push(c);
            }
        }
        s
    }

    fn flush_active(&mut self) {
        if let Some(a) = self.active.take() {
            if let Some(c) = a.to_char() {
                self.done.push(c);
            }
        }
    }

    /// 키 입력 하나를 자판에 맞게 조합한다.
    /// 두벌식은 알파벳을 조합하고, 단어 연결 부호('-', '\'', '_')는 앞 음절을 확정하고 그대로 붙인다.
    pub fn push(&mut self, ks: KeyStroke) -> bool {
        if let Some(unit) = self.layout.unit(ks.as_english_char()) {
            match unit {
                Unit::Cho(c) => self.push_cho(c),
                Unit::Jung(v) => self.push_jung(v),
                Unit::Jong(j) => self.push_jong(j),
                Unit::Sym(s) => {
                    self.flush_active();
                    self.done.push(s);
                }
            }
            return true;
        }
        if let Some(jamo) = key_to_jamo(ks) {
            match jamo {
                Jamo::Consonant(c) => self.push_consonant(c),
                Jamo::Vowel(v) => self.push_vowel(v),
            }
            return true;
        }
        if matches!(ks.key, '-' | '\'' | '_') {
            self.flush_active();
            self.done.push(ks.key);
            return true;
        }
        false
    }

    fn start(&mut self, cho: Option<u8>, jung: Option<u8>) {
        self.flush_active();
        self.active = Some(Syllable { cho, jung, jong: 0 });
    }

    /// 세벌식 초성. 같은 글쇠를 거듭 치면 된소리가 된다
    fn push_cho(&mut self, c: u8) {
        match &mut self.active {
            Some(Syllable { cho: Some(p), jung: None, .. }) if *p == c && matches!(c, 0 | 3 | 7 | 9 | 12) => *p += 1,
            _ => self.start(Some(c), None),
        }
    }

    fn push_jung(&mut self, v: u8) {
        match &mut self.active {
            Some(Syllable { cho: Some(_), jung: j @ None, .. }) => *j = Some(v),
            Some(Syllable { jung: Some(j), jong: 0, .. }) if combine_vowel(*j, v).is_some() => *j = combine_vowel(*j, v).unwrap_or(v),
            _ => self.start(None, Some(v)),
        }
    }

    /// 세벌식 종성. 겹받침은 한 글쇠로도, 두 글쇠로도 친다
    fn push_jong(&mut self, j: u8) {
        if let Some(Syllable { cho: Some(_), jung: Some(_), jong }) = &mut self.active {
            let joined = match (*jong, j) {
                (0, j) => Some(j),
                (1, 1) => Some(2),
                (19, 19) => Some(20),
                (first, j) => jong_to_cho(j).and_then(|c| combine_jong(first, c)),
            };
            if let Some(joined) = joined {
                *jong = joined;
                return;
            }
        }
        self.flush_active();
        self.done.push(JONG_CHARS[j as usize]);
    }

    fn push_consonant(&mut self, c: u8) {
        let Some(mut cur) = self.active else {
            // 뒷 음절을 ⌫로 지워 `active`가 비었을 때, 직전 확정 음절(`done` 끝)에 받침으로 붙을 수 있으면 다시 열어 결합한다.
            // 예: `토악` -> ⌫×3 (`토`) -> `ㅇ` => `통` (이어서 `ㅏ`를 치면 자동으로 `토아`로 분리됨)
            if let Some(&prev) = self.done.last() {
                if ('가'..='힣').contains(&prev) {
                    let code = (prev as u32) - 0xAC00;
                    let cho = (code / 588) as u8;
                    let jung = ((code % 588) / 28) as u8;
                    let jong = (code % 28) as u8;
                    let new_jong = if jong == 0 {
                        cho_to_jong(c)
                    } else {
                        combine_jong(jong, c)
                    };
                    if let Some(j) = new_jong {
                        self.done.pop();
                        self.active = Some(Syllable {
                            cho: Some(cho),
                            jung: Some(jung),
                            jong: j,
                        });
                        return;
                    }
                }
            }
            self.active = Some(Syllable {
                cho: Some(c),
                jung: None,
                jong: 0,
            });
            return;
        };

        match (cur.cho, cur.jung, cur.jong) {
            // 초성+중성 있고 받침 없음 -> 받침으로 붙을 수 있으면 붙임
            (Some(_), Some(_), 0) => {
                if let Some(jong) = cho_to_jong(c) {
                    cur.jong = jong;
                    self.active = Some(cur);
                } else {
                    self.flush_active();
                    self.active = Some(Syllable {
                        cho: Some(c),
                        jung: None,
                        jong: 0,
                    });
                }
            }
            // 이미 받침 있음 -> 겹받침 가능하면 합침, 아니면 새 글자 시작
            (Some(_), Some(_), j) => {
                if let Some(combined) = combine_jong(j, c) {
                    cur.jong = combined;
                    self.active = Some(cur);
                } else {
                    self.flush_active();
                    self.active = Some(Syllable {
                        cho: Some(c),
                        jung: None,
                        jong: 0,
                    });
                }
            }
            // 초성만 있거나 모음만 있음 -> 앞 글자 확정하고 새 초성 시작
            _ => {
                self.flush_active();
                self.active = Some(Syllable {
                    cho: Some(c),
                    jung: None,
                    jong: 0,
                });
            }
        }
    }

    fn push_vowel(&mut self, v: u8) {
        let Some(mut cur) = self.active else {
            self.active = Some(Syllable {
                cho: None,
                jung: Some(v),
                jong: 0,
            });
            return;
        };

        match (cur.cho, cur.jung, cur.jong) {
            // 초성만 있음 -> 중성 결합
            (Some(_), None, 0) => {
                cur.jung = Some(v);
                self.active = Some(cur);
            }
            // 초성+중성(또는 모음 단독), 받침 없음 -> 겹모음 가능하면 결합
            (_, Some(j), 0) => {
                if let Some(combined) = combine_vowel(j, v) {
                    cur.jung = Some(combined);
                    self.active = Some(cur);
                } else {
                    self.flush_active();
                    self.active = Some(Syllable {
                        cho: None,
                        jung: Some(v),
                        jong: 0,
                    });
                }
            }
            // 받침이 있는 상태에서 모음 -> 받침이 다음 글자 초성으로 이동 (도깨비불)
            (Some(_), Some(_), j) => {
                if let Some((remain_jong, next_cho)) = split_jong(j) {
                    cur.jong = remain_jong;
                    self.active = Some(cur);
                    self.flush_active();
                    self.active = Some(Syllable {
                        cho: Some(next_cho),
                        jung: Some(v),
                        jong: 0,
                    });
                } else if let Some(next_cho) = jong_to_cho(j) {
                    cur.jong = 0;
                    self.active = Some(cur);
                    self.flush_active();
                    self.active = Some(Syllable {
                        cho: Some(next_cho),
                        jung: Some(v),
                        jong: 0,
                    });
                } else {
                    self.flush_active();
                    self.active = Some(Syllable {
                        cho: None,
                        jung: Some(v),
                        jong: 0,
                    });
                }
            }
            _ => {
                self.flush_active();
                self.active = Some(Syllable {
                    cho: None,
                    jung: Some(v),
                    jong: 0,
                });
            }
        }
    }

    /// 맥 한글 입력기 방식 ⌫:
    /// - 마지막 글자(`active`)는 자모 단위로 지운다.
    /// - 그 글자를 다 지우면 앞 글자(`done`)부터는 글자째 지운다.
    /// - 지울 게 없으면 false 반환.
    pub fn backspace(&mut self) -> bool {
        if let Some(mut cur) = self.active {
            if cur.pop_jamo() {
                self.active = Some(cur);
            } else {
                self.active = None;
            }
            return true;
        }
        self.done.pop().is_some()
    }
}

/// 키 시퀀스를 두벌식 한글 문자열로 변환 (ML 모델·한영 뒤집기 공용)
pub fn compose_hangul_keys(keys: &[KeyStroke]) -> String {
    let mut c = HangulComposer::new();
    for &ks in keys {
        c.push(ks);
    }
    c.text()
}

/// 문자열이 완성형 한글(가-힣)로만 이루어져 있는지 확인 (낱자모 없음)
pub fn is_complete_hangul(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| ('\u{AC00}'..='\u{D7A3}').contains(&c))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ks(s: &str) -> Vec<KeyStroke> {
        s.chars()
            .map(|c| KeyStroke::new(c, c.is_ascii_uppercase()))
            .collect()
    }

    #[test]
    fn basic_dubeolsik_words() {
        assert_eq!(compose_hangul_keys(&ks("dkssud")), "안녕");
        assert_eq!(compose_hangul_keys(&ks("gksrmf")), "한글");
        assert_eq!(compose_hangul_keys(&ks("rkqtdl")), "값이");
        assert_eq!(compose_hangul_keys(&ks("dhkTsms")), "왔는");
        assert_eq!(compose_hangul_keys(&ks("Qkr")), "빡");
        assert_eq!(compose_hangul_keys(&ks("dP")), "예");
        assert_eq!(compose_hangul_keys(&ks("dO")), "얘");
    }

    #[test]
    fn compound_vowels_and_jongseong() {
        assert_eq!(compose_hangul_keys(&ks("rhk")), "과");
        assert_eq!(compose_hangul_keys(&ks("dhk")), "와");
        assert_eq!(compose_hangul_keys(&ks("dnj")), "워");
        assert_eq!(compose_hangul_keys(&ks("dml")), "의");
        assert_eq!(compose_hangul_keys(&ks("ekfr")), "닭");
        assert_eq!(compose_hangul_keys(&ks("ekfrdl")), "닭이");
        assert_eq!(compose_hangul_keys(&ks("ekfrdml")), "닭의");
    }

    #[test]
    fn macos_style_backspace_gapsi() {
        // "값이" ⌫ 3번에 사라짐: 값이 -> 값ㅇ -> 값 -> ""
        let mut c = HangulComposer::new();
        for k in ks("rkqtdl") {
            c.push(k);
        }
        assert_eq!(c.text(), "값이");
        assert!(c.backspace());
        assert_eq!(c.text(), "값ㅇ");
        assert!(c.backspace());
        assert_eq!(c.text(), "값");
        assert!(c.backspace());
        assert_eq!(c.text(), "");
        assert!(!c.backspace());
    }

    #[test]
    fn macos_style_backspace_seyo_boundary() {
        // "세요"에서 ㅛ를 지우면 "세ㅇ" ("셍"이 아님)
        let mut c = HangulComposer::new();
        for k in ks("tpdy") {
            c.push(k);
        }
        assert_eq!(c.text(), "세요");
        assert!(c.backspace());
        assert_eq!(c.text(), "세ㅇ");
    }

    #[test]
    fn macos_style_backspace_active_compound_jongseong() {
        // 마지막 글자 "값"은 자모씩: 값 -> 갑 -> 가 -> ㄱ -> ""
        let mut c = HangulComposer::new();
        for k in ks("rkqt") {
            c.push(k);
        }
        assert_eq!(c.text(), "값");
        c.backspace();
        assert_eq!(c.text(), "갑");
        c.backspace();
        assert_eq!(c.text(), "가");
        c.backspace();
        assert_eq!(c.text(), "ㄱ");
        c.backspace();
        assert_eq!(c.text(), "");
    }

    #[test]
    fn reattaches_jongseong_after_deleting_trailing_syllable() {
        let mut c = HangulComposer::new();
        for ch in ['x', 'h', 'd', 'k', 'r'] {
            c.push(KeyStroke::new(ch, false));
        }
        assert_eq!(c.text(), "토악");
        assert!(c.backspace());
        assert_eq!(c.text(), "토아");
        assert!(c.backspace());
        assert_eq!(c.text(), "토ㅇ");
        assert!(c.backspace());
        assert_eq!(c.text(), "토");
        // 이제 `ㅇ`을 치면 `토ㅇ`이 아니라 `통`으로 붙고, 이어서 `ㅏ`를 치면 `토아`로 분리된다
        c.push(KeyStroke::new('d', false));
        assert_eq!(c.text(), "통");
        c.push(KeyStroke::new('k', false));
        assert_eq!(c.text(), "토아");
    }

    #[test]
    fn complete_hangul_check() {
        assert!(is_complete_hangul("안녕"));
        assert!(!is_complete_hangul("안ㄴ"));
        assert!(!is_complete_hangul("ㅋㅋ"));
        assert!(!is_complete_hangul(""));
    }
}

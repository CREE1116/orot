//! 한글 자판. 자판이 바꾸는 것은 "글쇠 → 자모" 뿐이고, 조합은 [`HangulComposer`]가, 판단은 모델이 한다.
use crate::composer::HangulComposer;
use crate::key::KeyStroke;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(u8)]
pub enum Layout {
    #[default]
    Dubeolsik = 0,
    /// 세벌식 최종(391)
    Sebeolsik = 1,
    /// 세벌식 390
    Sebeolsik390 = 2,
}

/// 영문 자판 배열 (물리 QWERTY 글쇠를 영문 모드에서 매핑한다).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(u8)]
pub enum EnLayout {
    #[default]
    Qwerty = 0,
    Colemak = 1,
    Dvorak = 2,
}

impl EnLayout {
    pub fn from_u8(n: u8) -> Self {
        match n {
            1 => Self::Colemak,
            2 => Self::Dvorak,
            _ => Self::Qwerty,
        }
    }

    /// 물리 QWERTY 글자를 이 영문 자판의 출력 글자로 변환한다.
    pub fn map_char(self, c: char) -> char {
        match self {
            Self::Qwerty => c,
            Self::Colemak => match c {
                'e' => 'f', 'r' => 'p', 't' => 'g', 'y' => 'j', 'u' => 'l', 'i' => 'u', 'o' => 'y', 'p' => ';',
                's' => 'r', 'd' => 's', 'f' => 't', 'g' => 'd', 'j' => 'n', 'k' => 'e', 'l' => 'i', ';' => 'o',
                'n' => 'k',
                'E' => 'F', 'R' => 'P', 'T' => 'G', 'Y' => 'J', 'U' => 'L', 'I' => 'U', 'O' => 'Y', 'P' => ':',
                'S' => 'R', 'D' => 'S', 'F' => 'T', 'G' => 'D', 'J' => 'N', 'K' => 'E', 'L' => 'I', ':' => 'O',
                'N' => 'K',
                _ => c,
            },
            Self::Dvorak => match c {
                '-' => '[', '=' => ']',
                'q' => '\'', 'w' => ',', 'e' => '.', 'r' => 'p', 't' => 'y', 'y' => 'f', 'u' => 'g', 'i' => 'c', 'o' => 'r', 'p' => 'l', '[' => '/', ']' => '=',
                's' => 'o', 'd' => 'e', 'f' => 'u', 'g' => 'i', 'h' => 'd', 'j' => 'h', 'k' => 't', 'l' => 'n', ';' => 's', '\'' => '-',
                'z' => ';', 'x' => 'q', 'c' => 'j', 'v' => 'k', 'b' => 'x', 'n' => 'b', ',' => 'w', '.' => 'v', '/' => 'z',
                '_' => '{', '+' => '}',
                'Q' => '"', 'W' => '<', 'E' => '>', 'R' => 'P', 'T' => 'Y', 'Y' => 'F', 'U' => 'G', 'I' => 'C', 'O' => 'R', 'P' => 'L', '{' => '?', '}' => '+',
                'S' => 'O', 'D' => 'E', 'F' => 'U', 'G' => 'I', 'H' => 'D', 'J' => 'H', 'K' => 'T', 'L' => 'N', ':' => 'S', '"' => '_',
                'Z' => ':', 'X' => 'Q', 'C' => 'J', 'V' => 'K', 'B' => 'X', 'N' => 'B', '<' => 'W', '>' => 'V', '?' => 'Z',
                _ => c,
            },
        }
    }

    /// 자판 그림에 표시할 글자.
    pub fn face(self, c: char) -> char {
        let m = self.map_char(c);
        if m.is_ascii_lowercase() { m.to_ascii_uppercase() } else { m }
    }
}

/// 세벌식 글쇠 하나가 내는 것. 번호는 유니코드 초성·중성·종성 차례 (종성은 1부터)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Unit {
    Cho(u8),
    Jung(u8),
    Jong(u8),
    Sym(char),
}

/// 세벌식 최종. `!`부터 `~`까지 QWERTY 글자 차례
fn sebeol(c: char) -> Option<Unit> {
    use Unit::*;
    Some(match c {
        // 초성
        'k' => Cho(0), 'h' => Cho(2), 'u' => Cho(3), 'y' => Cho(5), 'i' => Cho(6), ';' => Cho(7), 'n' => Cho(9),
        'j' => Cho(11), 'l' => Cho(12), 'o' => Cho(14), '0' => Cho(15), '\'' => Cho(16), 'p' => Cho(17), 'm' => Cho(18),
        // 중성 (`/`와 `9`는 겹모음을 치기 좋은 자리의 ㅗ, ㅜ)
        'f' => Jung(0), 'r' => Jung(1), '6' => Jung(2), 'G' => Jung(3), 't' => Jung(4), 'c' => Jung(5), 'e' => Jung(6),
        '7' => Jung(7), 'v' | '/' => Jung(8), '4' => Jung(12), 'b' | '9' => Jung(13), '5' => Jung(17), 'g' => Jung(18),
        '8' => Jung(19), 'd' => Jung(20),
        // 종성
        'x' => Jong(1), '!' => Jong(2), 'V' => Jong(3), 's' => Jong(4), 'E' => Jong(5), 'S' => Jong(6), 'A' => Jong(7),
        'w' => Jong(8), '@' => Jong(9), 'F' => Jong(10), 'D' => Jong(11), 'T' => Jong(12), '%' => Jong(13), '$' => Jong(14),
        'R' => Jong(15), 'z' => Jong(16), '3' => Jong(17), 'X' => Jong(18), 'q' => Jong(19), '2' => Jong(20), 'a' => Jong(21),
        '#' => Jong(22), 'Z' => Jong(23), 'C' => Jong(24), 'W' => Jong(25), 'Q' => Jong(26), '1' => Jong(27),
        // 숫자와 기호
        'H' => Sym('0'), 'J' => Sym('1'), 'K' => Sym('2'), 'L' => Sym('3'), ':' => Sym('4'), 'Y' => Sym('5'), 'U' => Sym('6'),
        'I' => Sym('7'), 'O' => Sym('8'), 'P' => Sym('9'),
        '`' => Sym('*'), '~' => Sym('※'), '^' => Sym('='), '&' => Sym('“'), '*' => Sym('”'), '(' => Sym('\''), ')' => Sym('~'),
        '-' => Sym(')'), '_' => Sym(';'), '=' => Sym('>'), '+' => Sym('+'), '[' => Sym('('), ']' => Sym('<'), '{' => Sym('%'),
        '}' => Sym('/'), '\\' => Sym(':'), '|' => Sym('\\'), '"' => Sym('·'), 'M' => Sym('"'), 'N' => Sym('-'), 'B' => Sym('?'),
        '<' => Sym(','), '>' => Sym('.'), '?' => Sym('!'), ',' => Sym(','), '.' => Sym('.'),
        _ => return None,
    })
}

/// 세벌식 390 (libhangul `hangul-keyboard-39` 기준). `!`부터 `~`까지 QWERTY 글자 차례
fn sebeol390(c: char) -> Option<Unit> {
    use Unit::*;
    Some(match c {
        // 초성 (391과 동일)
        'k' => Cho(0), 'h' => Cho(2), 'u' => Cho(3), 'y' => Cho(5), 'i' => Cho(6), ';' => Cho(7), 'n' => Cho(9),
        'j' => Cho(11), 'l' => Cho(12), 'o' => Cho(14), '0' => Cho(15), '\'' => Cho(16), 'p' => Cho(17), 'm' => Cho(18),
        // 중성 (`R`이 ㅒ, `/`와 `9`는 겹모음용 ㅗ, ㅜ)
        'f' => Jung(0), 'r' => Jung(1), '6' => Jung(2), 'R' => Jung(3), 't' => Jung(4), 'c' => Jung(5), 'e' => Jung(6),
        '7' => Jung(7), 'v' | '/' => Jung(8), '4' => Jung(12), 'b' | '9' => Jung(13), '5' => Jung(17), 'g' => Jung(18),
        '8' => Jung(19), 'd' => Jung(20),
        // 종성 (겹받침 중 ㄳ·ㄵ·ㄼ·ㄽ·ㄾ·ㄿ은 낱받침 조합)
        'x' => Jong(1), 'F' => Jong(2), 's' => Jong(4), 'S' => Jong(6), 'A' => Jong(7),
        'w' => Jong(8), 'D' => Jong(9), 'C' => Jong(10), 'V' => Jong(15),
        'z' => Jong(16), '3' => Jong(17), 'X' => Jong(18), 'q' => Jong(19), '2' => Jong(20), 'a' => Jong(21),
        '!' => Jong(22), 'Z' => Jong(23), 'E' => Jong(24), 'W' => Jong(25), 'Q' => Jong(26), '1' => Jong(27),
        // 숫자와 기호 (QWERTY 기호 호환, 숫자는 Shift + 오른손)
        'N' => Sym('0'), 'M' => Sym('1'), '<' => Sym('2'), '>' => Sym('3'), 'J' => Sym('4'),
        'K' => Sym('5'), 'L' => Sym('6'), 'U' => Sym('7'), 'I' => Sym('8'), 'O' => Sym('9'),
        'B' => Sym('!'), 'G' => Sym('/'), 'H' => Sym('\''), 'P' => Sym('>'), 'T' => Sym(';'), 'Y' => Sym('<'),
        '"' | '#' | '$' | '%' | '&' | '(' | ')' | '*' | '+' | ',' | '-' | '.' | ':' | '=' | '?' | '@' | '[' | '\\'
        | ']' | '^' | '_' | '`' | '{' | '|' | '}' | '~' => Sym(c),
        _ => return None,
    })
}

impl Layout {
    pub fn from_u8(n: u8) -> Self {
        match n {
            1 => Self::Sebeolsik,
            2 => Self::Sebeolsik390,
            _ => Self::Dubeolsik,
        }
    }

    pub fn is_sebeolsik(self) -> bool {
        matches!(self, Self::Sebeolsik | Self::Sebeolsik390)
    }

    /// 글쇠가 QWERTY에서 내는 글자를 이 자판으로 읽는다. 두벌식은 조합기가 스스로 읽는다.
    pub(crate) fn unit(self, c: char) -> Option<Unit> {
        match self {
            Self::Dubeolsik => None,
            Self::Sebeolsik => sebeol(c),
            Self::Sebeolsik390 => sebeol390(c),
        }
    }

    /// QWERTY에서 글자가 아닌데 이 자판에서는 자모인 글쇠
    pub(crate) fn is_jamo_punct(self, c: char) -> bool {
        !c.is_ascii_alphabetic() && !matches!(self.unit(c), None | Some(Unit::Sym(_)))
    }

    /// 한글 모드에서 이 기호 글쇠가 내는 글자
    pub(crate) fn symbol(self, c: char) -> char {
        match self.unit(c) {
            Some(Unit::Sym(s)) => s,
            _ => c,
        }
    }

    /// 자판 그림에 적을 글자
    pub fn face(self, c: char) -> char {
        self.compose(&c.to_string()).chars().next().unwrap_or_else(|| self.symbol(c))
    }

    /// 한글을 이 자판으로 치려면 눌러야 하는 글쇠들. 두벌식은 모델의 `text_to_keys`가 맡는다.
    pub fn keys(self, text: &str) -> String {
        const CHO: &str = "ㄱㄲㄴㄷㄸㄹㅁㅂㅃㅅㅆㅇㅈㅉㅊㅋㅌㅍㅎ";
        const JONG: &str = "ㄱㄲㄳㄴㄵㄶㄷㄹㄺㄻㄼㄽㄾㄿㅀㅁㅂㅄㅅㅆㅇㅈㅊㅋㅌㅍㅎ";
        let at = |list: &str, c: char| list.chars().position(|x| x == c).map(|i| i as u8);
        // 같은 자모가 두 자리에 있으면 글자 쪽을 쓴다
        let key = |u: Unit| ('!'..='~').filter(|&c| self.unit(c) == Some(u)).max_by_key(char::is_ascii_alphabetic);
        let mut out = String::new();
        for c in text.chars() {
            let n = c as u32;
            let (cho, jung, jong) = match c {
                '가'..='힣' => {
                    let n = n - '가' as u32;
                    (Some((n / 588) as u8), Some((n / 28 % 21) as u8), Some((n % 28) as u8).filter(|&j| j > 0))
                }
                'ㅏ'..='ㅣ' => (None, Some((n - 'ㅏ' as u32) as u8), None),
                _ => (at(CHO, c), None, if at(CHO, c).is_none() { at(JONG, c).map(|i| i + 1) } else { None }),
            };
            if (cho, jung, jong) == (None, None, None) {
                out.push(c);
            }
            if let Some(i) = cho {
                match key(Unit::Cho(i)) {
                    Some(k) => out.push(k),
                    None => out.extend(key(Unit::Cho(i - 1)).into_iter().flat_map(|k| [k, k])), // 된소리는 두 번 친다
                }
            }
            // 겹모음의 앞은 `/`(ㅗ)와 `9`(ㅜ)로 친다
            match jung {
                Some(i @ 9..=11) => out.extend(['/'].into_iter().chain(key(Unit::Jung([0, 1, 20][i as usize - 9])))),
                Some(i @ 14..=16) => out.extend(['9'].into_iter().chain(key(Unit::Jung([4, 5, 20][i as usize - 14])))),
                _ => out.extend(jung.and_then(|i| key(Unit::Jung(i)))),
            }
            if let Some(i) = jong {
                if let Some(k) = key(Unit::Jong(i)) {
                    out.push(k);
                } else {
                    // 세벌식 390에서 직접 배당되지 않은 겹받침은 두 낱받침 글쇠로 풀어 적는다
                    let pair = match i {
                        3 => Some((1, 19)),   // ㄳ = ㄱ+ㅅ
                        5 => Some((4, 22)),   // ㄵ = ㄴ+ㅈ
                        11 => Some((8, 17)),  // ㄼ = ㄹ+ㅂ
                        12 => Some((8, 19)),  // ㄽ = ㄹ+ㅅ
                        13 => Some((8, 25)),  // ㄾ = ㄹ+ㅌ
                        14 => Some((8, 26)),  // ㄿ = ㄹ+ㅍ
                        _ => None,
                    };
                    if let Some((a, b)) = pair {
                        out.extend(key(Unit::Jong(a)));
                        out.extend(key(Unit::Jong(b)));
                    }
                }
            }
        }
        out
    }

    /// QWERTY로 적은 글쇠열을 이 자판의 한글로 읽는다.
    pub fn compose(self, keys: &str) -> String {
        let mut h = HangulComposer::with_layout(self);
        keys.chars().for_each(|c| {
            h.push(KeyStroke::new(c, c.is_ascii_uppercase()));
        });
        h.text()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sebeolsik_words() {
        for (keys, want) in [
            ("jfshea", "안녕"),
            ("mfskgw", "한글"),
            ("kfXjd", "값이"),
            ("kf3qjd", "값이"), // 겹받침은 따로 쳐도 된다
            ("j/f2hgs", "왔는"),
            ("jvf", "와"),
            ("j9td", "워ㅣ"),
            ("j8", "의"),
            ("kkf;;fx", "까빡"),
            ("uf@", "닭"),
            ("kfxkf", "각가"), // 받침이 초성으로 넘어가지 않는다
            ("KHKPhesB", "2029년?"),
            ("00", "ㅋㅋ"),
            ("s", "ㄴ"),
            ("sf", "ㄴㅏ"),
        ] {
            assert_eq!(Layout::Sebeolsik.compose(keys), want, "{keys}");
        }
    }

    #[test]
    fn key_faces() {
        let row = |l: Layout, keys: &str| keys.chars().map(|c| l.face(c)).collect::<String>();
        assert_eq!(row(Layout::Dubeolsik, "1qwk;"), "1ㅂㅈㅏ;");
        assert_eq!(row(Layout::Sebeolsik, "1qk;-"), "ㅎㅅㄱㅂ)");
        assert_eq!(row(Layout::Sebeolsik390, "1qk;-"), "ㅎㅅㄱㅂ-");
        assert_eq!(EnLayout::Colemak.face('e'), 'F');
        assert_eq!(EnLayout::Colemak.face(';'), 'O');
        assert_eq!(EnLayout::Dvorak.face('d'), 'E');
        assert_eq!(EnLayout::Dvorak.face(';'), 'S');
    }

    #[test]
    fn sebeolsik_390_words_and_roundtrip() {
        for (keys, want) in [
            ("jfshea", "안녕"),
            ("mfskgw", "한글"),
            ("kfXjd", "값이"),
            ("kf3qjd", "값이"),
            ("ufD", "닭"),
            ("nfC", "삶"),
            ("jfs!kf", "앉가"),
            ("j/f2hgs", "왔는"),
            ("MNM<hes?", "1012년?"),
            ("kR", "걔"),
        ] {
            assert_eq!(Layout::Sebeolsik390.compose(keys), want, "{keys}");
        }
        assert_eq!(Layout::Sebeolsik390.compose(&Layout::Sebeolsik390.keys("앉아닭삶값")), "앉아닭삶값");
        // Colemak / Dvorak 영문 자판 매핑 검증
        let map_str = |l: EnLayout, s: &str| s.chars().map(|c| l.map_char(c)).collect::<String>();
        assert_eq!(map_str(EnLayout::Colemak, "hkuu;"), "hello");
        assert_eq!(map_str(EnLayout::Dvorak, "jdpps"), "hello");
        assert_eq!(map_str(EnLayout::Dvorak, "qwe;"), "',.s");
        let units: Vec<Unit> = ('!'..='~').map(|c| sebeol390(c).unwrap_or_else(|| panic!("{c}"))).collect();
        for digit in '0'..='9' {
            assert!(units.contains(&Unit::Sym(digit)), "{digit}");
        }
        assert_eq!(units.iter().filter(|u| matches!(u, Unit::Cho(_))).count(), 14);
    }

    #[test]
    fn every_printable_key_is_assigned_once() {
        let units: Vec<Unit> = ('!'..='~').map(|c| sebeol(c).unwrap_or_else(|| panic!("{c}"))).collect();
        for jong in 1..28 {
            assert_eq!(units.iter().filter(|u| **u == Unit::Jong(jong)).count(), 1, "종성 {jong}");
        }
        for digit in '0'..='9' {
            assert!(units.contains(&Unit::Sym(digit)), "{digit}");
        }
        assert_eq!(units.iter().filter(|u| matches!(u, Unit::Cho(_))).count(), 14);
    }
}

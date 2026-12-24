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

impl Layout {
    pub fn from_u8(n: u8) -> Self {
        if n == 1 { Self::Sebeolsik } else { Self::Dubeolsik }
    }

    /// 글쇠가 QWERTY에서 내는 글자를 이 자판으로 읽는다. 두벌식은 조합기가 스스로 읽는다.
    pub(crate) fn unit(self, c: char) -> Option<Unit> {
        match self {
            Self::Dubeolsik => None,
            Self::Sebeolsik => sebeol(c),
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

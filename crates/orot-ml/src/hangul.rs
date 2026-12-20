//! 두벌식 자판 <-> 자모 <-> 완성형 한글 조합 오토마타 및 QWERTY 물리 좌표.

const CHO: [char; 19] = [
    'ㄱ', 'ㄲ', 'ㄴ', 'ㄷ', 'ㄸ', 'ㄹ', 'ㅁ', 'ㅂ', 'ㅃ', 'ㅅ',
    'ㅆ', 'ㅇ', 'ㅈ', 'ㅉ', 'ㅊ', 'ㅋ', 'ㅌ', 'ㅍ', 'ㅎ',
];

const JUNG: [char; 21] = [
    'ㅏ', 'ㅐ', 'ㅑ', 'ㅒ', 'ㅓ', 'ㅔ', 'ㅕ', 'ㅖ', 'ㅗ', 'ㅘ',
    'ㅙ', 'ㅚ', 'ㅛ', 'ㅜ', 'ㅝ', 'ㅞ', 'ㅟ', 'ㅠ', 'ㅡ', 'ㅢ', 'ㅣ',
];

const JONG: [char; 28] = [
    '\0', 'ㄱ', 'ㄲ', 'ㄳ', 'ㄴ', 'ㄵ', 'ㄶ', 'ㄷ', 'ㄹ', 'ㄺ',
    'ㄻ', 'ㄼ', 'ㄽ', 'ㄾ', 'ㄿ', 'ㅀ', 'ㅁ', 'ㅂ', 'ㅄ', 'ㅅ',
    'ㅆ', 'ㅇ', 'ㅈ', 'ㅊ', 'ㅋ', 'ㅌ', 'ㅍ', 'ㅎ',
];

pub const ALL_KO_KEYS: &[u8] = b"yuiophjklbnmqwertasdfgzxcv";

pub fn key_to_jamo(c: char) -> Option<char> {
    Some(match c {
        'q' => 'ㅂ', 'w' => 'ㅈ', 'e' => 'ㄷ', 'r' => 'ㄱ', 't' => 'ㅅ',
        'y' => 'ㅛ', 'u' => 'ㅕ', 'i' => 'ㅑ', 'o' => 'ㅐ', 'p' => 'ㅔ',
        'a' => 'ㅁ', 's' => 'ㄴ', 'd' => 'ㅇ', 'f' => 'ㄹ', 'g' => 'ㅎ',
        'h' => 'ㅗ', 'j' => 'ㅓ', 'k' => 'ㅏ', 'l' => 'ㅣ',
        'z' => 'ㅋ', 'x' => 'ㅌ', 'c' => 'ㅊ', 'v' => 'ㅍ',
        'b' => 'ㅠ', 'n' => 'ㅜ', 'm' => 'ㅡ',
        'Q' => 'ㅃ', 'W' => 'ㅉ', 'E' => 'ㄸ', 'R' => 'ㄲ', 'T' => 'ㅆ',
        'O' => 'ㅒ', 'P' => 'ㅖ',
        other if other.is_ascii_uppercase() => return key_to_jamo(other.to_ascii_lowercase()),
        _ => return None,
    })
}

pub fn jamo_to_key(j: char) -> Option<char> {
    Some(match j {
        'ㅂ' => 'q', 'ㅈ' => 'w', 'ㄷ' => 'e', 'ㄱ' => 'r', 'ㅅ' => 't',
        'ㅛ' => 'y', 'ㅕ' => 'u', 'ㅑ' => 'i', 'ㅐ' => 'o', 'ㅔ' => 'p',
        'ㅁ' => 'a', 'ㄴ' => 's', 'ㅇ' => 'd', 'ㄹ' => 'f', 'ㅎ' => 'g',
        'ㅗ' => 'h', 'ㅓ' => 'j', 'ㅏ' => 'k', 'ㅣ' => 'l',
        'ㅋ' => 'z', 'ㅌ' => 'x', 'ㅊ' => 'c', 'ㅍ' => 'v',
        'ㅠ' => 'b', 'ㅜ' => 'n', 'ㅡ' => 'm',
        'ㅃ' => 'Q', 'ㅉ' => 'W', 'ㄸ' => 'E', 'ㄲ' => 'R', 'ㅆ' => 'T',
        'ㅒ' => 'O', 'ㅖ' => 'P',
        _ => return None,
    })
}

pub fn shift_pair(b: u8) -> Option<u8> {
    Some(match b {
        b'q' => b'Q', b'w' => b'W', b'e' => b'E', b'r' => b'R', b't' => b'T', b'o' => b'O', b'p' => b'P',
        b'Q' => b'q', b'W' => b'w', b'E' => b'e', b'R' => b'r', b'T' => b't', b'O' => b'o', b'P' => b'p',
        _ => return None,
    })
}

pub fn adjacent_keys(b: u8) -> &'static [u8] {
    match b.to_ascii_lowercase() {
        b'q' => b"was",
        b'w' => b"qeasd",
        b'e' => b"wrsdf",
        b'r' => b"etdfg",
        b't' => b"ryfgh",
        b'y' => b"tughj",
        b'u' => b"yihjk",
        b'i' => b"uojkl",
        b'o' => b"ipkl",
        b'p' => b"ol",
        b'a' => b"qwszx",
        b's' => b"qweadzxc",
        b'd' => b"wersfxcv",
        b'f' => b"ertdgcvb",
        b'g' => b"rtyfhvbn",
        b'h' => b"tyugjbnm",
        b'j' => b"yuihknm",
        b'k' => b"uiojlm",
        b'l' => b"iopk",
        b'z' => b"asx",
        b'x' => b"asdzc",
        b'c' => b"sdfxv",
        b'v' => b"dfgcb",
        b'b' => b"fghvn",
        b'n' => b"ghjbm",
        b'm' => b"hjkn",
        _ => b"",
    }
}

fn cho_idx(c: char) -> Option<usize> {
    CHO.iter().position(|&x| x == c)
}

fn jung_idx(c: char) -> Option<usize> {
    JUNG.iter().position(|&x| x == c)
}

fn jong_idx(c: char) -> Option<usize> {
    JONG[1..].iter().position(|&x| x == c).map(|i| i + 1)
}

fn merge_jung(a: char, b: char) -> Option<char> {
    Some(match (a, b) {
        ('ㅗ', 'ㅏ') => 'ㅘ',
        ('ㅗ', 'ㅐ') => 'ㅙ',
        ('ㅗ', 'ㅣ') => 'ㅚ',
        ('ㅜ', 'ㅓ') => 'ㅝ',
        ('ㅜ', 'ㅔ') => 'ㅞ',
        ('ㅜ', 'ㅣ') => 'ㅟ',
        ('ㅡ', 'ㅣ') => 'ㅢ',
        _ => return None,
    })
}

fn merge_jong(a: char, b: char) -> Option<char> {
    Some(match (a, b) {
        ('ㄱ', 'ㅅ') => 'ㄳ',
        ('ㄴ', 'ㅈ') => 'ㄵ',
        ('ㄴ', 'ㅎ') => 'ㄶ',
        ('ㄹ', 'ㄱ') => 'ㄺ',
        ('ㄹ', 'ㅁ') => 'ㄻ',
        ('ㄹ', 'ㅂ') => 'ㄼ',
        ('ㄹ', 'ㅅ') => 'ㄽ',
        ('ㄹ', 'ㅌ') => 'ㄾ',
        ('ㄹ', 'ㅍ') => 'ㄿ',
        ('ㄹ', 'ㅎ') => 'ㅀ',
        ('ㅂ', 'ㅅ') => 'ㅄ',
        _ => return None,
    })
}

/// 영문 키열 -> (완성형 한글 문자열, 조합되지 않은 낱자모의 원본 키 인덱스 목록).
pub fn keys_to_hangul(keys: &str) -> (String, Vec<usize>) {
    let jamos: Vec<char> = keys
        .chars()
        .map(|c| key_to_jamo(c).unwrap_or(c))
        .collect();
    let n = jamos.len();
    let mut out = String::with_capacity(n * 3);
    let mut violations = Vec::new();
    let mut i = 0;

    while i < n {
        let c = jamos[i];
        if let Some(ci) = cho_idx(c) {
            if i + 1 < n && jung_idx(jamos[i + 1]).is_some() {
                let mut jung = jamos[i + 1];
                let mut j = i + 2;
                if j < n {
                    if let Some(mj) = merge_jung(jung, jamos[j]) {
                        jung = mj;
                        j += 1;
                    }
                }
                let mut jong_i = 0usize;
                if j < n {
                    if let Some(ji) = jong_idx(jamos[j]) {
                        let nxt_is_jung = j + 1 < n && jung_idx(jamos[j + 1]).is_some();
                        if !nxt_is_jung {
                            let first_jong = jamos[j];
                            jong_i = ji;
                            j += 1;
                            if j < n {
                                if let Some(mjong) = merge_jong(first_jong, jamos[j]) {
                                    let nxt2_is_jung = j + 1 < n && jung_idx(jamos[j + 1]).is_some();
                                    if !nxt2_is_jung {
                                        if let Some(mji) = jong_idx(mjong) {
                                            jong_i = mji;
                                            j += 1;
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                let ji = jung_idx(jung).unwrap();
                let code = 0xAC00 + (ci * 21 + ji) * 28 + jong_i;
                if let Some(ch) = char::from_u32(code as u32) {
                    out.push(ch);
                }
                i = j;
                continue;
            }
        }
        out.push(c);
        if ('ㄱ'..='ㅣ').contains(&c) {
            violations.push(i);
        }
        i += 1;
    }

    (out, violations)
}

/// 초성/호환 자모 문자열을 두벌식 소문자 키열로 변환.
pub fn choseong_to_keys(s: &str) -> String {
    s.chars()
        .map(|c| jamo_to_key(c).unwrap_or(c).to_ascii_lowercase())
        .collect()
}

//! 한자 키로 고르는 후보: 한/영 뒤집기, 이모지와 기호, 한자. 고를지는 사람이 정하므로 모델과 무관하다.
use orot_core::Layout;
use orot_ml::hangul::text_to_keys;

/// `낱말<탭>한자 뜻<탭>…`. libhangul의 사전이고 라이선스는 파일 머리에 있다.
static HANJA: &str = include_str!("../data/hanja.tsv");
static SYMBOLS: &str = include_str!("../data/symbols.tsv");
/// 한 번에 다시 바꿀 수 있는 글자 수. 실수로 문서 전체를 골라도 건드리지 않는다
const MAX_CHARS: usize = 200;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    pub text: String,
    pub note: String,
}

fn is_hangul(c: char) -> bool {
    matches!(c, 'ㄱ'..='ㅣ' | '가'..='힣')
}

/// 홀로 남은 겹자모를 두 글쇠로 나눈다
fn split_jamo(c: char) -> String {
    const PAIRS: &str = "ㄳrt ㄵsw ㄶsg ㄺfr ㄻfa ㄼfq ㄽft ㄾfx ㄿfv ㅀfg ㅄqt ㅘhk ㅙho ㅚhl ㅝnj ㅞnp ㅟnl ㅢml";
    PAIRS.split(' ').find_map(|p| p.strip_prefix(c)).map_or(c.to_string(), str::to_string)
}

/// 다른 자판으로 쳤다면 나왔을 글자 (ㅗ디ㅣㅐ ↔ hello). 띄어쓰기와 숫자는 그대로 둔다.
pub fn flip(text: &str, layout: Layout) -> String {
    if text.chars().any(is_hangul) {
        return match layout {
            Layout::Dubeolsik => text_to_keys(text).chars().map(split_jamo).collect(),
            Layout::Sebeolsik | Layout::Sebeolsik390 => layout.keys(text),
        };
    }
    // 두벌식에서 숫자와 기호는 자모가 아니다
    let is_key = |c: char| c.is_ascii_alphabetic() || layout.is_sebeolsik() && c.is_ascii_graphic();
    let mut out = String::new();
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        let end = rest.find(|x| is_key(x) != is_key(c)).unwrap_or(rest.len());
        let (run, tail) = rest.split_at(end);
        out += &if is_key(c) { layout.compose(run) } else { run.to_string() };
        rest = tail;
    }
    out
}

/// 줄이 첫 칸의 바이트 차례로 정렬된 표에서 찾는다.
fn find(table: &'static str, key: &str) -> Option<&'static str> {
    let (mut lo, mut hi) = (0, table.len());
    while lo < hi {
        let mid = (lo + hi) / 2;
        let start = table.as_bytes()[..mid].iter().rposition(|&b| b == b'\n').map_or(0, |i| i + 1);
        let end = table.as_bytes()[mid..].iter().position(|&b| b == b'\n').map_or(table.len(), |i| mid + i);
        let (k, row) = table[start..end].split_once('\t').unwrap_or((&table[start..end], ""));
        match k.cmp(key) {
            std::cmp::Ordering::Equal => return Some(row),
            std::cmp::Ordering::Less => lo = end + 1,
            std::cmp::Ordering::Greater => hi = start,
        }
    }
    None
}

/// 조사가 붙어 있으면 앞부분에서 찾고 나머지는 그대로 붙인다 (학교에서 → 學校에서).
fn lookup(text: &str) -> Option<(&'static str, &str)> {
    let cuts = text.char_indices().skip(2).map(|(i, _)| i).collect::<Vec<_>>();
    std::iter::once(text.len()).chain(cuts.into_iter().rev()).find_map(|i| Some((find(HANJA, &text[..i])?, &text[i..])))
}

/// `text`를 바꿀 수 있는 것들. 첫 후보는 언제나 한/영 뒤집기다.
pub fn candidates(text: &str, layout: Layout) -> Vec<Candidate> {
    let mut out: Vec<Candidate> = Vec::new();
    let mut add = |text: String, note: &str| {
        if !out.iter().any(|c| c.text == text) {
            out.push(Candidate { text, note: note.to_string() });
        }
    };
    if text.chars().count() > MAX_CHARS {
        return out;
    }
    let flipped = flip(text, layout);
    if flipped != text {
        add(flipped, "한/영");
    }
    if text.chars().all(is_hangul) {
        if let Some(row) = find(SYMBOLS, text) {
            row.split('\t').for_each(|s| add(s.to_string(), ""));
        }
        if let Some((row, rest)) = lookup(text) {
            for item in row.split('\t') {
                let (hanja, note) = item.split_once(' ').unwrap_or((item, ""));
                add(format!("{hanja}{rest}"), note);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(s: &str) -> Vec<String> {
        candidates(s, Layout::Dubeolsik).into_iter().map(|c| c.text).collect()
    }

    #[test]
    fn flips_both_ways_on_every_layout() {
        for (text, layout, want) in [
            ("ㅗ디ㅣㅐ", Layout::Dubeolsik, "hello"),
            ("dkssud, 3 gktpdy!", Layout::Dubeolsik, "안녕, 3 하세요!"),
            ("까ㄳ", Layout::Dubeolsik, "Rkrt"),
            ("jfshea kf3hduf", Layout::Sebeolsik, "안녕 갑니다"),
            ("안녕 과일", Layout::Sebeolsik, "jfshea k/fjdw"),
        ] {
            assert_eq!(flip(text, layout), want);
        }
        for text in ["닭 까치 왜 뒤 의자 삯", "ㅋㅋ ㅠㅠ"] {
            assert_eq!(flip(&flip(text, Layout::Sebeolsik), Layout::Sebeolsik), text);
        }
    }

    #[test]
    fn finds_hanja_symbols_and_emoji() {
        assert_eq!(texts("학교에서"), ["gkrrydptj", "學校에서", "學敎에서"]);
        let one = candidates("가", Layout::Dubeolsik);
        assert_eq!((one[1].text.as_str(), one[1].note.as_str()), ("可", "옳을 가"));
        assert!(texts("ㅁ").contains(&"※".to_string()));
        assert!(texts("고양이").contains(&"🐱".to_string()));
        assert_eq!(texts("hello"), ["ㅗ디ㅣㅐ"]);
        assert!(texts("123").is_empty() && texts("").is_empty() && texts(&"a".repeat(201)).is_empty());
    }

    #[test]
    fn every_row_can_be_found() {
        for table in [HANJA, SYMBOLS] {
            for row in table.lines().filter(|l| !l.starts_with('#')).step_by(97) {
                let (key, want) = row.split_once('\t').unwrap();
                assert_eq!(find(table, key), Some(want), "{key}");
            }
        }
    }
}

//! 순수 Rust 로마자(Hepburn/Kunrei) → 히라가나/가타카나 조합기 (외부 의존성 0).
//!
//! 특징:
//! - 표준 헵번식 + 훈령식(`si/shi`, `ti/chi`, `tu/tsu`, `hu/fu`, `zi/ji`) 모두 지원
//! - 촉음(`っ`: 동일 자음 연타 `kk`, `tt`, `ss`, `pp` 등) 및 발음(`ん`: `nn`, `n'`, 자음 앞 `n`, 어말 `n`) 처리
//! - 미해석 잔여 키 수(`leftover`)를 함께 반환해 영문 자음군(`strict`)이나 한국어 두벌식(`dkssud`)을 즉시 구분

/// 로마자 키열을 히라가나로 변환한다.
/// 반환: `(변환된 히라가나, 로마자로 해석되지 못한 잔여 알파벳 수)`.
/// `flush_final == true`이면 어말의 단독 `n`을 `ん`으로 확정한다.
pub fn romaji_to_hiragana(keys: &str, flush_final: bool) -> (String, usize) {
    let b: Vec<u8> = keys.bytes().map(|c| c.to_ascii_lowercase()).collect();
    let n = b.len();
    let mut out = String::with_capacity(n * 3);
    let mut i = 0usize;
    let mut leftover = 0usize;

    while i < n {
        let c0 = b[i];
        if c0 == b'-' {
            out.push('ー');
            i += 1;
            continue;
        }
        if !c0.is_ascii_alphabetic() {
            out.push(c0 as char);
            i += 1;
            continue;
        }

        // 1) 촉음(っ): 동일 자음 2연타 (n, a, i, u, e, o 제외)
        if i + 1 < n && b[i + 1] == c0 && is_sokuon_consonant(c0) {
            out.push('っ');
            i += 1;
            continue;
        }
        // `tch` -> `っ` + `ch...` (예: `matcha` -> `まっちゃ`)
        if i + 2 < n && c0 == b't' && b[i + 1] == b'c' && b[i + 2] == b'h' {
            out.push('っ');
            i += 1;
            continue;
        }

        // 2) 발음(ん): `nn`, `n'`, 또는 자음 앞 단독 `n`
        if c0 == b'n' {
            if i + 1 < n {
                let c1 = b[i + 1];
                if c1 == b'n' {
                    out.push('ん');
                    // `nn` 뒤에 모음/y가 오면 뒤 `n`은 `na/ni/nu/ne/no/nya`의 초성이다 (`konnichiha` -> `こんにちは`, `annai` -> `あんない`)
                    let next_is_vowel_or_y = i + 2 < n
                        && matches!(b[i + 2], b'a' | b'i' | b'u' | b'e' | b'o' | b'y');
                    i += if next_is_vowel_or_y { 1 } else { 2 };
                    continue;
                }
                if c1 == b'\'' {
                    out.push('ん');
                    i += 2;
                    continue;
                }
                if !matches!(c1, b'a' | b'i' | b'u' | b'e' | b'o' | b'y') && c1.is_ascii_alphabetic() {
                    out.push('ん');
                    i += 1;
                    continue;
                }
            } else if flush_final {
                out.push('ん');
                i += 1;
                continue;
            }
        }

        // 3) 3글자 → 2글자 → 1글자 최장 일치
        if i + 3 <= n {
            if let Some(k) = lookup_3(&b[i..i + 3]) {
                out.push_str(k);
                i += 3;
                continue;
            }
        }
        if i + 2 <= n {
            if let Some(k) = lookup_2(&b[i..i + 2]) {
                out.push_str(k);
                i += 2;
                continue;
            }
        }
        if let Some(k) = lookup_1(c0) {
            out.push_str(k);
            i += 1;
            continue;
        }

        // 로마자로 해석 불가
        leftover += 1;
        out.push(c0 as char);
        i += 1;
    }

    (out, leftover)
}

/// 히라가나 문자열을 가타카나로 변환한다 (유니코드 오프셋 +0x60).
pub fn hiragana_to_katakana(s: &str) -> String {
    s.chars()
        .map(|c| {
            let u = c as u32;
            if (0x3041..=0x3096).contains(&u) {
                char::from_u32(u + 0x60).unwrap_or(c)
            } else {
                c
            }
        })
        .collect()
}

/// 문자열이 순수 히라가나/가타카나/장음(`ー`)으로만 이루어져 있는지 확인한다.
pub fn is_kana_only(s: &str) -> bool {
    !s.is_empty()
        && s.chars().all(|c| {
            matches!(c, '\u{3041}'..='\u{3096}' | '\u{30A1}'..='\u{30FA}' | 'ー')
        })
}

/// 문자열에 히라가나·가타카나·한자가 포함되어 있는지 확인한다.
pub fn has_japanese(s: &str) -> bool {
    s.chars().any(|c| {
        matches!(
            c,
            '\u{3040}'..='\u{309F}' | '\u{30A0}'..='\u{30FF}' | '\u{4E00}'..='\u{9FFF}'
        )
    })
}

#[inline]
fn is_sokuon_consonant(c: u8) -> bool {
    matches!(
        c,
        b'b' | b'c' | b'd' | b'f' | b'g' | b'h' | b'j' | b'k' | b'm' | b'p' | b'r' | b's' | b't' | b'v' | b'w' | b'z'
    )
}

#[inline]
fn lookup_1(c: u8) -> Option<&'static str> {
    match c {
        b'a' => Some("あ"),
        b'i' => Some("い"),
        b'u' => Some("う"),
        b'e' => Some("え"),
        b'o' => Some("お"),
        _ => None,
    }
}

#[inline]
fn lookup_2(s: &[u8]) -> Option<&'static str> {
    match s {
        b"ka" => Some("か"), b"ki" => Some("き"), b"ku" => Some("く"), b"ke" => Some("け"), b"ko" => Some("こ"),
        b"sa" => Some("さ"), b"si" => Some("し"), b"su" => Some("す"), b"se" => Some("せ"), b"so" => Some("そ"),
        b"ta" => Some("た"), b"ti" => Some("ち"), b"tu" => Some("つ"), b"te" => Some("て"), b"to" => Some("と"),
        b"na" => Some("な"), b"ni" => Some("に"), b"nu" => Some("ぬ"), b"ne" => Some("ね"), b"no" => Some("の"),
        b"ha" => Some("は"), b"hi" => Some("ひ"), b"hu" => Some("ふ"), b"fu" => Some("ふ"), b"he" => Some("へ"), b"ho" => Some("ほ"),
        b"ma" => Some("ま"), b"mi" => Some("み"), b"mu" => Some("む"), b"me" => Some("め"), b"mo" => Some("も"),
        b"ya" => Some("や"), b"yu" => Some("ゆ"), b"yo" => Some("よ"),
        b"ra" => Some("ら"), b"ri" => Some("り"), b"ru" => Some("る"), b"re" => Some("れ"), b"ro" => Some("ろ"),
        b"wa" => Some("わ"), b"wi" => Some("うぃ"), b"we" => Some("うぇ"), b"wo" => Some("を"),
        b"ga" => Some("が"), b"gi" => Some("ぎ"), b"gu" => Some("ぐ"), b"ge" => Some("げ"), b"go" => Some("ご"),
        b"za" => Some("ざ"), b"zi" => Some("じ"), b"ji" => Some("じ"), b"zu" => Some("ず"), b"ze" => Some("ぜ"), b"zo" => Some("ぞ"),
        b"da" => Some("だ"), b"di" => Some("ぢ"), b"du" => Some("づ"), b"de" => Some("で"), b"do" => Some("ど"),
        b"ba" => Some("ば"), b"bi" => Some("び"), b"bu" => Some("ぶ"), b"be" => Some("べ"), b"bo" => Some("ぼ"),
        b"pa" => Some("ぱ"), b"pi" => Some("ぴ"), b"pu" => Some("ぷ"), b"pe" => Some("ぺ"), b"po" => Some("ぽ"),
        b"ja" => Some("じゃ"), b"ju" => Some("じゅ"), b"je" => Some("じぇ"), b"jo" => Some("じょ"),
        b"fa" => Some("ふぁ"), b"fi" => Some("ふぃ"), b"fe" => Some("ふぇ"), b"fo" => Some("ふぉ"),
        b"va" => Some("ゔぁ"), b"vi" => Some("ゔぃ"), b"vu" => Some("ゔ"), b"ve" => Some("ゔぇ"), b"vo" => Some("ゔぉ"),
        b"xa" | b"la" => Some("ぁ"), b"xi" | b"li" => Some("ぃ"), b"xu" | b"lu" => Some("ぅ"),
        b"xe" | b"le" => Some("ぇ"), b"xo" | b"lo" => Some("ぉ"),
        b"ca" => Some("か"), b"cu" => Some("く"), b"co" => Some("こ"),
        b"qa" => Some("くぁ"), b"qi" => Some("くぃ"), b"qu" => Some("く"), b"qe" => Some("くぇ"), b"qo" => Some("くぉ"),
        _ => None,
    }
}

#[inline]
fn lookup_3(s: &[u8]) -> Option<&'static str> {
    match s {
        b"shi" => Some("し"), b"chi" => Some("ち"), b"tsu" => Some("つ"),
        b"sha" | b"sya" => Some("しゃ"), b"shu" | b"syu" => Some("しゅ"), b"she" | b"sye" => Some("しぇ"), b"sho" | b"syo" => Some("しょ"),
        b"cha" | b"tya" | b"cya" => Some("ちゃ"), b"chu" | b"tyu" | b"cyu" => Some("ちゅ"), b"che" | b"tye" | b"cye" => Some("ちぇ"), b"cho" | b"tyo" | b"cyo" => Some("ちょ"),
        b"kya" => Some("きゃ"), b"kyi" => Some("きぃ"), b"kyu" => Some("きゅ"), b"kye" => Some("きぇ"), b"kyo" => Some("きょ"),
        b"nya" => Some("にゃ"), b"nyi" => Some("にぃ"), b"nyu" => Some("にゅ"), b"nye" => Some("にぇ"), b"nyo" => Some("にょ"),
        b"hya" => Some("ひゃ"), b"hyi" => Some("ひぃ"), b"hyu" => Some("ひゅ"), b"hye" => Some("ひぇ"), b"hyo" => Some("ひょ"),
        b"mya" => Some("みゃ"), b"myi" => Some("みぃ"), b"myu" => Some("みゅ"), b"mye" => Some("みぇ"), b"myo" => Some("みょ"),
        b"rya" => Some("りゃ"), b"ryi" => Some("りぃ"), b"ryu" => Some("りゅ"), b"rye" => Some("りぇ"), b"ryo" => Some("りょ"),
        b"gya" => Some("ぎゃ"), b"gyi" => Some("ぎぃ"), b"gyu" => Some("ぎゅ"), b"gye" => Some("ぎぇ"), b"gyo" => Some("ぎょ"),
        b"zya" | b"jya" => Some("じゃ"), b"zyi" | b"jyi" => Some("じぃ"), b"zyu" | b"jyu" => Some("じゅ"), b"zye" | b"jye" => Some("じぇ"), b"zyo" | b"jyo" => Some("じょ"),
        b"dya" => Some("ぢゃ"), b"dyi" => Some("ぢぃ"), b"dyu" => Some("ぢゅ"), b"dye" => Some("ぢぇ"), b"dyo" => Some("ぢょ"),
        b"bya" => Some("びゃ"), b"byi" => Some("びぃ"), b"byu" => Some("びゅ"), b"bye" => Some("びぇ"), b"byo" => Some("びょ"),
        b"pya" => Some("ぴゃ"), b"pyi" => Some("ぴぃ"), b"pyu" => Some("ぴゅ"), b"pye" => Some("ぴぇ"), b"pyo" => Some("ぴょ"),
        b"xtu" | b"ltu" => Some("っ"),
        b"xya" | b"lya" => Some("ゃ"), b"xyu" | b"lyu" => Some("ゅ"), b"xyo" | b"lyo" => Some("ょ"),
        b"xwa" | b"lwa" => Some("ゎ"),
        b"tsa" => Some("つぁ"), b"tsi" => Some("つぃ"), b"tse" => Some("つぇ"), b"tso" => Some("つぉ"),
        b"tha" => Some("てゃ"), b"thi" => Some("てぃ"), b"thu" => Some("てゅ"), b"the" => Some("てぇ"), b"tho" => Some("てょ"),
        b"dha" => Some("でゃ"), b"dhi" => Some("でぃ"), b"dhu" => Some("でゅ"), b"dhe" => Some("でぇ"), b"dho" => Some("でょ"),
        b"kwa" => Some("くぁ"), b"gwa" => Some("ぐぁ"),
        b"wha" => Some("うぁ"), b"whi" => Some("うぃ"), b"whe" => Some("うぇ"), b"who" => Some("うぉ"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn romaji_converts_standard_words_and_rejects_korean_or_english_clusters() {
        assert_eq!(romaji_to_hiragana("konnichiha", true), ("こんにちは".into(), 0));
        assert_eq!(romaji_to_hiragana("annai", true), ("あんない".into(), 0));
        assert_eq!(romaji_to_hiragana("kantann", true), ("かんたん".into(), 0));
        assert_eq!(romaji_to_hiragana("arigatou", true), ("ありがとう".into(), 0));
        assert_eq!(romaji_to_hiragana("nihongo", true), ("にほんご".into(), 0));
        assert_eq!(romaji_to_hiragana("kitte", true), ("きって".into(), 0));
        assert_eq!(romaji_to_hiragana("matcha", true), ("まっちゃ".into(), 0));
        assert_eq!(romaji_to_hiragana("shinbun", true), ("しんぶん".into(), 0));
        assert_eq!(romaji_to_hiragana("kan'i", true), ("かんい".into(), 0));
        assert_eq!(romaji_to_hiragana("ko-hi-", true), ("こーひー".into(), 0));
        assert_eq!(hiragana_to_katakana("こーひー"), "コーヒー");

        // 한국어 두벌식 / 영문 자음군은 잔여(leftover)가 생겨 일본어 로마자가 아님을 즉시 판별
        assert!(romaji_to_hiragana("dkssud", true).1 > 0);
        assert!(romaji_to_hiragana("strict", true).1 > 0);
    }
}

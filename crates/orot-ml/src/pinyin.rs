//! 순수 Rust 중국어 병음(Pinyin) 음절 분절기 (외부 의존성 0).
//!
//! - 표준 보통화(Mandarin) 유효 병음 410여 개를 정적 정렬 표로 이진 탐색해,
//!   띄어쓰기 없는 연속 병음(`woxihuanchizhongguocai`, `jintiantianqihenhao`)을
//!   최소 음절 수 + 최장 일치 DP로 정확히 분절한다.
//! - 한국어 두벌식(`dkssud`)이나 영문 자음군(`strict`)은 분절 불가(`None`)로 즉시 거부한다.

/// 표준 보통화(Mandarin) 유효 병음 음절 전체 (사전순 정렬).
const VALID_PINYIN: &[&str] = &[
    "a", "ai", "an", "ang", "ao",
    "ba", "bai", "ban", "bang", "bao", "bei", "ben", "beng", "bi", "bian", "biao", "bie", "bin", "bing", "bo", "bu",
    "ca", "cai", "can", "cang", "cao", "ce", "cen", "ceng", "cha", "chai", "chan", "chang", "chao", "che", "chen", "cheng", "chi", "chong", "chou", "chu", "chua", "chuai", "chuan", "chuang", "chui", "chun", "chuo", "ci", "cong", "cou", "cu", "cuan", "cui", "cun", "cuo",
    "da", "dai", "dan", "dang", "dao", "de", "dei", "den", "deng", "di", "dia", "dian", "diao", "die", "ding", "diu", "dong", "dou", "du", "duan", "dui", "dun", "duo",
    "e", "ei", "en", "eng", "er",
    "fa", "fan", "fang", "fei", "fen", "feng", "fo", "fou", "fu",
    "ga", "gai", "gan", "gang", "gao", "ge", "gei", "gen", "geng", "gong", "gou", "gu", "gua", "guai", "guan", "guang", "gui", "gun", "guo",
    "ha", "hai", "han", "hang", "hao", "he", "hei", "hen", "heng", "hong", "hou", "hu", "hua", "huai", "huan", "huang", "hui", "hun", "huo",
    "ji", "jia", "jian", "jiang", "jiao", "jie", "jin", "jing", "jiong", "jiu", "ju", "juan", "jue", "jun",
    "ka", "kai", "kan", "kang", "kao", "ke", "kei", "ken", "keng", "kong", "kou", "ku", "kua", "kuai", "kuan", "kuang", "kui", "kun", "kuo",
    "la", "lai", "lan", "lang", "lao", "le", "lei", "leng", "li", "lia", "lian", "liang", "liao", "lie", "lin", "ling", "liu", "lo", "long", "lou", "lu", "luan", "lue", "lun", "luo", "lv", "lve",
    "ma", "mai", "man", "mang", "mao", "me", "mei", "men", "meng", "mi", "mian", "miao", "mie", "min", "ming", "miu", "mo", "mou", "mu",
    "na", "nai", "nan", "nang", "nao", "ne", "nei", "nen", "neng", "ni", "nian", "niang", "niao", "nie", "nin", "ning", "niu", "nong", "nou", "nu", "nuan", "nue", "nun", "nuo", "nv", "nve",
    "o", "ou",
    "pa", "pai", "pan", "pang", "pao", "pei", "pen", "peng", "pi", "pian", "piao", "pie", "pin", "ping", "po", "pou", "pu",
    "qi", "qia", "qian", "qiang", "qiao", "qie", "qin", "qing", "qiong", "qiu", "qu", "quan", "que", "qun",
    "ran", "rang", "rao", "re", "ren", "reng", "ri", "rong", "rou", "ru", "rua", "ruan", "rui", "run", "ruo",
    "sa", "sai", "san", "sang", "sao", "se", "sen", "seng", "sha", "shai", "shan", "shang", "shao", "she", "shei", "shen", "sheng", "shi", "shou", "shu", "shua", "shuai", "shuan", "shuang", "shui", "shun", "shuo", "si", "song", "sou", "su", "suan", "sui", "sun", "suo",
    "ta", "tai", "tan", "tang", "tao", "te", "tei", "teng", "ti", "tian", "tiao", "tie", "ting", "tong", "tou", "tu", "tuan", "tui", "tun", "tuo",
    "wa", "wai", "wan", "wang", "wei", "wen", "weng", "wo", "wu",
    "xi", "xia", "xian", "xiang", "xiao", "xie", "xin", "xing", "xiong", "xiu", "xu", "xuan", "xue", "xun",
    "ya", "yan", "yang", "yao", "ye", "yi", "yin", "ying", "yo", "yong", "you", "yu", "yuan", "yue", "yun",
    "za", "zai", "zan", "zang", "zao", "ze", "zei", "zen", "zeng", "zha", "zhai", "zhan", "zhang", "zhao", "zhe", "zhei", "zhen", "zheng", "zhi", "zhong", "zhou", "zhu", "zhua", "zhuai", "zhuan", "zhuang", "zhui", "zhun", "zhuo", "zi", "zong", "zou", "zu", "zuan", "zui", "zun", "zuo",
];

#[inline]
pub fn is_valid_pinyin(s: &str) -> bool {
    VALID_PINYIN.binary_search(&s).is_ok()
}

/// 소문자 알파벳(선택적 `'` 구분자) 병음 문자열을 최소 음절 수 DP로 분절한다.
/// 완전 분절에 실패하면 `None` 반환 (영문 자음군·한국어 두벌식 즉시 차단).
pub fn segment_pinyin(keys: &str) -> Option<Vec<&str>> {
    if keys.is_empty() || !keys.bytes().all(|b| b.is_ascii_lowercase() || b == b'\'') {
        return None;
    }
    if keys.contains('\'') {
        let mut all = Vec::new();
        for part in keys.split('\'') {
            if part.is_empty() {
                continue;
            }
            all.extend(segment_pinyin_piece(part)?);
        }
        return (!all.is_empty()).then_some(all);
    }
    segment_pinyin_piece(keys)
}

fn segment_pinyin_piece(s: &str) -> Option<Vec<&str>> {
    let n = s.len();
    const INF: usize = usize::MAX / 2;
    // dp[i] = (최소 음절 수, 이전 위치)
    let mut dp = vec![(INF, 0usize); n + 1];
    dp[0] = (0, 0);
    for i in 0..n {
        if dp[i].0 >= INF {
            continue;
        }
        let max_j = (i + 6).min(n);
        // 긴 음절을 우선(동점 시 최소 음절 수 + 앞 음절 최장)
        for j in (i + 1)..=max_j {
            if is_valid_pinyin(&s[i..j]) {
                let cand = dp[i].0 + 1;
                if cand < dp[j].0 {
                    dp[j] = (cand, i);
                }
            }
        }
    }
    if dp[n].0 >= INF {
        return None;
    }
    let mut out = Vec::with_capacity(dp[n].0);
    let mut cur = n;
    while cur > 0 {
        let prev = dp[cur].1;
        out.push(&s[prev..cur]);
        cur = prev;
    }
    out.reverse();
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn segments_mandarin_pinyin_and_rejects_korean_or_english_clusters() {
        assert_eq!(segment_pinyin("nihao"), Some(vec!["ni", "hao"]));
        assert_eq!(segment_pinyin("zhongguo"), Some(vec!["zhong", "guo"]));
        assert_eq!(segment_pinyin("beijing"), Some(vec!["bei", "jing"]));
        assert_eq!(segment_pinyin("xi'an"), Some(vec!["xi", "an"]));
        assert_eq!(
            segment_pinyin("woxihuanchizhongguocai"),
            Some(vec!["wo", "xi", "huan", "chi", "zhong", "guo", "cai"])
        );
        assert_eq!(
            segment_pinyin("jintiantianqihenhao"),
            Some(vec!["jin", "tian", "tian", "qi", "hen", "hao"])
        );
        assert!(segment_pinyin("dkssud").is_none());
        assert!(segment_pinyin("strict").is_none());
    }
}

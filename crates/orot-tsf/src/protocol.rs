//! TSF DLL <-> `orot-daemon` 간 TSV 1줄 요청/응답 프로토콜.
//!
//! 조합 상태와 한/영 모드는 DLL(앱 프로세스) 안에만 있다. 데몬은 단어가 끝날 때 모델의 조언만 돌려주므로,
//! 데몬이 죽거나 멈춰도 잃을 상태가 없다.

use orot_core::{AppProfile, KeyStroke, Layout, Layouts, Mode, PrevWord, Suggestion, SuggestionReason};

/// 요청·응답 1건의 최대 크기. 파이프 버퍼와 같아 한 번의 write/read로 끝난다.
pub const MAX_MSG: usize = 4096;

/// 자동/수동 모드를 바꾸는 단축키
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToggleKey {
    DoubleTap,
    /// Ctrl + 한/영. Shift는 `Shift+Space`가 한/영 키인 자판과 겹쳐서 쓰지 않는다.
    Ctrl,
    Off,
}

/// 사용자 설정. 데몬이 원본을 들고 모든 응답에 실어 보낸다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Opts {
    pub manual_mode: bool,
    pub auto_switch: bool,
    pub typo_fix: bool,
    pub esc_to_english: bool,
    /// 한글 모드에서 Caps Lock이 켜져 있으면 쌍자음
    pub caps_double: bool,
    pub toggle_key: ToggleKey,
    pub double_tap_ms: u16,
    /// 이 앱은 영문 모드에서 자동 전환을 하지 않는다. 앱 이름을 보낸 `Hello`의 응답에서만 뜻이 있다.
    pub excluded: bool,
    pub learn_words: bool,
    pub layouts: Layouts,
}

impl Default for Opts {
    fn default() -> Self {
        Self {
            manual_mode: false,
            auto_switch: true,
            typo_fix: true,
            esc_to_english: true,
            caps_double: true,
            toggle_key: ToggleKey::DoubleTap,
            double_tap_ms: 320,
            excluded: false,
            learn_words: true,
            layouts: Layouts::default(),
        }
    }
}

impl Opts {
    pub fn auto(&self) -> bool {
        !self.manual_mode && self.auto_switch
    }

    pub fn typo(&self) -> bool {
        !self.manual_mode && self.typo_fix
    }

    fn to_bits(self) -> u32 {
        self.manual_mode as u32
            | (self.auto_switch as u32) << 1
            | (self.typo_fix as u32) << 2
            | (self.esc_to_english as u32) << 3
            | (self.caps_double as u32) << 4
            | (self.excluded as u32) << 5
            | (self.toggle_key as u32) << 6
            | (self.double_tap_ms as u32) << 8
            | (self.learn_words as u32) << 24
            | (self.layouts.to_bits() as u32) << 25
    }

    fn from_bits(b: u32) -> Self {
        Self {
            manual_mode: b & 1 != 0,
            auto_switch: b & 2 != 0,
            typo_fix: b & 4 != 0,
            esc_to_english: b & 8 != 0,
            caps_double: b & 16 != 0,
            excluded: b & 32 != 0,
            toggle_key: match b >> 6 & 3 {
                0 => ToggleKey::DoubleTap,
                1 => ToggleKey::Ctrl,
                _ => ToggleKey::Off,
            },
            double_tap_ms: (b >> 8) as u16,
            // 이전 버전 데몬은 이 비트를 켜지 않으므로 모르는 요청을 받지 않는다
            learn_words: b & 1 << 24 != 0,
            layouts: Layouts::from_bits((b >> 25 & 7) as u8),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Request {
    /// 설정만 가져온다. `app`은 예외 앱인지 확인할 실행 파일 이름.
    Hello { app: String },
    /// 자동/수동 모드 전환 (단축키)
    ToggleManual,
    /// 설정 메뉴를 커서 위치에 띄운다
    OpenMenu,
    WordEnd {
        keys: Vec<KeyStroke>,
        mode: Mode,
        manual_switch: bool,
        profile: AppProfile,
        prev: Vec<PrevWord>,
    },
    /// 이어진 어절들을 함께 본다. `settle`이면 어절마다 판단을, 아니면 마지막 어절이 애매한지를 묻는다.
    /// 모드와 앞말은 첫 어절의 것이다.
    Words {
        settle: bool,
        words: Vec<Vec<KeyStroke>>,
        mode: Mode,
        manual_switch: bool,
        profile: AppProfile,
        prev: Vec<PrevWord>,
    },
    /// `main.o에`처럼 점·빗금 뒤 영문 조각에 조사가 붙었는지
    Tail { keys: String },
    /// 한자 키로 고를 후보
    Candidates { text: String },
    /// 자동 변환을 사용자가 되돌림
    Reverted {
        keys: Vec<KeyStroke>,
        intended: Mode,
        by_lang_key: bool,
        reason: SuggestionReason,
    },
    /// 확정한 말이 다음 말까지 남음
    Accepted {
        keys: Vec<KeyStroke>,
        mode: Mode,
        text: String,
        prev: Option<String>,
        auto: bool,
    },
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Response {
    pub opts: Opts,
    pub suggestion: Option<Suggestion>,
    /// `Words { settle: false }`의 답
    pub ambiguous: bool,
    /// `Words { settle: true }`의 답
    pub words: Vec<Option<Suggestion>>,
    /// `Candidates`의 답 (글자, 설명)
    pub candidates: Vec<(String, String)>,
}

fn escape(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('\t', "\\t")
        .replace('\n', "\\n")
        .replace('\r', "\\r")
}

fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars();
    while let Some(c) = it.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match it.next() {
            Some('t') => out.push('\t'),
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some(o) => out.push(o),
            None => {}
        }
    }
    out
}

/// 키 하나 = (Shift 여부 0/1)(문자). `-` 같은 연결 부호의 Shift까지 그대로 보존한다.
fn encode_keys(keys: &[KeyStroke]) -> String {
    let raw: String = keys
        .iter()
        .flat_map(|k| [if k.shift { '1' } else { '0' }, k.key])
        .collect();
    escape(&raw)
}

fn decode_keys(s: &str) -> Option<Vec<KeyStroke>> {
    let raw: Vec<char> = unescape(s).chars().collect();
    if raw.len() % 2 != 0 {
        return None;
    }
    Some(raw.chunks(2).map(|c| KeyStroke::new(c[1], c[0] == '1')).collect())
}

fn encode_prev(prev: &[PrevWord]) -> String {
    prev.iter().map(|p| format!("\t{}\t{}", p.mode as u8, escape(&p.text))).collect()
}

fn decode_prev(parts: &[&str]) -> Option<Vec<PrevWord>> {
    if parts.len() % 2 != 0 {
        return None;
    }
    parts.chunks(2).map(|c| Some(PrevWord { mode: mode(c[0])?, text: unescape(c[1]) })).collect()
}

fn profile(s: &str) -> AppProfile {
    match s {
        "1" => AppProfile::Electron,
        "2" => AppProfile::Terminal,
        _ => AppProfile::Normal,
    }
}

fn mode(s: &str) -> Option<Mode> {
    match s {
        "0" => Some(Mode::Korean),
        "1" => Some(Mode::English),
        _ => None,
    }
}

fn reason(s: &str) -> Option<SuggestionReason> {
    Some(match s {
        "1" => SuggestionReason::AutoLangSwitch,
        "2" => SuggestionReason::MixedLang,
        "3" => SuggestionReason::Choseong,
        "4" => SuggestionReason::TypoCorrection,
        _ => return None,
    })
}

pub fn encode_request(req: &Request) -> String {
    match req {
        Request::Hello { app } => format!("H\t{}\n", escape(app)),
        Request::ToggleManual => "T\n".into(),
        Request::OpenMenu => "O\n".into(),
        Request::WordEnd {
            keys,
            mode,
            manual_switch,
            profile,
            prev,
        } => {
            format!(
                "W\t{}\t{}\t{}\t{}{}\n",
                encode_keys(keys),
                *mode as u8,
                *manual_switch as u8,
                *profile as u8,
                encode_prev(prev)
            )
        }
        Request::Words { settle, words, mode, manual_switch, profile, prev } => format!(
            "S\t{}\t{}\t{}\t{}\t{}{}{}\n",
            *settle as u8,
            *mode as u8,
            *manual_switch as u8,
            *profile as u8,
            words.len(),
            words.iter().map(|w| format!("\t{}", encode_keys(w))).collect::<String>(),
            encode_prev(prev)
        ),
        Request::Tail { keys } => format!("I\t{}\n", escape(keys)),
        Request::Candidates { text } => format!("C\t{}\n", escape(text)),
        Request::Reverted {
            keys,
            intended,
            by_lang_key,
            reason,
        } => format!(
            "F\t{}\t{}\t{}\t{}\n",
            encode_keys(keys),
            *intended as u8,
            *by_lang_key as u8,
            *reason as u8
        ),
        Request::Accepted { keys, mode, text, prev, auto } => format!(
            "A\t{}\t{}\t{}\t{}{}\n",
            encode_keys(keys),
            *mode as u8,
            *auto as u8,
            escape(text),
            prev.as_ref().map_or(String::new(), |p| format!("\t{}", escape(p)))
        ),
    }
}

/// 앱마다 자판이 다를 수 있어 요청 앞에 지금 자판을 붙인다.
pub fn with_layout(layout: Layout, request: &str) -> String {
    format!("L{}\t{request}", layout as u8)
}

/// 자판을 떼어 낸다. 붙이지 않는 이전 버전 DLL은 두벌식뿐이다.
pub fn split_layout(line: &str) -> (Layout, &str) {
    match line.split_once('\t') {
        Some(("L1", rest)) => (Layout::Sebeolsik, rest),
        Some(("L0", rest)) => (Layout::Dubeolsik, rest),
        _ => (Layout::Dubeolsik, line),
    }
}

pub fn decode_request(line: &str) -> Option<Request> {
    let parts: Vec<&str> = split_layout(line).1.strip_suffix('\n')?.split('\t').collect();
    match parts.as_slice() {
        ["H", app] => Some(Request::Hello { app: unescape(app) }),
        ["T"] => Some(Request::ToggleManual),
        ["O"] => Some(Request::OpenMenu),
        ["W", keys, m, manual, p, prev @ ..] => Some(Request::WordEnd {
            keys: decode_keys(keys)?,
            mode: mode(m)?,
            manual_switch: *manual == "1",
            profile: profile(p),
            prev: decode_prev(prev)?,
        }),
        ["S", settle, m, manual, p, n, rest @ ..] => {
            let (words, prev) = rest.split_at_checked(n.parse().ok()?)?;
            Some(Request::Words {
                settle: *settle == "1",
                words: words.iter().map(|w| decode_keys(w)).collect::<Option<_>>()?,
                mode: mode(m)?,
                manual_switch: *manual == "1",
                profile: profile(p),
                prev: decode_prev(prev)?,
            })
        }
        ["C", text] => Some(Request::Candidates { text: unescape(text) }),
        ["I", keys] => Some(Request::Tail { keys: unescape(keys) }),
        ["F", keys, m, by_lang_key, r] => Some(Request::Reverted {
            keys: decode_keys(keys)?,
            intended: mode(m)?,
            by_lang_key: *by_lang_key == "1",
            reason: reason(r)?,
        }),
        ["A", keys, m, auto, text, prev @ ..] if prev.len() < 2 => Some(Request::Accepted {
            keys: decode_keys(keys)?,
            mode: mode(m)?,
            text: unescape(text),
            prev: prev.first().map(|p| unescape(p)),
            auto: *auto == "1",
        }),
        _ => None,
    }
}

fn encode_suggestion(s: &Suggestion) -> String {
    format!("\t{}\t{}\t{}", s.mode as u8, s.reason as u8, escape(&s.text))
}

fn decode_suggestion(m: &str, r: &str, text: &str) -> Option<Suggestion> {
    Some(Suggestion { text: unescape(text), mode: mode(m)?, reason: reason(r)?, score: 1.0 })
}

/// `R`은 이전 버전 DLL도 읽는 형식이므로 바꾸지 않는다. 여러 어절의 답은 `S`로 보낸다.
pub fn encode_response(r: &Response) -> String {
    let opts = r.opts.to_bits();
    if !r.candidates.is_empty() {
        let mut out = format!("C\t{opts}");
        for (text, note) in &r.candidates {
            let row = format!("\t{}\t{}", escape(text), escape(note));
            if out.len() + row.len() < MAX_MSG {
                out += &row;
            }
        }
        return out + "\n";
    }
    if r.ambiguous || !r.words.is_empty() {
        let words: String =
            r.words.iter().map(|w| w.as_ref().map_or("\t\t\t".into(), encode_suggestion)).collect();
        return format!("S\t{opts}\t{}{words}\n", r.ambiguous as u8);
    }
    format!("R\t{opts}{}\n", r.suggestion.as_ref().map_or(String::new(), encode_suggestion))
}

pub fn decode_response(line: &str) -> Option<Response> {
    let parts: Vec<&str> = line.strip_suffix('\n')?.split('\t').collect();
    let mut out = Response::default();
    let bits = match parts.as_slice() {
        ["R", o] => o,
        ["R", o, m, r, text] => {
            out.suggestion = Some(decode_suggestion(m, r, text)?);
            o
        }
        ["C", o, rows @ ..] if rows.len() % 2 == 0 => {
            out.candidates = rows.chunks(2).map(|c| (unescape(c[0]), unescape(c[1]))).collect();
            o
        }
        ["S", o, ambiguous, words @ ..] if words.len() % 3 == 0 => {
            out.ambiguous = *ambiguous == "1";
            for w in words.chunks(3) {
                out.words.push(if w[0].is_empty() { None } else { Some(decode_suggestion(w[0], w[1], w[2])?) });
            }
            o
        }
        _ => return None,
    };
    out.opts = Opts::from_bits(bits.parse().ok()?);
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip() {
        let keys = vec![
            KeyStroke::new('r', true),
            KeyStroke::new('_', false),
            KeyStroke::new('\\', false),
        ];
        for req in [
            Request::Hello {
                app: "code.exe".into(),
            },
            Request::ToggleManual,
            Request::OpenMenu,
            Request::WordEnd {
                keys: keys.clone(),
                mode: Mode::English,
                manual_switch: true,
                profile: AppProfile::Terminal,
                prev: vec![PrevWord {
                    text: "탭\t줄\n\\n끝".into(),
                    mode: Mode::Korean,
                }],
            },
            Request::Words {
                settle: true,
                words: vec![keys.clone(), vec![KeyStroke::new('a', false)]],
                mode: Mode::Korean,
                manual_switch: false,
                profile: AppProfile::Normal,
                prev: vec![PrevWord { text: "앞말".into(), mode: Mode::Korean }],
            },
            Request::Tail { keys: "odp".into() },
            Request::Candidates { text: "ㅗ디ㅣㅐ\n둘".into() },
            Request::Accepted { keys: keys.clone(), mode: Mode::Korean, text: "탭\t끝".into(), prev: Some("앞말".into()), auto: true },
            Request::Accepted { keys: keys.clone(), mode: Mode::English, text: "a".into(), prev: None, auto: false },
            Request::Reverted {
                keys,
                intended: Mode::Korean,
                by_lang_key: true,
                reason: SuggestionReason::MixedLang,
            },
        ] {
            assert_eq!(decode_request(&encode_request(&req)), Some(req));
        }
        for suggestion in [
            None,
            Some(Suggestion {
                text: "pr을".into(),
                mode: Mode::Korean,
                reason: SuggestionReason::MixedLang,
                score: 1.0,
            }),
        ] {
            let r = Response {
                opts: Opts {
                    manual_mode: true,
                    typo_fix: false,
                    toggle_key: ToggleKey::Ctrl,
                    double_tap_ms: 600,
                    layouts: Layouts::from_bits(6),
                    excluded: true,
                    ..Opts::default()
                },
                suggestion: suggestion.clone(),
                ..Response::default()
            };
            assert_eq!(decode_response(&encode_response(&r)), Some(r));
            for r in [
                Response { candidates: vec![("가\t나".into(), "".into()), ("家".into(), "집 가".into())], ..Response::default() },
                Response { ambiguous: true, ..Response::default() },
                Response { words: vec![None, suggestion.clone(), None], ..Response::default() },
            ] {
                assert_eq!(decode_response(&encode_response(&r)), Some(r));
            }
        }
        // 어절 수가 맞지 않으면 버린다
        assert_eq!(decode_request("S\t1\t0\t0\t0\t3\t0a\n"), None);
        // 잘린 메시지는 버린다
        assert_eq!(decode_response("R\t2\t0\t1\t안"), None);
    }

    #[test]
    fn long_candidate_lists_still_fit_in_one_message() {
        let r = Response { candidates: vec![("가".repeat(60), "뜻".into()); 90], ..Response::default() };
        let line = encode_response(&r);
        assert!(line.len() <= MAX_MSG && decode_response(&line).unwrap().candidates.len() > 10);
    }
}

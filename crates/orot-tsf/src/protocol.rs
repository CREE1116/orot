//! TSF DLL <-> `orot-daemon` 간 TSV 1줄 요청/응답 프로토콜.
//!
//! 조합 상태와 한/영 모드는 DLL(앱 프로세스) 안에만 있다. 데몬은 단어가 끝날 때 모델의 조언만 돌려주므로,
//! 데몬이 죽거나 멈춰도 잃을 상태가 없다.

use orot_core::{AppProfile, KeyStroke, Mode, PrevWord, Suggestion, SuggestionReason};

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
    /// 자동 변환을 사용자가 되돌림
    Reverted {
        keys: Vec<KeyStroke>,
        intended: Mode,
        by_lang_key: bool,
        reason: SuggestionReason,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct Response {
    pub opts: Opts,
    pub suggestion: Option<Suggestion>,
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
            let mut s = format!(
                "W\t{}\t{}\t{}\t{}",
                encode_keys(keys),
                *mode as u8,
                *manual_switch as u8,
                *profile as u8
            );
            for p in prev {
                s.push_str(&format!("\t{}\t{}", p.mode as u8, escape(&p.text)));
            }
            s.push('\n');
            s
        }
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
    }
}

pub fn decode_request(line: &str) -> Option<Request> {
    let parts: Vec<&str> = line.strip_suffix('\n')?.split('\t').collect();
    match parts.as_slice() {
        ["H", app] => Some(Request::Hello { app: unescape(app) }),
        ["T"] => Some(Request::ToggleManual),
        ["O"] => Some(Request::OpenMenu),
        ["W", keys, m, manual, profile, prev @ ..] if prev.len() % 2 == 0 => {
            Some(Request::WordEnd {
                keys: decode_keys(keys)?,
                mode: mode(m)?,
                manual_switch: *manual == "1",
                profile: match *profile {
                    "1" => AppProfile::Electron,
                    "2" => AppProfile::Terminal,
                    _ => AppProfile::Normal,
                },
                prev: prev
                    .chunks(2)
                    .map(|c| {
                        Some(PrevWord {
                            mode: mode(c[0])?,
                            text: unescape(c[1]),
                        })
                    })
                    .collect::<Option<_>>()?,
            })
        }
        ["F", keys, m, by_lang_key, r] => Some(Request::Reverted {
            keys: decode_keys(keys)?,
            intended: mode(m)?,
            by_lang_key: *by_lang_key == "1",
            reason: reason(r)?,
        }),
        _ => None,
    }
}

pub fn encode_response(r: &Response) -> String {
    match &r.suggestion {
        None => format!("R\t{}\n", r.opts.to_bits()),
        Some(s) => format!(
            "R\t{}\t{}\t{}\t{}\n",
            r.opts.to_bits(),
            s.mode as u8,
            s.reason as u8,
            escape(&s.text)
        ),
    }
}

pub fn decode_response(line: &str) -> Option<Response> {
    let parts: Vec<&str> = line.strip_suffix('\n')?.split('\t').collect();
    let (bits, suggestion) = match parts.as_slice() {
        ["R", o] => (o, None),
        ["R", o, m, r, text] => (
            o,
            Some(Suggestion {
                text: unescape(text),
                mode: mode(m)?,
                reason: reason(r)?,
                score: 1.0,
            }),
        ),
        _ => return None,
    };
    Some(Response {
        opts: Opts::from_bits(bits.parse().ok()?),
        suggestion,
    })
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
                    excluded: true,
                    ..Opts::default()
                },
                suggestion,
            };
            assert_eq!(decode_response(&encode_response(&r)), Some(r));
        }
        // 잘린 메시지는 버린다
        assert_eq!(decode_response("R\t2\t0\t1\t안"), None);
    }
}

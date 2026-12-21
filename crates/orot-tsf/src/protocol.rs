//! TSF DLL <-> `orot-daemon` 간 경량 TSV 1줄 요청/응답 프로토콜.
//!
//! Windows TSF COM DLL은 모든 앱 프로세스마다 인프로세스로 로드되므로,
//! 31 MB v6 모델을 앱마다 중복 적재하지 않고 사용자당 `orot-daemon.exe` 1개만 모델을 들고
//! Named Pipe(`\\.\pipe\orot-ime-v6`)로 왕복 ~50µs 통신한다.

use orot_core::{AppProfile, EngineOutput, KeyEvent, KeyStroke, Mode};

pub const PIPE_NAME: &str = r"\\.\pipe\orot-ime-v6";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Request {
    /// session_id, kind, codepoint, shift
    Key {
        session: u32,
        event: KeyEvent,
    },
    SetMode {
        session: u32,
        mode: Mode,
    },
    SetProfile {
        session: u32,
        profile: AppProfile,
    },
    SyncContext {
        session: u32,
        text_before: String,
    },
    ForceCommit {
        session: u32,
    },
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
        if c == '\\' {
            match it.next() {
                Some('t') => out.push('\t'),
                Some('n') => out.push('\n'),
                Some('r') => out.push('\r'),
                Some('\\') => out.push('\\'),
                Some(o) => {
                    out.push('\\');
                    out.push(o);
                }
                None => out.push('\\'),
            }
        } else {
            out.push(c);
        }
    }
    out
}

pub fn encode_request(req: &Request) -> String {
    match req {
        Request::Key { session, event } => {
            let (kind, cp, sh) = match *event {
                KeyEvent::Letter(ks) => (0u8, ks.key as u32, ks.shift),
                KeyEvent::Space => (1, 0, false),
                KeyEvent::Enter => (2, 0, false),
                KeyEvent::Tab => (3, 0, false),
                KeyEvent::Backspace => (4, 0, false),
                KeyEvent::Escape => (5, 0, false),
                KeyEvent::LangSwitch => (6, 0, false),
                KeyEvent::Punct(c) => (7, c as u32, false),
                KeyEvent::NavOrBoundary => (8, 0, false),
                KeyEvent::ForcedPunct(c) => (9, c as u32, false),
            };
            format!("K\t{}\t{}\t{}\t{}\n", session, kind, cp, if sh { 1 } else { 0 })
        }
        Request::SetMode { session, mode } => format!("M\t{}\t{}\n", session, *mode as u8),
        Request::SetProfile { session, profile } => {
            format!("P\t{}\t{}\n", session, *profile as u8)
        }
        Request::SyncContext {
            session,
            text_before,
        } => format!("S\t{}\t{}\n", session, escape(text_before)),
        Request::ForceCommit { session } => format!("C\t{}\n", session),
    }
}

pub fn decode_request(line: &str) -> Option<Request> {
    let parts: Vec<&str> = line.trim_end_matches(['\r', '\n']).split('\t').collect();
    match parts.as_slice() {
        ["K", sid, kind, cp, sh] => {
            let session = sid.parse().ok()?;
            let k: u8 = kind.parse().ok()?;
            let code: u32 = cp.parse().ok()?;
            let shift = *sh == "1";
            let event = match k {
                0 => KeyEvent::Letter(KeyStroke::new(char::from_u32(code)?, shift)),
                1 => KeyEvent::Space,
                2 => KeyEvent::Enter,
                3 => KeyEvent::Tab,
                4 => KeyEvent::Backspace,
                5 => KeyEvent::Escape,
                6 => KeyEvent::LangSwitch,
                7 => KeyEvent::Punct(char::from_u32(code)?),
                8 => KeyEvent::NavOrBoundary,
                9 => KeyEvent::ForcedPunct(char::from_u32(code)?),
                _ => return None,
            };
            Some(Request::Key { session, event })
        }
        ["M", sid, m] => Some(Request::SetMode {
            session: sid.parse().ok()?,
            mode: if *m == "1" { Mode::English } else { Mode::Korean },
        }),
        ["P", sid, p] => Some(Request::SetProfile {
            session: sid.parse().ok()?,
            profile: match *p {
                "1" => AppProfile::Electron,
                "2" => AppProfile::Terminal,
                _ => AppProfile::Normal,
            },
        }),
        ["S", sid, txt] => Some(Request::SyncContext {
            session: sid.parse().ok()?,
            text_before: unescape(txt),
        }),
        ["C", sid] => Some(Request::ForceCommit {
            session: sid.parse().ok()?,
        }),
        _ => None,
    }
}

pub fn encode_output(out: &EngineOutput) -> String {
    let has_commit = if out.commit.is_some() { 1 } else { 0 };
    let commit = out.commit.as_deref().map(escape).unwrap_or_default();
    let preedit = escape(&out.preedit);
    format!(
        "R\t{}\t{}\t{}\t{}\t{}\t{}\n",
        has_commit,
        commit,
        preedit,
        out.mode as u8,
        if out.consume_key { 1 } else { 0 },
        if out.sync_mode_icon { 1 } else { 0 }
    )
}

pub fn decode_output(line: &str) -> Option<EngineOutput> {
    let parts: Vec<&str> = line.trim_end_matches(['\r', '\n']).split('\t').collect();
    match parts.as_slice() {
        ["R", hc, cm, pre, m, con, syn] => Some(EngineOutput {
            commit: if *hc == "1" { Some(unescape(cm)) } else { None },
            preedit: unescape(pre),
            mode: if *m == "1" { Mode::English } else { Mode::Korean },
            consume_key: *con == "1",
            sync_mode_icon: *syn == "1",
        }),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_request_and_output() {
        let req = Request::Key {
            session: 42,
            event: KeyEvent::Letter(KeyStroke::new('r', true)),
        };
        assert_eq!(decode_request(&encode_request(&req)), Some(req));

        let out = EngineOutput {
            commit: Some("안녕 ".to_string()),
            preedit: "하".to_string(),
            mode: Mode::Korean,
            consume_key: true,
            sync_mode_icon: true,
        };
        assert_eq!(decode_output(&encode_output(&out)), Some(out));
    }
}

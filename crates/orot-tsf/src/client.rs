//! 앱 프로세스 안에서 도는 입력 엔진. 데몬이 없어도 두벌식과 한/영 전환은 여기서 끝난다.

use crate::protocol::{decode_response, encode_request, Opts, Request, Response, MAX_MSG};
use orot_core::{
    Advisor, AdvisorContext, EngineOutput, Feedback, KeyEvent, OrotEngine, Suggestion,
};
use std::time::{Duration, Instant};

/// 데몬이 답하지 않으면 이 시간 동안 다시 묻지 않는다. 멈춘 데몬 때문에 매 단어가 느려지는 것을 막는다.
const RETRY_AFTER: Duration = Duration::from_secs(3);
const LANG_DOUBLE_TAP_WINDOW: Duration = Duration::from_millis(320);

/// 제한 시간 안에 요청 1줄을 보내고 응답 1줄을 받는 함수. 실패하면 `None`.
pub type Call = fn(&str) -> Option<String>;

pub struct RemoteAdvisor {
    call: Call,
    opts: Opts,
    down_since: Option<Instant>,
}

impl RemoteAdvisor {
    fn reachable(&self) -> bool {
        self.down_since.is_none_or(|t| t.elapsed() >= RETRY_AFTER)
    }

    fn ask(&mut self, req: &Request) -> Option<Suggestion> {
        if !self.reachable() {
            return None;
        }
        let line = encode_request(req);
        if line.len() > MAX_MSG {
            return None;
        }
        match (self.call)(&line).and_then(|l| decode_response(&l)) {
            Some(Response { opts, suggestion }) => {
                self.down_since = None;
                self.opts = opts;
                suggestion
            }
            None => {
                self.down_since = Some(Instant::now());
                None
            }
        }
    }

    fn active(&self) -> bool {
        self.reachable() && (self.opts.auto() || self.opts.typo())
    }
}

impl Advisor for RemoteAdvisor {
    fn wants_english_preedit(&self) -> bool {
        self.active()
    }

    fn needs_word_preedit(&self) -> bool {
        self.active()
    }

    fn on_word_end(&mut self, ctx: &AdvisorContext) -> Option<Suggestion> {
        self.ask(&Request::WordEnd {
            keys: ctx.keys.to_vec(),
            mode: ctx.mode,
            manual_switch: ctx.manual_switch,
            profile: ctx.app_profile,
            prev: ctx.prev_words.to_vec(),
        })
    }

    fn feedback(&mut self, signal: Feedback) {
        let req = match signal {
            // v6은 수락 신호를 쓰지 않으므로 왕복을 아낀다
            Feedback::Accepted { .. } => return,
            Feedback::RevertedByLangKey {
                keys,
                expected_mode,
                reason,
            } => Request::Reverted {
                keys,
                intended: expected_mode,
                by_lang_key: true,
                reason,
            },
            Feedback::DeletedAfterAutoChange {
                keys,
                original_mode,
                reason,
            } => Request::Reverted {
                keys,
                intended: original_mode,
                by_lang_key: false,
                reason,
            },
        };
        self.ask(&req);
    }
}

pub struct Client {
    engine: OrotEngine<RemoteAdvisor>,
    last_lang_switch: Option<Instant>,
}

impl Client {
    pub fn new(call: Call) -> Self {
        Self {
            engine: OrotEngine::with_advisor(RemoteAdvisor {
                call,
                opts: Opts::default(),
                down_since: None,
            }),
            last_lang_switch: None,
        }
    }

    pub fn engine(&mut self) -> &mut OrotEngine<RemoteAdvisor> {
        &mut self.engine
    }

    /// 트레이에서 바꾼 설정을 가져온다 (포커스를 얻을 때).
    pub fn refresh_opts(&mut self) {
        self.engine.advisor_mut().ask(&Request::Hello);
        self.apply_opts();
    }

    pub fn open_menu(&mut self) {
        self.engine.advisor_mut().ask(&Request::OpenMenu);
    }

    fn apply_opts(&mut self) {
        let esc = self.engine.advisor().opts.esc_to_english;
        self.engine.set_esc_to_english(esc);
    }

    pub fn handle_key(&mut self, event: KeyEvent) -> EngineOutput {
        let double_tap = event == KeyEvent::LangSwitch
            && self
                .last_lang_switch
                .take()
                .is_some_and(|t| t.elapsed() <= LANG_DOUBLE_TAP_WINDOW);
        self.last_lang_switch =
            (event == KeyEvent::LangSwitch && !double_tap).then(Instant::now);

        // 모드부터 바꾸고 나서 데몬에 알린다
        let mut out = self.engine.handle_key(event);
        if double_tap {
            self.engine.advisor_mut().ask(&Request::ToggleManual);
        }
        // 확정은 이미 동기적으로 끝났으므로 Tab은 앱으로 보낸다 (macOS만 재전송이 필요하다)
        if event == KeyEvent::Tab {
            out.consume_key = false;
        }
        self.apply_opts();
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::{decode_request, encode_response};
    use orot_core::{KeyStroke, Mode, SuggestionReason};
    use std::cell::Cell;

    fn letters(c: &mut Client, s: &str) {
        for ch in s.chars() {
            c.handle_key(KeyEvent::Letter(KeyStroke::new(ch, false)));
        }
    }

    fn daemon(line: &str) -> Option<String> {
        let suggestion = match decode_request(line)? {
            Request::WordEnd { keys, .. } if keys.len() == 5 => Some(Suggestion {
                text: "pr을".into(),
                mode: Mode::Korean,
                reason: SuggestionReason::MixedLang,
                score: 1.0,
            }),
            _ => None,
        };
        Some(encode_response(&Response {
            opts: Opts::default(),
            suggestion,
        }))
    }

    #[test]
    fn uses_daemon_advice() {
        let mut c = Client::new(daemon);
        letters(&mut c, "prdmf");
        assert_eq!(c.handle_key(KeyEvent::Space).commit.as_deref(), Some("pr을 "));
    }

    #[test]
    fn dead_daemon_never_loses_text_or_lang_switch() {
        thread_local!(static CALLS: Cell<u32> = const { Cell::new(0) });
        fn dead(_: &str) -> Option<String> {
            CALLS.with(|c| c.set(c.get() + 1));
            None
        }
        let mut c = Client::new(dead);
        for _ in 0..3 {
            letters(&mut c, "dkssud");
            assert_eq!(c.handle_key(KeyEvent::Space).commit.as_deref(), Some("안녕 "));
        }
        assert_eq!(CALLS.with(Cell::get), 1, "죽은 데몬을 매 단어마다 기다리면 안 된다");

        assert_eq!(c.handle_key(KeyEvent::LangSwitch).mode, Mode::English);
        // 조합 없이 앱으로 바로 통과
        let out = c.handle_key(KeyEvent::Letter(KeyStroke::new('a', false)));
        assert!(!out.consume_key && out.preedit.is_empty());
        assert_eq!(c.handle_key(KeyEvent::LangSwitch).mode, Mode::Korean);
        letters(&mut c, "rk");
        assert_eq!(c.engine().current_preedit(), "가");
    }

    #[test]
    fn garbage_reply_is_treated_as_dead() {
        let mut c = Client::new(|_| Some("???".into()));
        letters(&mut c, "dkssud");
        assert_eq!(c.handle_key(KeyEvent::Enter).commit.as_deref(), Some("안녕"));
    }

    #[test]
    fn tab_commits_and_still_reaches_the_app() {
        let mut c = Client::new(|_| None);
        letters(&mut c, "rk");
        let out = c.handle_key(KeyEvent::Tab);
        assert_eq!(out.commit.as_deref(), Some("가"));
        assert!(!out.consume_key);
    }
}

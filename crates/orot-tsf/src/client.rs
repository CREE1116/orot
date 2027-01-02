//! 앱 프로세스 안에서 도는 입력 엔진. 데몬이 없어도 두벌식과 한/영 전환은 여기서 끝난다.

use crate::protocol::{decode_response, encode_request, Opts, Request, Response, ToggleKey, MAX_MSG};
use orot_core::{
    Advisor, AdvisorContext, AppProfile, EngineOutput, Feedback, KeyEvent, KeyStroke, Mode, OrotEngine, Suggestion,
};
use std::time::{Duration, Instant};

/// 데몬이 답하지 않으면 잠시 묻지 않는다. 멈춘 데몬 때문에 매 단어가 느려지는 것을 막는다.
/// 한 번 늦은 것이면 곧 다시 묻고, 거듭 실패하면 3초까지 늘린다.
fn retry_after(fails: u32) -> Duration {
    Duration::from_millis((250u64 << fails.min(4)).min(3000))
}

/// 이만큼 쉬었다 치면 설정부터 다시 받는다. 포커스가 바뀐 것을 알려 주지 않는 앱도 있다 (Windows Terminal)
const OPTS_FRESH: Duration = Duration::from_secs(2);

/// 셸은 밑줄로 미뤄 둔 글자를 모르므로 터미널에서는 어절마다 바로 확정한다.
const TERMINALS: [&str; 10] = [
    "windowsterminal.exe", "openconsole.exe", "conhost.exe", "mintty.exe", "alacritty.exe",
    "wezterm-gui.exe", "kitty.exe", "putty.exe", "warp.exe", "ghostty.exe",
];

fn profile_of(app: &str, excluded: bool) -> AppProfile {
    if excluded || TERMINALS.contains(&app) {
        AppProfile::Terminal
    } else {
        AppProfile::Normal
    }
}

/// 제한 시간 안에 요청 1줄을 보내고 응답 1줄을 받는 함수. 실패하면 `None`.
pub type Call = fn(&str) -> Option<String>;

pub struct RemoteAdvisor {
    call: Call,
    opts: Opts,
    down_since: Option<Instant>,
    /// 연달아 답을 받지 못한 횟수
    fails: u32,
    asked_at: Option<Instant>,
}

impl RemoteAdvisor {
    fn reachable(&self) -> bool {
        self.down_since.is_none_or(|t| t.elapsed() >= retry_after(self.fails))
    }

    fn ask(&mut self, req: &Request) -> Option<Response> {
        if !self.reachable() {
            return None;
        }
        let line = encode_request(req);
        if line.len() > MAX_MSG {
            return None;
        }
        self.asked_at = Some(Instant::now());
        match (self.call)(&line).and_then(|l| decode_response(&l)) {
            Some(r) => {
                self.down_since = None;
                self.fails = 0;
                let excluded = match req {
                    Request::Hello { .. } => r.opts.excluded,
                    _ => self.opts.excluded,
                };
                self.opts = Opts { excluded, ..r.opts };
                Some(r)
            }
            None => {
                self.down_since = Some(Instant::now());
                self.fails += 1;
                None
            }
        }
    }

    fn ask_words(&mut self, settle: bool, words: &[Vec<KeyStroke>], ctx: &AdvisorContext) -> Option<Response> {
        if !self.opts.auto() || (self.opts.excluded && ctx.mode == Mode::English) {
            return None;
        }
        self.ask(&Request::Words {
            settle,
            words: words.to_vec(),
            mode: ctx.mode,
            manual_switch: ctx.manual_switch,
            profile: ctx.app_profile,
            prev: ctx.prev_words.to_vec(),
        })
    }

    fn active(&self) -> bool {
        self.reachable() && (self.opts.auto() || self.opts.typo())
    }
}

impl Advisor for RemoteAdvisor {
    fn wants_english_preedit(&self) -> bool {
        self.active() && !self.opts.excluded
    }

    fn needs_word_preedit(&self) -> bool {
        self.active()
    }

    fn on_key(&mut self, ctx: &AdvisorContext) -> Option<Suggestion> {
        if !self.opts.auto()
            || (self.opts.excluded && ctx.mode == Mode::English)
            || ctx.manual_switch
            || ctx.app_profile == AppProfile::Terminal
            || ctx.keys.len() < 4
            || ctx.keys.len() > 24
        {
            return None;
        }
        self.ask(&Request::OnKey {
            keys: ctx.keys.to_vec(),
            mode: ctx.mode,
            manual_switch: ctx.manual_switch,
            profile: ctx.app_profile,
        })?
        .suggestion
    }

    fn on_word_end(&mut self, ctx: &AdvisorContext) -> Option<Suggestion> {
        if self.opts.excluded && ctx.mode == Mode::English {
            return None;
        }
        self.ask(&Request::WordEnd {
            keys: ctx.keys.to_vec(),
            mode: ctx.mode,
            manual_switch: ctx.manual_switch,
            profile: ctx.app_profile,
            prev: ctx.prev_words.to_vec(),
        })?
        .suggestion
    }

    fn is_ambiguous(&mut self, words: &[Vec<KeyStroke>], ctx: &AdvisorContext) -> bool {
        self.ask_words(false, words, ctx).is_some_and(|r| r.ambiguous)
    }

    /// 데몬이 답하지 않거나 어절 수가 다르면 모두 친 그대로 둔다.
    fn on_words_end(&mut self, words: &[Vec<KeyStroke>], ctx: &AdvisorContext) -> Vec<Option<Suggestion>> {
        self.ask_words(true, words, ctx)
            .map(|r| r.words)
            .filter(|w| w.len() == words.len())
            .unwrap_or_else(|| vec![None; words.len()])
    }

    fn identifier_tail(&mut self, keys: &str) -> Option<String> {
        if !self.opts.auto() || self.opts.excluded {
            return None;
        }
        Some(self.ask(&Request::Tail { keys: keys.into() })?.suggestion?.text)
    }

    fn feedback(&mut self, signal: Feedback) {
        let req = match signal {
            Feedback::Accepted { .. } if !self.opts.learn_words || !self.active() => return,
            Feedback::Accepted { keys, text, mode, prev, was_auto_changed: auto } => {
                Request::Accepted { keys, mode, text, prev, auto }
            }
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
                fails: 0,
                asked_at: None,
            }),
            last_lang_switch: None,
        }
    }

    pub fn engine(&mut self) -> &mut OrotEngine<RemoteAdvisor> {
        &mut self.engine
    }

    /// 트레이에서 바꾼 설정을 가져온다 (포커스를 얻을 때).
    pub fn refresh_opts(&mut self) {
        let app = std::env::current_exe()
            .ok()
            .and_then(|p| Some(p.file_name()?.to_string_lossy().to_lowercase()))
            .unwrap_or_default();
        self.engine.advisor_mut().ask(&Request::Hello { app: app.clone() });
        self.engine.set_app_profile(profile_of(&app, self.opts().excluded));
        self.apply_opts();
    }

    pub fn open_menu(&mut self) {
        self.engine.advisor_mut().ask(&Request::OpenMenu);
    }

    pub fn candidates(&mut self, text: &str) -> Vec<(String, String)> {
        self.engine.advisor_mut().ask(&Request::Candidates { text: text.into() }).map_or(Vec::new(), |r| r.candidates)
    }

    pub fn opts(&self) -> Opts {
        self.engine.advisor().opts
    }

    /// 영문 글자를 앱이 직접 받아도 되는가 (자동 전환을 하지 않는 상태)
    pub fn passes_letters(&self) -> bool {
        self.engine.mode() == Mode::English
            && !self.engine.is_composing()
            && !self.engine.advisor().wants_english_preedit()
    }

    /// 작업 표시줄에 보일 상태: 한/영, 수동 모드인가
    pub fn shown(&self) -> (Mode, bool) {
        (self.engine.mode(), self.opts().manual_mode)
    }

    /// 자동/수동 모드를 바꾼다. 한/영은 그대로 둔다.
    pub fn toggle_manual(&mut self) {
        self.last_lang_switch = None;
        self.engine.advisor_mut().ask(&Request::ToggleManual);
    }

    fn apply_opts(&mut self) {
        let esc = self.engine.advisor().opts.esc_to_english;
        self.engine.set_esc_to_english(esc);
        // 조합 중이면 다음 낱말부터 바꾼다
        if !self.engine.is_composing() {
            let opts = self.opts();
            self.engine.set_layout(opts.layout());
            self.engine.set_en_layout(opts.en_layout_enum());
            self.engine.set_only(opts.only);
        }
    }

    pub fn handle_key(&mut self, event: KeyEvent) -> EngineOutput {
        let asked = self.engine.advisor().asked_at;
        if !self.engine.is_composing() && asked.is_some_and(|t| t.elapsed() > OPTS_FRESH) {
            self.refresh_opts();
        }
        let opts = self.opts();
        let double_tap = event == KeyEvent::LangSwitch
            && opts.toggle_key == ToggleKey::DoubleTap
            && self
                .last_lang_switch
                .take()
                .is_some_and(|t| t.elapsed() <= Duration::from_millis(opts.double_tap_ms.into()));
        self.last_lang_switch =
            (event == KeyEvent::LangSwitch && !double_tap).then(Instant::now);

        // 모드부터 바꾸고 나서 데몬에 알린다
        let mut out = self.engine.handle_key(event);
        if double_tap {
            self.toggle_manual();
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
    use orot_core::SuggestionReason;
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
            ..Response::default()
        }))
    }

    #[test]
    fn terminals_and_excluded_apps_commit_each_word() {
        assert_eq!(profile_of("windowsterminal.exe", false), AppProfile::Terminal);
        assert_eq!(profile_of("code.exe", true), AppProfile::Terminal);
        assert_eq!(profile_of("notepad.exe", false), AppProfile::Normal);
    }

    #[test]
    fn uses_daemon_advice() {
        let mut c = Client::new(daemon);
        letters(&mut c, "prdmf");
        assert_eq!(c.handle_key(KeyEvent::Space).commit.as_deref(), Some("pr을 "));
    }

    /// 애매한 어절은 밑줄로 남았다가 다음 어절과 함께 정해진다. 그 사이 데몬이 죽어도 친 글자는 남는다.
    #[test]
    fn ambiguous_word_waits_and_survives_a_dead_daemon() {
        thread_local!(static DEAD: Cell<bool> = const { Cell::new(false) });
        fn call(line: &str) -> Option<String> {
            let en = |t: &str| Some(Suggestion {
                text: t.into(),
                mode: Mode::English,
                reason: SuggestionReason::AutoLangSwitch,
                score: 1.0,
            });
            let r = match decode_request(line)? {
                Request::Words { settle: false, words, .. } => Response { ambiguous: words.len() == 1, ..Response::default() },
                Request::Words { .. } => Response { words: vec![en("to"), en("go")], ..Response::default() },
                _ => Response::default(),
            };
            (!DEAD.with(Cell::get)).then(|| encode_response(&r))
        }
        for (dead, want) in [(false, "to go "), (true, "새 해 ")] {
            DEAD.with(|d| d.set(false));
            let mut c = Client::new(call);
            letters(&mut c, "to");
            let out = c.handle_key(KeyEvent::Space);
            assert_eq!((out.commit, out.preedit.as_str()), (None, "새 "));
            DEAD.with(|d| d.set(dead));
            letters(&mut c, "go");
            let out = c.handle_key(KeyEvent::Space);
            assert_eq!(out.commit.as_deref(), Some(want));
        }
    }

    #[test]
    fn excluded_app_keeps_english_untouched() {
        fn excluding(line: &str) -> Option<String> {
            let excluded = matches!(decode_request(line)?, Request::Hello { .. });
            Some(encode_response(&Response {
                opts: Opts { excluded, ..Opts::default() },
                ..Response::default()
            }))
        }
        let mut c = Client::new(excluding);
        c.refresh_opts();
        assert!(!c.passes_letters(), "한글은 계속 조합한다");
        letters(&mut c, "dkssud");
        assert_eq!(c.handle_key(KeyEvent::Space).commit.as_deref(), Some("안녕 "));
        c.handle_key(KeyEvent::LangSwitch);
        // 다른 응답이 와도 예외 앱 표시는 남아 있어야 한다
        assert!(c.passes_letters());
    }

    #[test]
    fn double_tap_toggles_only_when_chosen() {
        thread_local!(static TOGGLES: Cell<u32> = const { Cell::new(0) });
        fn count<const CTRL: bool>(line: &str) -> Option<String> {
            if decode_request(line)? == Request::ToggleManual {
                TOGGLES.with(|c| c.set(c.get() + 1));
            }
            let toggle_key = if CTRL { ToggleKey::Ctrl } else { ToggleKey::DoubleTap };
            Some(encode_response(&Response {
                opts: Opts { toggle_key, ..Opts::default() },
                ..Response::default()
            }))
        }
        for (call, want) in [(count::<false> as Call, 1), (count::<true> as Call, 0)] {
            TOGGLES.with(|c| c.set(0));
            let mut c = Client::new(call);
            c.refresh_opts();
            c.handle_key(KeyEvent::LangSwitch);
            c.handle_key(KeyEvent::LangSwitch);
            assert_eq!(TOGGLES.with(Cell::get), want);
        }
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
    fn one_late_answer_costs_half_a_second_and_a_dead_daemon_three() {
        assert_eq!([1, 2, 3, 4, 99].map(|n| retry_after(n).as_millis()), [500, 1000, 2000, 3000, 3000]);
        let mut c = Client::new(|_| None);
        c.refresh_opts();
        assert!(!c.engine.advisor().reachable());
        c.engine.advisor_mut().down_since = Instant::now().checked_sub(retry_after(1));
        assert!(c.engine.advisor().reachable());
        c.refresh_opts();
        assert_eq!(c.engine.advisor().fails, 2);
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

    /// 포커스 신호가 없는 앱도 쉬었다 치면 첫 글자부터 새 설정으로 친다.
    #[test]
    fn a_word_after_a_pause_starts_with_current_settings() {
        fn call(_: &str) -> Option<String> {
            let opts = Opts { ko_layout: 1, ..Opts::default() };
            Some(crate::protocol::encode_response(&Response { opts, ..Response::default() }))
        }
        let mut c = Client::new(call);
        c.engine.advisor_mut().asked_at = Instant::now().checked_sub(OPTS_FRESH * 2);
        assert_eq!(c.handle_key(KeyEvent::Letter(KeyStroke::new('k', false))).preedit, "ㄱ");
    }
}

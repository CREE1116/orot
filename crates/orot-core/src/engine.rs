use crate::advisor::{
    Advisor, AdvisorContext, Feedback, NoopAdvisor, PrevWord, Suggestion, SuggestionReason,
};
use crate::composer::{compose_hangul_keys, HangulComposer};
use crate::diag::DiagRing;
use crate::key::{AppProfile, KeyEvent, KeyStroke, Mode};
use crate::layout::{EnLayout, Layout};
use std::collections::VecDeque;
#[cfg(not(target_arch = "wasm32"))]
use std::time::{Duration, Instant};

const MAX_PREV_WORDS: usize = 4;
#[cfg(not(target_arch = "wasm32"))]
const MANUAL_SWITCH_TTL: Duration = Duration::from_secs(5);

/// 키 이벤트 하나를 처리한 결과. 플랫폼 입력기(Swift IMK 등)가 이 결과를 그대로 적용한다.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EngineOutput {
    /// 앱에 확정(`insertText`)할 문자열. Some이면 먼저 확정하고 markedText를 갱신/해제한다.
    pub commit: Option<String>,
    /// 현재 조합 중(`setMarkedText`)으로 표시할 문자열. 비어 있으면 조합 해제.
    pub preedit: String,
    /// 처리 후 현재 입력 모드
    pub mode: Mode,
    /// 입력기가 이 키 이벤트를 소비했는지 여부 (false면 앱으로 통과)
    pub consume_key: bool,
    /// 입력 메뉴 아이콘 갱신이 필요한지 여부 (조합 중이 아닐 때만 true)
    pub sync_mode_icon: bool,
}

/// 플랫폼 무관 오롯 입력기 코어 엔진
pub struct OrotEngine<A: Advisor = NoopAdvisor> {
    mode: Mode,
    app_profile: AppProfile,
    composer: HangulComposer,
    /// 현재 조합 단어의 원시 키 시퀀스 (한영 뒤집기 + Advisor 판단용)
    raw_keys: Vec<KeyStroke>,
    /// `/`, `@`, `#`, `:`, `-`, `.` 뒤 명령어/멘션/경로 토큰은 영문에서 markedText 없이 통과
    raw_passthrough_token: bool,
    /// 영문 조각에 바로 이어진 `.`·`/` 뒤인지 (`main.o에`). 조합은 하되 언어 전환 없이 조사만 살핀다
    after_connector: bool,
    /// 직전 문자가 ASCII 숫자(`0`..=`9`)인지 (`3대`, `75.0도` 등 단위명사 오교정 방지)
    after_digit: bool,
    /// 스페이스 뒤에도 확정하지 않고 친 그대로 밑줄로 들고 있는 애매한 어절들. 다음 어절이 정해지면 함께 확정한다
    held: Vec<(Vec<KeyStroke>, PrevWord)>,
    /// Advisor가 중간에 텍스트를 덮어쓴 경우 표시용 오버라이드
    override_preedit: Option<String>,
    /// 사용자가 직접 한영 키를 누른 직후인지
    manual_switch: bool,
    /// `manual_switch`가 설정된 시각 (5초 이상 지나면 만료되어 잊고 친 다음 단어의 자동 전환을 막지 않는다)
    #[cfg(not(target_arch = "wasm32"))]
    manual_switch_at: Option<Instant>,
    /// 현재 단어가 Advisor에 의해 자동 변환된 상태인지
    auto_changed: Option<(SuggestionReason, Mode)>,
    /// 직전에 확정한 어절
    last_word: Option<PrevWord>,
    /// ⌫로 지우기 시작할 때의 원본 키열 (자동 변환 취소 피드백에 전체 키열을 전달하기 위함)
    erased_from: Option<Vec<KeyStroke>>,
    /// 문맥용 최근 확정 단어
    prev_words: VecDeque<PrevWord>,
    /// 방금 확정한 어절의 `Accepted`. 다음 어절까지 남아 있어야 모델에 알린다
    unconfirmed: Option<Feedback>,
    /// 방금 확정한 어절이 자동 변환이었던 경우: (원본 키열, 원래 모드, 사유, 확정 글자 수).
    /// 확정 직후 ⌫로 공백/구두점을 넘어 어절 본체를 지우면 즉시 `DeletedAfterAutoChange`를 보낸다.
    retractable_auto: Option<(Vec<KeyStroke>, Mode, SuggestionReason, isize)>,
    /// 다음 어절이 띄어쓰기 없이 `unconfirmed`에 이어진다 (갤럭시 + 한/영 + S)
    glued: bool,
    /// 확정한 말을 지우는 중이면, 그 말과 띄어쓰기를 다 지우기까지 남은 글자 수
    erase_left: Option<isize>,
    /// Caps Lock 길게 누르기(0.5초) 시 직전 한/영 전환을 되돌리기 위한 스냅샷
    lang_switch_undo: Option<(Mode, bool, Option<String>, Option<(SuggestionReason, Mode)>)>,
    /// ESC 누르면 영문 전환 여부
    esc_to_english: bool,
    /// 쓰는 언어가 하나뿐이면 그 언어. 한/영 키도 자동 전환도 여기서 벗어나지 않는다
    only: Option<Mode>,
    /// 영문 자판 배열 (QWERTY / Colemak / Dvorak)
    en_layout: EnLayout,
    advisor: A,
    diag: DiagRing,
}

impl OrotEngine<NoopAdvisor> {
    pub fn new() -> Self {
        Self::with_advisor(NoopAdvisor)
    }
}

impl Default for OrotEngine<NoopAdvisor> {
    fn default() -> Self {
        Self::new()
    }
}

impl<A: Advisor> OrotEngine<A> {
    pub fn with_advisor(advisor: A) -> Self {
        Self {
            mode: Mode::Korean,
            app_profile: AppProfile::Normal,
            composer: HangulComposer::new(),
            raw_keys: Vec::new(),
            raw_passthrough_token: false,
            after_connector: false,
            after_digit: false,
            held: Vec::new(),
            override_preedit: None,
            manual_switch: false,
            #[cfg(not(target_arch = "wasm32"))]
            manual_switch_at: None,
            auto_changed: None,
            last_word: None,
            erased_from: None,
            prev_words: VecDeque::with_capacity(MAX_PREV_WORDS),
            unconfirmed: None,
            retractable_auto: None,
            glued: false,
            erase_left: None,
            lang_switch_undo: None,
            esc_to_english: true,
            only: None,
            en_layout: EnLayout::Qwerty,
            advisor,
            diag: DiagRing::new(),
        }
    }

    pub fn mode(&self) -> Mode {
        self.mode
    }

    pub fn app_profile(&self) -> AppProfile {
        self.app_profile
    }

    pub fn set_app_profile(&mut self, profile: AppProfile) {
        self.app_profile = profile;
    }

    /// 한 언어만 쓰게 한다. `None`이면 한국어와 영어를 오간다.
    pub fn set_only(&mut self, only: Option<Mode>) -> Option<EngineOutput> {
        self.only = only;
        only.filter(|&m| m != self.mode).map(|m| self.set_mode(m))
    }

    fn allowed(&self, mode: Mode) -> Mode {
        self.only.unwrap_or(mode)
    }

    /// 한글 자판을 바꾼다. 조합 중이던 글자는 옛 자판으로 확정해 돌려준다.
    pub fn set_layout(&mut self, layout: Layout) -> Option<EngineOutput> {
        if self.composer.layout() == layout {
            return None;
        }
        let out = self.force_commit();
        self.composer = HangulComposer::with_layout(layout);
        self.advisor.set_layout(layout);
        Some(out)
    }

    /// 영문 자판을 바꾼다. 조합 중이던 글자는 확정해 돌려준다.
    pub fn set_en_layout(&mut self, layout: EnLayout) -> Option<EngineOutput> {
        if self.en_layout == layout {
            return None;
        }
        let out = self.force_commit();
        self.en_layout = layout;
        Some(out)
    }

    /// 숫자와 기호 글쇠도 자판에 맞게 읽는다. 자모면 낱말을 이루고, 빈자리의 다른 기호면 그 기호를 바로 넣는다.
    /// 셸이 가져갈 키인지 먼저 물어보는 OS(Windows)에서는 셸도 부른다.
    pub fn resolve(&self, event: KeyEvent) -> KeyEvent {
        // 영문 모드 + 비-QWERTY 자판(Colemak/Dvorak)이면 물리 QWERTY 글쇠를 영문 자판 글자로 먼저 변환한다.
        if self.mode == Mode::English && self.en_layout != EnLayout::Qwerty {
            match event {
                KeyEvent::Letter(ks) => {
                    let raw = if ks.shift { ks.key.to_ascii_uppercase() } else { ks.key };
                    let mapped = self.en_layout.map_char(raw);
                    return if mapped.is_ascii_alphabetic() {
                        KeyEvent::Letter(KeyStroke::new(mapped.to_ascii_lowercase(), mapped.is_ascii_uppercase()))
                    } else if self.word_active() {
                        KeyEvent::Punct(mapped)
                    } else {
                        KeyEvent::ForcedPunct(mapped)
                    };
                }
                KeyEvent::Punct(c) => {
                    let mapped = self.en_layout.map_char(c);
                    return if mapped.is_ascii_alphabetic() {
                        KeyEvent::Letter(KeyStroke::new(mapped.to_ascii_lowercase(), mapped.is_ascii_uppercase()))
                    } else if mapped != c {
                        if self.word_active() { KeyEvent::Punct(mapped) } else { KeyEvent::ForcedPunct(mapped) }
                    } else {
                        KeyEvent::Punct(c)
                    };
                }
                _ => {}
            }
        }
        match event {
            KeyEvent::Punct(c)
                if self.composer.layout().is_jamo_punct(c)
                    // 영어 모드의 빈자리에서는 초성이나 숫자만 낱말을 연다. `/`, `@`, `#`은 명령과 멘션이다
                    && (self.mode == Mode::Korean || self.word_active() || matches!(c, '0'..='9' | ';' | '\''))
                    // 이음표가 한글 자판에서는 다른 기호여도, 영어 낱말일 수 있으니 이어 둔다
                    || self.word_active() && matches!(c, '-' | '_') && self.symbol(c) != c =>
            {
                KeyEvent::Letter(KeyStroke::new(c, false))
            }
            KeyEvent::Punct(c) if !self.word_active() && self.symbol(c) != c => KeyEvent::ForcedPunct(self.symbol(c)),
            e => e,
        }
    }

    /// 지금 모드에서 이 기호 글쇠가 내는 글자
    fn symbol(&self, c: char) -> char {
        if self.mode == Mode::Korean { self.composer.layout().symbol(c) } else { c }
    }

    pub fn set_esc_to_english(&mut self, enabled: bool) {
        self.esc_to_english = enabled;
    }

    pub fn advisor(&self) -> &A {
        &self.advisor
    }

    pub fn advisor_mut(&mut self) -> &mut A {
        &mut self.advisor
    }

    pub fn is_composing(&self) -> bool {
        !self.held.is_empty() || self.word_active()
    }

    fn word_active(&self) -> bool {
        !self.raw_keys.is_empty() || !self.composer.is_empty() || self.override_preedit.is_some()
    }

    pub fn dump_diag(&self) -> String {
        self.diag.dump()
    }

    pub fn current_preedit(&self) -> String {
        self.held_text() + &self.word_preedit()
    }

    /// 미뤄 둔 어절들 (`새 `)
    fn held_text(&self) -> String {
        self.held.iter().map(|(_, w)| format!("{} ", w.text)).collect()
    }

    fn word_preedit(&self) -> String {
        if let Some(ref text) = self.override_preedit {
            return text.clone();
        }
        match self.mode {
            Mode::Korean => self.composer.text(),
            Mode::English => self.raw_keys.iter().map(|k| k.as_english_char()).collect(),
        }
    }

    fn mark_manual_switch(&mut self) {
        self.manual_switch = true;
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.manual_switch_at = Some(Instant::now());
        }
    }

    fn clear_manual_switch(&mut self) {
        self.manual_switch = false;
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.manual_switch_at = None;
        }
    }

    fn expire_stale_manual_switch(&mut self) {
        #[cfg(not(target_arch = "wasm32"))]
        if self.manual_switch {
            if let Some(t) = self.manual_switch_at {
                if t.elapsed() >= MANUAL_SWITCH_TTL {
                    self.clear_manual_switch();
                }
            }
        }
    }

    /// 입력 메뉴 등에서 모드를 외부에서 직접 설정할 때 호출
    pub fn set_mode(&mut self, mode: Mode) -> EngineOutput {
        let committed = self.commit_internal(false);
        let committed = self.release_held(committed);
        self.mode = self.allowed(mode);
        self.mark_manual_switch();
        self.raw_passthrough_token = false;
        self.after_digit = false;
        self.retractable_auto = None;
        let out = EngineOutput {
            commit: committed,
            preedit: String::new(),
            mode: self.mode,
            consume_key: true,
            sync_mode_icon: true,
        };
        self.record_diag("set_mode", &out);
        out
    }

    /// 인라인 편집·커서 이동 직후 앱 버퍼에서 읽은 커서 앞 문자열로 `prev_words` 문맥을 복원한다.
    pub fn sync_context_before_cursor(&mut self, text_before: &str) {
        self.prev_words.clear();
        if text_before.is_empty() {
            return;
        }
        // 마지막 문자가 줄바꿈이면 새 줄 시작이므로 이전 문장 문맥을 끌고 오지 않음
        if text_before.ends_with('\n') || text_before.ends_with('\r') {
            return;
        }
        // 마지막 줄만 사용
        let line = text_before.rsplit(['\n', '\r']).next().unwrap_or(text_before);
        let ends_with_sep = line
            .chars()
            .last()
            .is_some_and(|c| c.is_whitespace() || c.is_ascii_punctuation());
        let mut tokens: Vec<&str> = line.split_whitespace().collect();
        // 커서가 영문 단어 끝에 바로 붙어 있으면("hello wor") 편집 중인 조각이므로 제외한다.
        // 완성형 한글이 포함된 토큰("오늘 점심" 뒤 이어쓰기)은 한글 문맥으로 유지한다.
        if !ends_with_sep
            && tokens
                .last()
                .is_some_and(|t| !t.chars().any(|c| ('가'..='힣').contains(&c)))
        {
            tokens.pop();
        }
        // 숫자·기호만 있는 토큰은 건너뛰므로, 거른 뒤 마지막 MAX_PREV_WORDS개를 남긴다
        for raw_tok in &tokens {
            let tok = raw_tok.trim_matches(|c: char| c.is_ascii_punctuation());
            if tok.is_empty() {
                continue;
            }
            let has_ko = tok
                .chars()
                .any(|c| ('가'..='힣').contains(&c) || ('ㄱ'..='ㅣ').contains(&c));
            let has_en = tok.chars().any(|c| c.is_ascii_alphabetic());
            let mode = if has_ko {
                Mode::Korean
            } else if has_en {
                Mode::English
            } else {
                continue;
            };
            self.prev_words.push_back(PrevWord {
                text: tok.to_string(),
                mode,
            });
            if self.prev_words.len() > MAX_PREV_WORDS {
                self.prev_words.pop_front();
            }
        }
        // 한글 문장에 이어서 적을 때 이전 창/입력에서 남은 영문 모드로 시작해 짧은 한글이 영어로 튀는 것을 막는다.
        // (한글 모드에서 영어를 치면 자동 전환이 정상 동작하므로 손실이 없다.)
        if self.mode == Mode::English
            && !self.manual_switch
            && self.only != Some(Mode::English)
            && self.prev_words.back().is_some_and(|w| w.mode == Mode::Korean)
        {
            self.mode = Mode::Korean;
        }
    }

    /// 앱이 조합을 스스로 끝낸 뒤 엔진 상태만 비운다. 글자는 이미 앱에 있으므로 모델에도 묻지 않는다.
    pub fn abandon(&mut self) {
        self.commit_internal(false);
        self.glued = false;
        self.erase_left = None;
        self.held.clear();
        self.after_connector = false;
        self.after_digit = false;
        self.prev_words.clear();
        self.raw_passthrough_token = false;
        self.retractable_auto = None;
    }

    /// 조합 중이던 글자를 사용자가 후보에서 고른 `text`로 바꿨다. 글자는 셸이 넣는다.
    pub fn replace_composition(&mut self, text: &str) {
        let keys = if self.held.is_empty() { self.raw_keys.clone() } else { Vec::new() };
        let prev = self.prev_words.back().map(|p| p.text.clone());
        self.abandon();
        self.unconfirmed = None;
        let hangul = |c: char| matches!(c, 'ㄱ'..='ㅣ' | '가'..='힣');
        let mode = if text.chars().all(hangul) {
            Mode::Korean
        } else if text.chars().all(|c| c.is_ascii_alphabetic()) {
            Mode::English
        } else {
            return; // 한자와 기호는 배울 말도, 이어 칠 말도 정해 주지 않는다
        };
        self.mode = mode;
        self.prev_words.push_back(PrevWord { text: text.to_string(), mode });
        if !keys.is_empty() && self.app_profile != AppProfile::Terminal {
            self.unconfirmed =
                Some(Feedback::Accepted { keys, text: text.to_string(), mode, prev, was_auto_changed: true });
        }
    }

    /// 포커스 이동·마우스 클릭·앱 전환 시 강제 확정 (`commitComposition`)
    pub fn force_commit(&mut self) -> EngineOutput {
        // 백스페이스로 지우던 미완성 조합(예: "ㄱ 소ㅈ")은 강제 확정 시 모델에 넘기지 않고 그대로 확정한다.
        let run_advisor = self.erased_from.is_none();
        let committed = self.commit_internal(run_advisor);
        let committed = self.release_held(committed);
        self.glued = false;
        self.erase_left = None;
        self.prev_words.clear();
        self.after_connector = false;
        self.after_digit = false;
        self.clear_manual_switch();
        self.raw_passthrough_token = false;
        self.retractable_auto = None;
        let out = EngineOutput {
            commit: committed,
            preedit: String::new(),
            mode: self.mode,
            consume_key: false,
            sync_mode_icon: true,
        };
        self.record_diag("force_commit", &out);
        out
    }

    pub fn handle_key(&mut self, event: KeyEvent) -> EngineOutput {
        let event = self.resolve(event);
        // 미뤄 둔 어절만 있고 새 어절은 아직 없을 때
        let idle_held = !self.held.is_empty() && !self.word_active();
        if idle_held && event == KeyEvent::Backspace {
            let out = self.reopen_held();
            self.record_diag("bs_held", &out);
            return out;
        }
        if event == KeyEvent::Space && self.should_hold() {
            let keys = self.raw_keys.clone();
            self.commit_internal(false);
            self.held.extend(self.last_word.take().map(|w| (keys, w)));
            let out = EngineOutput {
                commit: None,
                preedit: self.current_preedit(),
                mode: self.mode,
                consume_key: true,
                sync_mode_icon: false,
            };
            self.record_diag("hold", &out);
            return out;
        }
        if !matches!(event, KeyEvent::Letter(_) | KeyEvent::Backspace)
            && !self.word_active()
            && !(self.after_connector && matches!(event, KeyEvent::Punct(':' | '-')))
        {
            self.after_connector = false;
            if event != KeyEvent::LangSwitch {
                self.glued = false;
                self.erase_left = None;
            }
        }
        // 경계 키는 앞말과 모드를 바꾸므로, 미뤄 둔 어절은 그 전에 정한다
        let shown_mode = self.mode;
        let settled = (idle_held && !matches!(event, KeyEvent::Letter(_))).then(|| self.release_held(None)).flatten();
        if event == KeyEvent::LangSwitch {
            self.mode = shown_mode; // 사용자는 지금 보이는 모드를 뒤집으려는 것이다
        }
        let pre_space_keys = if event == KeyEvent::Space && !idle_held && !self.held.is_empty() {
            Some(self.raw_keys.clone())
        } else {
            None
        };
        let (label, mut out) = match event {
            KeyEvent::Letter(ks) => ("letter", self.handle_letter(ks)),
            KeyEvent::Space => ("space", self.handle_space()),
            KeyEvent::Punct(ch) => ("punct", self.handle_punct(ch, false)),
            KeyEvent::ForcedPunct(ch) => ("forced_punct", self.handle_punct(ch, true)),
            KeyEvent::Enter => ("enter", self.handle_boundary_passthrough(true, true, false)),
            KeyEvent::Tab => ("tab", self.handle_boundary_passthrough(false, false, true)),
            KeyEvent::Escape => ("esc", self.handle_escape()),
            KeyEvent::NavOrBoundary => ("nav", self.handle_boundary_passthrough(true, true, false)),
            KeyEvent::Backspace => ("bs", self.handle_backspace()),
            KeyEvent::LangSwitch => ("lang", self.handle_lang_switch()),
        };
        if let Some(mut text) = settled {
            // 앱에 넘길 글자는 순서가 뒤집히지 않게 함께 넣는다
            match event {
                KeyEvent::Space => text.push(' '),
                KeyEvent::Punct(ch) if !out.consume_key => text.push(ch),
                _ => text.push_str(out.commit.as_deref().unwrap_or("")),
            }
            out.consume_key |= matches!(event, KeyEvent::Space | KeyEvent::Punct(_) | KeyEvent::Tab);
            out.commit = Some(text);
        } else if !self.held.is_empty() && (out.commit.is_some() || (idle_held && !self.word_active())) {
            // 슬라이딩 꼬리 확정(Rolling Tail): 스페이스에서 앞 어절(`held`)만 확정해 내보내고,
            // 방금 끝난 어절(`last_word`)을 새 꼬리(`held[0]`)로 유지한다.
            let rolled = if event == KeyEvent::Space
                && self.app_profile == AppProfile::Normal
                && self.advisor.prefers_rolling_tail()
            {
                if let Some(w_keys) = pre_space_keys.filter(|k| !k.is_empty() && k.len() <= 24) {
                    if let Some(w_word) = self.last_word.take() {
                        let old_held = self.held_text();
                        self.held.clear();
                        self.held.push((w_keys, w_word));
                        out.commit = Some(old_held);
                        true
                    } else {
                        false
                    }
                } else {
                    false
                }
            } else {
                false
            };
            if !rolled {
                out.commit = self.release_held(out.commit.take());
            }
        }
        if !self.held.is_empty() {
            out.preedit = self.current_preedit();
        }
        self.record_diag(label, &out);
        out
    }

    /// 스페이스에서 확정하지 않고 다음 어절까지 미룰지
    fn should_hold(&mut self) -> bool {
        const MAX_HELD: usize = 2;
        if self.only.is_some()
            || self.manual_switch
            || self.after_connector
            || self.auto_changed.is_some()
            || self.override_preedit.is_some()
            || self.app_profile == AppProfile::Terminal
            || (self.app_profile == AppProfile::Electron && !self.advisor.needs_word_preedit())
            || self.raw_keys.is_empty()
            || self.held.len() >= MAX_HELD
        {
            return false;
        }
        // 이미 조기 스페이스바 후보(`안ㄴ`, `프로ㄱ`)가 보류 중이면 2번째 어절은 보류하지 않고 즉시 병합·확정한다.
        if self.held.len() == 1 && Self::has_dangling_ko_jamo(&self.held[0].1.text) {
            return false;
        }
        // 완성 음절 + 깨진 자모(`프로ㄱ`, `안ㄴ`, `컴ㅍ`, `했ㅇ`)는 조기 스페이스바 가능성이 높으므로 1어절 보류한다.
        // (`ㅋㅋ`, `ㅎㅎ` 같은 순수 자모 슬랭은 완성 음절이 없으므로 보류하지 않음)
        if self.mode == Mode::Korean && Self::has_dangling_ko_jamo(&self.word_preedit()) {
            return true;
        }
        self.with_window(true, |advisor, words, ctx| advisor.is_ambiguous(words, ctx))
    }

    fn has_dangling_ko_jamo(text: &str) -> bool {
        let mut chars = text.chars();
        let Some(last) = chars.next_back() else { return false };
        let mut has_syll = false;
        for c in chars {
            if ('가'..='힣').contains(&c) {
                has_syll = true;
            } else {
                return false;
            }
        }
        has_syll && ('ㄱ'..='ㅣ').contains(&last)
    }

    /// 조기 스페이스바 병합 시도:
    /// - Case A: `안ㄴ` + `ㅕㅇ` -> `안녕` (앞 어절 깨진 자모 + 뒷 어절 자모 시작 + 합치면 완성형 한글)
    /// - Case B: `프로ㄱ` + `램` -> `프로그램` (키 대신 스페이스바를 눌러 1키 누락된 경우, 모델의 누락 복원 채널로 검증)
    fn try_merge_premature_space(&mut self) -> Option<Suggestion> {
        if self.held.len() != 1 || self.mode != Mode::Korean || self.raw_keys.is_empty() {
            return None;
        }
        let (ref w0_keys, ref w0_word) = self.held[0];
        if w0_word.mode != Mode::Korean {
            return None;
        }
        // Case C: 완성 음절 뒤 잘못 들어간 스페이스 (`감 사합니다` -> `감사합니다`, `안 녕하세요` -> `안녕하세요`)
        if !Self::has_dangling_ko_jamo(&w0_word.text) {
            let merged_text = self.advisor.merge_stray_space(w0_keys, &self.raw_keys)?;
            let mut merged_keys = Vec::with_capacity(w0_keys.len() + self.raw_keys.len());
            merged_keys.extend_from_slice(w0_keys);
            merged_keys.extend_from_slice(&self.raw_keys);
            self.held.clear();
            self.prev_words.pop_back();
            self.raw_keys = merged_keys;
            return Some(Suggestion {
                text: merged_text,
                mode: Mode::Korean,
                reason: SuggestionReason::TypoCorrection,
                score: 1.0,
            });
        }
        let w1_text = self.word_preedit();
        let mut merged_keys = Vec::with_capacity(w0_keys.len() + self.raw_keys.len());
        merged_keys.extend_from_slice(w0_keys);
        merged_keys.extend_from_slice(&self.raw_keys);

        let mut comp = HangulComposer::with_layout(self.composer.layout());
        for &ks in &merged_keys {
            comp.push(ks);
        }
        let merged_text = comp.text();

        // Case A: 뒷 어절이 자모로 시작하고 합치면 깨짐 없는 완성형 한글이 되는 경우 (100% 조기 스페이스)
        let w1_starts_jamo = w1_text.chars().next().is_some_and(|c| ('ㄱ'..='ㅣ').contains(&c));
        let merged_suggestion = if w1_starts_jamo && crate::is_complete_hangul(&merged_text) {
            Some(Suggestion {
                text: merged_text,
                mode: Mode::Korean,
                reason: SuggestionReason::TypoCorrection,
                score: 1.0,
            })
        } else if !crate::is_complete_hangul(&merged_text) {
            // Case B: 다음 키 대신 스페이스바를 누른 경우 (`프로ㄱ` + `램` -> `프로그램`)
            let known = self.prev_words.len().saturating_sub(self.held.len());
            let prev: Vec<PrevWord> = self.prev_words.iter().take(known).cloned().collect();
            let ctx = AdvisorContext {
                keys: &[],
                mode: Mode::Korean,
                manual_switch: false,
                prev_words: &prev,
                app_profile: self.app_profile,
            };
            self.advisor
                .on_words_end(&[merged_keys.clone()], &ctx)
                .into_iter()
                .next()
                .flatten()
                .filter(|s| {
                    s.mode == Mode::Korean
                        && s.reason == SuggestionReason::TypoCorrection
                        && crate::is_complete_hangul(&s.text)
                })
        } else {
            None
        }?;

        // 병합 확정: held[0]을 제거하고 raw_keys를 병합 키열로 교체한다.
        self.held.clear();
        self.prev_words.pop_back();
        self.raw_keys = merged_keys;
        Some(merged_suggestion)
    }

    /// 미뤄 둔 어절들(과 지금 어절)을 첫 어절의 문맥으로 모델에 보인다.
    fn with_window<T>(&mut self, current: bool, f: impl FnOnce(&mut A, &[Vec<KeyStroke>], &AdvisorContext) -> T) -> T {
        let mut words: Vec<Vec<KeyStroke>> = self.held.iter().map(|(k, _)| k.clone()).collect();
        if current {
            words.push(self.raw_keys.clone());
        }
        let known = self.prev_words.len().saturating_sub(self.held.len());
        let prev: Vec<PrevWord> = self.prev_words.iter().take(known).cloned().collect();
        let ctx = AdvisorContext {
            keys: &[],
            mode: self.held.first().map_or(self.mode, |(_, w)| w.mode),
            manual_switch: self.held.is_empty() && self.manual_switch,
            prev_words: &prev,
            app_profile: self.app_profile,
        };
        f(&mut self.advisor, &words, &ctx)
    }

    /// 미뤄 둔 어절들을 다시 판단한다. `current`면 지금 어절까지 함께 보고 그 판단을 돌려준다.
    fn settle_held(&mut self, current: bool) -> Option<Suggestion> {
        if current {
            if let Some(merged) = self.try_merge_premature_space() {
                return Some(merged);
            }
        }
        let mut found = self.with_window(current, |advisor, words, ctx| advisor.on_words_end(words, ctx));
        let last = if current { found.pop().flatten() } else { None };
        let known = self.prev_words.len().saturating_sub(self.held.len());
        for (i, s) in found.into_iter().enumerate() {
            let Some(s) = s else { continue };
            let orig_mode = self.held[i].1.mode;
            if i + 1 == self.held.len() {
                if let Some(Feedback::Accepted { text, mode, was_auto_changed, .. }) = &mut self.unconfirmed {
                    (*text, *mode, *was_auto_changed) = (s.text.clone(), s.mode, true);
                }
                if !current && self.app_profile != AppProfile::Terminal {
                    self.retractable_auto = Some((
                        self.held[i].0.clone(),
                        orig_mode,
                        s.reason,
                        s.text.chars().count() as isize,
                    ));
                }
            }
            self.held[i].1 = PrevWord { text: s.text, mode: s.mode };
            if let Some(p) = self.prev_words.get_mut(known + i) {
                *p = self.held[i].1.clone();
            }
        }
        if !current {
            self.mode = self.held.last().map_or(self.mode, |(_, w)| w.mode);
        }
        last
    }

    /// 미뤄 둔 어절들을 `commit` 앞에 붙여 내보낸다.
    fn release_held(&mut self, commit: Option<String>) -> Option<String> {
        if self.held.is_empty() {
            return commit;
        }
        if commit.is_none() {
            self.settle_held(false);
        }
        let text = self.held_text();
        self.held.clear();
        Some(text + commit.as_deref().unwrap_or(""))
    }

    /// 빈 어절에서 ⌫: 미뤄 둔 마지막 어절 뒤의 공백을 지우고 다시 조합 상태로 연다
    fn reopen_held(&mut self) -> EngineOutput {
        self.unconfirmed = None;
        if let Some((keys, word)) = self.held.pop() {
            self.prev_words.pop_back();
            self.mode = word.mode;
            self.composer.clear();
            for &ks in &keys {
                self.composer.push(ks);
            }
            self.raw_keys = keys;
        }
        EngineOutput {
            commit: None,
            preedit: self.current_preedit(),
            mode: self.mode,
            consume_key: true,
            sync_mode_icon: false,
        }
    }

    /// Caps Lock 0.5초 길게 누르기로 판정됐을 때, 방금 수행한 LangSwitch를 원래대로 되돌린다.
    pub fn revert_lang_switch(&mut self) -> EngineOutput {
        if let Some((prev_mode, prev_manual, prev_override, prev_auto)) =
            self.lang_switch_undo.take()
        {
            self.mode = prev_mode;
            self.manual_switch = prev_manual;
            self.override_preedit = prev_override;
            self.auto_changed = prev_auto;
            self.composer.clear();
            if self.mode == Mode::Korean {
                for &ks in &self.raw_keys {
                    self.composer.push(ks);
                }
            }
        }
        let preedit = self.word_preedit();
        let sync = preedit.is_empty();
        let out = EngineOutput {
            commit: None,
            preedit,
            mode: self.mode,
            consume_key: true,
            sync_mode_icon: sync,
        };
        self.record_diag("revert_lang", &out);
        out
    }

    fn handle_letter(&mut self, ks: KeyStroke) -> EngineOutput {
        let electron_safe = self.app_profile == AppProfile::Electron && !self.advisor.needs_word_preedit();

        // 구문 접두사(`/`, `@`, `#`, `:`, `-`, `.`) 뒤 또는 일렉트론 안전 모드에서
        // 영문은 조합(markedText) 없이 즉시 앱으로 통과
        if self.mode == Mode::English
            && !self.word_active()
            && (self.raw_passthrough_token
                || electron_safe
                || !self.advisor.wants_english_preedit())
        {
            return EngineOutput {
                commit: None,
                preedit: String::new(),
                mode: self.mode,
                consume_key: false,
                sync_mode_icon: false,
            };
        }

        self.lang_switch_undo = None;
        self.override_preedit = None;
        self.erased_from = None;
        self.retractable_auto = None;
        if !self.word_active() {
            self.expire_stale_manual_switch();
        }
        self.raw_keys.push(ks);
        if self.mode == Mode::Korean {
            self.composer.push(ks);
        }

        // 일렉트론 안전 모드: 완성된 앞 음절(`done`)은 즉시 확정해 markedText를 최대 1글자로 유지
        if electron_safe && self.mode == Mode::Korean {
            let flushed = self.composer.take_done();
            if !flushed.is_empty() {
                // 이미 확정된 앞부분에 해당하는 raw_keys는 유지할 필요 없음 (현재 1음절만 남김)
                self.raw_keys.clear();
                self.raw_keys.push(ks);
                return EngineOutput {
                    commit: Some(flushed),
                    preedit: self.composer.text(),
                    mode: self.mode,
                    consume_key: true,
                    sync_mode_icon: false,
                };
            }
        }

        // 중간 판단(on_key) 조회 (`after_connector` 뒤에서는 언어 전환 없이 끝에서만 조사를 살핀다)
        let before_mode = self.mode;
        if !self.after_connector {
            if let Some(suggestion) = self.query_advisor(false) {
                self.apply_suggestion(suggestion);
            }
        }

        EngineOutput {
            commit: None,
            preedit: self.word_preedit(),
            mode: self.mode,
            consume_key: true,
            sync_mode_icon: self.mode != before_mode,
        }
    }

    /// 스페이스: 일렉트론/디스코드에서 compositionend + keydown(Space) 경합을 막기 위해
    /// 조합 중이면 `insertText(확정단어 + " ")`로 원자적 커밋하고 Space 키를 소비한다.
    fn handle_space(&mut self) -> EngineOutput {
        self.raw_passthrough_token = false;
        if !self.word_active() {
            self.after_digit = false;
            self.retractable_auto = None;
            return EngineOutput {
                commit: None,
                preedit: String::new(),
                mode: self.mode,
                consume_key: false,
                sync_mode_icon: false,
            };
        }

        let mut text = self.commit_internal(true).unwrap_or_default();
        text.push(' ');
        EngineOutput {
            commit: Some(text),
            preedit: String::new(),
            mode: self.mode,
            consume_key: true,
            sync_mode_icon: true,
        }
    }

    fn is_url_prefix(keys: &[KeyStroke], punct: char) -> bool {
        if punct == '@' {
            return (2..=24).contains(&keys.len())
                && keys
                    .iter()
                    .all(|k| k.key.is_ascii_alphanumeric() || matches!(k.key, '.' | '_' | '-'));
        }
        if !(3..=10).contains(&keys.len()) {
            return false;
        }
        let mut buf = [0u8; 10];
        for (i, k) in keys.iter().enumerate() {
            if !k.key.is_ascii_alphabetic() {
                return false;
            }
            buf[i] = k.key.to_ascii_lowercase() as u8;
        }
        let s = &buf[..keys.len()];
        match punct {
            ':' => matches!(
                s,
                b"http"
                    | b"https"
                    | b"ftp"
                    | b"ws"
                    | b"wss"
                    | b"ssh"
                    | b"file"
                    | b"mailto"
                    | b"localhost"
            ),
            '.' => s == b"www",
            _ => false,
        }
    }

    /// 문장부호/숫자:
    /// - 단어 연결 부호(`-`, `'`, `_`)는 조합 중이면 토큰을 끊지 않고 이어 붙인다 (`n-gram`, `don't`, `foo_bar`).
    /// - 그 외 문장부호는 조합 중이면 `insertText(확정단어 + ch)`로 원자적 커밋하고 소비한다.
    /// - `force == true`이면 조합 중이 아니어도 `ch`를 직접 확정·소비한다 (예: 한글 모드에서 ₩ 대신 `).
    fn handle_punct(&mut self, ch: char, force: bool) -> EngineOutput {
        if !force && self.word_active() && matches!(ch, '-' | '\'' | '_') {
            let ks = KeyStroke::new(ch, false);
            self.lang_switch_undo = None;
            self.override_preedit = None;
            self.raw_keys.push(ks);
            if self.mode == Mode::Korean {
                self.composer.push(ks);
            }
            return EngineOutput {
                commit: None,
                preedit: self.word_preedit(),
                mode: self.mode,
                consume_key: true,
                sync_mode_icon: false,
            };
        }

        if !self.word_active() {
            self.retractable_auto = None;
            if !force {
                if ch.is_ascii_digit() {
                    self.after_digit = true;
                } else {
                    self.after_digit = false;
                    if matches!(ch, '.' | '!' | '?' | ';' | '\n') {
                        self.prev_words.clear();
                    }
                }
                if self.after_connector && ch == ':' {
                    self.raw_passthrough_token = false;
                } else if ch == '-'
                    && self.mode == Mode::English
                    && self.app_profile == AppProfile::Normal
                    && self.advisor.wants_english_preedit()
                {
                    // 일반 앱 영문 모드에서 `--release로`, `-v에` 등 CLI 플래그 뒤 조사를 살핀다
                    self.after_connector = true;
                    self.raw_passthrough_token = false;
                } else if matches!(ch, '/' | '@' | '#' | ':' | '-' | '.') {
                    self.raw_passthrough_token = true;
                }
                return EngineOutput {
                    commit: None,
                    preedit: String::new(),
                    mode: self.mode,
                    consume_key: false,
                    sync_mode_icon: false,
                };
            }
            self.raw_passthrough_token = false;
            self.after_digit = false;
            self.prev_words.clear();
            return EngineOutput {
                commit: Some(ch.to_string()),
                preedit: String::new(),
                mode: self.mode,
                consume_key: true,
                sync_mode_icon: false,
            };
        }

        if !force && self.word_active() && Self::is_url_prefix(&self.raw_keys, ch) {
            let mut text = String::with_capacity(self.raw_keys.len() + 1);
            for k in &self.raw_keys {
                text.push(k.as_english_char());
            }
            text.push(ch);
            self.raw_keys.clear();
            self.composer.clear();
            self.override_preedit = None;
            self.lang_switch_undo = None;
            self.prev_words.clear();
            self.mode = self.allowed(Mode::English);
            self.manual_switch = false;
            self.raw_passthrough_token = true;
            return EngineOutput {
                commit: Some(text),
                preedit: String::new(),
                mode: self.mode,
                consume_key: true,
                sync_mode_icon: true,
            };
        }

        let mut text = self.commit_internal(true).unwrap_or_default();
        // 낱말이 어느 말로 정해졌는지에 따라 같은 글쇠가 다른 기호를 낸다
        let ch = if force { ch } else { self.symbol(ch) };
        text.push(ch);
        self.after_digit = ch.is_ascii_digit();
        // 문장 종결 부호에서만 앞 문맥을 비우고, 쉼표·괄호·따옴표 등 절 내 부호에서는 앞말 문맥을 유지한다
        if force || matches!(ch, '.' | '!' | '?' | ';' | '\n') {
            self.prev_words.clear();
        }
        // 영문 조각에 이어진 `.`·`/`·`:`는 뒤에 조사가 붙을 수 있어 조합을 유지한다 (`main.rs에`, `std::io::Result를`).
        // 편집기(Electron)·터미널은 자동완성이 원시 키를 봐야 하므로 지금처럼 통과시킨다.
        self.after_connector = matches!(ch, '/' | '.' | ':')
            && self.mode == Mode::English
            && self.app_profile == AppProfile::Normal
            && self.advisor.wants_english_preedit();
        self.raw_passthrough_token =
            !self.after_connector && matches!(ch, '/' | '@' | '#' | ':' | '-' | '.');
        EngineOutput {
            commit: Some(text),
            preedit: String::new(),
            mode: self.mode,
            consume_key: true,
            sync_mode_icon: true,
        }
    }

    /// ESC: 조합 중이면 확정하고, 설정이 켜져 있으면 한글 모드에서 영어 모드로 전환한다 (ESC 키 자체는 앱으로 통과).
    fn handle_escape(&mut self) -> EngineOutput {
        self.raw_passthrough_token = false;
        self.retractable_auto = None;
        let committed = self.commit_internal(true);
        self.after_digit = false;
        self.prev_words.clear();
        let mut switched = false;
        if self.esc_to_english && self.only.is_none() && self.mode == Mode::Korean {
            self.mode = Mode::English;
            switched = true;
        }
        EngineOutput {
            commit: committed,
            preedit: String::new(),
            mode: self.mode,
            consume_key: false,
            sync_mode_icon: switched,
        }
    }

    /// Enter / Tab / Esc / 방향키:
    /// 조합 중이면 동기적으로 먼저 확정(commit)한 뒤 키 이벤트는 앱으로 통과(`consume_key: false`).
    /// 이렇게 해야 일렉트론에서 앱이 Enter 등을 받을 때 isComposing == false 상태가 보장된다.
    fn handle_boundary_passthrough(
        &mut self,
        reset_context: bool,
        consult_advisor: bool,
        consume_when_composing: bool,
    ) -> EngineOutput {
        self.raw_passthrough_token = false;
        if !self.word_active() {
            self.after_digit = false;
            self.retractable_auto = None;
            if reset_context {
                self.prev_words.clear();
            }
            return EngineOutput {
                commit: None,
                preedit: String::new(),
                mode: self.mode,
                consume_key: false,
                sync_mode_icon: false,
            };
        }

        let committed = self.commit_internal(consult_advisor);
        if reset_context {
            self.prev_words.clear();
        }
        EngineOutput {
            commit: committed,
            preedit: String::new(),
            mode: self.mode,
            consume_key: consume_when_composing,
            sync_mode_icon: true,
        }
    }

    /// 글자째 지웠으면 그 글자를 이루던 키도 모두 뺀다. 남겨 두면 모델이 지운 글자를 다시 읽는다.
    fn trim_raw_keys(&mut self) {
        let left = self.composer.text().chars().count();
        loop {
            self.raw_keys.pop();
            let mut c = HangulComposer::with_layout(self.composer.layout());
            for &ks in &self.raw_keys {
                c.push(ks);
            }
            if self.raw_keys.is_empty() || c.text().chars().count() <= left {
                return;
            }
        }
    }

    fn handle_backspace(&mut self) -> EngineOutput {
        if !self.word_active() {
            self.after_digit = false;
            let left = self.erase_left.unwrap_or(match self.unconfirmed.take() {
                Some(Feedback::Accepted { text, .. }) => text.chars().count() as isize + 1,
                _ => 0,
            });
            let next_left = left - 1;
            self.erase_left = Some(next_left);
            self.glued = false;
            // 직전 자동 변환 어절의 공백/구두점을 넘어 본체 글자를 지우기 시작하면 즉시 되돌림 피드백 전송
            if let Some((_, _, _, word_len)) = self.retractable_auto {
                if next_left < word_len {
                    if let Some((keys, original_mode, reason, _)) = self.retractable_auto.take() {
                        self.advisor.feedback(Feedback::DeletedAfterAutoChange {
                            keys,
                            original_mode,
                            reason,
                        });
                    }
                }
            }
            return EngineOutput {
                commit: None,
                preedit: String::new(),
                mode: self.mode,
                consume_key: false,
                sync_mode_icon: false,
            };
        }

        self.lang_switch_undo = None;
        self.override_preedit = None;
        if self.erased_from.is_none() && !self.raw_keys.is_empty() {
            self.erased_from = Some(self.raw_keys.clone());
        }
        match self.mode {
            Mode::Korean => {
                self.composer.backspace();
                // raw_keys도 대략 길이를 맞추되, 비었으면 완전히 정리
                if self.composer.is_empty() {
                    if let Some((reason, orig_mode)) = self.auto_changed.take() {
                        let orig_keys = self
                            .erased_from
                            .take()
                            .unwrap_or_else(|| self.raw_keys.clone());
                        self.raw_keys.clear();
                        self.advisor.feedback(Feedback::DeletedAfterAutoChange {
                            keys: orig_keys,
                            original_mode: orig_mode,
                            reason,
                        });
                    } else {
                        self.raw_keys.clear();
                        self.erased_from = None;
                    }
                } else {
                    self.trim_raw_keys();
                }
            }
            Mode::English => {
                self.raw_keys.pop();
                if self.raw_keys.is_empty() {
                    if let Some((reason, orig_mode)) = self.auto_changed.take() {
                        let orig_keys = self.erased_from.take().unwrap_or_default();
                        self.advisor.feedback(Feedback::DeletedAfterAutoChange {
                            keys: orig_keys,
                            original_mode: orig_mode,
                            reason,
                        });
                    } else {
                        self.erased_from = None;
                    }
                }
            }
        }

        let preedit = self.word_preedit();
        let now_empty = preedit.is_empty();
        EngineOutput {
            commit: None,
            preedit,
            mode: self.mode,
            consume_key: true,
            sync_mode_icon: now_empty,
        }
    }

    /// 한/영 전환 키 (짧은 Caps Lock):
    /// - 입력기가 자동으로 전환한 단어라면: 방금 자동 전환을 취소하고 원래/반대 언어로 뒤집는다 (+ 부정 피드백).
    /// - 일반 입력 중에 누른 거라면: 지금까지 친 글자는 그대로 확정하고, 여기부터 반대 언어로 전환한다 (`shift` + 한영 + `가`).
    /// - 단어 사이면 모드만 전환한다.
    fn handle_lang_switch(&mut self) -> EngineOutput {
        if self.only.is_some() {
            return EngineOutput {
                commit: None,
                preedit: self.word_preedit(),
                mode: self.mode,
                consume_key: true,
                sync_mode_icon: false,
            };
        }
        self.raw_passthrough_token = false;
        self.after_digit = false;
        self.retractable_auto = None;
        // 0.5초 길게 누르기 시 되돌릴 수 있게 직전 상태 저장
        self.lang_switch_undo = Some((
            self.mode,
            self.manual_switch,
            self.override_preedit.clone(),
            self.auto_changed,
        ));
        let new_mode = self.mode.toggle();

        if !self.word_active() {
            self.mode = new_mode;
            self.mark_manual_switch();
            return EngineOutput {
                commit: None,
                preedit: String::new(),
                mode: self.mode,
                consume_key: true,
                sync_mode_icon: true,
            };
        }

        // 자동 변환된 단어인 경우에만 단어 전체를 반대로 뒤집는다
        if let Some((reason, _orig)) = self.auto_changed.take() {
            self.mode = new_mode;
            self.mark_manual_switch();
            self.override_preedit = None;
            self.advisor.feedback(Feedback::RevertedByLangKey {
                keys: self.raw_keys.clone(),
                expected_mode: new_mode,
                reason,
            });
            self.composer.clear();
            if new_mode == Mode::Korean {
                for &ks in &self.raw_keys {
                    self.composer.push(ks);
                }
            }
            return EngineOutput {
                commit: None,
                preedit: self.word_preedit(),
                mode: self.mode,
                consume_key: true,
                // 조합 중에는 시스템 selectMode를 호출하지 않는다 (호출 시 macOS가 조합을 강제 확정함)
                sync_mode_icon: false,
            };
        }

        // 일반 입력 중 한영 키: 앞부분을 그대로 확정하고 여기부터 반대 언어로 전환
        let committed = self.commit_internal(false);
        self.glued = true;
        self.mode = new_mode;
        self.mark_manual_switch();
        EngineOutput {
            commit: committed,
            preedit: String::new(),
            mode: self.mode,
            consume_key: true,
            sync_mode_icon: true,
        }
    }

    fn query_advisor(&mut self, word_end: bool) -> Option<Suggestion> {
        if self.raw_keys.is_empty() {
            return None;
        }
        let prev_vec: Vec<PrevWord> = self.prev_words.iter().cloned().collect();
        let ctx = AdvisorContext {
            keys: &self.raw_keys,
            mode: self.mode,
            manual_switch: self.manual_switch,
            prev_words: &prev_vec,
            app_profile: self.app_profile,
        };
        if word_end {
            self.advisor.on_word_end(&ctx)
        } else {
            self.advisor.on_key(&ctx)
        }
    }

    fn apply_suggestion(&mut self, suggestion: Suggestion) {
        if self.allowed(suggestion.mode) != suggestion.mode {
            return;
        }
        let orig_mode = self.mode;
        self.mode = suggestion.mode;
        self.override_preedit = Some(suggestion.text);
        self.auto_changed = Some((suggestion.reason, orig_mode));
        self.composer.clear();
        if self.mode == Mode::Korean {
            for &ks in &self.raw_keys {
                self.composer.push(ks);
            }
        }
    }

    fn commit_internal(&mut self, run_word_end_advisor: bool) -> Option<String> {
        if !self.word_active() {
            return None;
        }

        let after_digit = std::mem::take(&mut self.after_digit);
        if std::mem::take(&mut self.after_connector) {
            let keys = self.word_preedit();
            let tail = if run_word_end_advisor {
                if let Some(pos) = keys.rfind(['-', '_']) {
                    self.advisor
                        .identifier_tail(&keys[pos + 1..])
                        .map(|t| format!("{}{}", &keys[..=pos], t))
                } else {
                    self.advisor.identifier_tail(&keys)
                }
            } else {
                None
            };
            if let Some(text) = tail {
                self.apply_suggestion(Suggestion {
                    text,
                    mode: Mode::Korean,
                    reason: SuggestionReason::MixedLang,
                    score: 1.0,
                });
            }
        } else if run_word_end_advisor {
            let suggestion = if self.held.is_empty() {
                self.query_advisor(true)
            } else if self.manual_switch {
                // 한영 키를 새로 눌렀으면 앞의 어절들과는 끊어서 본다
                let mode = self.mode;
                self.settle_held(false);
                self.mode = mode;
                self.query_advisor(true)
            } else {
                self.settle_held(true)
            };
            if let Some(suggestion) = suggestion {
                // 숫자 직후 완성된 1음절 한글(`3대`, `75.0도` 등 단위명사)은 투기적 오타 교정을 억제한다
                let suppress_digit_unit_typo = after_digit
                    && suggestion.reason == SuggestionReason::TypoCorrection
                    && self.mode == Mode::Korean
                    && {
                        let s = self.composer.text();
                        s.chars().count() == 1 && s.chars().all(|c| ('가'..='힣').contains(&c))
                    };
                if !suppress_digit_unit_typo {
                    self.apply_suggestion(suggestion);
                }
            }
        }

        let final_text = self.word_preedit();
        let keys = std::mem::take(&mut self.raw_keys);
        let auto_change = self.auto_changed.take();
        let was_auto = auto_change.is_some();
        self.erased_from = None;
        self.composer.clear();
        self.lang_switch_undo = None;
        self.override_preedit = None;
        self.clear_manual_switch();

        if final_text.is_empty() {
            self.retractable_auto = None;
            return None;
        }

        self.retractable_auto = if let Some((reason, orig_mode)) = auto_change {
            (!keys.is_empty() && self.app_profile != AppProfile::Terminal)
                .then(|| (keys.clone(), orig_mode, reason, final_text.chars().count() as isize))
        } else {
            None
        };
        self.note_accepted(keys, &final_text, was_auto);

        if self.prev_words.len() == MAX_PREV_WORDS {
            self.prev_words.pop_front();
        }
        let word = PrevWord {
            text: final_text.clone(),
            mode: self.mode,
        };
        self.last_word = Some(word.clone());
        self.prev_words.push_back(word);

        Some(final_text)
    }

    /// 앞서 확정한 어절이 남아 있음을 모델에 알리고, 지금 어절은 다음 어절까지 기다린다.
    fn note_accepted(&mut self, keys: Vec<KeyStroke>, text: &str, was_auto_changed: bool) {
        // 확정한 말을 일부만 지우고 이어 친 조각은 낱말이 아니다
        let fragment = self.erase_left.take().is_some_and(|n| n != 0);
        if std::mem::take(&mut self.glued) {
            if let Some(Feedback::Accepted { keys: k, text: t, mode, .. }) = &mut self.unconfirmed {
                k.extend(keys);
                t.push_str(text);
                *mode = self.mode;
            }
            return;
        }
        if let Some(kept) = self.unconfirmed.take() {
            self.advisor.feedback(kept);
        }
        // 터미널은 비밀번호를 묻는 중인지 알려 주지 않으므로 배우지 않는다
        if !fragment && !keys.is_empty() && self.app_profile != AppProfile::Terminal {
            self.unconfirmed = Some(Feedback::Accepted {
                keys,
                text: text.to_string(),
                mode: self.mode,
                prev: self.prev_words.back().map(|p| p.text.clone()),
                was_auto_changed,
            });
        }
    }

    fn record_diag(&mut self, event: &'static str, out: &EngineOutput) {
        self.diag.push(
            event,
            out.mode,
            self.app_profile,
            out.preedit.chars().count(),
            out.commit.as_ref().map_or(0, |s| s.chars().count()),
            out.consume_key,
        );
    }
}

/// 디버그/테스트용: 키 시퀀스를 한글과 영문으로 변환하는 편의 함수
pub fn preview_both(keys: &[KeyStroke]) -> (String, String) {
    let ko = compose_hangul_keys(keys);
    let en: String = keys.iter().map(|k| k.as_english_char()).collect();
    (ko, en)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn type_letters<A: Advisor>(engine: &mut OrotEngine<A>, s: &str) -> EngineOutput {
        let mut last = EngineOutput {
            commit: None,
            preedit: String::new(),
            mode: engine.mode(),
            consume_key: false,
            sync_mode_icon: false,
        };
        for c in s.chars() {
            last = engine.handle_key(KeyEvent::Letter(KeyStroke::new(c, c.is_ascii_uppercase())));
        }
        last
    }

    #[test]
    fn electron_atomic_space_commit() {
        let mut eng = OrotEngine::new();
        eng.set_app_profile(AppProfile::Electron);

        // 일렉트론 안전 모드: "안녕" 입력 시 "안"은 다음 글자 시작 시 즉시 확정되고, preedit은 마지막 1글자("녕")만 유지
        let mut committed = String::new();
        let mut last_preedit = String::new();
        for c in "dkssud".chars() {
            let out = eng.handle_key(KeyEvent::Letter(KeyStroke::new(c, false)));
            if let Some(cm) = out.commit {
                committed.push_str(&cm);
            }
            last_preedit = out.preedit;
            assert!(last_preedit.chars().count() <= 1, "Electron preedit must be <= 1 syllable");
        }
        assert_eq!(committed, "안");
        assert_eq!(last_preedit, "녕");

        // Space는 남은 마지막 1글자("녕") + " "을 한 번에 커밋하고 키를 소비한다
        let space = eng.handle_key(KeyEvent::Space);
        assert_eq!(space.commit.as_deref(), Some("녕 "));
        assert_eq!(space.preedit, "");
        assert!(space.consume_key);
        assert!(space.sync_mode_icon);

        // 비어 있을 때 Space는 앱으로 통과
        let space2 = eng.handle_key(KeyEvent::Space);
        assert_eq!(space2.commit, None);
        assert!(!space2.consume_key);
    }

    #[test]
    fn enter_commits_synchronously_then_passes_through() {
        let mut eng = OrotEngine::new();
        eng.set_app_profile(AppProfile::Electron);

        // "한글" -> "한"은 중간에 이미 확정, Enter 시 남은 "글"만 동기 커밋 후 통과
        type_letters(&mut eng, "gksrmf");
        let enter = eng.handle_key(KeyEvent::Enter);
        assert_eq!(enter.commit.as_deref(), Some("글"));
        assert_eq!(enter.preedit, "");
        assert!(!enter.consume_key);
        assert!(!eng.is_composing());
    }

    #[test]
    fn mid_word_lang_switch_commits_prefix_when_not_auto_changed() {
        // 일반 입력 중 한영 키: 앞부분("shift")을 망가뜨리지 않고 확정 후 여기부터 한글("가")
        let mut eng = OrotEngine::new();
        eng.set_mode(Mode::English);
        type_letters(&mut eng, "shift");

        let sw = eng.handle_key(KeyEvent::LangSwitch);
        assert_eq!(sw.commit.as_deref(), Some("shift"));
        assert_eq!(sw.preedit, "");
        assert_eq!(sw.mode, Mode::Korean);
        assert!(sw.sync_mode_icon);

        let ko = type_letters(&mut eng, "rk");
        assert_eq!(ko.preedit, "가");
    }

    #[test]
    fn lang_switch_flips_only_when_auto_changed() {
        struct MockAutoSwitchAdvisor;
        impl Advisor for MockAutoSwitchAdvisor {
            fn on_key(&mut self, ctx: &AdvisorContext) -> Option<Suggestion> {
                if ctx.mode == Mode::Korean && ctx.keys.len() == 5 {
                    let en: String = ctx.keys.iter().map(|k| k.as_english_char()).collect();
                    if en == "hello" {
                        return Some(Suggestion {
                            text: en,
                            mode: Mode::English,
                            reason: SuggestionReason::AutoLangSwitch,
                            score: 10.0,
                        });
                    }
                }
                None
            }
        }

        let mut eng = OrotEngine::with_advisor(MockAutoSwitchAdvisor);
        let out = type_letters(&mut eng, "hello");
        assert_eq!(out.mode, Mode::English);
        assert_eq!(out.preedit, "hello");

        // 자동 전환된 상태이므로 한영 키를 누르면 되돌려 한글로 뒤집힘
        let reverted = eng.handle_key(KeyEvent::LangSwitch);
        assert_eq!(reverted.commit, None);
        assert_eq!(reverted.mode, Mode::Korean);
        assert_eq!(reverted.preedit, "ㅗ디ㅣㅐ");
    }

    #[test]
    fn connector_punctuation_keeps_token_together() {
        // n-gram 입력 시 '-'에서 'n'만 잘라 확정하지 않고 하나의 토큰으로 유지
        let mut eng = OrotEngine::new();
        eng.set_mode(Mode::English);
        type_letters(&mut eng, "n");
        let dash = eng.handle_key(KeyEvent::Punct('-'));
        assert_eq!(dash.commit, None);
        assert_eq!(dash.preedit, "n-");
        assert!(dash.consume_key);

        let full = type_letters(&mut eng, "gram");
        assert_eq!(full.preedit, "n-gram");

        let sp = eng.handle_key(KeyEvent::Space);
        assert_eq!(sp.commit.as_deref(), Some("n-gram "));
    }

    #[test]
    fn revert_lang_switch_for_long_caps_lock() {
        let mut eng = OrotEngine::new();
        assert_eq!(eng.mode(), Mode::Korean);

        let switched = eng.handle_key(KeyEvent::LangSwitch);
        assert_eq!(switched.mode, Mode::English);

        let reverted = eng.revert_lang_switch();
        assert_eq!(reverted.mode, Mode::Korean);
    }

    #[test]
    fn escape_commits_and_switches_to_english() {
        let mut eng = OrotEngine::new();
        type_letters(&mut eng, "gksrmf");

        let esc = eng.handle_key(KeyEvent::Escape);
        assert_eq!(esc.commit.as_deref(), Some("한글"));
        assert_eq!(esc.mode, Mode::English);
        assert!(!esc.consume_key);
        assert!(esc.sync_mode_icon);
    }

    #[test]
    fn forced_punct_backtick_works_composing_and_idle() {
        let mut eng = OrotEngine::new();
        // 비어 있을 때도 `를 강제 확정·소비 (₩ 방지)
        let idle = eng.handle_key(KeyEvent::ForcedPunct('`'));
        assert_eq!(idle.commit.as_deref(), Some("`"));
        assert!(idle.consume_key);

        // 조합 중일 때도 원자적 커밋
        type_letters(&mut eng, "rk");
        let comp = eng.handle_key(KeyEvent::ForcedPunct('`'));
        assert_eq!(comp.commit.as_deref(), Some("가`"));
        assert!(comp.consume_key);
    }

    #[test]
    fn deleted_after_auto_change_sends_full_original_keys() {
        use std::sync::{Arc, Mutex};

        struct RecordingAdvisor {
            captured: Arc<Mutex<Option<(Vec<KeyStroke>, Mode)>>>,
        }
        impl Advisor for RecordingAdvisor {
            fn on_key(&mut self, ctx: &AdvisorContext) -> Option<Suggestion> {
                let s: String = ctx.keys.iter().map(|k| k.as_english_char()).collect();
                if ctx.mode == Mode::Korean && s == "hello" {
                    return Some(Suggestion {
                        text: "hello".to_string(),
                        mode: Mode::English,
                        reason: SuggestionReason::AutoLangSwitch,
                        score: 12.0,
                    });
                }
                None
            }
            fn feedback(&mut self, signal: Feedback) {
                if let Feedback::DeletedAfterAutoChange {
                    keys,
                    original_mode,
                    ..
                } = signal
                {
                    *self.captured.lock().unwrap() = Some((keys, original_mode));
                }
            }
        }

        let captured = Arc::new(Mutex::new(None));
        let mut eng = OrotEngine::with_advisor(RecordingAdvisor {
            captured: captured.clone(),
        });
        type_letters(&mut eng, "hello");
        assert_eq!(eng.mode(), Mode::English);

        for _ in 0..5 {
            eng.handle_key(KeyEvent::Backspace);
        }
        let got = captured.lock().unwrap().take().expect("feedback should fire");
        let s: String = got.0.iter().map(|k| k.as_english_char()).collect();
        assert_eq!(s, "hello");
        assert_eq!(got.1, Mode::Korean);
    }

    #[test]
    fn tab_commits_raw_without_consulting_advisor() {
        struct RewriteOnWordEnd;
        impl Advisor for RewriteOnWordEnd {
            fn wants_english_preedit(&self) -> bool {
                true
            }
            fn needs_word_preedit(&self) -> bool {
                true
            }
            fn on_word_end(&mut self, _ctx: &AdvisorContext) -> Option<Suggestion> {
                Some(Suggestion {
                    text: "WRONG".to_string(),
                    mode: Mode::Korean,
                    reason: SuggestionReason::AutoLangSwitch,
                    score: 100.0,
                })
            }
        }

        let mut eng = OrotEngine::with_advisor(RewriteOnWordEnd);
        eng.set_mode(Mode::English);
        type_letters(&mut eng, "gi");

        let out = eng.handle_key(KeyEvent::Tab);
        assert_eq!(out.commit.as_deref(), Some("gi"));
        assert!(out.preedit.is_empty());
        assert!(out.consume_key);
    }

    #[test]
    fn slash_command_passes_through_without_preedit_until_space() {
        struct AlwaysEnglishPreedit;
        impl Advisor for AlwaysEnglishPreedit {
            fn wants_english_preedit(&self) -> bool {
                true
            }
            fn needs_word_preedit(&self) -> bool {
                true
            }
        }

        let mut eng = OrotEngine::with_advisor(AlwaysEnglishPreedit);
        eng.set_mode(Mode::English);

        let slash = eng.handle_key(KeyEvent::Punct('/'));
        assert!(!slash.consume_key);
        for ch in "comp".chars() {
            let out = eng.handle_key(KeyEvent::Letter(KeyStroke::new(ch, false)));
            assert!(!out.consume_key);
            assert!(out.preedit.is_empty());
        }
        let tab = eng.handle_key(KeyEvent::Tab);
        assert!(!tab.consume_key);
        assert!(tab.commit.is_none());

        // Tab 이후에는 다시 일반 영문 조합 복귀
        let after = eng.handle_key(KeyEvent::Letter(KeyStroke::new('h', false)));
        assert!(after.consume_key);
        assert_eq!(after.preedit, "h");
    }

    fn ctx_texts<A: Advisor>(engine: &OrotEngine<A>) -> Vec<(String, Mode)> {
        engine.prev_words.iter().map(|w| (w.text.clone(), w.mode)).collect()
    }

    #[test]
    fn sync_context_before_cursor_parses_last_line() {
        let mut eng = OrotEngine::new();
        let ko = Mode::Korean;
        let en = Mode::English;

        // 구분자로 끝나면 마지막 토큰까지 문맥, 구두점은 벗겨내고 언어 판별
        eng.sync_context_before_cursor("어제 git, 배포했다 ");
        assert_eq!(
            ctx_texts(&eng),
            vec![("어제".into(), ko), ("git".into(), en), ("배포했다".into(), ko)]
        );

        // 커서가 단어에 붙어 있으면 편집 중인 조각은 제외
        eng.sync_context_before_cursor("hello wor");
        assert_eq!(ctx_texts(&eng), vec![("hello".into(), en)]);

        // 마지막 줄만 쓰고, 최대 MAX_PREV_WORDS개만 유지, 숫자·기호만 있는 토큰은 버림
        eng.sync_context_before_cursor("윗줄\na b 123 c d e ");
        assert_eq!(
            ctx_texts(&eng).iter().map(|(t, _)| t.as_str()).collect::<Vec<_>>(),
            vec!["b", "c", "d", "e"]
        );

        // 줄바꿈 직후·빈 문자열이면 문맥을 비움
        eng.sync_context_before_cursor("문장 끝\n");
        assert!(ctx_texts(&eng).is_empty());
        eng.sync_context_before_cursor("a b ");
        eng.sync_context_before_cursor("");
        assert!(ctx_texts(&eng).is_empty());
    }

    #[test]
    fn url_prefix_switches_to_english_passthrough() {
        let mut eng = OrotEngine::new();
        // 한글 모드에서 https://github.com 입력 시 영문 원문으로 자동 전환 및 패스스루
        type_letters(&mut eng, "https");
        let colon = eng.handle_key(KeyEvent::Punct(':'));
        assert_eq!(colon.commit.as_deref(), Some("https:"));
        assert_eq!(colon.mode, Mode::English);
        assert!(colon.consume_key);

        let s1 = eng.handle_key(KeyEvent::Punct('/'));
        assert!(!s1.consume_key);
        let g = eng.handle_key(KeyEvent::Letter(KeyStroke::new('g', false)));
        assert!(!g.consume_key, "URL 경로 문자는 영문 원문으로 패스스루");

        // 한글 모드에서 www.naver.com 입력 시 www. 즉시 영문 확정
        eng.handle_key(KeyEvent::Space);
        eng.set_mode(Mode::Korean);
        type_letters(&mut eng, "www");
        let dot = eng.handle_key(KeyEvent::Punct('.'));
        assert_eq!(dot.commit.as_deref(), Some("www."));
        assert_eq!(dot.mode, Mode::English);
    }

    /// 새/to, ㅁ/a를 미루고 visit·cat 앞에서만 영어로 되돌리는 대역
    struct HoldAdvisor;
    impl Advisor for HoldAdvisor {
        fn needs_word_preedit(&self) -> bool {
            true
        }
        fn wants_english_preedit(&self) -> bool {
            true
        }
        fn on_word_end(&mut self, ctx: &AdvisorContext) -> Option<Suggestion> {
            let keys: String = ctx.keys.iter().map(|k| k.as_english_char()).collect();
            (ctx.mode == Mode::Korean && matches!(keys.as_str(), "visit" | "cat")).then(|| Suggestion {
                text: keys,
                mode: Mode::English,
                reason: SuggestionReason::AutoLangSwitch,
                score: 1.0,
            })
        }
        fn is_ambiguous(&mut self, words: &[Vec<KeyStroke>], _ctx: &AdvisorContext) -> bool {
            let last = &words[words.len() - 1];
            matches!(last[0].key, 't' | 'a') && last.len() <= 2
        }
        fn on_words_end(&mut self, words: &[Vec<KeyStroke>], _ctx: &AdvisorContext) -> Vec<Option<Suggestion>> {
            let text = |w: &Vec<KeyStroke>| w.iter().map(|k| k.as_english_char()).collect::<String>();
            let english = words.iter().any(|w| matches!(text(w).as_str(), "visit" | "cat"));
            let to_en = |w| Suggestion { text: text(w), mode: Mode::English, reason: SuggestionReason::AutoLangSwitch, score: 1.0 };
            words.iter().map(|w| english.then(|| to_en(w))).collect()
        }
        fn identifier_tail(&mut self, keys: &str) -> Option<String> {
            (keys == "odp").then(|| "o에".to_string())
        }
    }

    /// 앱 화면에 남는 글자: (확정, 밑줄). ' '은 Space, '<'은 ⌫, '\n'은 Enter
    fn screen(profile: AppProfile, input: &str) -> (String, String) {
        let mut e = OrotEngine::with_advisor(HoldAdvisor);
        e.set_app_profile(profile);
        let (mut text, mut pre) = (String::new(), String::new());
        for c in input.chars() {
            let ev = match c {
                ' ' => KeyEvent::Space,
                '<' => KeyEvent::Backspace,
                '\n' => KeyEvent::Enter,
                c if c.is_ascii_alphabetic() => {
                    KeyEvent::Letter(KeyStroke::new(c.to_ascii_lowercase(), c.is_ascii_uppercase()))
                }
                c => KeyEvent::Punct(c),
            };
            let out = e.handle_key(ev);
            text.push_str(out.commit.as_deref().unwrap_or(""));
            if !out.consume_key {
                match c {
                    '<' => drop(text.pop()),
                    c => text.push(c),
                }
            }
            pre = out.preedit;
            assert_eq!(e.is_composing(), !pre.is_empty(), "{input:?} {c:?}");
        }
        (text, pre)
    }

    #[test]
    fn held_word_is_decided_by_the_next_word() {
        let normal = |s: &str| screen(AppProfile::Normal, s);
        let done = |s: &str| (s.to_string(), String::new());
        let held = |s: &str| (String::new(), s.to_string());
        assert_eq!(normal("to "), held("새 "));
        assert_eq!(normal("to visit "), done("to visit "));
        assert_eq!(normal("to a cat."), done("to a cat."));
        assert_eq!(normal("to rk "), done("새 가 "));
        // 다음 어절 없이 끝나도 글자를 잃지 않는다
        assert_eq!(normal("to \n"), done("새 \n"));
        assert_eq!(normal("to  "), done("새  "));
        assert_eq!(normal("to ("), done("새 ("));
        assert_eq!(normal("to,"), done("새,"));
        // ⌫: 공백만 지우고 어절을 다시 연다
        assert_eq!(normal("to <"), held("새"));
        assert_eq!(normal("to <<"), held("ㅅ"));
        assert_eq!(normal("to r<"), held("새 "));
        // 터미널에서는 미루지 않는다
        assert_eq!(screen(AppProfile::Terminal, "to "), done("새 "));
    }

    #[test]
    fn held_word_survives_focus_change_and_mode_keys() {
        for f in [
            (|e: &mut OrotEngine<HoldAdvisor>| e.force_commit()) as fn(&mut _) -> EngineOutput,
            |e| e.set_mode(Mode::English),
            |e| e.handle_key(KeyEvent::LangSwitch),
            |e| e.handle_key(KeyEvent::Escape),
            |e| e.handle_key(KeyEvent::Tab),
        ] {
            let mut e = OrotEngine::with_advisor(HoldAdvisor);
            type_letters(&mut e, "to");
            e.handle_key(KeyEvent::Space);
            assert_eq!(f(&mut e).commit.as_deref(), Some("새 "));
            assert!(!e.is_composing());
        }
    }

    #[test]
    fn particle_after_connector_only_in_normal_apps() {
        let run = |p, s: &str| screen(p, s).0;
        assert_eq!(run(AppProfile::Normal, "cat.odp "), "cat.o에 ");
        assert_eq!(run(AppProfile::Normal, "cat.visit "), "cat.visit ");
        assert_eq!(run(AppProfile::Electron, "cat.odp "), "cat.odp ");
        assert_eq!(run(AppProfile::Terminal, "cat.odp "), "cat.odp ");
    }

    /// 앱 화면에 남는 글자. '|'는 한/영, '<'는 ⌫
    fn sebeol(mode: Mode, input: &str) -> String {
        let mut e = OrotEngine::with_advisor(HoldAdvisor);
        e.set_layout(Layout::Sebeolsik);
        e.set_mode(mode);
        let mut text = String::new();
        for c in input.chars() {
            let out = e.handle_key(match c {
                ' ' => KeyEvent::Space,
                '|' => KeyEvent::LangSwitch,
                '<' => KeyEvent::Backspace,
                c if c.is_ascii_alphabetic() => KeyEvent::Letter(KeyStroke::new(c, c.is_ascii_uppercase())),
                c => KeyEvent::Punct(c),
            });
            text.push_str(out.commit.as_deref().unwrap_or(""));
            if !out.consume_key {
                text.push(c);
            }
        }
        text + e.force_commit().commit.as_deref().unwrap_or("")
    }

    #[test]
    fn sebeolsik_types_hangul_digits_and_symbols() {
        let (ko, en) = (Mode::Korean, Mode::English);
        assert_eq!(sebeol(ko, "kf3hduf. "), "갑니다. ");
        assert_eq!(sebeol(ko, "0gy8n9ifng? "), "크릐수마스! "); // 숫자 줄과 기호 줄
        assert_eq!(sebeol(ko, "KHKPhes, "), "2029년, ");
        assert_eq!(sebeol(ko, "? "), "! ", "빈자리의 기호도 자판을 따른다");
        // 영어 모드는 QWERTY 그대로다
        assert_eq!(sebeol(en, "It's 10:30; a/b? /help @me "), "It's 10:30; a/b? /help @me ");
        // 숫자 줄로 시작하는 말도 한/영 키로 나뉜다
        assert_eq!(sebeol(ko, "0f|cat, "), "카cat, ");
        // ⌫는 자모 하나씩
        assert_eq!(sebeol(ko, "kf3<w "), "갈 ");
    }

    #[test]
    fn picking_a_candidate_replaces_the_word_and_its_language() {
        let mut e = OrotEngine::with_advisor(HoldAdvisor);
        type_letters(&mut e, "hello");
        e.replace_composition("hello");
        assert!(!e.is_composing() && e.mode() == Mode::English);
        assert!(matches!(&e.unconfirmed, Some(Feedback::Accepted { text, .. }) if text == "hello"));
        e.set_mode(Mode::Korean);
        type_letters(&mut e, "gkrry");
        e.replace_composition("學校");
        assert!(!e.is_composing() && e.mode() == Mode::Korean && e.unconfirmed.is_none());
    }

    #[test]
    fn one_language_never_leaves_it() {
        struct Flip;
        impl Advisor for Flip {
            fn on_word_end(&mut self, ctx: &AdvisorContext) -> Option<Suggestion> {
                Some(Suggestion { text: "X".into(), mode: ctx.mode.toggle(), reason: SuggestionReason::AutoLangSwitch, score: 1.0 })
            }
        }
        for (only, want) in [(Mode::Korean, "안녕"), (Mode::English, "dkssud")] {
            let mut e = OrotEngine::with_advisor(Flip);
            e.set_only(Some(only));
            for event in [KeyEvent::LangSwitch, KeyEvent::Escape] {
                e.handle_key(event);
                assert_eq!(e.mode(), only, "{event:?}");
            }
            e.set_mode(only.toggle());
            type_letters(&mut e, "dkssud");
            e.handle_key(KeyEvent::LangSwitch);
            let commit = e.handle_key(KeyEvent::Space).commit.unwrap_or_default();
            assert_eq!((commit.trim(), e.mode()), (want, only));
            type_letters(&mut e, "http");
            e.handle_key(KeyEvent::Punct(':'));
            assert_eq!(e.mode(), only);
            e.set_only(None);
            assert_eq!(e.handle_key(KeyEvent::LangSwitch).mode, only.toggle());
        }
    }

    #[test]
    fn changing_layout_commits_what_was_typed() {
        let mut e = OrotEngine::new();
        type_letters(&mut e, "rk");
        assert_eq!(e.set_layout(Layout::Sebeolsik).and_then(|o| o.commit).as_deref(), Some("가"));
        assert_eq!(e.set_layout(Layout::Sebeolsik), None);
        assert_eq!(type_letters(&mut e, "kf").preedit, "가");
    }

    #[test]
    fn deleting_a_whole_syllable_drops_all_its_keys() {
        let mut e = OrotEngine::new();
        type_letters(&mut e, "dkssudgk"); // 안녕하
        for (left, keys) in [("안녕ㅎ", "dkssudg"), ("안녕", "dkssud"), ("안", "dks")] {
            assert_eq!(e.handle_key(KeyEvent::Backspace).preedit, left);
            assert_eq!(e.raw_keys.iter().map(|k| k.as_english_char()).collect::<String>(), keys);
        }
    }

    #[test]
    fn namespace_double_colon_preserves_after_connector() {
        struct Tail;
        impl Advisor for Tail {
            fn wants_english_preedit(&self) -> bool { true }
            fn identifier_tail(&mut self, keys: &str) -> Option<String> {
                (keys == "Resultfmf").then(|| "Result를".to_string())
            }
        }
        let mut e = OrotEngine::with_advisor(Tail);
        e.set_mode(Mode::English);
        let mut out = String::new();
        for c in "std::io::Resultfmf ".chars() {
            let r = e.handle_key(match c {
                ' ' => KeyEvent::Space,
                ':' => KeyEvent::Punct(':'),
                c => KeyEvent::Letter(KeyStroke::new(c.to_ascii_lowercase(), c.is_ascii_uppercase())),
            });
            out.push_str(&r.commit.unwrap_or_default());
            if !r.consume_key {
                out.push(c);
            }
        }
        assert_eq!(out, "std::io::Result를 ");
    }

    #[test]
    fn premature_space_merges_broken_hangul_and_keeps_slang() {
        let mut e = OrotEngine::new();
        // 1) "ㅋㅋ " 같은 순수 자모 슬랭은 보류하지 않고 즉시 확정
        let mut committed = String::new();
        for ch in ['z', 'z'] {
            let o = e.handle_key(KeyEvent::Letter(KeyStroke::new(ch, false)));
            if let Some(c) = o.commit { committed.push_str(&c); }
        }
        let o = e.handle_key(KeyEvent::Space);
        if let Some(c) = o.commit { committed.push_str(&c); }
        assert_eq!(committed, "ㅋㅋ ");
        assert!(e.current_preedit().is_empty());

        // 2) "안ㄴ" + Space + "ㅕㅇ" + Space -> "안녕 " (조기 스페이스바 자동 병합!)
        committed.clear();
        for ev in [
            KeyEvent::Letter(KeyStroke::new('d', false)),
            KeyEvent::Letter(KeyStroke::new('k', false)),
            KeyEvent::Letter(KeyStroke::new('s', false)),
            KeyEvent::Letter(KeyStroke::new('s', false)),
            KeyEvent::Space,
            KeyEvent::Letter(KeyStroke::new('u', false)),
            KeyEvent::Letter(KeyStroke::new('d', false)),
            KeyEvent::Space,
        ] {
            let o = e.handle_key(ev);
            if let Some(c) = o.commit { committed.push_str(&c); }
        }
        assert_eq!(committed, "안녕 ");
    }

    #[test]
    fn digit_glued_single_syllable_suppresses_typo_not_lang_switch() {
        struct DigitTestAdvisor;
        impl Advisor for DigitTestAdvisor {
            fn on_word_end(&mut self, ctx: &AdvisorContext) -> Option<Suggestion> {
                let s: String = ctx.keys.iter().map(|k| k.as_english_char()).collect();
                match (ctx.mode, s.as_str()) {
                    (Mode::Korean, "eo") => Some(Suggestion {
                        text: "때".into(),
                        mode: Mode::Korean,
                        reason: SuggestionReason::TypoCorrection,
                        score: 2.0,
                    }),
                    (Mode::Korean, "kg") => Some(Suggestion {
                        text: "kg".into(),
                        mode: Mode::English,
                        reason: SuggestionReason::AutoLangSwitch,
                        score: 5.0,
                    }),
                    _ => None,
                }
            }
        }

        let mut e = OrotEngine::with_advisor(DigitTestAdvisor);
        // `3대 `: 숫자 직후 1음절 한글 오타 교정은 억제되어 `3대 ` 유지
        let mut out = String::new();
        for ev in [
            KeyEvent::Punct('3'),
            KeyEvent::Letter(KeyStroke::new('e', false)),
            KeyEvent::Letter(KeyStroke::new('o', false)),
            KeyEvent::Space,
        ] {
            let r = e.handle_key(ev);
            out.push_str(r.commit.as_deref().unwrap_or(""));
            if !r.consume_key {
                if let KeyEvent::Punct(c) = ev {
                    out.push(c);
                }
            }
        }
        assert_eq!(out, "3대 ");

        // `3kg `: 숫자 직후라도 AutoLangSwitch는 정상 동작
        let mut out2 = String::new();
        for ev in [
            KeyEvent::Punct('3'),
            KeyEvent::Letter(KeyStroke::new('k', false)),
            KeyEvent::Letter(KeyStroke::new('g', false)),
            KeyEvent::Space,
        ] {
            let r = e.handle_key(ev);
            out2.push_str(r.commit.as_deref().unwrap_or(""));
            if !r.consume_key {
                if let KeyEvent::Punct(c) = ev {
                    out2.push(c);
                }
            }
        }
        assert_eq!(out2, "3kg ");
    }

    #[test]
    fn comma_preserves_prev_words_while_period_clears() {
        let mut e = OrotEngine::new();
        type_letters(&mut e, "dkssud"); // 안녕
        e.handle_key(KeyEvent::Punct(','));
        assert_eq!(ctx_texts(&e), vec![("안녕".into(), Mode::Korean)]);

        type_letters(&mut e, "gktpdy"); // 하세요
        e.handle_key(KeyEvent::Punct('.'));
        assert!(ctx_texts(&e).is_empty());
    }

    #[test]
    fn cli_flag_tail_converts_korean_particle_in_normal_app() {
        struct FlagTail;
        impl Advisor for FlagTail {
            fn wants_english_preedit(&self) -> bool { true }
            fn identifier_tail(&mut self, keys: &str) -> Option<String> {
                match keys {
                    "releasefh" => Some("release로".into()),
                    "cachefh" => Some("cache로".into()),
                    _ => None,
                }
            }
        }
        let run = |profile: AppProfile, input: &str| {
            let mut e = OrotEngine::with_advisor(FlagTail);
            e.set_app_profile(profile);
            e.set_mode(Mode::English);
            let mut out = String::new();
            for c in input.chars() {
                let r = e.handle_key(match c {
                    ' ' => KeyEvent::Space,
                    '-' => KeyEvent::Punct('-'),
                    c => KeyEvent::Letter(KeyStroke::new(c, false)),
                });
                out.push_str(r.commit.as_deref().unwrap_or(""));
                if !r.consume_key {
                    out.push(c);
                }
            }
            out
        };
        assert_eq!(run(AppProfile::Normal, "--releasefh "), "--release로 ");
        assert_eq!(run(AppProfile::Normal, "--no-cachefh "), "--no-cache로 ");
        assert_eq!(run(AppProfile::Terminal, "--releasefh "), "--releasefh ");
    }

    #[test]
    fn post_space_backspace_retract_emits_deleted_after_auto_change() {
        use std::sync::{Arc, Mutex};

        struct AutoTypoAdvisor {
            reverted: Arc<Mutex<Vec<(String, Mode, SuggestionReason)>>>,
        }
        impl Advisor for AutoTypoAdvisor {
            fn on_word_end(&mut self, ctx: &AdvisorContext) -> Option<Suggestion> {
                let s: String = ctx.keys.iter().map(|k| k.as_english_char()).collect();
                (ctx.mode == Mode::Korean && s == "eo").then(|| Suggestion {
                    text: "때".into(),
                    mode: Mode::Korean,
                    reason: SuggestionReason::TypoCorrection,
                    score: 3.0,
                })
            }
            fn feedback(&mut self, signal: Feedback) {
                if let Feedback::DeletedAfterAutoChange { keys, original_mode, reason } = signal {
                    let s: String = keys.iter().map(|k| k.as_english_char()).collect();
                    self.reverted.lock().unwrap().push((s, original_mode, reason));
                }
            }
        }

        let reverted = Arc::new(Mutex::new(Vec::new()));
        let mut e = OrotEngine::with_advisor(AutoTypoAdvisor { reverted: reverted.clone() });

        // 1) 스페이스만 지우고 쉼표를 치는 경우: 되돌림 피드백이 오발되면 안 됨
        type_letters(&mut e, "eo");
        assert_eq!(e.handle_key(KeyEvent::Space).commit.as_deref(), Some("때 "));
        e.handle_key(KeyEvent::Backspace); // 공백만 삭제
        assert!(reverted.lock().unwrap().is_empty());
        e.handle_key(KeyEvent::Punct(','));
        assert!(reverted.lock().unwrap().is_empty());

        // 2) 스페이스 + 본체 글자까지 지우면 즉시 DeletedAfterAutoChange 발송
        type_letters(&mut e, "eo");
        assert_eq!(e.handle_key(KeyEvent::Space).commit.as_deref(), Some("때 "));
        e.handle_key(KeyEvent::Backspace); // 공백 삭제
        assert!(reverted.lock().unwrap().is_empty());
        e.handle_key(KeyEvent::Backspace); // '때' 삭제 -> 즉시 피드백
        assert_eq!(
            *reverted.lock().unwrap(),
            vec![("eo".into(), Mode::Korean, SuggestionReason::TypoCorrection)]
        );
    }
}

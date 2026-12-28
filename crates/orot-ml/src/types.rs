//! 트랙 1(`orot-core`)과의 인터페이스 계약.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Korean,
    English,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppProfile {
    Normal,
    Electron,
    Terminal,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyStroke {
    pub key: char,
    pub shift: bool,
}

impl KeyStroke {
    pub fn new(key: char, shift: bool) -> Self {
        Self { key, shift }
    }

    /// 원시 키스트로크를 두벌식/영문 정규화 문자(Shift 반영)로 변환.
    pub fn to_char(self) -> char {
        if self.shift {
            self.key.to_ascii_uppercase()
        } else {
            self.key.to_ascii_lowercase()
        }
    }
}

#[derive(Debug, Clone)]
pub struct PrevWord {
    pub text: String,
    pub mode: Mode,
}

#[derive(Debug, Clone)]
pub struct AdvisorContext<'a> {
    pub keys: &'a [KeyStroke],
    pub mode: Mode,
    pub manual_switch: bool,
    pub prev_words: &'a [PrevWord],
    pub app_profile: AppProfile,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SuggestionReason {
    AutoLangSwitch,
    MixedLang,
    Choseong,
    TypoCorrection,
}

#[derive(Debug, Clone, Default)]
pub struct ScoreBreakdown {
    pub lm_score: f32,
    pub channel_score: f32,
    pub context_score: f32,
    pub lexical_score: f32,
    pub personal_score: f32,
    pub detail: String,
}

#[derive(Debug, Clone)]
pub struct Suggestion {
    pub text: String,
    pub mode: Mode,
    pub reason: SuggestionReason,
    pub score: f32,
    pub breakdown: ScoreBreakdown,
}

#[derive(Debug, Clone)]
pub enum Feedback {
    /// 다음 단어까지 수정 없이 유지됨 (약한 긍정 학습).
    Accepted {
        keys: String,
        mode: Mode,
        text: String,
        prev: Option<String>,
        was_auto_changed: bool,
    },
    /// 자동 변환 직후 사용자가 ⌫로 삭제함 (원래 모드 쪽 강한 학습).
    Reverted { keys: String, intended_mode: Mode },
    /// 단어 중간에 사용자가 직접 한/영 전환함 (해당 모드 쪽 강한 학습).
    ManualSwitch { keys: String, target_mode: Mode },
}

pub trait Advisor: Send {
    /// 단어 입력 중(매 글자 키) 호출. 확신이 매우 높을 때만 중간 제안 반환.
    fn on_key(&mut self, ctx: &AdvisorContext) -> Option<Suggestion>;

    /// 단어 경계(Space, Enter, 문장부호 등)에서 호출.
    /// 한/영 전환·섞어쓰기·두벌식 오타 교정의 주 판단 지점.
    fn on_word_end(&mut self, ctx: &AdvisorContext) -> Option<Suggestion>;

    /// 사용자의 수락/취소 신호로 온라인 개인화 학습 수행.
    fn feedback(&mut self, signal: Feedback);
}

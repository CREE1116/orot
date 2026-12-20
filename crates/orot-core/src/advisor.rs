use crate::key::{AppProfile, KeyStroke, Mode};

/// 직전 확정 단어 요약 (문맥 판단용)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrevWord {
    pub text: String,
    pub mode: Mode,
}

/// ML 모델(Advisor)에 전달되는 현재 단어·문맥 정보
#[derive(Debug, Clone)]
pub struct AdvisorContext<'a> {
    pub keys: &'a [KeyStroke],
    pub mode: Mode,
    pub manual_switch: bool,
    pub prev_words: &'a [PrevWord],
    pub app_profile: AppProfile,
}

/// 모델이 변환을 제안한 이유 (설명 가능성 및 로그용)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum SuggestionReason {
    AutoLangSwitch = 1,
    MixedLang = 2,
    Choseong = 3,
    TypoCorrection = 4,
}

/// 모델의 변환 제안
#[derive(Debug, Clone, PartialEq)]
pub struct Suggestion {
    /// 대체할 최종 문자열 (NFC)
    pub text: String,
    /// 이 단어 이후 이어갈 모드
    pub mode: Mode,
    /// 변환 사유
    pub reason: SuggestionReason,
    /// 판단 근거 점수
    pub score: f32,
}

/// 온라인 개인화 학습용 사용자 피드백 신호
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Feedback {
    /// 단어가 수정 없이 확정됨
    Accepted {
        keys: Vec<KeyStroke>,
        text: String,
        mode: Mode,
        was_auto_changed: bool,
    },
    /// 자동 변환된 단어를 사용자가 한영 키로 되돌림
    RevertedByLangKey {
        keys: Vec<KeyStroke>,
        expected_mode: Mode,
        reason: SuggestionReason,
    },
    /// 자동 변환된 단어를 사용자가 ⌫로 전부 지움
    DeletedAfterAutoChange {
        keys: Vec<KeyStroke>,
        original_mode: Mode,
        reason: SuggestionReason,
    },
}

/// 트랙 2(비신경망 ML 모델)가 구현하는 인터페이스.
/// 트랙 1(입력기)은 이 트레이트를 통해서만 모델과 통신한다.
pub trait Advisor: Send {
    /// 영문 모드에서도 단어 단위 한영 뒤집기·자동 전환을 위해 preedit(밑줄)를 유지할지 여부.
    /// 기본값(true)으로 두면 일반 앱에서 단어 중 한영 키로 즉시 뒤집을 수 있다.
    fn wants_english_preedit(&self) -> bool {
        true
    }

    /// 일렉트론 앱에서도 단어 전체를 밑줄로 들고 있어야 하는지 여부 (ML 모델 연결 시 true).
    /// 기본값(false)은 일렉트론에서 완성된 앞 음절을 즉시 확정해 최대 1글자만 밑줄에 둔다.
    fn needs_word_preedit(&self) -> bool {
        false
    }

    /// 단어 입력 중(매 글자 키) 호출. 오탐 0%에 가까운 확실한 경우에만 제안.
    fn on_key(&mut self, _ctx: &AdvisorContext) -> Option<Suggestion> {
        None
    }

    /// 단어 경계(Space, Enter, 문장부호 등)에서 호출.
    /// 한/영 전환·섞어쓰기·두벌식 오타 교정의 주 판단 지점.
    fn on_word_end(&mut self, _ctx: &AdvisorContext) -> Option<Suggestion> {
        None
    }

    /// 사용자 수락/취소 신호로 온라인 개인화 학습 수행.
    fn feedback(&mut self, _signal: Feedback) {}
}

/// 모델 없이 동작하는 기본 구현 (트랙 1 단독 검증용)
#[derive(Debug, Default)]
pub struct NoopAdvisor;

impl Advisor for NoopAdvisor {}

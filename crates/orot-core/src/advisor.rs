use crate::key::{AppProfile, KeyStroke, Mode};
use crate::layout::Layout;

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
    /// 단어가 확정된 뒤 다음 단어를 칠 때까지 지워지지 않음
    Accepted {
        keys: Vec<KeyStroke>,
        text: String,
        mode: Mode,
        prev: Option<String>,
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

    /// 이어진 어절들(마지막이 지금 어절)을 한 번에 다시 판단한다. `None`인 어절은 친 그대로 둔다.
    /// `ctx`의 모드와 앞말은 첫 어절의 것이고 `ctx.keys`는 쓰지 않는다.
    fn on_words_end(&mut self, words: &[Vec<KeyStroke>], _ctx: &AdvisorContext) -> Vec<Option<Suggestion>> {
        vec![None; words.len()]
    }

    /// 마지막 어절이 어느 말인지 정하기 어려워(새/to) 다음 어절까지 확정을 미룰지 여부.
    fn is_ambiguous(&mut self, _words: &[Vec<KeyStroke>], _ctx: &AdvisorContext) -> bool {
        false
    }

    /// 일반 앱에서 직전 어절 1개를 항상 꼬리(`markedText`)에 남기는 슬라이딩 확정(Rolling Tail) 사용 여부.
    fn prefers_rolling_tail(&self) -> bool {
        false
    }

    /// 두 한글 어절 사이 잘못 들어간 스페이스(`감 사합니다` → `감사합니다`)를 병합할지 판정.
    fn merge_stray_space(&self, _w0: &[KeyStroke], _w1: &[KeyStroke]) -> Option<String> {
        None
    }

    /// `main.o에`, `src/lib를`처럼 점·빗금 뒤 영문 조각에 조사가 붙었으면 고친 글자를 반환.
    fn identifier_tail(&mut self, _keys: &str) -> Option<String> {
        None
    }

    /// 한글 자판이 바뀌었다. 이제부터 받는 키는 이 자판의 것이다.
    fn set_layout(&mut self, _layout: Layout) {}

    /// 사용자 수락/취소 신호로 온라인 개인화 학습 수행.
    fn feedback(&mut self, _signal: Feedback) {}
}

/// 모델 없이 동작하는 기본 구현 (트랙 1 단독 검증용)
#[derive(Debug, Default)]
pub struct NoopAdvisor;

impl Advisor for NoopAdvisor {}

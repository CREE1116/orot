/// 입력 언어 모드
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum Mode {
    Korean = 0,
    English = 1,
}

impl Mode {
    pub fn toggle(self) -> Self {
        match self {
            Mode::Korean => Mode::English,
            Mode::English => Mode::Korean,
        }
    }
}

/// 활성 앱의 특성 프로파일 (일렉트론/터미널 등 조합 버퍼 정책 분기용)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum AppProfile {
    Normal = 0,
    Electron = 1,
    Terminal = 2,
}

/// 영문 QWERTY 기준 글자 키 입력 (소문자 a-z + Shift 여부)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct KeyStroke {
    pub key: char,
    pub shift: bool,
}

impl KeyStroke {
    pub fn new(key: char, shift: bool) -> Self {
        Self {
            key: key.to_ascii_lowercase(),
            shift,
        }
    }

    pub fn as_english_char(self) -> char {
        if self.shift {
            self.key.to_ascii_uppercase()
        } else {
            self.key
        }
    }
}

/// 플랫폼 독립적인 키 이벤트
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyEvent {
    /// 영문 알파벳 키 (a-z, Shift 여부)
    Letter(KeyStroke),
    /// 스페이스바
    Space,
    /// 엔터/리턴
    Enter,
    /// 탭
    Tab,
    /// 백스페이스 (⌫)
    Backspace,
    /// ESC
    Escape,
    /// 한/영 전환 키 (짧은 Caps Lock 등)
    LangSwitch,
    /// 출력 가능한 비-알파벳 문자 (숫자, 문장부호 등). 조합 중일 때만 원자적 커밋
    Punct(char),
    /// 조합 여부와 무관하게 반드시 이 문자로 확정·소비해야 하는 키 (예: 한글 모드에서 ₩ 대신 `)
    ForcedPunct(char),
    /// 방향키·클릭 등 조합을 확정하고 통과시켜야 하는 경계 이벤트
    NavOrBoundary,
}

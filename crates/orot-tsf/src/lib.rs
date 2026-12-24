//! Windows Text Services Framework (TSF) COM DLL (`orot_tsf.dll`)과 모델 데몬의 공용 코드.
//!
//!   - OS 독립: `keymap`(스캔코드 매퍼), `protocol`(요청/응답), `client`(앱 안의 입력 엔진),
//!     `line`(한 글자만 조합하는 앱의 화면)
//!   - Windows 전용: `pipe`(Named Pipe), `lang_bar`(가/A 표시), `tsf_com`(COM 진입점)

pub mod client;
pub mod keymap;
pub mod line;
pub mod protocol;

#[cfg(windows)]
pub mod lang_bar;
#[cfg(windows)]
pub mod menu;
#[cfg(windows)]
pub mod pipe;
#[cfg(windows)]
pub mod tsf_com;

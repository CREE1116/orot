//! Windows Text Services Framework (TSF) COM DLL (`orot_tsf.dll`).
//!
//! 아키텍처 (docs/V6_SPEC.md 5장):
//!   - OS 독립 모듈: `keymap` (물리 스캔코드 매퍼), `protocol` (Named Pipe 프레이밍).
//!   - Windows 전용 COM 진입점(`#[cfg(windows)]`):
//!       `DllGetClassObject` / `DllRegisterServer` / `DllUnregisterServer`
//!       + `ITfTextInputProcessor` / `ITfKeyEventSink` / `ITfComposition`.

pub mod keymap;
pub mod protocol;

#[cfg(windows)]
pub mod tsf_com;

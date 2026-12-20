<div align="center">

<img width="108" alt="Orot" src="site/assets/AppIcon.svg" />

# 오롯 (Orot)

**생각을 오롯이 한 흐름으로 — 맥 한국어 입력기**

두벌식 오타 완화 · 디스코드·일렉트론 한글 깨짐 방어 · 자연스러운 한/영 전환을 하나의 가벼운 로컬 입력기(Rust 코어 + Swift IMK)로 풉니다.

[![Website](https://img.shields.io/badge/Website-cree1116.github.io/orot-15803D?style=for-the-badge)](https://cree1116.github.io/orot/)
[![Platform](https://img.shields.io/badge/macOS-Apple_Silicon-1d1d1f?style=for-the-badge&logo=apple&logoColor=white)](#설치)
[![Core](https://img.shields.io/badge/Core-Rust-b7410e?style=for-the-badge&logo=rust&logoColor=white)](#아키텍처)

<a href="README.md">English</a> · <b>한국어</b> &nbsp;|&nbsp;
<a href="https://cree1116.github.io/orot/">웹사이트</a> ·
<a href="#설치">설치</a> ·
<a href="docs/DESIGN.md">설계 문서</a> ·
<a href="docs/ML_HANDOFF.md">ML 트랙</a>

</div>

---

## 세 가지 핵심 목표

1. **두벌식 빈발 오타 완화** — Shift 누락(`햇다→했다`), 빠른 타자 시 자모 순서 뒤바뀜, 인접 키 오타를 신경망 없는 경량 확률 모델로 교정합니다. **맞게 친 걸 망치지 않는 것(오탐 ≤ 0.1%)**이 1순위입니다.
2. **디스코드·일렉트론 한글 깨짐 방어** — Discord(Slate), Slack, Notion, VS Code 등에서 `Space`·`Enter`·방향키 경계의 조합 충돌을 입력기 레벨에서 차단해 끝 글자 증발·중복·자소 분리를 줄입니다.
3. **자연스러운 한/영 전환** — `Caps Lock` 0ms 전환, 오롯 단일 입력 소스 고정 + 자체 메뉴바 `한`/`A` 즉시 표시, `shift가`·`n-gram`·`so help`·`ㅇㅇ`까지 키 흐름으로 자연스럽게 처리합니다.

## 매일 쓰면서 거슬렸던 디테일까지

- **한글에서도 `₩` 대신 백틱(`` ` ``)**: 코드 블록이나 터미널 입력 시 흐름이 끊기지 않습니다 (`Shift`는 그대로 `~`).
- **Caps Lock 짧게 = 한/영, 0.5초 길게 = 대소문자**: 켜진 상태에선 한글 쌍자음(`ㅃㅉㄸㄲㅆ`)·쌍모음(`ㅒㅖ`)으로 동작합니다.
- **오롯 하나로 고정 + 메뉴바 `한` / `A`**: 느린 시스템 입력 소스 전환 없이 오롯 자체 메뉴바 아이콘이 즉시 상태를 보여줍니다.
- **단어 중간 한영 키도 자연스럽게**: 자동 전환된 단어에서만 뒤집고, 일반 입력 중에는 앞 글자를 그대로 확정한 뒤 다음 글자부터 전환합니다 (`shift` + 한영 + `가` → `shift가`).
- **연결 부호(`-`, `'`, `_`) 유지**: `n-gram`, `don't`, `foo_bar`가 중간에 끊기지 않고 한 토큰으로 다뤄집니다.
- **맥 방식 `⌫` & `ESC` 영문 전환**: 마지막 글자는 자모씩, 앞 글자는 글자째 지워집니다(`값이` ⌫ 3회). `ESC`로 즉시 영문 전환(Vim/터미널).
- **100% 로컬 · < 1ms/key**: 외부 서버 전송 0건.

---

## 설치

> macOS (Apple Silicon) · Rust + Swift Command Line Tools 필요

```sh
git clone https://github.com/CREE1116/orot.git
cd orot
cargo test
./macos/install.sh
```

1. **시스템 설정 → 키보드 → 입력 소스 → 편집 → `+`**에서 **한국어 → 오롯**을 추가합니다.
2. 같은 화면에서 **「Caps Lock 키로 ABC 입력 소스 전환」**을 끄고 입력 소스를 **오롯** 하나로 선택해 쓰면 전환 지연이 사라집니다.
3. 메뉴바의 `한` / `A` 아이콘을 눌러 **오롯 설정…** 또는 **진단 로그 저장 (`diag.tsv`)**을 사용할 수 있습니다.

---

## 아키텍처 (2-Track)

```text
Swift IMK (macos/OrotIM) ── C FFI (crates/orot-ffi) ──▶ Rust Core (crates/orot-core) ── Advisor trait ──▶ 비신경망 ML (crates/orot-ml)
```

| 문서 / 경로 | 내용 |
|---|---|
| [crates/orot-core](crates/orot-core) | 플랫폼 무관 두벌식 조합기, 맥 방식 `⌫`, 일렉트론 경계 엔진, `Advisor` 트레이트, 진단 링버퍼 |
| [crates/orot-ffi](crates/orot-ffi) | Swift 등 플랫폼 입력기 연결용 C FFI (`liborot_ffi.a`, `orot.h`) |
| [macos/OrotIM](macos/OrotIM) | macOS `InputMethodKit` 입력기, 앱 감지기, HID 매핑, 메뉴바 `한`/`A`, 설정·온보딩 UI |
| [docs/DESIGN.md](docs/DESIGN.md) | 3대 목표, 2트랙 구조, 일렉트론 방어 전략 |
| [docs/ML_HANDOFF.md](docs/ML_HANDOFF.md) | 트랙 2(한/영 전환 + 두벌식 오타 비신경망 ML) 사양 및 계약 |
| [docs/MODEL.md](docs/MODEL.md) | 이전(`pre-ark`) 모델 구조 및 교훈 |

## 데이터 출처

`ark/data`의 단어 빈도 목록은 [hermitdave/FrequencyWords](https://github.com/hermitdave/FrequencyWords) (OpenSubtitles 2018), CC-BY-SA 4.0.

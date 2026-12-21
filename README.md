<div align="center">

<img width="96" alt="오롯" src="site/assets/AppIcon.svg" />

# 오롯

**생각, 오롯이.**

[![Website](https://img.shields.io/badge/Try_Live-cree1116.github.io/orot-141413?style=for-the-badge)](https://cree1116.github.io/orot/)
[![Release](https://img.shields.io/badge/Release-v0.4.0-D64026?style=for-the-badge)](https://github.com/CREE1116/orot/releases/latest)
[![Platform](https://img.shields.io/badge/macOS-Apple_Silicon-1d1d1f?style=for-the-badge&logo=apple&logoColor=white)](#설치)

<b>한국어</b> · <a href="README.en.md">English</a> &nbsp;|&nbsp;
<a href="#동작">동작</a> ·
<a href="#설치">설치</a> ·
<a href="#모델--개인화--업데이트">모델·개인화</a> ·
<a href="#문서">문서</a>

</div>

---

100% 로컬에서 동작하는 macOS 한국어/영문 입력기입니다.  
한/영 전환, 두벌식 오타 교정, 디스코드·일렉트론 한글 깨짐 완화를 한 엔진에서 처리합니다.

## 동작

| 입력 | 결과 | 비고 |
| :--- | :--- | :--- |
| 영문 상태에서 `dkssud` | `안녕` | 자동 한/영 전환 |
| 한영 키 없이 `shiftrk`, `prdmf` | `shift가`, `pr을` | 한영 혼합어 |
| `gotek` (Shift 누락) | `했다` | 두벌식 오타 교정 |
| `n-gram`, `don't`, `foo_bar` | 그대로 유지 | 연결 문장부호(`-` `'` `_`) 토큰 보존 |
| `shift` → `Caps Lock` → `rk` | `shift가` | 직접 치던 단어는 보존하고 다음 키부터 전환 |
| 자동 변환된 단어에서 `Caps Lock` | 원래 언어로 복구 | 오롯이 바꾼 단어만 되돌림 |
| `ㅇㅇ`, `ㅋㅋ` | 그대로 유지 | 초성 약어 보존 |
| 디스코드에서 `안녕` + `Enter` | `안녕` | 경계 동기 확정으로 중복·증발 완화 |

### 키 동작

- **`Caps Lock`**: 짧게 = 한/영 전환(0ms) · `0.5초` 길게 = 대소문자 고정 · 켜진 상태에서 한글 = 쌍자음/쌍모음(`ㅃㅉㄸㄲㅆㅒㅖ`)
- **한글 모드 `` ` ``**: `₩` 대신 `` ` `` 입력 (`Shift`는 그대로 `~`)
- **`⌫`**: 마지막 글자는 자모 단위, 이전 글자는 글자 단위 (`값이` 3회)
- **`ESC`**: 즉시 영문 모드 전환 (설정에서 On/Off)
- **단일 입력 소스**: 시스템 입력 소스를 **오롯** 하나로 고정하고 메뉴바 `한` / `A`로 상태 표시

---

## 설치

### Homebrew (권장)
```sh
brew tap CREE1116/orot https://github.com/CREE1116/orot
brew install --cask orot
```

### DMG
[최신 릴리즈](https://github.com/CREE1116/orot/releases/latest)에서 `OrotIM-0.4.0-macos.dmg`를 받아 `install.command`를 실행하거나 `OrotIM.app`을 `~/Library/Input Methods/`로 복사하세요.

### 소스 빌드
```sh
git clone https://github.com/CREE1116/orot.git
cd orot
./macos/install.sh
```

### 초기 설정
1. **시스템 설정 → 키보드 → 입력 소스 → 편집 → `+`** → **한국어 → 오롯** 추가
2. **「Caps Lock 키로 ABC 입력 소스 전환」** 끄기
3. 메뉴바의 `한` / `A`에서 **오롯 설정…** 열기

> **목록에 오롯이 안 보이면**: `./macos/install.sh`(또는 DMG의 `install.command`) 실행 후 로그아웃·로그인하면 캐시가 갱신됩니다.  
> **디스코드·일렉트론에서 글자가 여전히 깨지면**: 설정의 `일렉트론 1글자 안전 모드`를 켜거나, `diag.tsv 저장`으로 진단 로그를 확보할 수 있습니다. (단, 1글자 안전 모드를 켜면 모델이 단어 전체를 보지 못해 자동 전환·오타 교정 범위가 줄어듭니다.)

---

## 모델 · 개인화 · 업데이트

- **`.orot` 모델 핫스왑**: 새 `model.orot`을 `~/Library/Application Support/orot/model.orot`에 덮어쓰거나 메뉴바 → 설정 → `교체…`로 고르면 재시작 없이 즉시 반영됩니다. 파일 내부 `[META]`의 `name`·`version`으로 식별되며, 파싱 실패 시 기존 모델을 유지합니다.
- **개인화 학습**: 모든 학습 데이터는 `~/Library/Application Support/orot/personal.tsv`에만 로컬 저장됩니다. 자동 변환 단어를 `⌫`로 지우면 원본 키 시퀀스를 기록해 재발을 줄입니다. 메뉴바 **배운 단어 보기…**에서 검색·개별 삭제·초기화할 수 있습니다.
- **자동 업데이트 감지**: 시작 10초 뒤 + 6시간마다 GitHub Releases를 확인합니다. 새 버전이 있으면 메뉴바와 알림으로 알려주며, `model.orot`만 즉시 교체하거나 DMG를 내려받을 수 있습니다.
- **프라이버시**: 입력 내용·학습 단어·진단 로그 모두 외부로 전송되지 않습니다. (업데이트 확인 기능은 GitHub Releases API만 조회하며 설정에서 끌 수 있습니다.)

---

## 문서

- [아키텍처 · 포팅 가이드 (`docs/ARCHITECTURE.md`)](docs/ARCHITECTURE.md) — 크레이트 구조, 키 파이프라인, macOS IMK 트랩, Linux(Fcitx5/IBus)·Windows(TSF) 포팅 기준
- [`.orot` 포맷 · FFI 명세 (`docs/OROT_FORMAT.md`)](docs/OROT_FORMAT.md) — 섹션 스키마, 핫스왑 검증 규칙, `orot.h` API
- [설계 문서 (`docs/DESIGN.md`)](docs/DESIGN.md) · [모델 개요 (`docs/MODEL.md`)](docs/MODEL.md) · [ML 핸드오프 (`docs/ML_HANDOFF.md`)](docs/ML_HANDOFF.md) · [서체 핸드오프 (`docs/FONT_HANDOFF.md`)](docs/FONT_HANDOFF.md)

**데이터 출처**: `ark/data` 단어 빈도 목록은 [hermitdave/FrequencyWords](https://github.com/hermitdave/FrequencyWords) (OpenSubtitles 2018, CC-BY-SA 4.0).

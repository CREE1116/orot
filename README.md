<div align="center">

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/assets/banner-dark.png" />
  <source media="(prefers-color-scheme: light)" srcset="docs/assets/banner-light.png" />
  <img alt="오롯 (Orot) — 생각, 오롯이." src="docs/assets/banner-light.png" width="100%" />
</picture>

<br />

[![Try Live](https://img.shields.io/badge/Try_Live-cree1116.github.io/orot-141413?style=for-the-badge)](https://cree1116.github.io/orot/)
[![Release](https://img.shields.io/badge/Release-v0.6.4-D64026?style=for-the-badge)](https://github.com/CREE1116/orot/releases/latest)
[![Platforms](https://img.shields.io/badge/macOS_·_Windows-Linux_(예정)-242422?style=for-the-badge)](#지원-플랫폼)
[![Typeface](https://img.shields.io/badge/Orot_Typeface-SIL_OFL_1.1-575652?style=for-the-badge)](https://cree1116.github.io/orot/font.html)

<b>한국어</b> · <a href="README.en.md">English</a> &nbsp;|&nbsp;
<a href="#한눈에-보기">시연</a> ·
<a href="#지원-플랫폼">지원 플랫폼</a> ·
<a href="#설치">설치</a> ·
<a href="#모델--개인화--프라이버시">모델·개인화</a> ·
<a href="#오롯-서체">서체</a> ·
<a href="#문서">문서</a>

</div>

---

> **생각, 오롯이.**  
> **오롯이** *[부사]* 모자람이 없이 온전하게.  
> 하나의 Rust 코어(`orot-core` · `orot-ml`) 위에서 **macOS · Windows**를 지원하는 100% 로컬 입력기이며, **Linux**도 같은 엔진으로 준비 중입니다.

<br />

## 한눈에 보기

<p align="center">
  <img src="docs/assets/demo.gif" alt="오롯 동작 시연 — 한/영 자동 전환, 두벌식 오타 교정, 한영 혼합어" width="840" />
</p>

<p align="center">
  <sub>브라우저에서 실제 Rust → WebAssembly 엔진을 바로 쳐볼 수 있습니다 → <a href="https://cree1116.github.io/orot/"><b>cree1116.github.io/orot</b></a></sub>
</p>

### 핵심 동작 (전 플랫폼 공통)

확신이 설 때만 조용히 고치고, 애매한 문장은 끝내 건드리지 않습니다.

| 입력 | 결과 | 동작 |
| :--- | :--- | :--- |
| 영문 상태에서 `todrkr`, `dkssud` | `생각`, `안녕` | 자동 한/영 전환 |
| 한영 키 없이 `prdmf`, `githubdptj` | `pr을`, `github에서` | 영어 + 한국어 조사 혼합어 |
| `dltdjtdj` (Shift 누락), `todrkrogqhk` (도치) | `있었어`, `생각해봐` | 두벌식 물리 타이밍 오타 교정 |
| `n-gram`, `don't`, `foo_bar`, URL | 그대로 유지 | 식별자·연결 문장부호·URL 보존 |
| `ㅋㅋ`, `ㅇㅇ`, `ㄹㅇ` | 그대로 유지 | 초성 채팅체 보존 |
| 자동 변환 직후 `⌫` 또는 한/영 키 | 원래대로 복구 + 예외 학습 | 되돌린 단어는 다음부터 건드리지 않음 |

### 정확도

| 부문 (%) | Orot 0.6.4 | Orot 0.6.3 | Araso (오타 켬) | Amu |
| :--- | :---: | :---: | :---: | :---: |
| 한/영 전환 | 99.1 | 97.9 | **99.7** | 96.8 |
| 한영 혼합어 | **97.1** | 88.9 | 69.0 | 68.5 |
| 오타 교정 | **67.0** | 47.6 | 20.3 | 0.0 |
| 코드·식별자 | **99.3** | 59.3 | 77.5 | 78.3 |
| 정상 입력 보존 | **99.9** | 99.2 | 99.5 | 92.8 |

학습에 쓰지 않은 글 30,644건 기준입니다. 단순 한/영 전환은 Araso가 조금 더 정확합니다. 조건과 전체 표는 [벤치마크 문서](docs/BENCHMARK.md)에 있습니다.

---

## 실제 화면 & 사용감

<p align="center">
  <img src="docs/assets/ui-showcase.png" alt="오롯 UI — macOS 설정, Windows TSF 입력기, 로컬 예외 단어 개인화" width="860" />
</p>

## 지원 플랫폼

오롯은 Pure-std Rust 코어와 단일 `.orot` 모델을 공유하는 **크로스 플랫폼 입력기**입니다.

| 플랫폼 | 상태 | 네이티브 셸 | 설치 방식 | 비고 |
| :--- | :---: | :--- | :--- | :--- |
| **macOS** | ✅ 지원 | InputMethodKit (`OrotIM.app`) | Homebrew Cask / DMG / 소스 빌드 | 단일 입력 소스, 메뉴바 `한`/`A`, 키 디테일, 일렉트론 깨짐 완화 |
| **Windows** | ✅ 지원 | TSF (`orot_tsf.dll` + `orot-daemon`) | 설치 파일 (`.exe`) / 수동 ZIP | `Win + Space` 전환, 로그인 시 데몬 자동 시작 |
| **Linux** | 🧪 시험판 | Fcitx5 애드온 | 소스 빌드 (`.deb`) | Wayland · X11, [설치 안내](linux/README.md) |

---

## 설치

### macOS

#### Homebrew (권장)
```sh
brew tap CREE1116/orot https://github.com/CREE1116/orot
brew install --cask orot
```

#### DMG / 소스 빌드
- **DMG**: [최신 릴리즈](https://github.com/CREE1116/orot/releases/latest)에서 `OrotIM-0.6.4-macos.dmg`를 받아 `install.command`를 실행하거나 `OrotIM.app`을 `~/Library/Input Methods/`로 복사합니다.
- **소스 빌드**:
  ```sh
  git clone https://github.com/CREE1116/orot.git && cd orot
  ./macos/install.sh
  ```

#### 초기 설정 (macOS)
1. **시스템 설정 → 키보드 → 입력 소스 → 편집 → `+`** → **한국어 → 오롯** 추가
2. **「Caps Lock 키로 ABC 입력 소스 전환」** 끄기
3. 메뉴바의 `한` / `A`에서 **오롯 설정…** 열기

<details>
<summary><b>macOS 전용 키 디테일 &amp; 트러블슈팅</b></summary>

- **`Caps Lock`**: 짧게 = 한/영 전환(0ms) · `0.5초` 길게 = 대소문자 고정 · 켜진 상태에서 한글 = 쌍자음/쌍모음(`ㅃㅉㄸㄲㅆㅒㅖ`)
- **한글 모드 `` ` ``**: `₩` 대신 `` ` `` 입력 (`Shift`는 그대로 `~`)
- **`⌫`**: 마지막 글자는 자모 단위, 이전 글자는 글자 단위
- **`ESC`**: 즉시 영문 모드 전환 (Vim/IDE용, 설정에서 On/Off)
- **일렉트론 끝 글자 깨짐 완화**: 디스코드·슬랙·노션에서 조합을 동기 확정해 끝 글자 중복·자음 분리를 완화합니다. (필요 시 설정에서 `일렉트론 1글자 안전 모드` 사용 가능)
- **입력 소스 목록에 안 보이면**: 설치 후 로그아웃·로그인하면 시스템 캐시가 갱신됩니다.

</details>

---

### Windows

#### 설치 파일 (권장)
1. [최신 릴리즈](https://github.com/CREE1116/orot/releases/latest)에서 **`OrotIM-0.6.4-windows-x64-setup.exe`**를 내려받아 실행합니다.  
   *(TSF 입력기 등록과 `orot-daemon` 백그라운드 자동 시작이 함께 설정됩니다.)*
2. 작업 표시줄 언어 표시기 또는 **`Win + Space`**로 **`오롯 (Orot)`**을 선택합니다.
3. 설정은 시작 메뉴의 **오롯 설정**이나 트레이의 오롯 아이콘을 클릭하면 열립니다. 배운 단어와 예외 앱도 여기서 관리합니다. 트레이 아이콘이 안 보이면 `^`(숨겨진 아이콘)를 눌러 보세요.

#### 수동 ZIP 설치
[최신 릴리즈](https://github.com/CREE1116/orot/releases/latest)의 `OrotIM-*-windows-x64.zip` 압축을 푼 뒤 `install.bat`을 **관리자 권한으로 실행**합니다. 제거는 `uninstall.bat`을 실행하세요.

---

### Linux (시험판)

Fcitx5 애드온을 소스에서 빌드해 설치합니다. 방법은 [linux/README.md](linux/README.md)를 참고하세요. 설정에서 **오롯 하나만** 등록해야 한/영 키가 제대로 동작합니다.

---

## 모델 · 개인화 · 프라이버시

- **`.orot` 모델 핫스왑**: 앱을 다시 설치하지 않아도 새 `model.orot` 파일만 교체하면 어휘와 가중치가 반영됩니다.
  - macOS: `~/Library/Application Support/orot/model.orot` (또는 메뉴바 → 설정 → `교체…`). 다시 켤 때는 앱에 든 모델과 비교해 새 버전을 씁니다
  - Windows: `%ProgramFiles%\Orot\model.orot`
- **로컬 개인화 학습**: 자동 변환을 `⌫`나 한/영 키로 되돌리면 원본 키 시퀀스를 로컬(`personal.tsv`)에 기록해 같은 오탐을 반복하지 않습니다.
- **프라이버시 (0 byte)**: 입력 내용, 학습 단어, 진단 로그는 어떤 경우에도 외부로 전송되지 않습니다. (macOS 자동 업데이트 확인은 GitHub Releases API만 조회하며 설정에서 끌 수 있습니다.)

---

## 오롯 서체

타자기처럼 활자가 늘 같은 자리에 찍히는 규칙으로 만든 한글 서체 **오롯세벌**(3벌식)과 **오롯네벌**(4벌식)을 **SIL OFL 1.1**로 함께 공개합니다. 명조(Serif), 슬래브(Slab), 송명(Song), 고딕(Sans)마다 기본, 볼드, 기울임, 볼드 기울임이 있고, 직접 그린 직결 고딕 **Orot Direct**도 있습니다. 한글 11,172자를 모두 담은 웹폰트 하나가 24~42 KB입니다.

👉 [오롯 서체 시편 & 다운로드 (`cree1116.github.io/orot/font.html`)](https://cree1116.github.io/orot/font.html)

---

## 문서

- [아키텍처 · 포팅 가이드 (`docs/ARCHITECTURE.md`)](docs/ARCHITECTURE.md) — 크레이트 구조, 키 파이프라인, macOS IMK · Windows TSF · Linux(IBus/Fcitx5) 포팅 기준
- [`.orot` 포맷 · FFI 명세 (`docs/OROT_FORMAT.md`)](docs/OROT_FORMAT.md) — 섹션 스키마, 핫스왑 검증 규칙, `orot.h` API
- [설계 문서 (`docs/DESIGN.md`)](docs/DESIGN.md) · [모델 개요 (`docs/MODEL.md`)](docs/MODEL.md) · [ML 핸드오프 (`docs/ML_HANDOFF.md`)](docs/ML_HANDOFF.md) · [서체 핸드오프 (`docs/FONT_HANDOFF.md`)](docs/FONT_HANDOFF.md)

<sub>**데이터 출처**: `ark/data` 단어 빈도 목록은 [hermitdave/FrequencyWords](https://github.com/hermitdave/FrequencyWords) (OpenSubtitles 2018, CC-BY-SA 4.0)를 기반으로 합니다.</sub>

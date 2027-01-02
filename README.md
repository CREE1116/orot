<div align="center">

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/assets/banner-dark.png" />
  <source media="(prefers-color-scheme: light)" srcset="docs/assets/banner-light.png" />
  <img alt="오롯 (Orot) — 생각, 오롯이." src="docs/assets/banner-light.png" width="100%" />
</picture>

<br />

[![Try Live](https://img.shields.io/badge/Try_Live-cree1116.github.io/orot-141413?style=for-the-badge)](https://cree1116.github.io/orot/)
[![Release](https://img.shields.io/badge/Release-v0.9.0-D64026?style=for-the-badge)](https://github.com/CREE1116/orot/releases/latest)
[![Platforms](https://img.shields.io/badge/macOS_·_Windows-Linux_(시험판)-242422?style=for-the-badge)](#지원-플랫폼)
[![Typeface](https://img.shields.io/badge/Orot_Typeface-SIL_OFL_1.1-575652?style=for-the-badge)](https://cree1116.github.io/orot-fonts/)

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
> 하나의 Rust 코어(`orot-core` · `orot-ml`) 위에서 **macOS · Windows**를 지원하는 100% 로컬 입력기이며, **Linux**는 시험판입니다.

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
| 영문 상태에서 `todrkr`, `dkssudgktpdy` | `생각`, `안녕하세요` | 4~5타 실시간 스트리밍 한/영 전환 (깜빡임 `0.00%`) |
| 한영 키 없이 `prdmf`, `Rustdptj` | `pr을`, `Rust에서` | 영어 + 한국어 조사 혼합어 |
| `dltdjtdj` (Shift 누락), `todrkrogqhk` (도치), `감ㅅ합니다`·`안녀하세요` (키 누락), `안ㄴ ㅕㅇ` (조기 스페이스), `keybaord` (영문 도치) | `있었어`, `생각해봐`, `감사합니다`·`안녕하세요`, `안녕`, `keyboard` | 두벌식·영문 5종 물리 오타 및 깨진 자모 교정 |
| `n-gram`, `don't`, `foo_bar`, URL | 그대로 유지 | 식별자·연결 문장부호·URL 보존 |
| `ㅋㅋ`, `ㅇㅇ`, `ㄹㅇ` | 그대로 유지 | 초성 채팅체 보존 |
| 세벌식 390·최종 / 영문 Colemak·Dvorak / 일본어·중국어 `.opack` | 자판별 변환·다국어 지원 | 설정에서 언어팩과 자판을 고르면 제로카피 `mmap`으로 로드 |
| `학교` 다음 한자 키 (맥은 `⌥Return`) | `學校`, `🏫` … | 조합 중인 글자나 선택한 글자를 한자·기호·이모지로, 또는 한/영을 다시 바꿈 (`ㅗ디ㅣㅐ` → `hello`) |
| 자동 변환 직후 `⌫` 또는 한/영 키 | 원래대로 복구 + 예외 학습 | 되돌린 단어는 다음부터 건드리지 않음 |

### 정확도

| 부문 (%) | **Orot 0.9.0** (`PureGraph`, 4팩) | Orot 0.7.0 (`Bayes-MBR`, 2팩) | Araso (`5cee732`, fixSlips) | Araso (`5cee732`, 기본) |
| :--- | :---: | :---: | :---: | :---: |
| 낱말 전환 (`switch`) | 98.7 | 99.1 | **99.6** | **99.6** |
| 한영 혼합 (`mixed`) | 96.1 | **97.5** | 75.8 | 76.4 |
| 오타 교정 (`typo`) | **79.5** | 78.2 | 32.7 | 0.0 |
| 코드·식별자 (`code`) | 99.4 | **99.5** | 92.4 | 92.4 |
| 어려운 입력 (`hard`) | 95.6 | **96.7** | 78.2 | 70.3 |
| 정상 입력 보존 (`guard`) | 99.5 | **99.7** | 99.3 | 99.4 |
| **8개 부문 평균 (`TrackMean`)** | 96.0 | **96.3** | 84.7 | 79.7 |
| **추론 지연시간** | **16.0 µs/w** | 56.5 µs/w | 822.2 µs/w | 517.7 µs/w |

학습에 쓰지 않은 봉인 셋 `x4`(30,644건) 동일 조건 실측 기준입니다. **v0.9.0**부터는 33개 피처 가중치를 걷어낸 **순수 3-계층 그래프 엔진(`PureGraph`: KL-50% 5-gram + 압축 De Bruijn `UnitigGraph` + 64비트 정렬 해시 `BridgeGraph`, 해시맵 0개)**과 코퍼스 실측 공백 전이확률로 동작하며, 4개 언어팩(`ko/en/ja/zh`) 활성 기준 `x4 TrackMean 96.0%` (`CleanFP 0.25%`), 블라인드 `x3, x5` `95.6%` (`CleanFP 0.37%`), 추론 속도 **`16.0 µs/w`**(기존 대비 3.5~4.5배 빠름)를 기록합니다. 상세 표는 [통합 벤치마크](docs/BENCHMARK_BAYES_MBR.md)와 [이전 벤치마크](docs/BENCHMARK.md)에 있습니다.

---

## 실제 화면 & 사용감

<p align="center">
  <img src="docs/assets/ui-showcase.png" alt="오롯 UI — macOS 설정, Windows TSF 입력기, 로컬 예외 단어 개인화" width="860" />
</p>

## 지원 플랫폼

오롯은 Pure-std Rust 코어와 단일 `.orot` 모델을 공유하는 **크로스 플랫폼 입력기**입니다.

| 플랫폼 | 상태 | 네이티브 셸 | 설치 방식 | 비고 |
| :--- | :---: | :--- | :--- | :--- |
| **macOS** | ✅ 지원 | InputMethodKit (`OrotIM.app`) | Homebrew Cask / DMG / 소스 빌드 | macOS 13 이상, Apple 실리콘·인텔. 단일 입력 소스, 메뉴바 `한`/`A`, 키 디테일, 일렉트론 깨짐 완화 |
| **Windows** | ✅ 지원 | TSF (`orot_tsf.dll` + `orot-daemon`) | 설치 파일 (`.exe`) | x64·ARM64(시험판). `Win + Space` 전환, 로그인 시 데몬 자동 시작 |
| **Linux** | 🧪 시험판 | Fcitx5 애드온 | `.deb` | Wayland · X11, [설치 안내](linux/README.md) |

---

## 설치

### macOS

#### Homebrew (권장)
```sh
brew tap CREE1116/orot https://github.com/CREE1116/orot
brew install --cask orot
```

#### DMG / 소스 빌드
- **DMG**: [최신 릴리즈](https://github.com/CREE1116/orot/releases/latest)에서 `OrotIM-0.9.0-macos.dmg`를 받아 열고 `OrotIM`을 두 번 클릭하면 설치됩니다. 이후로는 메뉴바 → 업데이트 확인…에서 바로 업데이트됩니다.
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
- **`⌥Return`**: 조합 중이거나 글자를 선택했을 때 한자·기호·이모지 후보를 엽니다. 그 밖에는 앱이 그대로 받습니다 (설정에서 On/Off)
- **`ESC`**: 즉시 영문 모드 전환 (Vim/IDE용, 설정에서 On/Off)
- **일렉트론 끝 글자 깨짐 완화**: 디스코드·슬랙·노션에서 조합을 동기 확정해 끝 글자 중복·자음 분리를 완화합니다. (필요 시 설정에서 `일렉트론 1글자 안전 모드` 사용 가능)
- **입력 소스 목록에 안 보이면**: 설치 후 로그아웃·로그인하면 시스템 캐시가 갱신됩니다.

</details>

---

### Windows

#### 설치 파일 (권장)
1. [최신 릴리즈](https://github.com/CREE1116/orot/releases/latest)에서 **`OrotIM-0.9.0-windows-x64-setup.exe`**를 내려받아 실행합니다.  
   *(TSF 입력기 등록과 `orot-daemon` 백그라운드 자동 시작이 함께 설정됩니다.)*
2. 작업 표시줄 언어 표시기 또는 **`Win + Space`**로 **`오롯 (Orot)`**을 선택합니다.
3. 설정은 시작 메뉴의 **오롯 설정**이나 트레이의 오롯 아이콘을 클릭하면 열립니다. 배운 단어와 예외 앱도 여기서 관리합니다. 트레이 아이콘이 안 보이면 `^`(숨겨진 아이콘)를 눌러 보세요.

새 버전이 나오면 알림이 뜨고, 설정 창의 버튼으로 바로 설치할 수 있습니다.

---

### Linux (시험판)

Ubuntu 24.04, Debian 13용 Fcitx5 패키지입니다. [최신 릴리즈](https://github.com/CREE1116/orot/releases/latest)에서 `fcitx5-orot_0.9.0_amd64.deb`(ARM은 `arm64`)를 받아 설치합니다.

```sh
sudo apt install ./fcitx5-orot_0.9.0_amd64.deb
fcitx5 -r -d
```

소스 빌드와 사용법은 [linux/README.md](linux/README.md)에 있습니다. 설정에서 **오롯 하나만** 등록해야 한/영 키가 제대로 동작합니다.

---

## 모델 · 개인화 · 프라이버시

- **`.orot` 모델 핫스왑**: 앱을 다시 설치하지 않아도 새 `model.orot` 파일만 교체하면 어휘와 가중치가 반영됩니다.
  - macOS: `~/Library/Application Support/orot/model.orot` (또는 메뉴바 → 설정 → 일반 → 모델 파일). 두 플랫폼 모두 다시 켤 때 앱에 든 모델과 비교해 새 버전을 씁니다
  - Windows: `%APPDATA%\Orot\model.orot`
- **작고 빠른 모델 파일**: 값을 비트 단위로 줄이고 되풀이하는 앞부분을 한 번만 적은 6.6 MB 파일을 `mmap`으로 바로 읽습니다. 자세한 구조는 [포맷 문서](docs/OROT_FORMAT.md)에 있습니다.
- **자주 쓰는 말 배우기**: 두 번 이상 쓴 이름이나 용어를 기억해 변환과 오타 교정에 씁니다. 바로 지운 말은 배우지 않고, 오래 안 쓴 말은 잊습니다. 터미널에서 친 말은 배우지 않습니다. macOS와 Windows에서는 목록을 보고 지울 수 있고, 모든 플랫폼에서 설정으로 끌 수 있습니다.
- **단어·상용구 직접 넣기**: 단어를 넣으면 바로 알아보고, 풀어 쓸 글을 함께 적으면 상용구가 됩니다 (`ㅈㅅ` → `죄송합니다`). 수동 모드에서는 한글 줄임말만 풀립니다.
- **내보내기·가져오기**: 배운 말, 상용구, 설정을 파일 하나로 옮깁니다. macOS와 Windows가 같은 파일을 씁니다. Linux는 [파일을 직접 둡니다](linux/README.md#단어와-상용구-직접-넣기).
- **되돌린 말 기억**: 자동 변환을 `⌫`나 한/영 키로 되돌리면 원본 키 시퀀스를 로컬(`personal.tsv`)에 기록해 같은 오탐을 반복하지 않습니다.
- **프라이버시 (0 byte)**: 입력 내용, 학습 단어, 진단 로그는 어떤 경우에도 외부로 전송되지 않습니다. (업데이트 확인은 GitHub Releases만 조회합니다. macOS에서는 설정에서 끌 수 있고, Windows에서는 로그인할 때 한 번 확인합니다.)

---

## 오롯 서체

타자기처럼 활자가 늘 같은 자리에 찍히는 규칙으로 만든 한글 서체 **오롯세벌**(3벌식)과 **오롯네벌**(4벌식)을 **SIL OFL 1.1**로 함께 공개합니다. 명조(Serif), 슬래브(Slab), 송명(Song), 고딕(Sans)마다 기본, 볼드, 기울임, 볼드 기울임이 있고, 칠 때마다 잉크가 번졌다 말라 가고 활자가 흔들리기도 하는 **잉크 서체**와 직접 그린 직결 고딕 **Orot Direct**도 있습니다. 한글 11,172자를 모두 담은 웹폰트 하나가 24~42 KB입니다.

👉 [오롯 서체 시편 & 다운로드 (`cree1116.github.io/orot-fonts`)](https://cree1116.github.io/orot-fonts/)

---

## 문서

- [아키텍처 · 포팅 가이드 (`docs/ARCHITECTURE.md`)](docs/ARCHITECTURE.md) — 크레이트 구조, 키 파이프라인, macOS IMK · Windows TSF · Linux(Fcitx5) 포팅 기준
- [`.orot` 포맷 · FFI 명세 (`docs/OROT_FORMAT.md`)](docs/OROT_FORMAT.md) — 압축과 배치, 섹션, 모델 교체 규칙, `orot.h` API
- [ML 구조 (`docs/ML_ARCHITECTURE.md`)](docs/ML_ARCHITECTURE.md) · [벤치마크 (`docs/BENCHMARK.md`)](docs/BENCHMARK.md) · [ML 작업 기록 (`docs/ML_WORKLOG.md`)](docs/ML_WORKLOG.md)
- 지난 기록: [첫 설계 (`docs/DESIGN.md`)](docs/DESIGN.md) · [옛 모델 (`docs/MODEL.md`)](docs/MODEL.md)

<sub>**데이터 출처**: `ark/data` 단어 빈도 목록은 [hermitdave/FrequencyWords](https://github.com/hermitdave/FrequencyWords) (OpenSubtitles 2018, CC-BY-SA 4.0)를 기반으로 합니다. 한자 사전은 [libhangul](https://github.com/libhangul/libhangul)의 `hanja.txt`(BSD-3-Clause, Choe Hwanjin)이며, 라이선스 전문은 [`hanja.tsv`](crates/orot-advisor/data/hanja.tsv) 앞부분에 있습니다.</sub>

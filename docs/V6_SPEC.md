# 오롯(Orot) v6 확정 스펙

> **지난 기록입니다.** 0.6.3까지 쓴 2단 디코더(v6)의 스펙입니다. 0.6.4부터는 두 단계를 하나로 합쳤습니다. 지금 구조는 [ML_ARCHITECTURE.md](ML_ARCHITECTURE.md), 모델 파일은 [OROT_FORMAT.md](OROT_FORMAT.md)를 보세요.

> 기준일: 2026-12-22  
> 목표: **한·영 자동 전환**과 **두벌식 타이밍 오타 수정**만 100% 결정론적·초저지연으로 해결하는 크로스 플랫폼(macOS / Windows / Linux / WASM) 입력기 코어.

---

## 1. 문제 정의와 범위

### 우리가 푸는 문제 (딱 두 가지)
1. **문제 A — 한·영 자동 전환 (언어 구간 분할)**:
   - 키 시퀀스(공백 포함) 위에서 어느 구간이 한국어이고 어느 구간이 영어인지 경계를 찾는다.
   - 모드 착각(`dkssud`), 영문+조사(`prdmf`), 영문+일반한글(`github가서`), 한글+영문(`이거git`), 3구간(`API를commit`), 짧은 2키 감탄사(`dh→오`, `dk→아`)를 **단일 분할 문제**로 통합한다.
2. **문제 B — 순수 두벌식 타이밍 오타 3종 (`pure3`)**:
   - 사용자가 **실제로 누른 키**에서 두벌식 물리·조합 구조 때문에 생기는 타이밍 실수만 고친다.
     1. **Shift 누락·과잉** (`출근햇지→출근했지`, `잇었어→있었어`)
     2. **인접 순서 바뀜(양손/한손 도치)** (`생가갷봐→생각해봐`, `자릇겠습니당→잘쓰겠습니당`)
     3. **중복키·반복 삭제** (`출근햇ㅆ지→출근했지`, `ㄱ꽃기는→꽃기는`, `믿은게게→믿은게`) + **깨진 스페이스 병합** (`하짐 ㅏㄴ→하지만`)

### 명시적 범위 밖 (과감히 버리는 것)
- **빠진 키 삽입(생성)**: 안 누른 키를 상상해 끼워 넣지 않는다. (오교정·환각 원천 차단)
- **물리 인접 키 치환**: 정상 신조어·고유명사(`호린이`, `스켈레톤`, `스트롱홀드`) 오탐의 주범이므로 폐기한다.
- **`SymSpellIndex` / 1-Delete 역색인**: `pure3`에서는 필요 없다. (Peak RSS 대폭 절감, 로딩 고속화)
- **맞춤법·문맥 어휘 교정**(`ㅐ/ㅔ` 혼동, 정상 단어 간 교체 `이번→이건`).

---

## 2. 입력기 동작 계약 (OS 공통: macOS IMK / Windows TSF / Linux Fcitx5)

### 2.1 조합·확정과 창(Window)
- **어절 단위 확정(기본)**: 공백·문장부호·엔터·탭에서 현재 preedit을 앱에 원자적 확정한다. (다어절 preedit 미사용)
- **창(Window) 버퍼**: 확정 여부와 무관하게 엔진은 마지막 고정점(Anchor) 이후의 최근 키열(최대 **40키**)을 창 버퍼에 유지한다.
- **출력 액션 2계층 분리**:
  - `ReplacePreedit { text, mode }`: 현재 조합 중인 꼬리(`preedit_start..`)만 교체. **모든 앱(Electron·Terminal 포함) 100% 안전.**
  - `ReplaceWindow { expect_committed, text, mode }`: 커서 앞 텍스트를 실제로 읽어 `expect_committed`와 **1글자도 틀리지 않고 같을 때만** 확정 구간까지 교체. 검증 불가 앱은 fail-closed로 자동 비활성화.

### 2.2 고정점(Anchor) & 사용자 개입 규칙
- **Anchor (창 리셋)**: `Enter`, `Tab`, `Esc`, 방향키·Home/End·PageUp/Down, 마우스 클릭, 포커스 전환, `Cmd/Ctrl/Alt` 단축키.
- **수동 한·영 키 (Hard Boundary)**:
  - 방금 자동 변환된 preedit에서 누름 → 자동 변환 취소 + 해당 구간 잠금(`locked`, 재변환 금지).
  - 일반 입력 중 누름 → 앞부분 확정 + 해당 위치에 하드 경계 기록(모델이 뒤집지 못함).
- **백스페이스(`⌫`)**:
  - preedit 안에서의 `⌫`는 창 버퍼에서도 키를 제거.
  - 이미 확정된 영역으로 `⌫`가 넘어가면 창을 즉시 리셋(유령 문맥 방지).
- **구문 패스스루**: `/`, `@`, `#`, `:`, `-`, `.` 직후 영문 토큰과 앱별 즉시통과 설정 시 모델 미호출.

### 2.3 모델이 사용할 수 있는 정보 (OS 공통 인터페이스)
| 구분 | 필드 | 설명 |
|---|---|---|
| **항상 있음 (필수)** | `window_keys` | Anchor 이후 물리 키열 (`a-z`, `Shift`, `Space`, `-`/`'`/`_`, `dt_ms`) |
| | `key_modes` | 각 키 입력 시점의 입력기 모드 (`KO`/`EN`) |
| | `preedit_start` | 창 내 미확정 꼬리 시작 인덱스 |
| | `hard_boundaries` | 수동 한영키 위치 + 지정 모드 |
| | `locked_ranges` | 사용자가 취소해 잠근 구간 |
| **앱에 따라 있음 (선택)** | `left_context` | Anchor 직후 커서 앞 텍스트 스냅샷(최대 64자). 없어도 정상 동작 |
| | `can_replace_committed` | 확정 텍스트 검증·교체 가능 여부 (Electron/Terminal=`false`) |
| | `app_profile` | `Normal` / `Terminal` / `Electron` |
| **가정 금지** | `prev_words` 누적 상태, 커서 뒤 텍스트, Anchor 이전 키열 | 폐기 |

---

## 3. 2단 디코더 아키텍처 (`crates/orot-ml`)

A(언어 분할)와 B(두벌식 오타)의 상호 간섭(`prdmf`가 `게을` 오타에 잡아먹히는 현상)을 원천 차단하기 위해 **2단 파이프라인**으로 분리한다.

### Stage 1: 창 위 언어 분할 + 깨진 스페이스 병합 (문제 A)
1. **깨진 스페이스 병합**: 공백 뒤 토큰에 `broken_jamo`가 있고(단, 순수 감탄 슬랭 `ㅋㅋ/ㅎㅎ/ㅠㅠ/ㅜㅜ` 제외), 앞뒤를 합쳤을 때 조합 위반이 0이 되며 사전/형태소에 등재된 한글이면 병합한다(`하짐 ㅏㄴ → 하지만`).
2. **창 위 빔 Viterbi (`beam = 40`)**:
   - 각 `LangPack`은 자기 단일 언어 문장만으로 학습한 **공백·외래 자리표시 `#`(`<X>`) 포함 키 5-gram (Witten-Bell)**을 사용한다. (한영 혼합 학습 데이터 0건, 랭팩 독립성 100% 유지)
   - 토큰 경계(공백·언어 전환·끝)에서 추가 점수:
     - `KO`: 초성 슬랭(`choseong_slang`), `broken_jamo` 페널티(`-5.5 × viols`), 빈도 비례 어휘 보너스(`2.0~3.6`), 형태소/조사 보너스.
     - `EN`: 1글자 소문자 무공백 전환 차단(`-14.0`, 단독 `a`/`i`만 허용), 대소문자 정합성, 빈도 비례 어휘 보너스(`2.0~4.2`), 대문자 약어 보너스.
   - 모드 관측 항(`mode_bias = +0.20/key`) + Keep 대비 이진 사후확률 `p_vs_keep >= tau_switch (0.70)`.

### Stage 2: 순수 두벌식 타이밍 오타 교정 (`pure3`, 문제 B)
1. **대상**: Stage 1이 `KO`로 판정한 토큰 중 `broken_jamo > 0`이거나 `ko_vocab`에 없는 OOV 토큰만 (사전에 있는 정상 단어·감탄 슬랭·문장 끝 단독 `ㅠ/ㅜ/ㅋ/ㅎ`이 붙은 정상어는 즉시 보호).
2. **후보 생성 (SymSpell 0)**:
   - 1-edit: 유효 Shift 쌍(`QWERTOP↔qwertop`), 중복키 삭제(대소문자 무관 연속 반복, `ㅋㅋ/ㅎㅎ/ㅠㅠ` 보호), 끝 2키 음절 반복, 인접 전치(양손/한손).
   - 2-edit: Shift/중복삭제/조합위반 감소 시드(최대 12개)에서 1회 추가 확장(결과가 사전/형태소 등재어일 때만).
3. **7피처 Softmax CRF**:
   - 피처: `[lm_logp, broken_jamo, ed_shift, ed_trans_cross, ed_trans_same, ed_del_dtap, is_keep]`
   - 학습: AI Hub `train.jsonl`의 **범위 내 오타 = 교정**, **범위 밖 오타 = Keep**, 정상 OOV = Keep으로 학습하며 **모든 편집 가중치 `≤ -0.3`** 물리 제약 적용.
   - 결정 규칙: `top_prob >= 0.50` AND `P(top | top or Keep) >= tau_typo` (`dev` 보호셋으로 자동 피팅, 기본 `0.75`).

---

## 4. `.orot` v2 모델 포맷 (`format = orot/2`)

기존 `orot/1`의 텍스트 섹션 구조를 유지하되 v6에 필요한 섹션만 깔끔하게 둔다:
- `[META]`: `format=orot/2`, `name`, `version`, `tau_switch`, `tau_typo`, `beta`, `mode_bias`
- `[WEIGHTS_S2]`: 7개 Stage 2 CRF 가중치
- `[KO_KEY5]`, `[EN_KEY5]`: 공백(`_`)·`#` 포함 키 1~5-gram 카운트 (Witten-Bell 자동 집계)
- `[SYLL_UNI]`, `[SYLL_BI]`, `[SYLL_TRI]`: 한글 음절 3-gram 카운트
- `[KO_WORD]`, `[EN_WORD]`, `[KO_SUFFIX]`, `[CHOSEONG]`
- **제거됨**: `[WORD_BI]`, `[BOUND_BI]`, `[OP_LOGP]`, `[ADJ_SUB]`, 18피처 `[WEIGHTS]`, `SymSpellIndex` 런타임 빌드.

---

## 5. 크로스 플랫폼 (Windows TSF) 셸 매핑 기준

코어(`orot-core`, `orot-ml`, `orot-ffi`)는 외부 크레이트 없는 pure-std Rust로 OS 독립이며, 플랫폼 셸은 아래 4개 동작만 구현하면 된다.

| 동작 | macOS (`InputMethodKit`) | Windows (`TSF COM DLL`, `crates/orot-tsf`) |
|---|---|---|
| 키 가로채기 | `IMKInputController.handle(_:client:)` | `ITfKeyEventSink::OnTestKeyDown` / `OnKeyDown` |
| 한·영 키 | `Caps Lock → F19` (+ `CGEventTap`) | `VK_HANGUL` / `VK_KANA` (선택: Caps Lock 후킹) |
| 조합/확정 | `setMarkedText` / `insertText` | `ITfContext::StartComposition` / `ITfRange::SetText` / `EndComposition` |
| 왼쪽 문맥(`left_context`) | `attributedSubstring(from:)` | `ITfContext::GetSelection` + `ShiftStart(-64)` + `GetText` |
| 소급 교체(`ReplaceWindow`) | 네이티브 앱 한정 opt-in | `ITfRange::ShiftStart(-n)` 텍스트 일치 검증 후 `SetText` (fail-closed) |
| 모델/개인화 경로 | `~/Library/Application Support/orot/` | `%APPDATA%\orot\` |

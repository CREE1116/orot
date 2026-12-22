# 오롯 (Orot) 설계

> **지난 기록입니다.** 처음 세운 목표와 원칙입니다. 원칙은 그대로지만 모델 설명은 옛것입니다. 지금 구조는 [ML_ARCHITECTURE.md](ML_ARCHITECTURE.md), 모델 파일은 [OROT_FORMAT.md](OROT_FORMAT.md)를 보세요.

한/영 전환, 두벌식 오타, 일렉트론 한글 깨짐을 한 번에 푸는 입력기. 생각을 오롯이 한 흐름으로.

## 1. 세 가지 핵심 목표

1. **두벌식 빈발 오타 완화** — Shift 누락/지연(`햇다→했다`), 자모 순서 뒤바뀜, 인접 키 등 두벌식에서 자주 나는 오타를 줄인다.
2. **디스코드·일렉트론 한글 깨짐 완화** — 일렉트론/Chromium 편집기(Slate, ProseMirror 등)에서 한글이 뭉개지거나 지워지고 자소가 분해되는 문제를 입력기 레벨에서 줄인다.
3. **자연스러운 한/영 전환** — 한/영을 의식하지 않고 쳐도 알아서 맞게 나온다 (`shift가`, `so help`, `ㅇㅇ` 포함). 한영 키는 매번 누르는 키가 아니라 틀렸을 때 고치는 도구다.

## 2. 공통 원칙

- **맞게 친 걸 망치는 게 최악이다.** 한/영 전환이든 오타 교정이든 확신이 없으면 손대지 않는다. (평가 1순위 지표: 정상 입력 오변환 0.1% 이하)
- **인라인 조합 → 커밋.** 별도 오버레이 창 없이 입력칸 안에서 바로 조합(`setMarkedText`)하고 확정(`insertText`)한다.
- **평소 맥 한글 입력기와 같은 감각.** 두벌식 표준 조합, `⌫`(마지막 글자는 자모씩, 앞 글자는 글자째), Caps Lock(짧게 한/영, 길게 Caps Lock).
- **가볍고 설명 가능하다.** 비신경망 통계/확률 모델. 키당 1ms 미만. 왜 바꿨는지 점수로 확인할 수 있다.
- **기기 내 개인화.** 기록은 기기 안에만 저장한다.

## 3. 아키텍처: 2-Track + Rust 코어

코어는 **Rust**로 작성해 크로스플랫폼(macOS / 추후 Windows·Linux)으로 재사용하고, macOS 입력기 껍데기만 **Swift (`InputMethodKit`)**로 얇게 감싼다.

```text
[트랙 1: 플랫폼 인터페이스]                 [공통 코어: Rust]                     [트랙 2: 비신경망 ML]
Swift IMK (macOS) ── C FFI (orot-ffi) ──▶ orot-core::OrotEngine ── Advisor trait ──▶ 통합 확률 디코더
  - 인라인 setMarkedText / insertText       - Composer (두벌식·⌫)                     - 언어별 키 n-gram + 단어 트리
  - 일렉트론/디스코드 경계 방어               - AppProfile별 커밋 정책                 - 두벌식 오타 채널 (AI Hub 71560)
  - Caps Lock ↔ F19 매핑                    - 링버퍼 진단 로그                        - 한/영 + 오타 비터비/빔 탐색
  - 앱 감지 (Electron / Terminal 등)                                                  - 온라인 개인화 학습
```

### 디렉터리 구조

```text
orot/
├── Cargo.toml                  # Rust workspace
├── crates/
│   ├── orot-core/              # 플랫폼 무관 순수 코어 (Composer, Engine, Advisor trait, Diag)
│   └── orot-ffi/               # Swift 등 외부 언어용 C FFI (staticlib + orot.h)
├── macos/
│   ├── OrotIM/                 # Swift InputMethodKit 입력기 + HID + 리소스
│   ├── build.sh                # Rust staticlib + Swift IMK 앱 번들 빌드
│   └── install.sh              # ~/Library/Input Methods/OrotIM.app 설치
├── docs/
│   ├── DESIGN.md               # 이 문서
│   ├── MODEL.md                # 이전(pre-ark) 모델 기록
│   └── ML_HANDOFF.md           # 트랙 2(ML) 독립 세션용 핸드오프
└── ark/                        # 보존된 데이터·평가 사례·개인 기록
```

## 4. 트랙 1: 강건한 입력기 (macOS IMK)

모델이 꺼져 있어도 맥 기본 한글 입력기보다 **디스코드·일렉트론에서 덜 깨지는 인라인 입력기**를 먼저 완성한다.

### 일렉트론/디스코드 깨짐 방어 전략
1. **경계 키 충돌 차단**: `markedText`가 있는 상태에서 `Space / Enter / Tab / 방향키 / ⌫`가 들어오면, 앱에 raw `keyDown`이 먼저 닿아 `compositionend`와 꼬이지 않도록 입력기가 먼저 깔끔하게 `insertText`로 확정하고 `markedText`를 비운다.
   - `Space`는 앱에 raw 키를 넘기지 않고 입력기가 `insertText(확정문자 + " ")`로 한 번에 처리할 수 있게 해 Slate/ProseMirror의 끝 글자 증발·중복을 막는다.
   - `Enter / 방향키 / Tab`은 조합을 먼저 확정하고 `setMarkedText("")`로 조합 상태를 완전히 종료한 뒤 키 이벤트를 전달한다.
2. **최소 갱신 & NFC 유지**: 직전 `markedText`와 동일한 문자열이면 중복 호출하지 않고, 모든 출력은 NFC 완성형(또는 독립 호환 자모)으로 일관되게 내보낸다.
3. **앱별 프로파일 (`AppProfile`)**:
   - `Electron` (Discord, Slack, Notion, VS Code, Electron, Chrome 등): 조합 버퍼를 보수적으로 관리(긴 다단어 밑줄 금지, 경계 즉시 확정).
   - `Terminal` (Terminal, iTerm2, Ghostty, WezTerm, Warp 등): 단어 단위 즉시 확정, 영문 사전 확률 가중.
   - `Normal`: 일반 네이티브 앱.
4. **블랙박스 링버퍼 진단**: 최근 키 종류·엔진 상태·IMK 호출(`setMarkedText`/`insertText`/`commit`) 시퀀스를 메모리에 링버퍼로 유지(기본적으로 원문 텍스트는 남기지 않음). 깨짐 발생 시 덤프해 정확히 재현한다.
5. **Caps Lock 안정화**: 입력기 활성화 시에만 Caps Lock → F19 매핑을 걸고, 비활성화 시 해제한다. 짧게 = 한/영, 0.5초 이상 길게 = 실제 키 상태 확인 후 Caps Lock 토글.

## 5. 트랙 2: 한/영 전환 + 두벌식 오타 통합 ML 모델

세부 사양과 인터페이스 계약은 [ML_HANDOFF.md](ML_HANDOFF.md)에 정리한다.

- **비신경망 확률 모델**: 언어별 키 n-gram + 단어 트리(Trie) + 두벌식 오타 채널(AI Hub `71560` PC 쿼티 데이터 학습) + 2-상태/빔 디코더.
- **오타 교정 타이밍**: 화면 깜빡임과 일렉트론 안전성을 위해 기본은 **단어 끝 확정 시점**에 교정.
- **온라인 개인화**: 기본 모델을 사전 확률로 두고 수정/유지 신호로 업데이트(시간 감쇠).

## 6. 디자인 언어 (현대적 한글 타자기)

- **모티브**: 1985년 공병우 박사의 **직결식(빨랫줄) 탈네모틀** 타자기 조형미. 입력기·로고·아이콘은 윗선(빨랫줄)을 타고 흐르는 탈네모틀 비례와 둥근 타자기 획 끝처리를 따른다.
- **핵심 색상 (타자지 + 2색 타자기 리본)**
  - 바탕(타자지): `#F4F4F1` / 순백 `#FFFFFF`
  - 메인(카본 리본): `#141414` (글자·키캡 덱)
  - 포인트(레드 리본): `#D64026` (커서·활성 점·오타 교정 하이라이트에만 절제해 사용)
- **핵심 글꼴 (OFL 오픈소스)**
  - 타이핑·고정폭·헤드라인: `Monoplex KR` / `IBM Plex Mono` (추후 원하는 OFL 탈네모틀 서체로 교체 가능)
  - UI·본문: `Pretendard`
- **표현 스탠스**: 인터랙션과 사용감을 전면에 두고, 아키텍처·설계 문서는 뒤쪽 접이식 영역에 배치해 보고 싶은 사람만 열어 보게 한다.

## 7. 정한 것

- 이름: **오롯 (Orot)**, 번들 ID `local.inputmethod.orot`, 설정 도메인 `local.orot`, 저장 `~/Library/Application Support/orot/`
- 코어는 **Rust**, macOS 인터페이스는 **Swift**
- 인라인 조합 유지 (오버레이 창은 쓰지 않음)
- 메뉴바 앱은 은퇴, 추후 입력기 전용 설정 앱 구성
- 한자 변환은 넣지 않음
- 오타 데이터: AI Hub `71560` (인터페이스별 고빈도 오류 교정 데이터)

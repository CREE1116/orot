# 오롯 (Orot) 아키텍처 및 포팅 가이드

이 문서는 현재 구현(앱 0.6.4 이후, 모델 v16)을 기준으로 저장소 구조, 키 처리 파이프라인, macOS 셸의 특이사항, 그리고 Linux/Windows 포팅 기준을 정리합니다.

---

## 1. 저장소 구조

| 경로 | 역할 |
| :--- | :--- |
| `crates/orot-core/` | OS 독립 순수 Rust 입력기 코어. 한글 조합기(`composer.rs`), 두벌식·세벌식 최종 글쇠표(`layout.rs`), 상태/경계 처리 엔진(`engine.rs`), 키 모델(`key.rs`), `Advisor` 트레이트(`advisor.rs`), 프라이버시 안전 진단 링버퍼(`diag.rs`). |
| `crates/orot-ml/` | 비신경망 통계 모델. 통합 낱말 모델(`v6/word.rs`), n-gram·모델 읽기(`v6.rs`), `mmap` 해시 테이블(`mmap_store.rs`), 한글 자모 도구(`hangul.rs`). `decoder.rs`·`personal.rs`는 옛 v5 모델을 읽을 때만 쓴다. |
| `crates/orot-ffi/` | C ABI 정적 라이브러리(`liborot_ffi.a`) 및 헤더(`include/orot.h`). 모델 연결은 `orot-advisor`에 있다. |
| `crates/orot-advisor/` | `orot-core`와 `orot-ml`을 잇는 공용 어댑터. 모델 로드·핫스왑·패닉 차단. |
| `crates/orot-tsf/` | Windows TSF DLL(`tsf_com.rs`, `client.rs`)과 모델 데몬(`src/daemon/`: 설정 창, 업데이트). |
| `linux/fcitx5/` | Linux Fcitx5 애드온. |
| `crates/orot-wasm/` | 브라우저 체험판용 WebAssembly 빌드(`site/assets/orot.wasm`). 모델은 `ml/scripts/pack_web.py`로 작게 묶은 `model.web.gz`(4.2 MB)를 받는다. |
| `macos/OrotIM/` | 얇은 Swift `InputMethodKit` 셸 (`main.swift`, `EngineBridge.swift`, `HID.swift`, `AppDetector.swift`, `SettingsStore.swift`, `StatusBar.swift`, `LearnedWordsWindow.swift`, `Onboarding.swift`, `UpdateChecker.swift`, `Installer.swift`). |
| `macos/build.sh` | `orot-ffi` 릴리즈 빌드 + `OrotIM.app` 번들 조립 + `swiftc` 링크 + ad-hoc 코드 서명. |
| `macos/install.sh` | `~/Library/Input Methods/OrotIM.app` 설치 + `lsregister` + `TISRegisterInputSource` + `TextInputMenuAgent` 재시작. |
| `macos/package_dmg.sh` | `OrotIM-<ver>-macos.dmg` 패키징 (`OrotIM.app`, 안내문) 및 SHA-256 출력. |
| `Casks/orot.rb` | Homebrew Cask 정의 (`input_method "OrotIM.app"`). |
| `models/model.orot` | 현재 배포용 모델 (`orot/3` 바이너리, [OROT_FORMAT.md](OROT_FORMAT.md)). |
| `ml/scripts/` | 정제·학습·평가 (`clean_corpus.py`, `train_v7.py`, `fit_word.py`, `bench_v2.py`). 순서는 [ML_ARCHITECTURE.md](ML_ARCHITECTURE.md) 5장. |
| `site/` | GitHub Pages 정적 사이트 + WASM 체험판 (`.github/workflows/pages.yml`로 자동 배포). |

---

## 2. 키 처리 파이프라인

```text
OS 키 이벤트
  └─ Platform Shell (Swift IMK / Fcitx5 / Windows TSF)
       ├─ Caps Lock 리매핑 (짧게=LangSwitch, 0.5s 길게=대소문자)
       ├─ 앱 프로파일 감지 (Normal / Electron / Terminal)
       └─ orot_engine_handle_key(kind, codepoint, shift)
            └─ OrotEngine (crates/orot-core)
                 ├─ HangulComposer (두벌식 조합 · 맥 방식 ⌫)
                 ├─ 낱말이 끝나면 Advisor에 묻는다 (crates/orot-ml)
                 │    ├─ 한/영 구간과 오타를 한 번에 푸는 통합 낱말 모델
                 │    ├─ 애매하면 밑줄을 둔 채 다음 낱말까지 기다린다
                 │    └─ 되돌린 적 있는 낱말은 건드리지 않는다
                 └─ OrotResult { commit, preedit, mode, consume_key, sync_mode_icon }
```

### 조합·확정 원칙
- **오버레이 창 없음**: 모든 조합은 클라이언트 인라인 `setMarkedText` → `insertText`로만 처리합니다.
- **연결 문장부호 보존**: `-`, `'`, `_`는 현재 토큰 안에 유지해 `n-gram`, `don't`, `foo_bar`가 끊기지 않습니다.
- **중간 한/영 전환 규칙**:
  - 오롯이 **자동으로 변환한 단어**에 대해서만 `LangSwitch`가 단어 전체를 원래 언어로 되돌립니다.
  - 사용자가 직접 치던 단어 중 `LangSwitch`를 누르면 앞부분은 그대로 확정하고 다음 키부터 새 모드로 입력합니다(`shift` + `Caps Lock` + `rk` → `shift가`).
- **일렉트론/디스코드 경계 처리**:
  - `Enter`/`Space` 등 경계 키에서 조합 문자열을 먼저 동기 확정한 뒤 키를 통과시킵니다.
  - `electronOneSyllableSafe`는 기본값이 `false`입니다. `true`로 켜면 1글자마다 확정해 증발을 강하게 막지만, ML 디코더가 전체 단어를 보지 못하므로 자동 전환·오타 교정 정확도가 떨어집니다.

---

## 3. 온라인 개인화 학습 (`personal.tsv`)

- 저장 위치 (macOS): `~/Library/Application Support/orot/personal.tsv`
- 원자적 저장: `.tsv.tmp` 작성 후 `rename`으로 교체합니다.
- 저장 시점: 입력기 비활성화·단어 확정 시 20초 스로틀 저장, 앱 종료·단어 삭제·초기화 시 즉시 저장.
- 자주 쓰는 말: 확정한 말은 **다음 낱말을 확정할 때** 배웁니다(`OrotEngine::unconfirmed`). 그 전에 `⌫`로 지우면 배우지 않습니다. 비밀번호 칸(Secure Event Input)의 키는 엔진에 오지 않으므로 배울 수 없습니다.
- 파일에는 두 번 이상 쓴 말(`WORD`)과 앞말 짝(`PAIR`)만 적고, 본인만 읽을 수 있게(0600) 만듭니다. 한 번 쓴 말은 메모리에만 있습니다.
- 무엇을 언제 배울지는 모두 `orot-core`와 `orot-ml`이 정하고 기본으로 켜져 있습니다. 셸은 끄는 스위치(`orot_engine_set_learning`)만 잇습니다. Windows는 DLL의 엔진이 낸 `Accepted`를 데몬에 보내 배웁니다.
- 한/영 키로 나눠 친 말(`갤럭시` + `S`)은 한 낱말로 잇고, 확정한 말을 일부만 지우고 이어 친 조각은 버립니다.
- 터미널 프로파일에서는 배우지 않습니다. 비밀번호를 묻는 중인지 알 수 없기 때문입니다.
- 삭제 피드백: 자동 변환된 단어를 사용자가 `⌫`로 지우면 `OrotEngine`이 보관한 **원본 키 시퀀스 전체**를 `GUARD` 줄로 적어, 다음부터 같은 모드에서 같은 글쇠열을 건드리지 않습니다. 가중치는 바꾸지 않습니다.
- 직접 넣은 단어는 30번 쓴 `WORD`로 적습니다. 따로 판단하는 규칙이 없습니다. 상용구는 `SNIP\t줄임말\t글`이며 단어 끝에서 모델보다 먼저 봅니다(`ModelAdvisor::expand`). `배운 단어 모두 지우기`에도 남습니다.
- 내보낸 파일은 이 형식 뒤에 `SET\t이름\t값`을 붙인 것입니다. 가져올 때 말은 합치고(여러 번 가져와도 같음) 설정은 바꿉니다. 이름은 Windows `config.ini`와 같고 모르는 이름은 건너뜁니다.
- 관리 UI: 설정 창의 `단어장`에서 검색, 쓴 횟수와 유지할 언어 확인, 개별 삭제, 전체 초기화가 가능합니다.

---

## 4. macOS 셸 구현 시 핵심 회피 사항

새 플랫폼이나 macOS 셸을 수정할 때 아래 동작을 유지해야 합니다.

1. **단일 입력 소스 고정 (`local.inputmethod.orot.hangul`)**:
   - 시스템의 영문 입력 소스(`roman`)는 `tsInputModeIsVisibleKey = false`로 숨깁니다.
   - `OrotController.setValue(_:forTag:client:)`는 반드시 **no-op**으로 유지해야 합니다. 그렇지 않으면 Spotlight 등이 포커스를 바꿀 때 영문 모드를 한글로 덮어씁니다.
   - 한/영 키를 직접 받는 것은 맥의 전환이 늦거나 빠지는 것을 막기 위해서입니다. 전환을 시스템 입력 소스에 맡기지 않습니다.
   - 한/영은 언어만 바꿉니다. 자판은 언어마다 설정에서 정해 두며(한국어는 두벌식·세벌식 최종, 영어는 QWERTY) 키로 오가지 않습니다. 언어를 하나만 남기면 코어의 `set_only`가 모든 전환을 막습니다.
2. **IMK `replacementRange`**:
   - 항상 `NSRange(location: NSNotFound, length: NSNotFound)`를 사용합니다.
3. **포커스 전환 시 `nil` 클라이언트 방어**:
   - `EngineBridge`는 `weak var lastClient`를 유지해 `deactivateServer(nil)` 상황에서도 조합 중 글자를 잃지 않도록 합니다.
4. **HID Caps Lock 리매핑 해제 조건**:
   - 메뉴바를 열거나 창을 클릭할 때 `deactivateServer`가 불려도 `TISCopyCurrentKeyboardInputSource()`가 여전히 오롯이면 매핑을 풀지 않습니다.

---

## 5. 업데이트 감지 & 모델 핫스왑

- **자동 업데이트 감지 (`UpdateChecker.swift`)**:
  - 시작 10초 뒤 + 6시간마다 `https://api.github.com/repos/CREE1116/orot/releases` 조회. 앱(`v*`)과 모델(`model3-v*`) 릴리즈를 따로 본다.
  - `CFBundleShortVersionString`과 릴리즈 `tag_name`을 semver 비교.
  - 새 모델은 재시작 없이 바로 교체하고, 앱 업데이트는 DMG를 내려받아 SHA-256·버전·번들 무결성을 확인하고 교체한 뒤 다시 시작합니다 (`Installer.swift`). 앱을 Input Methods 밖에서 열면 같은 코드로 스스로 설치합니다.
- **Windows (`src/daemon/update.rs`)**: 로그인 15초 뒤 한 번 확인한다. 새 모델은 바로 갈아 끼우고, 새 앱은 알림을 띄운 뒤 설정 창에서 누르면 설치 파일을 받아 SHA-256을 확인하고 `/SILENT`로 실행한다.
- **모델 자동 업데이트**: `model3-v*` 태그의 릴리즈만 받는다. 숫자 3은 파일 형식이다. 형식 3을 읽지 못하는 앱이 보는 `model-v16.*`(0.6.4~0.6.10)와 `model-v6.*`(0.6.3 이하)로는 **새 모델을 내면 안 된다.**
- **로컬 핫스왑 드롭존**:
  - macOS: `~/Library/Application Support/orot/model.orot`, Windows: `%APPDATA%\Orot\model.orot`
  - 드롭존과 번들의 `model.orot` 중 `[META] version`이 새것을 쓴다(macOS·Windows). 예전에 내려받은 모델이 새 앱의 모델을 가리지 않는다.
  - macOS는 `DispatchSource`로 디렉터리 변경을 감시하고 0.3초 디바운스 후 `orot_engine_reload_model`을 호출합니다. 파싱 실패 시 기존 모델을 유지합니다.

---

## 6. 플랫폼 셸

### 원칙: 엔진이 죽어도 입력은 된다
- 두벌식 조합과 한/영 전환은 `orot-core`만으로 끝난다. 모델은 단어 끝에서 조언만 하며, 없거나 깨졌거나 패닉해도 "제안 없음"이 될 뿐이다.
- 모델 연결은 `crates/orot-advisor` 한 곳에만 둔다. FFI(macOS·Linux), Windows 데몬, WASM이 모두 이것을 쓴다.

### 한자 키와 후보 목록
- 후보는 `orot-advisor`의 `candidates`가 만든다. 순서는 한/영 다시 바꾸기, 기호·이모지, 한자다. 한자는 libhangul의 `hanja.txt`를 `ml/scripts/build_candidates.py`로 줄인 것이다.
- 조합 중이거나 글자를 선택했을 때만 열고, 아니면 키를 앱에 넘긴다. "방금 친 낱말"을 찾아 바꾸지는 않는다. 앱마다 커서 앞 글자를 읽고 바꾸는 방법이 달라 깨지기 쉽다.
- 고르면 셸이 글자를 넣고 `OrotEngine::replace_composition`을 부른다. 한/영을 다시 바꾼 말은 배운다.
- 창은 맥은 `CandidatePanel.swift`, Windows는 기본 메뉴(`menu.rs`), Linux는 Fcitx5의 목록이다. Windows는 데몬에 `C` 요청으로 묻는다.

| | macOS | Windows | Linux |
| :--- | :--- | :--- | :--- |
| 셸 | `macos/OrotIM` (IMK) | `crates/orot-tsf` (TSF DLL) | `linux/fcitx5` (Fcitx5 애드온) |
| 조합 상태 | 입력기 프로세스 | 각 앱에 로드된 DLL | Fcitx5 프로세스 |
| 모델 | 같은 프로세스 | `orot-daemon.exe` (Named Pipe) | 같은 프로세스 |
| 모델이 멈추면 | 해당 없음 | 150ms 뒤 친 그대로 확정, 3초간 묻지 않음 | 해당 없음 |
| 비밀번호 칸 | 통과 | 통과 (`IS_PASSWORD`, 입력기 비활성 칸) | 통과 |
| 사용자 폴더 | `~/Library/Application Support/orot` | `%APPDATA%\Orot` | `${XDG_DATA_HOME:-~/.local/share}/orot` |

### Windows
- DLL은 모든 앱에 로드되므로 COM 콜백의 패닉을 `guarded`로 막는다. 패닉이 새면 그 앱이 죽는다.
- 파이프는 로그인 세션마다 이름이 다르고 같은 사용자만 열 수 있다. 로그인·UAC 화면에서는 데몬을 쓰지 않는다.
- 설정 창(`src/daemon/settings_window.rs`)은 데몬에 있다. 창이 잘못돼도 입력에는 영향이 없다. 설정은 `config.ini`에 저장하고 모든 응답에 실어 DLL로 보낸다.
- ARM 윈도우에서는 ARM 앱과 x64 앱이 같은 레지스트리를 읽으므로, 둘 다 읽을 수 있는 ARM64X `orot_tsf.dll`이 `orot_arm64.dll`이나 `orot_x64.dll`로 넘긴다(`windows/build-arm64x.ps1`). 설치 파일은 하나다.
- TSF를 쓰지 않는 앱에서는 선택한 글자를 IMM32의 재변환 요청(`IMR_RECONVERTSTRING`)으로 읽는다. 2초 넘게 쉬었다 치면 설정을 다시 받는다. 포커스가 바뀐 것을 알려 주지 않는 앱이 있다.
- 32비트 앱을 위해 32비트 DLL을 `{app}\x86`에 함께 설치한다.

- 어절 판단은 `W`, 여러 어절을 함께 보는 판단은 `S`, 점·빗금 뒤 조사는 `I` 요청이다(`protocol.rs`). 데몬이 답하지 않으면 미뤄 둔 어절도 친 그대로 나간다.

### Linux
- 오롯만 등록해야 한다. 입력기가 둘 이상이면 Fcitx5가 한/영 키를 가로챈다. 자세한 내용은 `linux/README.md`.

---

## 7. 빌드 · 테스트 · 릴리즈

```sh
# Rust 코어 테스트
cargo test -p orot-core
cargo test --manifest-path crates/orot-ml/Cargo.toml

# 웹 체험판 WASM 빌드
cargo build --release -p orot-wasm --target wasm32-unknown-unknown
cp target/wasm32-unknown-unknown/release/orot_wasm.wasm site/assets/orot.wasm
cp models/model.orot site/assets/model.orot

# macOS 빌드 및 로컬 설치
./macos/install.sh

# DMG 패키징 (SHA-256 출력). 배포용은 두 가지 프로세서를 모두 넣는다
OROT_ARCHS="arm64 x86_64" ./macos/package_dmg.sh
```

새 릴리즈 발행 시 `macos/OrotIM/Resources/Info.plist`의 `CFBundleShortVersionString`, `windows/orot.iss`, `linux/fcitx5/CMakeLists.txt`, `Casks/orot.rb`의 `version`/`sha256`을 맞춥니다. `v<ver>` 릴리즈에는 macOS CI 산출물 `OrotIM-<ver>-macos.dmg`(Apple 실리콘·인텔 공용. 로컬에서 만들면 한쪽만 들어간다)와 Windows CI 산출물 `OrotIM-<ver>-windows-x64-setup.exe`를, 모델만 바뀌면 `model3-v<ver>` 릴리즈에 `model.orot`을 첨부합니다([OROT_FORMAT.md](OROT_FORMAT.md) 3절). 웹 데모는 `site/index.html`의 `?v=` 번호도 올립니다.

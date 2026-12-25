# `.orot` 모델 포맷 명세 (`orot/2`, `orot/3`)

`.orot`은 오롯의 통계 모델과 메타데이터를 담는 단일 파일입니다. 같은 내용을 두 가지로 적습니다.

| 포맷 | 쓰임 | v16.1 크기 |
| :--- | :--- | ---: |
| `orot/2` | 학습 결과. 사람이 읽을 수 있는 UTF-8 텍스트 | 21.3 MB |
| `orot/3` | 앱에 넣는 파일(`models/model.orot`). `mmap`으로 바로 읽는 바이너리 | 6.6 MB |

확장자가 아니라 파일 앞부분으로 구분합니다. `OROT3BIN`으로 시작하면 `orot/3`, 앞 12줄 안에 `format	orot/2`가 있으면 `orot/2`, 나머지는 옛 `orot/1`로 읽습니다. 모델의 이름과 버전도 파일 안에 있으므로 고정 경로(`model.orot`)에 덮어쓰기만 하면 됩니다.

---

## 1. `orot/3`: 압축과 배치

구현은 `crates/orot-ml/src/mmap_store.rs`와 `syllable.rs`에 있고 외부 크레이트를 쓰지 않습니다.

1. **되풀이하는 키를 한 번만 적는다.** 줄을 정렬해 두면 앞부분이 같은 줄이 이어집니다. 앞부분은 구간의 시작 자리로만 남깁니다. 문맥의 총 횟수와 이어진 종류 수도 구간을 한 번 훑어 얻으므로 문맥 표가 따로 없습니다.
2. **양자화로 줄인다.** 범용 압축(zip 등)은 풀어야 찾아볼 수 있어 쓰지 않습니다. 대신 키와 값을 비트 단위로 한 줄에 넣습니다.
3. **`mmap`으로 읽는다.** macOS는 `mmap`, Windows는 `MapViewOfFile`을 씁니다. Linux는 매핑한 파일을 덮어쓰면 입력기가 죽을 수 있어 통째로 메모리에 읽습니다. WASM은 받은 바이트를 그대로 씁니다.
4. **열 때 체크섬을 본다.** 한 바이트라도 달라진 파일은 읽지 않고, 쓰던 모델이나 앱에 든 모델을 씁니다.

### 표의 구조

| 표 | 찾는 법 | 줄 |
| :--- | :--- | :--- |
| 키 3~5-gram | 가까운 두 글자로 구간(4,096개) → 먼 두 글자를 이진 탐색 | 2바이트: 글자 6비트, 횟수 10비트 (지수 5 + 가수 5, 오차 3% 안) |
| 낱말·낱말 짝 | 해시 앞자리로 구간(평균 여덟 줄 아래) → 차례로 견줌 | 4바이트: 해시 다음 22비트, 로그확률 10비트 (`-24~0`을 균등하게) |
| 한글 음절 1~3-gram | 짧은 줄이 이어지는 긴 줄의 시작 자리를 가리킴 | 끝 글자 2바이트, 횟수 2바이트, (1·2-gram만) 시작 자리 4바이트 |

- 한 글자를 예측할 때 보는 문맥 셋(2·3·4글자)이 한 구간에 모여 있습니다. 최근에 계산한 5-gram 값 4,096개는 언어마다 기억합니다.
- 낱말은 해시만 남기므로 원래 글자를 되살릴 수 없고, 드물게 없는 낱말이 있는 것으로 보일 수 있습니다.

### 파일 배치

```text
0    "OROT3BIN"                       8바이트
8    포맷 버전 u32 (지금 3)
12   체크섬 u32 (16번째 바이트부터 끝까지)
16   섹션 16개의 (시작 u64, 길이 u64)   남는 자리는 0
272  섹션 내용 (8바이트 정렬, 리틀 엔디언)
```

| 번호 | 섹션 | v16.1 크기 | 읽는 법 |
| :---: | :--- | ---: | :--- |
| 0 | 메타: 이름, 버전, 조사, 초성체, 키 1~2-gram, 가중치 | 15 KB | 시작할 때 메모리로 |
| 1 | 한글 키 3~5-gram | 1,832 KB | `mmap` |
| 2 | 영어 키 3~5-gram | 613 KB | `mmap` |
| 3 | 한글 낱말 | 1,744 KB | `mmap` |
| 4 | 영어 낱말 | 290 KB | `mmap` |
| 5 | 한글 음절 1~3-gram | 2,099 KB | `mmap` |

버전이 다른 파일은 읽지 않습니다. 0.6.10까지의 앱은 버전 2만, 이 코드는 버전 3만 읽습니다.

### 변환

```sh
cargo run --release --manifest-path crates/orot-ml/Cargo.toml --example pack_orot3 -- 입력.orot 출력.orot3
```

`orot/2`를 읽어 `orot/3`으로만 바꿀 수 있습니다. 이미 `orot/3`인 파일을 다시 변환하면 낱말 표가 빠지므로 반드시 텍스트 원본에서 만듭니다.

---

## 2. `orot/2`: 텍스트 섹션

탭으로 나눈 줄이고, `[이름]` 줄이 새 섹션을 엽니다. 모르는 섹션과 `[META]` 키는 건너뜁니다.

| 섹션 | 한 줄 | 설명 |
| :--- | :--- | :--- |
| `[META]` | `key	value` | `format`, `name`, `version` |
| `[META]`의 `w.<특징>` | `w.KO_LM	0.3723` | 통합 낱말 모델의 가중치. 0.6.4부터 읽습니다. 없으면 코드에 든 기본값을 씁니다. |
| `[KO_KEY5]`, `[EN_KEY5]` | `gram	횟수` | 언어별 키 1~5-gram. `#`은 다른 언어 자리입니다. |
| `[SYLL_UNI]`, `[SYLL_BI]`, `[SYLL_TRI]` | `음절	횟수` | 한글 음절 1~3-gram |
| `[KO_WORD]`, `[EN_WORD]` | `낱말	로그확률` | 가운데 빈칸이 있으면(`앞 뒤`) 두 낱말의 결합도입니다. |
| `[KO_SUFFIX]` | `조사` | 조사·어미 |
| `[CHOSEONG]` | `ㅇㅇ` | 초성체 |
| `[WEIGHTS_S2]`와 `[META]`의 `tau_switch`, `tau_typo`, `beta`, `mode_bias` | | 0.6.3 이하가 읽던 값. 지금은 쓰지 않고 그대로 옮겨 적기만 합니다. |

`orot/1`(v5 이하)은 읽을 수만 있습니다. 명세는 git 태그 `v0.5.0`의 이 문서에 있습니다.

---

## 3. 모델 교체 (`Model::reload`)

1. 새 파일을 별도 모델로 끝까지 읽습니다. 읽다가 패닉해도 오류로 바꿉니다.
2. 성공했을 때만 바꾸고, 배운 단어를 새 모델로 옮깁니다. 실패하면 쓰던 모델이 그대로 남습니다.
3. 번들과 사용자 폴더에 모두 모델이 있으면 `version`이 새것을 씁니다.

`w.*` 가중치를 모르는 0.6.3 이하가 새 모델을 받으면 안 되므로 v16 모델은 **`model-v16.*`** 태그로만 냈습니다.

**버전 3 파일을 `model-v16.*` 태그로 내면 안 됩니다.** 0.6.10까지의 앱이 받아 가지만 읽지 못하고, 업데이트를 확인할 때마다 다시 받습니다. v16.1은 0.6.11에 넣어서 냈고, 0.6.11부터는 **`model3-v*`** 태그를 봅니다. 파일 형식을 또 바꾸면 숫자도 올립니다.

---

## 4. C FFI (`crates/orot-ffi/include/orot.h`)

```c
OrotEngineHandle *orot_engine_new_with_model(const char *model_path);
bool orot_engine_has_model(const OrotEngineHandle *handle);

// 무중단 교체 (0 = 성공, -1 = 실패, 기존 모델 유지)
int32_t orot_engine_reload_model(OrotEngineHandle *handle, const char *path);

// 파일에 적힌 이름/버전 (반환값은 orot_string_free로 해제)
char *orot_engine_model_label(const OrotEngineHandle *handle);
char *orot_engine_model_version(const OrotEngineHandle *handle);

// 배운 단어
int32_t orot_engine_load_personal(OrotEngineHandle *handle, const char *path);
int32_t orot_engine_save_personal(const OrotEngineHandle *handle, const char *path);
size_t orot_engine_personal_count(const OrotEngineHandle *handle);
char *orot_engine_dump_personal(const OrotEngineHandle *handle);
bool orot_engine_remove_personal(OrotEngineHandle *handle, const char *key);
void orot_engine_clear_personal(OrotEngineHandle *handle);
int32_t orot_engine_merge_personal(OrotEngineHandle *handle, const char *path);
bool orot_engine_add_word(OrotEngineHandle *handle, const char *word);
bool orot_engine_set_snippet(OrotEngineHandle *handle, const char *key, const char *expansion);
char *orot_engine_candidates(const OrotEngineHandle *handle, const char *text);
void orot_engine_replace_composition(OrotEngineHandle *handle, const char *picked);
```

# `.orot` 모델 포맷 명세 (`orot/2`, `orot/3`)

`.orot`은 오롯의 통계 모델과 메타데이터를 담는 단일 파일입니다. 같은 내용을 두 가지로 적습니다.

| 포맷 | 쓰임 | v16 크기 |
| :--- | :--- | ---: |
| `orot/2` | 학습 결과. 사람이 읽을 수 있는 UTF-8 텍스트 | 21.3 MB |
| `orot/3` | 앱에 넣는 파일(`models/model.orot`). `mmap`으로 바로 읽는 바이너리 | 13.9 MB |

확장자가 아니라 파일 앞부분으로 구분합니다. `OROT3BIN`으로 시작하면 `orot/3`, 앞 12줄 안에 `format	orot/2`가 있으면 `orot/2`, 나머지는 옛 `orot/1`로 읽습니다. 모델의 이름과 버전도 파일 안에 있으므로 고정 경로(`model.orot`)에 덮어쓰기만 하면 됩니다.

---

## 1. `orot/3`: 압축과 배치

구현은 `crates/orot-ml/src/mmap_store.rs`에 있고 외부 크레이트를 쓰지 않습니다. 세 가지를 합친 구조입니다.

1. **양자화로 줄인다.** 범용 압축(zip 등)을 쓰지 않습니다. 풀어야 하면 `mmap`한 그대로 찾아볼 수 없기 때문입니다. 대신 키와 값을 비트 단위로 한 칸에 욱여넣습니다.
2. **빈도가 높은 것부터 놓는다.** 충돌하면 옆 칸으로 가는 해시 테이블에 자주 나오는 항목부터 넣습니다. 그래서 자주 찾는 항목일수록 제자리에 있습니다.
3. **`mmap`으로 읽는다.** macOS·Linux는 `mmap`, Windows는 `MapViewOfFile`을 씁니다. 필요한 쪽만 메모리에 올라옵니다. v16을 여는 데 이 Mac에서 텍스트는 139ms, `orot/3`은 10ms 걸렸습니다. WASM은 받은 바이트를 그대로 씁니다.

### 한 칸의 구조

| 표 | 칸 크기 | 키 | 값 |
| :--- | ---: | :--- | :--- |
| 키 3~5-gram 횟수 | 6바이트 | 30비트 (글쇠 5개 × 6비트) | 18비트 (지수 5 + 가수 13) |
| 키 3~4-gram 문맥 | 8바이트 | 24비트 (글쇠 4개 × 6비트) | 20비트 두 개 (총 횟수, 이어진 종류 수) |
| 낱말·낱말 짝 | 6바이트 | 36비트 (FNV-1a 64비트 해시의 윗부분) | 12비트 (로그확률을 `-24~0` 구간에서 균등하게) |

- n-gram 키는 글쇠를 그대로 적은 것이라 서로 겹치지 않습니다. 낱말은 해시만 남기므로 원래 글자를 되살릴 수 없고, 드물게 없는 낱말이 있는 것으로 보일 수 있습니다.
- 칸은 85%까지 채웁니다. 자리는 나눗셈 없이 곱셈과 시프트로 정합니다(Lemire fast range).
- 정렬 기준은 n-gram은 횟수, 문맥은 총 횟수, 낱말은 로그확률입니다.

### 빈도순 배치의 효과 (v16 실측)

| 표 | 항목 수 | 첫 칸에 있는 항목 | 빈도로 가중한 첫 칸 비율 | 평균 확인 칸 수 |
| :--- | ---: | ---: | ---: | ---: |
| 한글 키 3~5-gram | 661,910 | 57.5% | **97.1%** | 1.06 |
| 한글 문맥 | 121,853 | 57.9% | **96.8%** | 1.05 |
| 영어 키 3~5-gram | 200,162 | 57.3% | **95.2%** | 1.10 |
| 영어 문맥 | 48,378 | 57.6% | **95.0%** | 1.08 |

가중치는 모델에 적힌 횟수입니다. 실제 타자 기록으로 잰 값은 아닙니다.

### 파일 배치

```text
0    "OROT3BIN"                       8바이트
8    포맷 버전 u32 (지금 2)            + 예약 4바이트
16   섹션 16개의 (시작 u64, 길이 u64)   남는 자리는 0
272  섹션 내용 (8바이트 정렬, 리틀 엔디언)
```

| 번호 | 섹션 | v16 크기 | 읽는 법 |
| :---: | :--- | ---: | :--- |
| 0 | 메타: 이름, 버전, 조사, 초성체, 키 1~2-gram, 가중치 | 39 KB | 시작할 때 메모리로 |
| 1 | 한글 키 3~5-gram | 4,672 KB | `mmap` |
| 2 | 한글 문맥 | 1,147 KB | `mmap` |
| 3 | 영어 키 3~5-gram | 1,413 KB | `mmap` |
| 4 | 영어 문맥 | 455 KB | `mmap` |
| 5 | 한글 낱말 | 2,616 KB | `mmap` |
| 6 | 영어 낱말 | 454 KB | `mmap` |
| 7 | 한글 음절 1~3-gram | 3,138 KB | `mmap` |

음절 표는 해시 테이블이 아니라 정렬한 줄이고, 이진 탐색으로 찾습니다. 정렬하면 앞 음절이 같은 줄이 한곳에 모이므로 구간의 합이 문맥의 총 횟수, 구간의 길이가 이어진 종류 수가 됩니다. 그래서 문맥 표가 따로 없습니다(`crates/orot-ml/src/syllable.rs`). 0.6.6까지 만든 파일은 순서가 섞여 있어 읽을 때 한 번 정렬해 메모리에 둡니다. 형식은 같으므로 옛 버전도 새 파일을 읽습니다.

### 변환

```sh
cargo run --release --manifest-path crates/orot-ml/Cargo.toml --example pack_orot3 -- 입력.orot 출력.orot3
```

`orot/2`를 읽어 `orot/3`으로만 바꿀 수 있습니다. 이미 `orot/3`인 파일을 다시 변환하면 n-gram 표가 빠지므로 반드시 텍스트 원본에서 만듭니다.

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

`w.*` 가중치를 모르는 0.6.3 이하가 새 모델을 받으면 안 되므로 새 모델은 **`model-v16.*`** 태그로만 냅니다.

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

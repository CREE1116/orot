# `.orot` 모델 포맷 명세 (`orot/1`)

`.orot`은 오롯 입력기의 통계/확률 모델과 메타데이터를 담는 단일 파일 포맷입니다.  
**파일명이 아니라 파일 내부 `[META]` 섹션의 `name`·`version`으로 모델이 식별**되므로, 고정 경로(`model.orot`)에 덮어쓰기만 하면 UI 표시와 동작이 함께 갱신됩니다.

---

## 1. 파일 인코딩 및 구조

- 인코딩: UTF-8 (LF 개행)
- 빈 줄은 무시합니다.
- `[SECTION]` 형태의 줄이 새 섹션을 시작합니다.
- 각 데이터 줄은 탭(`\t`)으로 구분된 key/value 또는 단일 값입니다.
- 알 수 없는 `[META]` 키나 섹션은 하위 호환을 위해 무시합니다.

```text
[META]
format	orot/1
name	orot
version	v4.0
beta_key	30.0
beta_syll	15.0
beta_syll_tri	10.0
[WEIGHTS]
key_lm	2.3463
syll_lm	1.5345
...
```

---

## 2. 섹션 정의

| 섹션 | 형식 | 설명 |
| :--- | :--- | :--- |
| `[META]` | `key\tvalue` | 포맷 버전(`format=orot/1`), 모델 이름(`name`), 모델 버전(`version`), 스무딩 하이퍼파라미터(`beta_key`, `beta_syll`, `beta_syll_tri`). |
| `[META]` `w.<특징>` | `w.name\tweight` | 통합 낱말 모델(`crates/orot-ml/src/v6/word.rs`)의 학습된 가중치. 0.6.4부터 읽는다. |
| `[WEIGHTS]` | `feature\tweight` | 리랭커 선형 가중치 벡터 (순서대로 `weights[0..NUM_FEATURES]`에 로드). |
| `[KO_GRAM]` | `gram\tcount` | 한글 두벌식 키 시퀀스 n-gram 빈도. |
| `[EN_GRAM]` | `gram\tcount` | 영문 키 시퀀스 n-gram 빈도. |
| `[SYLL_UNI]` | `syll\tcount` | 한글 음절 unigram 빈도. |
| `[SYLL_BI]` | `s1s2\tcount` | 한글 음절 bigram 빈도. |
| `[SYLL_TRI]` | `s1s2s3\tcount` | 한글 음절 trigram 빈도. |
| `[WORD_BI]` | `w1 w2\tlogp` | 어절 bigram 점수. |
| `[BOUND_BI]` | `s1s2\tcount` | 어절 경계 음절 bigram 빈도. |
| `[KO_WORD]` | `word\tlogp` | 한글 단어 사전 로그 확률. |
| `[EN_WORD]` | `word\tlogp` | 영문 단어 사전 로그 확률. |
| `[KO_SUFFIX]` | `suffix` | 한글 조사/어미 목록 (혼합어 `shift가`, `pr을` 판정용). |
| `[CHOSEONG]` | `keys[\ttext]` | 초성 약어 목록 (`ㅇㅇ`, `ㅋㅋ` 등). |
| `[OP_LOGP]` | `op\tlogp` | 편집 연산별 로그 확률 (삽입/삭제/치환/전치 등). |
| `[ADJ_SUB]` | `pair\tlogp` | 인접 키 치환 로그 확률. |

> `[META]`에 `name`이나 `version`이 없는 구형 `.dat` 파일도 기본값(`orot`, `v2`)으로 그대로 로드됩니다.

---

## 3. 검증 및 원자적 핫스왑 규칙

`orot_advisor::Model::reload(path)`는 다음 순서로 동작합니다.

1. 새 `.orot` 파일을 임시 `OrotAdvisor` 인스턴스로 끝까지 파싱합니다.
2. **최소 유효성 검증**: `ko_grams`와 `en_grams`가 모두 비어 있으면 `InvalidData` 에러를 반환하고 기존 모델을 유지합니다.
3. 파싱과 검증이 모두 성공하면 기존 모델의 `personal: PersonalModel`을 `std::mem::swap`으로 새 모델에 옮긴 뒤 교체합니다.

결과적으로 **반쯤 쓰인 파일, 손상된 파일, 빈 파일**이 드롭존에 들어와도 입력기가 죽지 않고 개인화 학습 데이터도 유실되지 않습니다.

---

## 4. 모델 내보내기 (`ml/scripts/export_model.py`)

```sh
python3 ml/scripts/export_model.py \
  --name orot \
  --version v4.0 \
  --out models/model.orot
```

- `--name`: `[META]`의 `name` 값 (기본: `orot`)
- `--version`: `[META]`의 `version` 값 (미지정 시 메타 JSON의 `version` 또는 `v2`)
- `--out`: 출력 경로 (기본: `models/orot_v2.dat`)

---

## 5. C FFI 레퍼런스 (`crates/orot-ffi/include/orot.h`)

모델·개인화 관련 주요 함수:

```c
OrotEngineHandle *orot_engine_new_with_model(const char *model_path);
bool orot_engine_has_model(const OrotEngineHandle *handle);

// 무중단 핫스왑 (0 = 성공, -1 = 실패 및 기존 모델 유지)
int32_t orot_engine_reload_model(OrotEngineHandle *handle, const char *path);

// 파일 내부 [META] 기준 이름/버전 (반환값은 orot_string_free로 해제)
char *orot_engine_model_label(const OrotEngineHandle *handle);
char *orot_engine_model_version(const OrotEngineHandle *handle);

// 온라인 개인화 영속 저장 및 관리
int32_t orot_engine_load_personal(OrotEngineHandle *handle, const char *path);
int32_t orot_engine_save_personal(const OrotEngineHandle *handle, const char *path);
size_t orot_engine_personal_count(const OrotEngineHandle *handle);
char *orot_engine_dump_personal(const OrotEngineHandle *handle);
bool orot_engine_remove_personal(OrotEngineHandle *handle, const char *key);
void orot_engine_clear_personal(OrotEngineHandle *handle);
```

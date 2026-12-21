# 오롯(Orot) ML 코어 아키텍처 및 오탐 방어 설계 (`v5.0`)

이 문서는 오롯(Orot)의 비신경망 통계·확률 추론 코어(`crates/orot-ml`, `ml/`)의 `v5.0` 아키텍처, `v4.0 → v5.0`에서 수작업 매직넘버 ~40개를 걷어낸 과정, `LangPack` 다국어 추상화, 그리고 L2-SP 온디바이스 주기적 습관 학습 구조를 정리합니다.

---

## 1. 설계 제약과 핵심 원리

오롯 ML 코어는 네 가지 원칙을 전제로 설계되었습니다.

1. **비신경망 · 결정론적 추론**: 예측 불가능한 환각과 크기·메모리·지연 폭증을 피하기 위해 순수 통계 언어모델, 순수 기하학 물리 채널, 18피처 Softmax CRF만 사용합니다.
2. **초저지연 · 저메모리**: 외부 크레이트 의존성 없는 Pure-std Rust(`crates/orot-ml`)로 구현합니다 (`on_key 0.10 µs`, 정상 단어 `13.5 µs`, 오타·혼합 `88.4 µs`, Peak RSS `77.0 MB`).
3. **오탐 최우선 억제 (`FP ≤ 0.1%`)**: 정상 입력을 훼손하는 오탐(False Positive)을 최우선으로 막습니다.
4. **매직넘버 제거와 단일 원리**: 수작업 스무딩 상수(`beta`, `alpha_f`), 수작업 채널 비용(`-1.2*d`, `+0.65`), 수작업 마진 게이트(`7.0`, `2.0`, `8.5`)를 전부 걷어내고 데이터에서 직접 학습된 18개 볼록 가중치와 Bayes Risk 확률 문턱만 남깁니다.

### 왜 `v4.0`(14피처 + 매직넘버 ~40개)에서 `v5.0`(18피처 Zero-Magic-Number CRF)로 넘어갔는가

`v4.0`은 32개 누더기 피처를 14개로 줄였지만, 실제 학습하는 파라미터가 14개뿐이라 나머지 경계(스무딩 상수 `beta`/`alpha_f`, 어휘 혼합비 `0.85/0.15`, 슬랭 `-7.5`, 어미 `-2.5`, 채널 거리 감쇠 `-1.2*d`, 양손 보너스 `+0.65`, Tier 2 마진 게이트 `7.0`, 로컬 1-edit 길이 컷 `kb.len() <= 8`)를 약 40개의 코드 매직넘버로 메우고 있었습니다.

실사용에서 `생가갷봐 → 생각해봐`(11키 OOV 도치), `소실되낟거나 → 소실된다거나`, `스탭` 오교정 같은 케이스를 만날 때마다 매직넘버 하나가 발목을 잡았고, 하나를 건드리면 다른 지표가 흔들렸습니다. `v5.0`은 이 상수들을 전부 걷어내고 네 가지 단일 원리로 통합했습니다.

1. **Witten-Bell 자동 스무딩 + 대칭 `0.5/0.5` 혼합 LM** (`lang_pack.rs`)
2. **순수 기하학 물리 채널** (`channel.rs`, 비용 상수 0개)
3. **18피처 Softmax CRF + Bayes Risk 확률 문턱** (`decoder.rs`, 마진 게이트 0개)
4. **L2-SP 앵커 정규화 온디바이스 주기적 습관 학습** (`personal.rs`)

---

## 2. `LangPack` 다국어 추상화와 Witten-Bell 혼합 LM

`crates/orot-ml/src/lang_pack.rs`는 언어를 자기완결적 `LangPack` 단위로 분리합니다(`packs: Vec<LangPack>`, 현재 `ko`, `en`, 추후 `ja`/`ru`/`code` 등 확장 가능).

### 2.1 Witten-Bell 자동 스무딩 (스무딩 상수 0개)
임의의 `beta_key`, `beta_syll`, `beta_syll_tri`, `alpha_f`, Jelinek-Mercer 바닥 상수를 모두 제거했습니다. 모든 n-gram 계층(키 4-gram, 음절 3-gram, 초·중·종성 분해 음운 백오프)은 컨텍스트 $c$의 총 빈도 $N(c)$와 관측된 고유 후속 종류 수 $T(c)$로 자동 보간합니다.

$$P_{\text{WB}}(x \mid c) = \frac{C(c, x) + T(c) \cdot P_{\text{backoff}}(x)}{N(c) + T(c)}$$

- `.orot` 파일에는 기존 카운트만 저장하고, 로드 시 $T(c)$를 자동 집계하므로 파일 크기 증가가 없습니다.
- 한글 음절 유니그램의 백오프는 `syll_uni`에서 자동 계산한 $P(\text{초성}) \cdot P(\text{중성} \mid \text{초성}) \cdot P(\text{종성})$을 사용합니다.

### 2.2 대칭 `0.5 / 0.5` 혼합 생성 확률
임의의 혼합비(`0.85/0.15`)와 고정 로그확률(`-7.5`, `-2.5`, `-9.5`, `-13.5`)을 제거하고 대칭 혼합으로 통일했습니다.

$$\log P_{\text{LM}}(Y) = \operatorname{logaddexp}\!\big(\log P_{\text{vocab/morph}}(Y),\; \log P_{\text{subword}}(Y)\big) - \ln 2$$

- 형태소 분해(어간 ≥ 2음절 + 조사/어미)는 고정 페널티 `-2.5` 대신 $\log P_{\text{vocab}}(\text{stem}) - \ln |\text{suffixes}|$를 사용합니다.
- 초성 슬랭(`is_slang`)과 대문자 약어(`is_upper_en`)는 가짜 로그확률 대신 0/1 지시자 피처로 넘겨 CRF가 데이터에서 직접 가중치를 학습합니다.

### 2.3 Flat 정렬 배열 1-Delete SymSpell
`SymSpellIndex`는 `HashMap<u64, Vec<u32>>` 대신 정렬된 플랫 배열 `Vec<(u64, u32)>` + `partition_point` 이진탐색으로 구현해 힙 파편화를 없애고 Peak RSS를 `185.6 MB → 77.0 MB`(-59%)로 줄였습니다.

---

## 3. 순수 기하학 채널과 18피처 Softmax CRF

### 3.1 순수 기하학 물리 채널 (`crates/orot-ml/src/channel.rs`)
`channel.rs`에는 오타 비용 상수가 하나도 없습니다. QWERTY 2D 좌표·행·손(좌/우)과 물리 인접 키 그래프(거리 ≤ `1.55`)만 제공하고, OSA 정렬(`align_geom`)이 방출한 9개 기하학 피처의 가중치를 CRF가 AI Hub 오타 데이터에서 직접 학습합니다.

실제 학습 결과, 수작업 보정 없이도 데이터 자체가 물리 법칙을 정확히 복원합니다.
- **양손 교대 도치(`-3.77`) < 한손 도치(`-4.36`)**: 양손 도치가 더 흔함
- **거리 감쇠(`-2.88 * dist`)**, **같은 행 보너스(`+0.25`)**: 가까울수록, 같은 행일수록 더 흔함
- **더블탭 삭제(`-3.90`) < 일반 삭제(`-5.70`)**, **Shift 누락(`-1.66`)**: 가장 흔한 물리 실수

### 3.2 18개 순수 피처 (`NUM_FEATURES = 18`)

| 인덱스 | 피처명 | 설명 |
| :---: | :--- | :--- |
| 0 | `lm_logp` | 대칭 혼합 Witten-Bell 언어모델 $\log P_{\text{LM}}(Y)$ |
| 1\~4 | `is_slang`, `is_upper_en`, `broken_jamo`, `num_switches` | 초성 슬랭, 대문자 약어, 자모 깨짐 수, 분절 전환 수 |
| 5\~13 | `ed_shift`, `ed_trans_{cross,same}`, `ed_sub_{cnt,dist,same_row}`, `ed_{del,ins,dtap}` | 9개 순수 기하학 물리 편집 피처 |
| 14\~15 | `ctx_word_bi`, `ctx_mode` | 직전 한국어 어절 바이그램 및 최근 3어절 언어 비율 `(ko - en) / 3.0` |
| 16\~17 | `is_keep`, `keep_mode_match` | 원문 유지 사전확률 및 현재 입력 모드 일치 여부 |

### 3.3 단일 Softmax 확률과 Bayes Risk 결정 규칙
후보 생성(`0-edit 전 팩` + `SymSpell 1..2-edit` + `끝 2키 음절 반복` + `전 위치 균일 로컬 1-edit` + `2구간 혼합어`) 후 모든 후보 $Y \in \mathcal{C}(X)$에 대해 Softmax 확률을 계산합니다.

$$P(Y \mid X) = \frac{\exp\big((w_0 + \Delta w) \cdot \phi(X, Y)\big)}{\sum_{Y' \in \mathcal{C}(X)} \exp\big((w_0 + \Delta w) \cdot \phi(X, Y')\big)}$$

- **편집 오타 교정 (`edits > 0`)**: $P(Y^* \mid X) \ge \tau_{\text{typo}} = 0.85$
- **0-edit 언어 전환 (`edits == 0`)**: $P(Y^* \mid X) \ge \tau_{\text{switch}} = 0.70$

---

## 4. L2-SP 온디바이스 주기적 습관 학습 (`personal.rs`)

`v5.0`의 18개 Softmax CRF 가중치는 볼록 목적함수이므로, 기존 단어별 3계층 개인화(`EXACT` → `TRI` → `recent`)에 더해 **유저 개인의 타이핑 습관 자체를 가중치 델타 $\Delta w \in \mathbb{R}^{18}$로 미세학습**합니다.

$$\mathcal{L}(\Delta w) = -\sum_{i \in \mathcal{B}} c_i \log P_{w_0 + \Delta w}(Y_i^* \mid X_i) + \frac{\lambda}{2} \|\Delta w\|^2$$

- 어절 확정 시 상위 6개 후보 피처 스냅샷을 1건 캐시하고, 피드백(`Accepted` `1.0`, `ManualSwitch` `4.0`, `Reverted` `6.0`)이 도착하면 링 버퍼(최대 64건)에 적재합니다.
- 16건 주기 또는 되돌림(`Reverted`/`ManualSwitch`) 즉시 `< 0.5 ms` 만에 L2-SP 경사하강 5스텝을 돌려 `delta_w`를 갱신하며, `[-1.5, +1.5]` 클램프와 베이스 앵커 $w_0$ 덕분에 모델이 폭주하지 않습니다.
- `personal.tsv`에 `W_DELTA` 레코드로 저장·복원되며, 개인화 초기화 시 즉시 `0`으로 원복됩니다.

---

## 5. 인라인 편집 문맥 동기화 (`orot-core` + `OrotIM`)

커서 이동(`NavOrBoundary`)이나 클릭·포커스 전환(`commit`) 직후 새 어절을 시작할 때, `EngineBridge.swift`가 `IMKTextInput.attributedSubstring(from:)`으로 커서 앞 최대 64자를 읽어 `orot_engine_sync_context`로 넘깁니다. `OrotEngine::sync_context_before_cursor`는 마지막 줄의 완성된 최대 4어절을 파싱해 `prev_words`를 복원하므로 문장 중간 편집에서도 문맥이 유지됩니다.

---

## 6. 실측 성능 비교 (`v3.6 → v4.0 → v5.0`, Rust Release)

평가용 모델(`orot_v2_full.json`, `word_hash % 10 == 0` 10% holdout 엄격 격리) 기준 실측입니다. 실사용 배포용 `models/model.orot`(`6.99 MB`, `ko_vocab = 173,530`)은 `--deploy-only`로 100% 전체 사전을 포함해 별도 내보냅니다.

| 지표 | `v3.6` (32피처) | `v4.0` (14피처) | **`v5.0` (18피처 CRF, 0 매직넘버)** |
| :--- | :---: | :---: | :---: |
| 코드 매직넘버 수 | ~50개 | ~40개 | **0개** (Bayes Risk $\tau$만) |
| Peak RSS | ~190 MB | 185.6 MB | **77.0 MB** (-59%) |
| `on_key` 지연 | `0.19 µs` | `0.09 µs` | **`0.10 µs`** |
| `on_word_end` (정상 / 오타·혼합) | `42.4 / 299.9 µs` | `9.25 / 65.80 µs` | **`13.5 / 88.4 µs`** |
| `cases.tsv` EN-start (41건) | `92.7%` | `95.1%` | **`97.6%` (40/41)** |
| `ko_50k` / `en_50k` holdout FP | `0.061% / 0.051%` | `0.132% / 0.027%` | **`0.101% / 0.051%`** |
| AI Hub Dev 교정 / 오교정 | `28.9% / 8.8%` | `33.5% / 6.8%` | **`32.9% / 2.6%`** |
| AI Hub Test 교정 / 오교정 | `24.1% / 8.9%` | `27.3% / 6.6%` | **`29.8% / 3.2%`** |

---

## 7. 학습 및 배포 파이프라인

```bash
# 1. 통계 모델 구축 (평가용 OOF/Full)
python3 ml/scripts/train_model.py

# 2. v5.0 Softmax CRF 가중치 OOF 학습
python3 ml/scripts/train_v5_crf.py

# 3. 실사용 100% 전체 사전 배포 모델 생성 및 .orot 내보내기
python3 ml/scripts/train_model.py --deploy-only
python3 ml/scripts/export_model.py --src ml/models/orot_v2_deploy.json --version v5.0 --out models/model.orot

# 4. Rust 검증 및 macOS 앱 빌드·설치
cd crates/orot-ml && cargo test && cargo run --release --example eval_full && cargo run --release --example bench
bash macos/install.sh
```

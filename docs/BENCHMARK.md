# 오롯 (Orot) 한·영 입력기 표준 벤치마크 명세 및 결과

이 문서는 **오롯(Orot)** 및 다른 한·영 자동 전환기·입력기·오타 교정 도구를 **동일한 데이터와 기준**으로 공정하게 비교하기 위한 **6개 부문 표준 벤치마크** 명세입니다.

---

## 1. 평가 원칙 (공정 비교 규칙)

1. **입력은 물리 키 시퀀스(QWERTY + Shift + 경계키)**로 통일합니다.
   - 평가 대상 도구는 초기 입력 모드(`KO` 또는 `EN`)와 물리 키열을 입력받아 최종 출력 문자열을 반환합니다.
2. **오탐(False Positive) 우선 방어**:
   - 정상 한국어·정상 영문을 망가뜨리는 오탐은 교정 실패(미탐)보다 사용자 피로도가 훨씬 크므로, 모든 정확도 지표는 반드시 **정상어 보존률(Guard FP)**과 함께 표기합니다.
3. **데이터 격리 (Holdout)**:
   - 모든 평가 데이터(`mixed_eval.tsv`의 `test`, AI Hub `test.jsonl`, Guard 1,000문장)는 학습 및 하이퍼파라미터 튜닝(`dev`)에 절대 사용하지 않습니다.
4. **도구 독립 TSV 규격**:
   - 외부 도구도 아래 TSV 파일을 그대로 읽어 동일한 채점기(정확 일치, 토큰 단위 오탐률)로 비교할 수 있습니다.

| 데이터셋 | 경로 | 형식 (TSV / JSONL) | 규모 |
| :--- | :--- | :--- | :--- |
| 핵심 회귀 케이스 | `ark/eval/cases.tsv` | `keys\tgold\tcategory\tnote` | 41건 |
| 한영 섞어쓰기 | `ml/data/mixed_eval.tsv` | `split\tkeys\tinit_mode\tgold\tcategory` | dev 592 / **test 649건** |
| 컴퓨터 실사용 다상황 | `ark/eval/computer_cases.tsv` | `init_mode\tkeys\tgold\tcategory` | **72건** (19개 세부 상황) |
| 두벌식 오타 (AI Hub) | `ml/data/splits/test.jsonl` | `{"token_errors":[{"err","cor","prev_words"}]}` | 1,000문장 (`pure3` 범위 내 318건) |
| 정상어 가드 (KO / EN) | 코퍼스 Holdout 앞 1,000문장 | 원문 문장 → `text_to_keys` → 복원 일치율 | KO 8,079토큰 / EN 1,777토큰 |

---

## 2. 6개 평가 부문 및 Orot v6.2 (`v0.6.1`) 공식 성적

### 부문 1 · 한↔영 자동 전환 (단어·짧은말·초성)
- **평가 내용**: 영문 모드에서 한글 입력(`dkssud → 안녕`, `dh → 오`, `dk → 아`, `dd → ㅇㅇ`, `zz → ㅋㅋ`), 한글 모드에서 영문 입력(`git → git`, `github → github`, `hello → hello`), 애매한 짧은 영단어 보호(`to`, `do`, `go`, `an`, `so help me`).
- **데이터셋**: `ark/eval/cases.tsv` (41건)
- **Orot v6.2 성적**: **39 / 41 (95.1%)**, 평균 **155.1 µs/case**
  - 잔여 오답 2건: `dlrjgit → 이거햣` (기대: `이거git`), `sms → 는` (기대: `sms`)

---

### 부문 2 · 한영 섞어쓰기 (Mixed-Language Segmentation)
- **평가 내용**: 띄어쓰기 없이 영어와 한글이 붙어 있는 5가지 패턴을 정확히 분할·변환하는 능력.
- **데이터셋**: `ml/data/mixed_eval.tsv` (`test` 649건, 학습 완전 격리)
- **Orot v6.2 성적**: **620 / 649 (95.5%)**, 평균 **185.1 µs/item** (vs `v5.0` 39.0%)

| 세부 패턴 | 예시 | Orot v5.0 | **Orot v6.2** |
| :--- | :--- | :---: | :---: |
| `약어+한글` | `AWS쓰게`, `API를` | - | **100.0%** (132/132) |
| `en+단어` | `pause왔었어`, `github가서` | - | **97.8%** (131/134) |
| `en+조사` | `pr을`, `git에서`, `model을` | - | **95.9%** (118/123) |
| `en+조사+en` (3구간) | `API를commit`, `sharply는taco` | - | **93.4%** (127/136) |
| `단어+en` | `해냈어요sour`, `이거git` | - | **90.3%** (112/124) |
| **합계** | **649건** | **39.0%** | **95.5% (620/649)** |

---

### 부문 3 · 두벌식 물리 타이밍 오타 교정 (`pure3`)
- **평가 범위**: 환각(없는 키 삽입)과 정상 신조어 훼손(인접 키 치환)을 배제하고, 두벌식 특유의 물리 타이밍 오타 3종 + 깨진 스페이스 병합만 다룹니다.
  1. **Shift 토글** (`있었어 ← 잇었어`, `출근했지 ← 출근햇지`)
  2. **인접 순서 바뀜 / 도치** (`생각해봐 ← 생가갷봐`, `안녕 ← dksusd`, `git에서 ← gitdtpj`)
  3. **중복 연타 삭제** (`꽃기는 ← ㄱ꽃기는`, `출근했지 ← 출근햇ㅆ지`)
  4. **깨진 스페이스 병합** (`하지만 ← 하짐 ㅏㄴ`)
- **데이터셋**: AI Hub `test.jsonl` (`pure3` 범위 내 오타) + 실사용 난제 12건
- **Orot v6.2 성적**:
  - AI Hub `pure3` (Joint V6): **재현율 57.6%**, **오교정률 0.9%** (기존 2.2% → 절반 이하)
  - 실사용 난제 12건: **11 / 12 (91.7%)** (`pr을 올렸다`, `근데 github가서 봤어`, `API를commit`, `하지만`, `꽃기는`, `생각해봐`, `출근했지`, `있었어` 등 통과)

---

### 부문 4 · 컴퓨터·개발 실사용 다상황 (End-to-End 입력기 엔진 포함)
- **평가 내용**: 실제 OS 입력기(`OrotEngine + V6Decoder`)를 통해 문장부호·포커스·초기 모드(`KO`/`EN`)·문장 문맥이 섞인 실전 컴퓨터 사용 패턴 검증.
- **데이터셋**: `ark/eval/computer_cases.tsv` (**72건**, 21개 상황)
- **Orot v6.2 성적**: **71 / 72 (98.6%)**

| 카테고리 | 대표 예시 | 통과율 |
| :--- | :--- | :---: |
| `camelCase` / `PascalCase` | `getUserInfo`, `useState`, `handleKeyDown`, `OrotEngine`, `parseJSON` | **100.0%** (15/15) |
| `camel+조사` | `useState로`, `OrotEngine에서`, `getUserInfo을 호출해` | **100.0%** (5/5) |
| `snake_case` / `kebab-case` | `user_id`, `orot_daemon`, `auto-switch`, `react-router`, `한글-단어`(가드) | **100.0%** (12/12) |
| `URL` / `email` / `path` | `https://github.com/cree`, `www.naver.com`, `localhost:3000`, `user@gmail.com`, `src/main.rs` | **100.0%** (11/11) |
| `CLI` / `-go` 영단어 가드 | `git commit -m`, `npm run dev`, `cargo test --release`, `docker compose up`, `mango logo bingo` | **100.0%** (10/10) |
| `mixed` / `mixed+typo` / `문장부호` | `git에서`(KO/EN/문맥), `gitdtpj → git에서`, `안녕, git 봐!`, `hello, 안녕.` | **100.0%** (10/10) |
| `filename` | `README.md`, `index.html`, `package.json` (`v6.rs` KO모드 1건만 미탐) | **88.9%** (8/9) |

---

### 부문 5 · 정상어 보존 / 오탐 방어 (Guard FP)
- **평가 내용**: 정상적인 한국어·영어 문장을 그대로 입력했을 때 입력기가 불필요하게 훼손하는 토큰 비율 (낮을수록 우수).
- **Orot v6.2 성적**:
  - **정상 한국어 Holdout** (1,000문장): **토큰 오탐 0.64%** (vs `v5.0` 2.55%, **4배 개선**)
  - **정상 영어 Holdout** (1,777토큰): **토큰 오탐 0.06%** (1/1,777)

---

### 부문 6 · 시스템 효율성 (비신경망 · 무의존 Rust 코어)
| 항목 | Orot v5.0 | **Orot v6.2 (`orot/2`)** |
| :--- | :---: | :---: |
| 모델 파일 크기 | ~11 MB | **9.46 MB** |
| 모델 로드 시간 | 104.2 ms | **69.4 ms** |
| 메모리 점유 (Peak RSS) | 77.0 MB | **31.3 MB (-59%)** |
| 단어당 추론 지연 | ~250 µs | **155 ~ 185 µs (< 0.2 ms)** |
| 외부 런타임 / GPU | 없음 | **없음 (Pure std Rust + WASM 386 KB)** |

---

## 3. 재현 실행 방법

```bash
# 1. Rust 코어 + ML 단위 테스트 (30건)
cargo test --workspace
cargo test --manifest-path crates/orot-ml/Cargo.toml

# 2. 부문 1·2·3 공식 벤치마크 (eval_v6)
cargo run --release --manifest-path crates/orot-ml/Cargo.toml --example eval_v6 -- models/model_v6.orot

# 3. 부문 4 컴퓨터 실사용 다상황 벤치마크 (72건, OrotEngine + V6 End-to-End)
cargo build --release -p orot-tsf --bin orot-daemon
python3 ml/scripts/eval_computer.py
```

---

## 4. 향후 성능 개선 메모: 코퍼스 도메인 비중 설계

현재 모델의 잔여 오답(`dlrjgit → 이거햣`, `db cjfl → 유 처리`, `sms → 는`, `github`/`json`/`npm`/`llm` 미등재 등)은 알고리즘 한계보다 **학습 코퍼스 도메인 편향**에서 기인합니다.
- 일반 뉴스·위키 코퍼스만 쓰면 개발/업무용 짧은 영문 약어(`git`, `db`, `pr`, `ci`, `cli`, `npm`, `json`, `llm`, `api`)의 `en_vocab` 및 `EN_KEY5` 빈도가 지나치게 낮게 추정됩니다.
- 반대로 개발 코퍼스 비중을 과도하게 높이면 일상 한국어 오탐(Guard FP)이 올라갈 수 있습니다.
- **권장 코퍼스 혼합 비율(실험 후보)**:
  - **일상·구어·메신저 한국어 55%** + **뉴스·위키 문어체 25%** + **한영 혼용 개발·IT 문서/로그 20%**
  - 모든 도메인 비중 실험은 반드시 위 **부문 1~5 전체**(특히 부문 5 Guard FP)를 동시 검증해 파레토 개선 시에만 반영합니다.

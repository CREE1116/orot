# 트랙 2 핸드오프: 한/영 전환 + 두벌식 오타 통합 ML 모델

> **지난 기록입니다.** ML 작업을 처음 나눌 때 쓴 핸드오프입니다. 지금 구조는 [ML_ARCHITECTURE.md](ML_ARCHITECTURE.md), 모델 파일은 [OROT_FORMAT.md](OROT_FORMAT.md)를 보세요.

이 문서는 **오롯(Orot)의 ML 트랙(트랙 2)**을 별도 세션에서 독립적으로 진행하기 위한 핸드오프입니다.
입력기 껍데기(트랙 1: Swift macOS IMK + Rust `Composer`/`Engine`)는 다른 세션에서 구축하며, 두 트랙은 `crates/orot-core`의 `Advisor` 트레이트로 연결됩니다.

---

## 1. 목표와 절대 제약

### 수행해야 할 두 가지 과제 (하나의 모델/파이프라인으로 통합)
1. **자연스러운 한/영 전환**
   - 단어 단위뿐만 아니라 **키 입력 흐름** 기준으로 판단:
     - 영어 + 한글 조사 (`shiftrk` → `shift가`, `git으로`, `API를`)
     - 문맥 기반 확정 (`so help` → 영어)
     - 초성/자모 채팅체 (`dd` → `ㅇㅇ`, `rr` → `ㄱㄱ`, `zz` → `ㅋㅋ`, `bb` → `ㅠㅠ`)
2. **두벌식 빈발 오타 완화**
   - Shift 누락/지연 (`햇다→했다`, 쌍자음 오입력)
   - 빠른 타자 시 자모 순서 뒤바뀜
   - 인접 키 치환, 누락/삽입 등 PC 두벌식 고빈도 오타

### 절대 제약
- **신경망(Neural Net / Transformer / RNN 등) 사용 금지.** 통계적·확률적 비신경망 ML 모델(언어별 키 n-gram, 단어 트리/Trie, Noisy Channel / WFST / Viterbi·Beam 등)로 구현한다.
- **1순위 지표 = 정상 입력을 망친 비율(False Positive) 0.1% 이하.** 맞게 친 걸 잘못 바꾸는 게 못 바꾸는 것보다 훨씬 나쁘다. 확신이 기준치 미만이면 절대 손대지 않는다.
- **속도**: 키당 1ms 미만 (Rust 추론 기준).
- **설명 가능성**: 왜 바꿨는지(또는 안 바꿨는지) 점수/근거를 수치로 출력할 수 있어야 한다.
- **추론 코어 언어**: **Rust** (`crates/orot-core`). 데이터 전처리·실험·학습 스크립트는 Rust 또는 Python 자유롭게 사용 가능하지만, 최종 추론 모델은 `orot-core`에서 바로 로드·실행돼야 한다.

---

## 2. 사용 가능한 데이터 자원

### 2-1. 레포 내 보존 자원 (`ark/`)
- `ark/data/ko_50k.txt`, `ark/data/en_50k.txt`: OpenSubtitles 2018 단어 빈도 목록 (CC-BY-SA 4.0)
- `ark/model/keymodel.tsv`: 이전 4-gram 나이브 베이즈 기본 모델 (72,369줄, 참고 및 베이스라인 비교용)
- `ark/model/train-output.txt`: 이전 모델 단어 단위 기준 수치 (단어 끝 한글 99.6%, 영어 99.7%)
- `ark/eval/cases.tsv`: 수동 작성 평가 사례 41개 (섞어쓰기, 잘리면 안 되는 영단어, 짧은 말, 초성, 문맥 등)
- `ark/personal/learnedWords.json`, `ark/personal/personal.tsv`: 실제 사용 개인 기록 (잘못 배운 사례 포함 — 온라인 학습 방어 테스트 재료)
- 이전 모델의 세부 규칙과 교훈은 `docs/MODEL.md`, `ark/README.md` 참고.

### 2-2. AI Hub 오타 데이터 (사용자 신청 완료 · API 키 보유)
- **데이터셋**: AI Hub `71560` — **인터페이스(자판/음성)별 고빈도 오류 교정 데이터**
  - URL: `https://aihub.or.kr/aihubdata/data/view.do?currMenu=115&topMenu=100&aihubDataSe=data&dataSetSn=71560`
  - 구성: 총 290,500문장 중 **PC 쿼티(두벌식) 자판 오탈자** 포함 (모바일 천지인, STT 음성 오류 등은 필터링해서 제외할 것!)
  - 활용 3가지:
    1. **오타 채널 모델 학습**: `(오타 문장, 정답 문장)`을 두벌식 키 시퀀스로 변환해 실제 키 단위 오류 분포 $P(\text{입력 키열} \mid \text{원래 키열})$ (Shift 누락/지연, 인접 키, 순서 도치, 누락/삽입) 추정.
    2. **한국어 문장 말뭉치**: 정답 문장에서 단어 빈도(단어 트리), 바이그램/문맥, 조사 패턴 추출.
    3. **평가 세트**: 학습/검증/평가 분할(절대 누수 금지)로 **오타 교정률**과 **정상 문장 오탐률**을 동시에 측정.
- *참고*: 대용량 데이터 파일은 `.gitignore`에 추가해 git에 커밋하지 말고, 재현 가능한 전처리/학습 스크립트와 경량 모델 파일만 관리할 것.

---

## 3. 트랙 1과의 인터페이스 계약 (`crates/orot-core/src/advisor.rs`)

트랙 1(`orot-core`)이 정의하는 `Advisor` 트레이트에 모델을 꽂으면 입력기에 즉시 연동됩니다.

```rust
pub trait Advisor: Send {
    /// 단어 입력 중(매 글자 키) 호출. 확신이 매우 높을 때만 중간 제안 반환.
    fn on_key(&mut self, ctx: &AdvisorContext) -> Option<Suggestion>;

    /// 단어 경계(Space, Enter, 문장부호 등)에서 호출.
    /// 한/영 전환·섞어쓰기·두벌식 오타 교정의 주 판단 지점.
    fn on_word_end(&mut self, ctx: &AdvisorContext) -> Option<Suggestion>;

    /// 사용자의 수락/취소 신호로 온라인 개인화 학습 수행.
    fn feedback(&mut self, signal: Feedback);
}
```

- `AdvisorContext`에 들어오는 정보:
  - `keys: &[KeyStroke]` — 현재 단어의 원시 키 시퀀스 (`key: char` + `shift: bool`)
  - `mode: Mode` — 현재 입력 모드 (`Korean` / `English`)
  - `manual_switch: bool` — 방금 사용자가 직접 한영 키를 눌렀는지 여부
  - `prev_words: &[PrevWord]` — 직전 단어들의 모드/텍스트(문맥용)
  - `app_profile: AppProfile` — `Normal` / `Electron` / `Terminal`
- `Suggestion`:
  - `text: String` — 대체할 최종 문자열 (NFC 완성형 한글/영문/혼합)
  - `mode: Mode` — 이 단어 이후 이어갈 모드
  - `reason: SuggestionReason` — `AutoLangSwitch` / `MixedLang` / `Choseong` / `TypoCorrection`
  - `score: f32` — 판단 근거 점수
- **주의**:
  - 일렉트론 인라인 안정성과 깜빡임 억제를 위해, **오타 교정은 기본적으로 `on_word_end`(단어 끝)**에서만 제안하는 것을 권장합니다. `on_key`는 기존 모델의 `midMargin`처럼 오탐 0%에 가까운 확실한 한/영 전환에만 제한적으로 사용하세요.
  - **단어 연결 부호(`-`, `'`, `_`)**: `n-gram`, `don't`, `foo_bar` 같은 토큰이 중간에서 잘리지 않도록 코어 엔진이 `-`, `'`, `_`를 `ctx.keys` 안에 그대로 포함해 전달합니다. 모델은 연결 부호가 포함된 토큰을 통째로 판단해야 하며, `n` 같은 1글자 조각을 성급히 바꾸지 않아야 합니다.
  - **한영 키 되돌리기 계약**: 코어 엔진은 `Advisor`가 자동 전환(`Suggestion`)을 발생시킨 단어에서만 한영 키를 "단어 뒤집기 + `Feedback::RevertedByLangKey`"로 처리합니다. 일반 입력 중 한영 키는 앞 글자를 그대로 확정하고 다음 글자부터 반대 언어로 전환합니다 (`shift` + 한영 + `가`).

---

## 4. 권장 진행 순서

1. **AI Hub `71560` 다운로드 및 PC 두벌식 필터링**
   - 사용자가 가진 AI Hub 키로 데이터 확보 (또는 로컬 경로 확인).
   - PC 쿼티(두벌식) 오타 쌍만 분리하고, Train / Dev / Test 분할 고정.
   - 두벌식 키 시퀀스 기준으로 오류 유형별 빈도표(Shift 누락, 순서 바뀜, 인접 키, 자모 탈락 등) 먼저 뽑아보기.
2. **통합 평가 하네스 구축 (가장 먼저)**
   - 평가 시나리오:
     - A. 한영 키 안 누름 (한/영·섞어쓰기·초성·문맥: `ark/eval/cases.tsv` + 합성 문장)
     - B. 한영 키 제때 누름 (오탐 측정 — 손대면 안 됨)
     - C. 두벌식 오타 문장 (AI Hub 71560 Test — 교정률)
     - D. 정상 한국어 문장 (AI Hub 71560 정답 문장 — 오탐률)
   - 핵심 지표표: **정상 입력 오탐률(1순위)**, 한/영 전환율, 섞어쓰기 정답률, 오타 교정률, 키당 지연시간(µs).
   - 기존 `ark/model/keymodel.tsv` 베이스라인 점수부터 기록.
3. **언어 모델 고도화 (비신경망)**
   - `keymodel`을 "점수 차이"에서 **언어별 개별 확률 $\log P(k \mid \text{lang})$** 로 변경.
   - 단어 트리(Trie: prefix 빈도 합 포함) + 한국어 조사 목록 + 초성 말 + 앱별 사전 확률.
   - 2-상태 비터비 디코더로 단어 내 전환(`shift가`)·문맥(`so help`) 해결.
4. **두벌식 오타 채널 + 통합 디코더**
   - AI Hub 71560 Train에서 키 단위 혼동 행렬/편집 비용 학습.
   - 제한된 편집 거리(예: Shift 토글, 인접 키, 인접 2키 도치 등)로 후보 생성 → $P(\text{키열} \mid \text{후보}) \cdot P_{\text{LM}}(\text{후보})$ 점수 계산.
   - **강한 마진 필터링**으로 오탐률 0.1% 이하 유지하면서 교정률 극대화.
5. **온라인 개인화 학습 v2**
   - `docs/MODEL.md` 교훈 반영: 배운 기록이 모델을 무조건 덮어쓰지 않고 **증거(가산 점수)**로 작용, 2키 미만 학습 금지, 기본 모델 사전 확률($\beta$) 유지, 시간 감쇠.
6. **`orot-core::Advisor` 구현 및 직렬화 포맷 확정**
   - 경량 바이너리/TSV 모델 파일을 `orot-core`에서 로드해 키당 1ms 미만으로 동작 검증.

---

## 5. 잊지 말아야 할 과거 교훈 (`ark/README.md` 요약)

- 배운 말 한 줄이 모델을 무조건 이기면 `dh`(오)가 영어로 굳거나 `o`가 `ㅐ`로 굳는 사고가 난다 → 반드시 점수에 더하는 증거 + 2키 미만 학습 금지.
- 개인 기록 몇 개가 `hello` 같은 흔한 단어를 뒤집지 않게 기본 모델 스무딩(기존 $\beta=30$)과 "다음 단어까지 안 고치면 그때 약하게 학습" 원칙 유지.
- 채팅 자모(`ㅋㅋ`, `ㅎㅎ`, `ㅠㅠ`, `ㅇㅇ`, `ㄱㄱ` 등)가 학습 데이터에 없으면 한글 모드에서 `zz`, `dd`로 오변환된다.
- 한글 후보가 완성형으로 조합되지 않는(낱자모가 남는) 경우, 초성 말이 아니면 한글로 바꾸지 않는다.

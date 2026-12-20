# 오롯 (Orot)

두벌식 오타 완화 · 일렉트론 한글 깨짐 완화 · 자연스러운 한/영 전환을 함께 푸는 입력기. 생각을 오롯이 한 흐름으로.

- **코어**: Rust (`crates/orot-core`, `crates/orot-ffi`)
- **macOS 입력기**: Swift `InputMethodKit` (`macos/OrotIM`)
- **트랙 분리**: 트랙 1(강건한 입력기)과 트랙 2(비신경망 통합 ML 모델)가 `Advisor` 인터페이스로 연결됩니다.

| 문서 | 내용 |
|---|---|
| [docs/DESIGN.md](docs/DESIGN.md) | 3대 목표, 2트랙 구조, 일렉트론 방어 전략, 정한 것 |
| [docs/ML_HANDOFF.md](docs/ML_HANDOFF.md) | 트랙 2(한/영 + 오타 비신경망 ML) 독립 세션용 핸드오프 |
| [docs/MODEL.md](docs/MODEL.md) | 이전(`pre-ark`) 모델 구조, 판단·학습 규칙, 한글 처리 규칙 |
| [ark/README.md](ark/README.md) | 겪어서 알게 된 것, 보존한 데이터·모델·평가 사례·개인 기록 |

이전 구현(메뉴바 앱 + Swift IMK 시제품)은 git 태그 `pre-ark`.

## 데이터

`ark/data`의 단어 빈도 목록은 [hermitdave/FrequencyWords](https://github.com/hermitdave/FrequencyWords) (OpenSubtitles 2018), CC-BY-SA 4.0.

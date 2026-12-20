# 오롯 (Orot)

한/영을 신경 쓰지 않고 치면 알아서 맞게 나오는 맥 입력기. 생각을 오롯이 한 흐름으로.

지금은 코드 없이 기획과 자원만 있다. 다시 만드는 중.

| 문서 | 내용 |
|---|---|
| [docs/DESIGN.md](docs/DESIGN.md) | 목표, 원칙, 앞으로 갈 구조, 단계, 정한 것 |
| [docs/MODEL.md](docs/MODEL.md) | 지금까지의 모델 구조, 학습 절차, 판단·학습 규칙, 한글 처리 규칙 |
| [ark/README.md](ark/README.md) | 겪어서 알게 된 것, 보존한 데이터·모델·평가 사례·개인 기록, 기준 수치 |

이전 구현(메뉴바 앱 + InputMethodKit 입력기 시제품)은 git 태그 `pre-ark`.

## 데이터

`ark/data`의 단어 빈도 목록은 [hermitdave/FrequencyWords](https://github.com/hermitdave/FrequencyWords) (OpenSubtitles 2018), CC-BY-SA 4.0.

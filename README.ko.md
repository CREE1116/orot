<div align="center">

<img width="108" alt="Orot" src="site/assets/AppIcon.svg" />

# 오롯 (Orot)

**한/영 신경 쓰지 않고 치면 알아서 맞게 나오는 맥 입력기**

구독료도, 클라우드 전송도 없이. 한/영 전환, 두벌식 오타, 디스코드 한글 깨짐까지 내 맥 안에서 조용히 해결합니다.

[![Website](https://img.shields.io/badge/Website-cree1116.github.io/orot-15803D?style=for-the-badge)](https://cree1116.github.io/orot/)
[![Platform](https://img.shields.io/badge/macOS-Apple_Silicon-1d1d1f?style=for-the-badge&logo=apple&logoColor=white)](#설치)

<a href="README.md">English</a> · <b>한국어</b> &nbsp;|&nbsp;
<a href="https://cree1116.github.io/orot/">웹사이트</a> ·
<a href="#설치">설치</a> ·
<a href="#개발자용-상세-정보">개발자 정보</a>

</div>

---

## 왜 오롯인가요?

맥에서 한글을 칠 때 누구나 한 번쯤 겪는 세 가지 짜증을 한 번에 없애려고 만들었습니다.

- **한/영 전환이 편해집니다**: 한영 키를 매번 누르지 않아도 되고, 눌러야 할 때도 딜레이나 글자 씹힘이 없습니다. 입력 소스를 오롯 하나로 고정해 두고 메뉴바의 `한` / `A`로 현재 상태를 바로 확인하세요.
- **자주 나는 두벌식 오타를 줄여줍니다**: 급하게 치다 Shift를 덜 눌러 `햇다`가 되거나 자모가 살짝 엇갈려도 자연스럽게 바로잡아 줍니다. **맞게 친 글자는 절대 망치지 않는 것**을 가장 중요하게 생각합니다.
- **디스코드·슬랙·노션에서 한글이 덜 깨집니다**: 엔터를 눌렀는데 마지막 글자가 사라지거나 두 번 찍히고, 자음이 분리되는 답답한 현상을 입력기 단계에서 완화합니다.

## 이렇게 입력됩니다

| 내가 친 것 | 오롯이 적어 주는 것 |
| :--- | :--- |
| 영문 상태에서 깜빡하고 `dkssud` | `안녕` |
| 한영 키 없이 `shiftrk` | `shift가` |
| 급하게 Shift 덜 누른 `햇다` | `했다` |
| `n-gram`, `don't` 처럼 기호가 섞인 말 | 중간에 끊기지 않고 `n-gram`, `don't` 그대로 |
| `shift` 치고 한영 키 누른 뒤 `가` | 앞 글자를 망가뜨리지 않고 `shift가` |
| 디스코드에서 `안녕` 치고 바로 `Enter` | 끝 글자 증발·중복 없이 `안녕` 그대로 전송 |

## 매일 쓰면서 거슬렸던 디테일까지

- **한글에서도 `₩` 대신 `` ` ``**: 마크다운이나 터미널을 칠 때 한글 모드에서 `₩`가 찍혀 흐름이 끊기지 않습니다. (`Shift`는 그대로 `~`)
- **Caps Lock 짧게 = 한/영, 0.5초 길게 = 대소문자**: 누르는 순간 지연 없이 전환되고, 0.5초 길게 누르면 Caps Lock이 켜집니다. Caps Lock이 켜진 상태에선 한글 쌍자음(`ㅃㅉㄸㄲㅆ`)과 쌍모음(`ㅒㅖ`)을 편하게 칠 수 있습니다.
- **손에 익은 맥 방식 지우기 (`⌫`)**: 마지막 글자는 자모 하나씩, 앞 글자부터는 글자 단위로 지워집니다. (`값이`는 ⌫ 세 번에 깔끔하게 지워집니다.)
- **ESC 누르면 바로 영문**: Vim이나 터미널을 쓸 때 ESC 한 번으로 영문 모드로 돌아옵니다.
- **100% 내 맥 안에서만**: 내가 친 글자는 외부 서버로 단 한 글자도 나가지 않습니다. 인터넷이 없어도 똑같이 작동합니다.

---

## 설치

> macOS (Apple Silicon) · 현재는 소스에서 직접 설치하는 초기 버전입니다.

```sh
git clone https://github.com/CREE1116/orot.git
cd orot
./macos/install.sh
```

1. **시스템 설정 → 키보드 → 입력 소스 → 편집 → `+`**에서 **한국어 → 오롯**을 추가합니다.
2. 같은 화면에서 **「Caps Lock 키로 ABC 입력 소스 전환」**을 끄고, 입력 소스를 **오롯**으로 선택해 두세요.
3. 메뉴바에 나타나는 `한` / `A`를 누르면 **오롯 설정…**에서 원하는 기능을 켜고 끌 수 있습니다.

---

<details>
<summary id="개발자용-상세-정보"><strong>개발자용 상세 정보 (아키텍처 · 문서)</strong></summary>

- **코어**: 크로스플랫폼 Rust (`crates/orot-core`, `crates/orot-ffi`) — 두벌식 조합기, 일렉트론 경계 처리 엔진, 비신경망 ML 연동용 `Advisor` 트레이트, 진단 링버퍼
- **macOS 입력기**: Swift `InputMethodKit` (`macos/OrotIM`) — 앱 프로파일 감지기, HID Caps Lock 매핑, 메뉴바 UI·설정·온보딩
- **문서**: [docs/DESIGN.md](docs/DESIGN.md) · [docs/ML_HANDOFF.md](docs/ML_HANDOFF.md) · [docs/MODEL.md](docs/MODEL.md)
- **데이터 출처**: `ark/data`의 단어 빈도 목록은 [hermitdave/FrequencyWords](https://github.com/hermitdave/FrequencyWords) (OpenSubtitles 2018), CC-BY-SA 4.0.

</details>

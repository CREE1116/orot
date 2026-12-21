<div align="center">

<img width="96" alt="오롯" src="site/assets/AppIcon.svg" />

# 오롯

**생각, 오롯이.**

<b>한국어</b> · <a href="README.en.md">English</a> &nbsp;|&nbsp;
<a href="https://cree1116.github.io/orot/">직접 쳐보기</a> ·
<a href="https://github.com/CREE1116/orot/releases/latest">다운로드</a> ·
<a href="#설치">설치</a>

</div>

---

- **한/영 전환** — `dkssud` → `안녕`, `shiftrk` → `shift가`
- **오타 교정** — `햇다` → `했다`, 맞게 친 글자는 건드리지 않음
- **깨짐 완화** — 디스코드·슬랙·노션에서 끝 글자 증발·중복·분리 완화
- **디테일** — 한글에서 `₩` 대신 `` ` `` · `Caps Lock` 짧게 전환 / 길게 대소문자 · `ESC` 영문 · 100% 로컬

---

## 설치

### Homebrew
```sh
brew tap CREE1116/orot https://github.com/CREE1116/orot
brew install --cask orot
```

### DMG
[최신 릴리즈](https://github.com/CREE1116/orot/releases/latest)에서 `.dmg`를 받아 `install.command`를 실행하세요.

설치 후 **시스템 설정 → 키보드 → 입력 소스 → `+` → 한국어 → 오롯**을 추가하고,  
**「Caps Lock 키로 ABC 입력 소스 전환」**을 끄면 지연 없이 동작합니다.

> **모델(`.orot`) 핫스왑** — `~/Library/Application Support/orot/model.orot`에 덮어쓰거나 메뉴바 → 설정 → `교체…`로 재시작 없이 적용됩니다.  
> **자동 업데이트 감지** — GitHub Releases에 새 버전이 올라오면 메뉴바에서 알려줍니다.

---

<details>
<summary><strong>개발자 정보</strong></summary>

- **Core**: Rust (`crates/orot-core`, `crates/orot-ml`, `crates/orot-ffi`, `crates/orot-wasm`)
- **macOS Shell**: Swift `InputMethodKit` (`macos/OrotIM`)
- **Docs**: [DESIGN.md](docs/DESIGN.md) · [ML_HANDOFF.md](docs/ML_HANDOFF.md) · [MODEL.md](docs/MODEL.md)
- **Data**: `ark/data` — [hermitdave/FrequencyWords](https://github.com/hermitdave/FrequencyWords) (CC-BY-SA 4.0)

</details>

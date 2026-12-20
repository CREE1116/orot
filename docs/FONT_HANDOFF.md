# 폰트·브랜드 트랙 핸드오프: 오롯 직결체 (`Orot Direct`) & 심볼

이 문서는 **오롯(Orot) 전용 직결식 타자기 서체(`Orot Direct`)와 브랜드 심볼**을 별도 세션에서 완성도 있게 제작하기 위한 핸드오프입니다.

---

## 1. 목표

- **서체**: 1985년 공병우 박사의 **직결식(빨랫줄 탈네모틀)** 타자기 감성을 현대적으로 재해석한 **100% 자체 제작 SIL OFL 1.1 서체 (`Orot Direct`)**
  - 용도: 오롯 웹사이트 헤드라인 · 타이핑 데모 · 앱 아이콘 · macOS 메뉴바 `한` / `A`
  - 본문/설정 UI는 `Pretendard`가 담당하므로, `Orot Direct`는 **디스플레이·타이핑 포인트 서체**로 최적화한다.
- **브랜드 디자인 언어** (`docs/DESIGN.md` §6):
  - **색상**: 타자지 `#F4F4F1` / 순백 `#FFFFFF` · 카본 리본 `#141414` · 레드 리본 `#D64026` (또는 시안 보드에서 확정한 팔레트)
  - **심볼**: 단순 `"한"` 글자 배지 대신 추상 조형 (`O |` 오롯한 원+커서, 빨랫줄 리듬, 경계 없는 두 조각 등) 확정 후 `site/assets/AppIcon.svg` 반영

---

## 2. 지금까지의 프로토타입과 교훈 (`tools/font/build_orot_direct.py`)

### 이미 구축된 파이프라인
- `tools/font/build_orot_direct.py`: Python `fontTools` + `skia-pathops` + `brotli`로 **초성(3벌: 오른쪽/아래쪽/복합 모음) 57개 + 중성(받침 유/무) 42개 + 종성 27개**만 조합해 **유니코드 한글 완성형 11,172자 전체 + 호환 자모 + ASCII**를 TrueType 합성 글리프로 생성.
- 결과물 크기: `.ttf` 약 520 KB, `.woff2` **~33 KB** (초경량).

### 1차 프로토타입의 한계 (다음 세션에서 해결할 점)
- Python 좌표 직선·원호만으로는 **가로/세로 획 굵기 대비(optical modulation)**, **곡선 오버슈트**, **영문 소문자(`g`, `a`, `s`, `e`) 베지어 조형**의 미감을 살리기 어려움.
- 둥근 끝처리(round cap)는 다소 장난감 같고, 단순 직각(square cap)은 기계적으로 딱딱함 → 진짜 서체 디자이너 수준의 미세한 곡률/획 대비 필요.

### 권장 제작 방식 (하이브리드 파이프라인)
1. **영문·숫자·문장부호**: 이미 완성도가 검증된 OFL 고정폭/타자기 서체(**IBM Plex Mono**, **Space Mono**, **JetBrains Mono** 등)의 글리프를 가져와 메트릭·획 두께를 맞춤.
2. **한글 자모 컴포넌트 (~70~100개)**:
   - 무료 폰트 에디터(**Fontra** 웹 에디터 / **FontForge** / **Glyphs**)에서 자모 컴포넌트만 베지어 곡선(SVG 또는 UFO)으로 정교하게 디자인.
   - `build_orot_direct.py`가 해당 SVG/UFO 자모 컴포넌트 + 영문 글리프를 읽어 **11,172자 완성형 `.ttf` / `.woff2`**로 자동 합성하도록 연결.

---

## 3. 반드시 지켜야 할 TrueType / macOS / MS Word 기술 교훈

1차 검증에서 직접 겪어 해결한 함정들 (절대 되돌리지 말 것):
1. **`hmtx` LSB == `glyf` `xMin` 일치 필수**:
   - 컴포넌트 글리프의 `lsb`를 `0`으로 두면 Pillow/FreeType에서는 멀쩡해 보여도 **macOS CoreText와 MS Word에서 모음 `ㅣ` 등이 왼쪽으로 밀려 초성과 겹친다** (`이`→`p` 깨짐).
   - 반드시 모든 글리프에 `g.recalcBounds(glyf_table)` 후 `metrics[name] = (adv, g.xMin)`을 설정할 것.
2. **합성 글리프 플래그**:
   - `comp.flags = 0x0002` (`ARGS_ARE_XY_VALUES`)만 사용. `0x0004` (`ROUND_XY_TO_GRID`)를 켜면 폰트 크기에 따라 글자 위치가 미세하게 튈 수 있다.
3. **MS Word 한글 폰트 인식 (`OS/2` 테이블)**:
   - `ulUnicodeRange1` (Basic Latin + Hangul Jamo), `ulUnicodeRange2` (Hangul Compat Jamo + Hangul Syllables), `ulCodePageRange1` (Latin 1 + **bit 19 Korean Wansung**)을 반드시 설정할 것.
4. **macOS 폰트 캐시 주의**:
   - `~/Library/Fonts/`에 같은 버전 번호로 덮어쓰면 크기에 따라 옛 캐시와 새 폰트가 섞여 보인다. 수정 시 `version`/`fontRevision`을 올리고 `atsutil databases -removeUser` 후 Word/앱을 재시작해 검증할 것.
5. **검증은 반드시 macOS CoreText로**:
   - Pillow가 아니라 Swift `NSAttributedString` / CoreText로 PNG를 렌더링해 `오롯이 우리 글씨로 shift가 값이`를 확인할 것.

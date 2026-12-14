# gksrmf

맥 한글 입력 불편을 한 번에 푸는 메뉴바 앱. 이름은 "한글"을 영문 자판으로 친 것.

| 기능 (메뉴에서 각각 켜고 끔) | 설명 |
|---|---|
| Caps Lock 즉시 한영 전환 | 키를 뗄 때까지 기다리지 않고 누르는 순간 전환. 0.5초 넘게 누르면 입력 소스는 그대로 두고 Caps Lock만 토글 |
| 한글 + Caps Lock 쌍자음 고정 | 한글에서 Caps Lock이 켜져 있으면 ㅃㅉㄸㄲㅆㅒㅖ로 입력 (맥 한글 입력기는 Caps Lock을 무시함) |
| ESC → 영어 | 한글일 때 ESC를 누르면 영어로. ESC는 앱에 그대로 전달 (vim 등) |
| 한글에서 ₩ 대신 ` | 한글 두벌식에서 ₩ 키로 `를 입력. ⌥₩는 ₩ |
| 앱별 자동 영어 | 터미널·iTerm·Ghostty·Warp·kitty·Alacritty로 가면 자동으로 영어. 메뉴의 "‘앱’도 자동 영어로 (지금 앱)"으로 지금 쓰던 앱을 추가·제거 |
| macOS 입력 메뉴 아이콘 숨기기 | 메뉴바의 기본 입력 소스 아이콘과 "한"/"A"가 겹치지 않게. 원래 보이던 경우만 숨기고 종료 때 되살림 |
| 로그인 시 실행 | 메뉴에서 켜고 끔 |
| ⌃⌥K 선택 글자 한↔영 변환 | `dkssud` ↔ `안녕`처럼 잘못 친 글자를 선택하고 변환. 입력 소스도 결과 언어로 바뀜 |
| 다운로드·데스크탑 파일 이름 NFC | 압축 해제나 윈도우와 주고받기로 자모가 분리된(NFD) 이름을 완성형(NFC)으로 |
| 폴더 골라서 파일 이름 NFC로… | 윈도우로 보내기 전 등에 직접 고른 폴더를 변환 |

메뉴바에 "한"/"A"가 표시된다. 설정 창은 없고, 이 메뉴에서 기능마다 체크로 켜고 끈다(기본 모두 켜짐).

## 빌드와 실행

```bash
./build.sh                 # 테스트 → build/gksrmf.app
open build/gksrmf.app
```

1. **시스템 설정 → 개인정보 보호 및 보안 → 손쉬운 사용**에서 gksrmf를 켠다. ad-hoc 서명이라 다시 빌드할 때마다 권한을 다시 줘야 한다. 켜도 적용이 안 되면 `tccutil reset Accessibility local.gksrmf` 후 다시 실행.
2. Caps Lock 초록불을 쓰려면 시스템 설정 → 키보드 → 입력 소스 편집…에서 **"Caps Lock 키로 ABC 입력 소스 전환"을 끈다.** 켜져 있으면 키보드 드라이버가 불을 직접 관리한다.

## 바꾸는 것과 복원

- 키보드마다 Caps Lock→F19 매핑(`UserKeyMapping`)을 넣는다. 다른 매핑은 건드리지 않는다.
- "이전 입력 소스 선택" 단축키(`com.apple.symbolichotkeys` 60번)를 F19로 바꾼다. 원래 값은 `defaults read local.gksrmf originalHotkey60`에 저장된다.
- macOS 입력 메뉴 아이콘이 보이고 있었다면 숨긴다(`com.apple.TextInputMenu visible`).
- 앱을 종료하면(SIGTERM 포함) 모두 원래대로 돌린다. 매핑은 재부팅해도 사라진다.

## 원리

[gksdud](https://github.com/codingnoye/gksdud)(Apache-2.0)의 한영 전환 원리([docs/tricks.md](https://github.com/codingnoye/gksdud/blob/main/docs/tricks.md))를 참고했고 코드는 새로 짰다. Caps Lock을 F19로 바꾸고 전환 단축키를 F19로 맞춘다. 키를 누르는 순간 이벤트 탭이 그 키를 막고 F19 누름·뗌을 HID 단계에 바로 보낸다. 그래서 키를 뗄 때가 아니라 누를 때 전환된다.

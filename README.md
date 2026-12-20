# gksrmf

안 씹히는 맥 한영 전환 메뉴바 앱. 이름은 "한글"을 영문 자판으로 친 것.

| 기능 | 설명 |
|---|---|
| 누르는 순간 한영 전환 | 키를 뗄 때까지 기다리지 않아서 빠르게 쳐도 안 씹힘. 0.5초 넘게 누르면 입력 소스는 그대로 두고 Caps Lock만 토글 |
| 한영 키 직접 기록 | 기본은 Caps Lock. 설정 창에서 "키 추가"를 누르고 원하는 키(오른쪽 ⌘ 등)나 조합(⇧Space 등)을 눌러 더함 |
| 앱마다 마지막 한/영 기억 | 앱으로 돌아가면 그 앱에서 마지막으로 쓰던 한/영으로. 설정 창에서 앱별로 보고 고치고 지움 |
| 한글 + Caps Lock 쌍자음·쌍모음 | 한글에서 Caps Lock이 켜져 있으면 ㅃㅉㄸㄲㅆㅒㅖ (맥 한글 입력기는 Caps Lock을 무시함) |
| 한글에서 ₩ 대신 ` | ⌥₩는 ₩ |
| ESC → 영어 | 한글일 때 ESC를 누르면 영어로. ESC는 앱에 그대로 전달 (vim 등) |
| 잘못 친 한/영 자동 변환 | 영어 상태로 친 한글(dkssud → 안녕)과 한글 상태로 친 영어(ㅗ디ㅣㅐ → hello)를 바꿈. 키 순서 n-gram 모델로 판단하고 평소 입력·고친 것으로 계속 배움. 바로 ⌫면 되돌림 |

메뉴바 "한"/"A" 메뉴에서 기능을 바로 켜고 끄고, "설정…"(⌘,)에서 한영 키와 앱 목록을 관리한다. 처음 실행하면 소개와 권한 설정 안내가 나온다.

## 빌드와 실행

```bash
./build.sh                 # 테스트 → build/gksrmf.app
open build/gksrmf.app
```

- 손쉬운 사용 권한이 필요하다. ad-hoc 서명이라 다시 빌드할 때마다 권한을 다시 줘야 하고, 켜도 안 먹으면 `tccutil reset Accessibility local.gksrmf` 후 다시 실행.
- Caps Lock 초록불을 쓰려면 키보드 → 입력 소스 편집…에서 **"Caps Lock 키로 ABC 입력 소스 전환"을 끈다.** 켜져 있으면 키보드 드라이버가 불을 직접 관리한다.

## 바꾸는 것과 복원

- 단독 한영 키(Caps Lock, 오른쪽 ⌘ 등)는 키보드마다 F19로 매핑(`UserKeyMapping`)한다. 다른 매핑은 건드리지 않는다. 조합 키는 매핑 없이 이벤트 탭에서 잡는다.
- "이전 입력 소스 선택" 단축키(`com.apple.symbolichotkeys` 60번)를 F19로 바꾼다. 원래 값은 `defaults read local.gksrmf originalHotkey60`에 저장된다.
- 앱을 종료하면(SIGTERM 포함) 둘 다 원래대로 돌린다. 매핑은 재부팅해도 사라진다.

## 원리

[gksdud](https://github.com/codingnoye/gksdud)(Apache-2.0)의 한영 전환 원리([docs/tricks.md](https://github.com/codingnoye/gksdud/blob/main/docs/tricks.md))를 참고했고 코드는 새로 짰다. 한영 키를 F19로 바꾸고 전환 단축키를 F19로 맞춘다. 키를 누르는 순간 이벤트 탭이 그 키를 막고 F19 누름·뗌을 HID 단계에 바로 보낸다. 그래서 키를 뗄 때가 아니라 누를 때 전환된다.

## 키 모델 데이터

`Resources/keymodel.tsv`는 [hermitdave/FrequencyWords](https://github.com/hermitdave/FrequencyWords)의 한국어·영어 단어 빈도 목록(OpenSubtitles 2018, CC-BY-SA 4.0)을 키 순서 n-gram 횟수로 바꾼 것이다. 다시 만들기: `Tools/train.sh` (정확도도 출력).

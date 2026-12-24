# 오롯 for Linux (Fcitx5)

Wayland와 X11을 지원합니다. IBus는 아직 지원하지 않습니다.

패키지(`.deb`, x64·arm64)는 빌드할 때마다 Ubuntu 24.04와 Debian 13에 설치해 확인합니다.

## 빌드와 설치 (Debian 13, Ubuntu 24.04)

Rust(`cargo`)와 아래 패키지가 필요합니다.

```sh
sudo apt install fcitx5 cmake extra-cmake-modules g++ gettext dpkg-dev file \
  libfcitx5core-dev libfcitx5config-dev libfcitx5utils-dev fcitx5-modules-dev
linux/build.sh
sudo apt install ./target/linux/fcitx5-orot_*.deb
fcitx5 -r -d
```

`fcitx5-configtool`에서 **오롯만 남기고 다른 입력기를 모두 지우세요.** 둘 이상 등록하면 Fcitx5가 한/영 키를 먼저 가로채 다른 입력기로 바꿉니다. 영문 입력은 오롯이 직접 처리합니다.

## 사용

- 한/영 전환: `한/영` 또는 오른쪽 `Alt` (설정에서 변경)
- 한/영 빠르게 2번: 자동 ↔ 수동 모드
- `ESC`: 영문 전환 (앱에도 전달)
- `한자` 또는 `F9`: 조합 중인 글자나 선택한 글자를 한자·기호·이모지로 바꾸거나 한/영을 다시 바꿉니다. (설정에서 변경)

## 파일

- `~/.local/share/orot/model.orot`: 있으면 설치된 모델 대신 사용 (Fcitx5 재시작 시 적용)
- `~/.local/share/orot/personal.tsv`: 자주 쓰는 말과 되돌린 말. 이 컴퓨터에만 저장됩니다. 설정에서 배우기를 끌 수 있고, 모두 지우려면 Fcitx5를 끈 뒤 이 파일을 지웁니다.

### 단어와 상용구 직접 넣기

Fcitx5를 끈 뒤(`fcitx5-remote -e`) `personal.tsv`에 한 줄씩 적습니다. 칸은 탭으로 나눕니다.

```
WORD	오롯이	30
SNIP	ㅈㅅ	죄송합니다
```

맥이나 윈도우에서 내보낸 파일도 이 자리에 두면 읽습니다. 이때 단어와 상용구만 옮겨지고 설정은 옮겨지지 않습니다.

모델 파일이 없거나 깨져도 한글 입력과 한/영 전환은 계속 됩니다.

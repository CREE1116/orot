#!/bin/sh
# OrotIM.app을 ~/Library/Input Methods에 설치하고 재시작합니다.
# 주의: 현재 활성화된 입력기가 오롯이면, 제거 전에 다른 입력 소스(ABC 등)로 잠깐 바꾼 뒤 설치하는 것이 안전합니다.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
"$ROOT/macos/build.sh"

DEST="$HOME/Library/Input Methods/OrotIM.app"
mkdir -p "$HOME/Library/Input Methods"
rm -rf "$DEST"
cp -R "$ROOT/build/OrotIM.app" "$DEST"
killall OrotIM 2>/dev/null || true
/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister -f "$DEST"
swift -e "import Carbon; _ = TISRegisterInputSource(URL(fileURLWithPath: \"$DEST\") as CFURL)"
killall TextInputMenuAgent 2>/dev/null || true

echo "Installed $DEST"
echo "처음 설치했다면: 시스템 설정 -> 키보드 -> 입력 소스에서 '오롯'을 추가하세요."

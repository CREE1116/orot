#!/bin/sh
# 입력기를 ~/Library/Input Methods에 설치(덮어쓰기)하고 돌던 것을 끈다. 처음이면 시스템 설정 → 키보드 → 입력 소스에서 오롯 추가
set -e
cd "$(dirname "$0")/.."
DEST="$HOME/Library/Input Methods/OrotIM.app"
rm -rf "$DEST"
cp -R build/OrotIM.app "$DEST"
killall OrotIM 2>/dev/null || true
echo "installed $DEST"

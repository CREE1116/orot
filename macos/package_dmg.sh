#!/bin/sh
set -euo pipefail

VERSION="${1:-0.3.4}"
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
APP="$ROOT/build/OrotIM.app"
STAGE="$ROOT/build/dmg-stage"
DMG="$ROOT/build/OrotIM-${VERSION}-macos.dmg"

"$ROOT/macos/build.sh"

rm -rf "$STAGE" "$DMG"
mkdir -p "$STAGE"
cp -R "$APP" "$STAGE/OrotIM.app"

cat > "$STAGE/설치 안내.txt" <<'EOF'
오롯 (Orot) macOS 설치 안내

1. 가장 간단한 방법 (권장):
   터미널에서 아래 명령으로 설치하거나, 같은 폴더의 install.command 를 실행하세요.
   brew install --cask CREE1116/orot/orot

2. 수동 설치:
   OrotIM.app 을 아래 폴더로 복사하세요.
   ~/Library/Input Methods/OrotIM.app

3. 시스템 설정 → 키보드 → 입력 소스 → '+' → 한국어 → '오롯' 추가.
   (Caps Lock 전환 지연 없이 쓰려면 'Caps Lock 키로 ABC 입력 소스 전환'을 끄세요.)

4. 새 모델(.orot) 핫스왑:
   ~/Library/Application Support/orot/model.orot 에 덮어쓰거나
   오롯 메뉴바 → 설정 → '교체…' 버튼을 누르면 재시작 없이 적용됩니다.
EOF

cat > "$STAGE/install.command" <<'EOF'
#!/bin/sh
set -euo pipefail
SRC="$(cd "$(dirname "$0")" && pwd)/OrotIM.app"
DEST="$HOME/Library/Input Methods/OrotIM.app"
mkdir -p "$HOME/Library/Input Methods"
rm -rf "$DEST"
cp -R "$SRC" "$DEST"
xattr -dr com.apple.quarantine "$DEST" 2>/dev/null || true
killall OrotIM 2>/dev/null || true
/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister -f "$DEST"
swift -e "import Carbon; _ = TISRegisterInputSource(URL(fileURLWithPath: \"$DEST\") as CFURL)"
killall TextInputMenuAgent 2>/dev/null || true
echo "설치 완료: $DEST"
echo "시스템 설정 → 키보드 → 입력 소스에서 '오롯'을 추가하세요."
EOF
chmod +x "$STAGE/install.command"

hdiutil create \
  -volname "Orot ${VERSION}" \
  -srcfolder "$STAGE" \
  -ov \
  -format UDZO \
  "$DMG"

rm -rf "$STAGE"
shasum -a 256 "$DMG"
ls -lh "$DMG"

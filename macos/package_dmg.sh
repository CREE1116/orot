#!/bin/sh
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
# 업데이트할 때 앱 버전과 릴리즈 태그를 맞춰 보므로 Info.plist를 그대로 쓴다
VERSION="$(/usr/libexec/PlistBuddy -c 'Print CFBundleShortVersionString' "$ROOT/macos/OrotIM/Resources/Info.plist")"
APP="$ROOT/build/OrotIM.app"
STAGE="$ROOT/build/dmg-stage"
DMG="$ROOT/build/OrotIM-${VERSION}-macos.dmg"

"$ROOT/macos/build.sh"

rm -rf "$STAGE" "$DMG"
mkdir -p "$STAGE"
cp -R "$APP" "$STAGE/OrotIM.app"

cat > "$STAGE/OrotIM을 두 번 클릭하면 설치됩니다.txt" <<'EOF'
오롯 (Orot) macOS 설치 안내

1. OrotIM을 두 번 클릭하고 [설치]를 누르세요.
   입력기는 응용 프로그램 폴더가 아니라 ~/Library/Input Methods 에서만 동작하며,
   설치하면 알아서 그 자리로 들어갑니다.

2. "열 수 없음" 경고가 나오면 (Apple 공증을 받지 않은 앱이라 처음 한 번 나옵니다)
   시스템 설정 → 개인정보 보호 및 보안 → 아래쪽의 [그래도 열기]를 누르세요.

3. 입력 메뉴에 오롯이 없으면
   시스템 설정 → 키보드 → 입력 소스 → 편집… → + → 한국어 → 오롯을 추가하세요.

다음 버전부터는 메뉴바의 오롯 → 업데이트 확인…에서 바로 업데이트됩니다.
EOF

ICON="$ROOT/macos/OrotIM/Resources/AppIcon.icns"
if [ -f "$ICON" ]; then
  cp "$ICON" "$STAGE/.VolumeIcon.icns"
  SetFile -c icnC "$STAGE/.VolumeIcon.icns" 2>/dev/null || true
  SetFile -a C "$STAGE" 2>/dev/null || true
fi

hdiutil create \
  -volname "Orot ${VERSION}" \
  -srcfolder "$STAGE" \
  -ov \
  -format UDZO \
  "$DMG"

if [ -f "$ICON" ]; then
  swift -e "import Cocoa; if let img = NSImage(contentsOfFile: \"$ICON\") { _ = NSWorkspace.shared.setIcon(img, forFile: \"$DMG\", options: []) }" 2>/dev/null || true
fi

rm -rf "$STAGE"
shasum -a 256 "$DMG"
ls -lh "$DMG"

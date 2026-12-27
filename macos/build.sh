#!/bin/bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
APP="$ROOT/build/OrotIM.app"

# 배포판은 OROT_ARCHS="arm64 x86_64"로 두 가지를 합친다 (.github/workflows/macos.yml)
ARCHS="${OROT_ARCHS:-$(uname -m)}"
# 정하지 않으면 빌드한 맥의 버전부터만 실행된다. Info.plist의 LSMinimumSystemVersion과 맞춘다
export MACOSX_DEPLOYMENT_TARGET=13.0

echo "[1/3] Building Rust FFI (orot-ffi, release: $ARCHS)..."
for ARCH in $ARCHS; do
    cargo build --release -p orot-ffi --manifest-path "$ROOT/Cargo.toml" --target "${ARCH/arm64/aarch64}-apple-darwin"
done

echo "[2/3] Assembling OrotIM.app bundle..."
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp "$ROOT/macos/OrotIM/Resources/Info.plist" "$APP/Contents/Info.plist"
cp "$ROOT/macos/OrotIM/Resources/badge_hangul.tiff" "$APP/Contents/Resources/"
cp "$ROOT/macos/OrotIM/Resources/badge_roman.tiff" "$APP/Contents/Resources/"
cp "$ROOT/macos/OrotIM/Resources/OrotSebeol-Serif.ttf" "$APP/Contents/Resources/"
if [ -f "$ROOT/macos/OrotIM/Resources/AppIcon.icns" ]; then
    cp "$ROOT/macos/OrotIM/Resources/AppIcon.icns" "$APP/Contents/Resources/AppIcon.icns"
fi
if [ -f "$ROOT/models/packs/ko.opack" ] && [ -f "$ROOT/models/packs/en.opack" ]; then
    mkdir -p "$APP/Contents/Resources/packs"
    cp "$ROOT/models/packs/"*.opack "$APP/Contents/Resources/packs/"
elif [ -f "$ROOT/models/model.orot" ]; then
    cp "$ROOT/models/model.orot" "$APP/Contents/Resources/model.orot"
elif [ -f "$ROOT/models/orot_v2.dat" ]; then
    cp "$ROOT/models/orot_v2.dat" "$APP/Contents/Resources/orot_v2.dat"
fi
cp -R "$ROOT/macos/OrotIM/Resources/en.lproj" "$APP/Contents/Resources/"
cp -R "$ROOT/macos/OrotIM/Resources/ko.lproj" "$APP/Contents/Resources/"

echo "[3/3] Compiling Swift IMK shell and linking liborot_ffi.a..."
for ARCH in $ARCHS; do
    swiftc -O -target "$ARCH-apple-macosx$MACOSX_DEPLOYMENT_TARGET" \
        -import-objc-header "$ROOT/crates/orot-ffi/include/orot.h" \
        "$ROOT"/macos/OrotIM/Sources/*.swift \
        "$ROOT/target/${ARCH/arm64/aarch64}-apple-darwin/release/liborot_ffi.a" \
        -framework Cocoa \
        -framework SwiftUI \
        -framework InputMethodKit \
        -framework Carbon \
        -framework IOKit \
        -framework UserNotifications \
        -o "$ROOT/build/OrotIM-$ARCH"
done
lipo -create $(for ARCH in $ARCHS; do echo "$ROOT/build/OrotIM-$ARCH"; done) -output "$APP/Contents/MacOS/OrotIM"
rm -f "$ROOT"/build/OrotIM-arm64 "$ROOT"/build/OrotIM-x86_64

codesign --force --sign - "$APP"
echo "Built $APP"

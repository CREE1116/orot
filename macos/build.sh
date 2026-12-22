#!/bin/sh
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
APP="$ROOT/build/OrotIM.app"

echo "[1/3] Building Rust FFI (orot-ffi, release)..."
cargo build --release -p orot-ffi --manifest-path "$ROOT/Cargo.toml"

echo "[2/3] Assembling OrotIM.app bundle..."
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp "$ROOT/macos/OrotIM/Resources/Info.plist" "$APP/Contents/Info.plist"
cp "$ROOT/macos/OrotIM/Resources/badge_hangul.tiff" "$APP/Contents/Resources/"
cp "$ROOT/macos/OrotIM/Resources/badge_roman.tiff" "$APP/Contents/Resources/"
cp "$ROOT/macos/OrotIM/Resources/OrotDirect.ttf" "$APP/Contents/Resources/"
if [ -f "$ROOT/macos/OrotIM/Resources/AppIcon.icns" ]; then
    cp "$ROOT/macos/OrotIM/Resources/AppIcon.icns" "$APP/Contents/Resources/AppIcon.icns"
fi
if [ -f "$ROOT/models/model.orot" ]; then
    cp "$ROOT/models/model.orot" "$APP/Contents/Resources/model.orot"
elif [ -f "$ROOT/models/orot_v2.dat" ]; then
    cp "$ROOT/models/orot_v2.dat" "$APP/Contents/Resources/orot_v2.dat"
fi
cp -R "$ROOT/macos/OrotIM/Resources/en.lproj" "$APP/Contents/Resources/"
cp -R "$ROOT/macos/OrotIM/Resources/ko.lproj" "$APP/Contents/Resources/"

echo "[3/3] Compiling Swift IMK shell and linking liborot_ffi.a..."
swiftc -O \
    -import-objc-header "$ROOT/crates/orot-ffi/include/orot.h" \
    "$ROOT/macos/OrotIM/Sources/HID.swift" \
    "$ROOT/macos/OrotIM/Sources/AppDetector.swift" \
    "$ROOT/macos/OrotIM/Sources/SettingsStore.swift" \
    "$ROOT/macos/OrotIM/Sources/Onboarding.swift" \
    "$ROOT/macos/OrotIM/Sources/LearnedWordsWindow.swift" \
    "$ROOT/macos/OrotIM/Sources/UpdateChecker.swift" \
    "$ROOT/macos/OrotIM/Sources/Installer.swift" \
    "$ROOT/macos/OrotIM/Sources/DebugLogger.swift" \
    "$ROOT/macos/OrotIM/Sources/StatusBar.swift" \
    "$ROOT/macos/OrotIM/Sources/EngineBridge.swift" \
    "$ROOT/macos/OrotIM/Sources/main.swift" \
    "$ROOT/target/release/liborot_ffi.a" \
    -framework Cocoa \
    -framework SwiftUI \
    -framework InputMethodKit \
    -framework Carbon \
    -framework IOKit \
    -framework UserNotifications \
    -o "$APP/Contents/MacOS/OrotIM"

codesign --force --sign - "$APP"
echo "Built $APP"

#!/bin/bash
# 앱의 입력 코드를 가짜 입력칸으로 시험한다. 먼저 macos/build.sh로 빌드해 둔다.
set -euo pipefail
[ -n "${CI:-}" ] || { echo "내 설정과 배운 말을 바꾸므로 CI에서만 돌립니다."; exit 1; }
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
ARCH="$(uname -m)"
OUT="$ROOT/build/test"
mkdir -p "$OUT/OrotTest.app/Contents/MacOS" "$OUT/OrotTest.app/Contents/Resources"
cp "$ROOT/models/model.orot" "$ROOT/macos/OrotIM/Resources/OrotSebeol-Serif.ttf" "$OUT/OrotTest.app/Contents/Resources/"
cp "$ROOT/macos/OrotIM/Resources/Info.plist" "$OUT/OrotTest.app/Contents/"
swiftc -target "$ARCH-apple-macosx13.0" -import-objc-header "$ROOT/crates/orot-ffi/include/orot.h" \
    $(ls "$ROOT"/macos/OrotIM/Sources/*.swift | grep -v /main.swift) "$ROOT/macos/OrotIM/Tests/main.swift" \
    "$ROOT/target/${ARCH/arm64/aarch64}-apple-darwin/release/liborot_ffi.a" \
    -framework Cocoa -framework SwiftUI -framework InputMethodKit -framework Carbon -framework IOKit -framework UserNotifications \
    -o "$OUT/OrotTest.app/Contents/MacOS/OrotIM"
cd "$OUT"
./OrotTest.app/Contents/MacOS/OrotIM

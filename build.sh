#!/bin/sh
# 테스트를 돌리고 gksrmf.app을 만든다. 사용법: ./build.sh
set -e
cd "$(dirname "$0")"
mkdir -p build

swiftc -swift-version 5 -O Sources/Hangul.swift Sources/KeyModel.swift Tests/main.swift -o build/tests
./build/tests

APP=build/gksrmf.app
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp Resources/keymodel.tsv "$APP/Contents/Resources/"   # 기본 키 모델: Tools/train.sh로 만듦
swiftc -swift-version 5 -O Sources/*.swift -o "$APP/Contents/MacOS/gksrmf"
cat > "$APP/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>CFBundleIdentifier</key><string>local.gksrmf</string>
  <key>CFBundleName</key><string>gksrmf</string>
  <key>CFBundleExecutable</key><string>gksrmf</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>0.4</string>
  <key>LSUIElement</key><true/>
</dict></plist>
EOF
# 개인 서명(ad-hoc): 다시 빌드하면 손쉬운 사용 권한을 다시 줘야 할 수 있음
codesign --force -s - "$APP"
echo "built $APP"

# 입력기 (시제품). 설치: IME/install.sh
IM=build/gksrmfIM.app
rm -rf "$IM"
mkdir -p "$IM/Contents/MacOS" "$IM/Contents/Resources"
swiftc -swift-version 5 -O Sources/Hangul.swift Sources/KeyModel.swift Sources/Typer.swift Sources/HID.swift IME/*.swift -o "$IM/Contents/MacOS/gksrmfIM"
cp IME/Info.plist "$IM/Contents/"
cp -R Resources/keymodel.tsv IME/*.tiff IME/*.lproj "$IM/Contents/Resources/"
codesign --force -s - "$IM"
echo "built $IM"

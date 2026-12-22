#!/bin/sh
# Fcitx5 애드온을 빌드·테스트하고 .deb를 만든다. 필요 패키지는 linux/README.md 참고.
set -eu
cd "$(dirname "$0")/.."
B="${1:-target/linux}"
cmake -S linux/fcitx5 -B "$B" -DCMAKE_BUILD_TYPE=Release -DCMAKE_INSTALL_PREFIX=/usr -DENABLE_TEST=ON
cmake --build "$B" -j"$(nproc)"
ctest --test-dir "$B" --output-on-failure
(cd "$B" && cpack)

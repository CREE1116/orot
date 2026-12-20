#!/bin/sh
# 기본 키 모델(Resources/keymodel.tsv)을 다시 만든다. 데이터: hermitdave/FrequencyWords (OpenSubtitles 2018, CC-BY-SA 4.0)
set -e
cd "$(dirname "$0")/.."
mkdir -p build/data
for l in ko en; do
  [ -f build/data/${l}_50k.txt ] || curl -sfL -o build/data/${l}_50k.txt https://raw.githubusercontent.com/hermitdave/FrequencyWords/master/content/2018/$l/${l}_50k.txt
done
swiftc -swift-version 5 -O Sources/Hangul.swift Sources/KeyModel.swift Tools/train/main.swift -o build/train
./build/train

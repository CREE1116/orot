#!/bin/sh
# 방주 안의 것만으로 기본 키 모델을 다시 만든다: ark/data → ark/model/keymodel.tsv. 정확도도 출력
set -e
cd "$(dirname "$0")/.."
mkdir -p build
swiftc -swift-version 5 -O ark/src/Hangul.swift ark/src/KeyModel.swift ark/src/train/main.swift -o build/ark-train
./build/ark-train

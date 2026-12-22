#!/bin/zsh
# 획 언어 한 바퀴: 빌드 -> 규칙 검사 -> 렌더. 사용: loop.sh [언어...]
set -e
cd "${0:h}"
(( $# )) || set -- round nib slab reverse seam
L=("$@")
../.venv/bin/python languages.py $L > /dev/null
../.venv/bin/python ../check_rules.py out/${^L}/Orot{Gong,Clover}.ttf | grep -v '^$' || true
for n in Gong Clover; do swift ../render_specimen.swift out/$n.png out/${^L}/Orot$n.ttf & done
wait

#!/bin/zsh
# 패밀리 한 바퀴: 빌드 -> 규칙 검사 -> 비교표 두 장. 사용: family.sh [이름...]
cd "${0:h}/.."; O=explore/family
.venv/bin/python build_family.py $O "$@" > /dev/null || exit 1
ls $O/*.ttf | xargs -P 8 -n 2 .venv/bin/python check_rules.py > $O/rules.txt || echo '규칙 위반!'
echo "규칙 통과 $(grep -c '규칙: 통과' $O/rules.txt)벌"; grep -E 'ttf|닿는' $O/rules.txt | paste - - &
sheet(){ out=$1; shift; A=(); for f in "$@"; do A+=("$f=$O/OrotSebeol-$f.ttf,$O/OrotNebeol-$f.ttf"); done; swift explore/sheet.swift $O/$out.png $A }
sheet styles Serif Serif-Bold Serif-Italic Serif-BoldItalic & sheet faces Serif Song Slab Batang Sans & wait

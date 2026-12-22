#!/bin/zsh
# 한 바퀴: 후보 빌드 -> 규칙 검사 -> 고정 견본 렌더(배포본, 후보 순). 결과는 tools/font/candidate/
set -e
cd "${0:h}"
mkdir -p candidate
.venv/bin/python build_orot_noto.py candidate
.venv/bin/python check_rules.py candidate/OrotSebeol-Serif.ttf candidate/OrotNebeol-Serif.ttf || true
for n in OrotSebeol:OrotGong OrotNebeol:OrotClover; do   # 비교 기준인 v1.4는 옛 이름이다
  swift render_specimen.swift candidate/${n%:*}.png orot_noto_release/${n#*:}.ttf candidate/${n%:*}-Serif.ttf &
done
wait

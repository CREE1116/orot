#!/usr/bin/env python3
"""패밀리 검사. 사용: check_family.py <폴더>  모든 벌이 Regular와 글자 구성·폭이 같고 스타일 정보가 맞는지 본다."""
import glob
import os
import sys
from fontTools.ttLib import TTFont

for sets in ("Sebeol", "Nebeol"):
    ref = TTFont(os.path.join(sys.argv[1], f"Orot{sets}-Serif.ttf"))
    cmap = ref.getBestCmap()
    seen = set()
    for path in sorted(glob.glob(os.path.join(sys.argv[1], f"Orot{sets}-*.ttf"))):
        f, c, name = TTFont(path), None, os.path.basename(path)
        c = f.getBestCmap()
        assert set(c) == set(cmap), (name, [hex(x) for x in set(c) ^ set(cmap)][:9])
        assert all(f["hmtx"][c[u]][0] == ref["hmtx"][cmap[u]][0] for u in range(0xAC00, 0xD7A4)), name
        assert all(f["glyf"][c[u]].numberOfContours for u in c if u not in (0x20, 0xA0)), name
        for g in f.getGlyphOrder():
            assert not hasattr(f["glyf"][g], "xMin") or f["glyf"][g].xMin == f["hmtx"][g][1], (name, g)
        ko = f["name"].getName(1, 3, 1, 0x412).toUnicode()
        assert ko.startswith({"Sebeol": "오롯세벌 ", "Nebeol": "오롯네벌 "}[sets]) and f["gasp"].gaspRange == {0xFFFF: 15}, (name, ko)
        n = {i: f["name"].getDebugName(i) for i in (1, 2, 4, 6)}
        bold, italic = "Bold" in n[2], "Italic" in n[2]
        assert f["head"].macStyle == bold | italic << 1 and f["OS/2"].usWeightClass == (700 if bold else 400)
        assert f["OS/2"].fsSelection == ((bold << 5 | italic) or 0x40)
        assert not any(w in " ".join(n.values()) for w in ("Nanum", "Plex", "Gong", "Clover")), name      # OFL 예약 이름과 남의 제품 이름
        assert n[6] not in seen; seen.add(n[6])
        print(f"{name}: 통과 ({n[4]}) WOFF2 {os.path.getsize(path[:-4] + '.woff2')/1024:.0f} KB")

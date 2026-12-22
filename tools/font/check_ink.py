#!/usr/bin/env python3
"""잉크 기능 검사. 사용: check_ink.py <원본.ttf> <잉크 폰트 폴더>
기능을 끄면 원본과 같고, 켜도 폭과 타점이 같고, 같은 글자가 되풀이되면 모양이 바뀌고, 처음부터 ss03으로 찍히는지 본다."""
import json
import os
import subprocess
import sys
from collections import Counter
from fontTools.ttLib import TTFont
from add_ink_features import ink_name

a, b = sys.argv[1], os.path.join(sys.argv[2], ink_name(os.path.basename(sys.argv[1])))
A, B = TTFont(a), TTFont(b)
order, cmap = B.getGlyphOrder(), A.getBestCmap()
assert cmap == B.getBestCmap()
for g in A.getGlyphOrder():
    assert A["hmtx"][g] == B["hmtx"][g] and A["glyf"][g] == B["glyf"][g], g
for g in order:
    assert not hasattr(B["glyf"][g], "xMin") or B["hmtx"][g][1] == B["glyf"][g].xMin, f"lsb {g}"


def shape(lines, feature):
    cmd = ["hb-shape", "--output-format=json", "--no-glyph-names", b] + (["--features=" + feature] if feature else [])
    out = subprocess.run(cmd, input="\n".join(lines), capture_output=True, text=True, check=True).stdout
    return [json.loads(x) for x in out.splitlines()]


# 치환표: 음절 -> 활자들, 찍힌 모양 -> 원래 활자
looks = [[t.ExtSubTable if t.LookupType == 7 else t for t in x.SubTable] for x in B["GSUB"].table.LookupList.Lookup]
split, origin = {}, {}
for subs in [looks[0], *looks[2:]]:         # 1번은 찍힌 모양을 되돌리는 RESET
    for t in subs:
        if t.LookupType == 2:
            split.update(t.mapping)
        elif t.LookupType == 1:
            for k, v in t.mapping.items():
                assert origin.setdefault(v, k) == k
box = lambda g: (g.xMin, g.yMin, g.xMax, g.yMax)
for v, k in origin.items():
    if v != k:
        assert B["glyf"][v].numberOfContours, v
        assert max(abs(p - q) for p, q in zip(box(B["glyf"][v]), box(B["glyf"][k]))) < 32, (v, k)
for u in range(0xAC00, 0xD7A4):             # 풀어 놓은 활자가 원래 타점에 그대로 있는지
    parts = A["glyf"][cmap[u]].components
    assert len(split[cmap[u]]) == len(parts) + 1
    for q, slug in zip(parts, split[cmap[u]]):
        x0, y0, x1, y1 = box(A["glyf"][q.glyphName])
        assert max(abs(p - r) for p, r in zip((x0 + q.x, y0, x1 + q.x, y1), box(B["glyf"][slug]))) <= 2, chr(u)

def look(g):                                # 이름만 다른 복사본은 같은 모양으로 친다
    q = B["glyf"][g]
    return q.components[0].glyphName if q.isComposite() and len(q.components) == 1 and g in origin else g


syl = [chr(u) for u in range(0xAC00, 0xD7A4)]
for ch, run in zip(syl, shape(syl, "-ccmp")):
    assert [order[q["g"]] for q in run] == [cmap[ord(ch)]], ch
for tag in ("ss01", "ss02", "ss03"):
    still, runs = [], shape([ch * 4 for ch in syl], tag)
    assert len(runs) == len(syl)
    for ch, run in zip(syl, runs):
        assert sum(q["ax"] for q in run) == 4 * A["hmtx"][cmap[ord(ch)]][0], (tag, ch)
        parts = [[order[q["g"]] for q in run if q["cl"] == k] for k in range(4)]
        for p in parts:
            assert [origin.get(x, x) for x in p] == split[cmap[ord(ch)]], (tag, ch, p)
        if any([look(x) for x in p] == [look(x) for x in q] for p, q in zip(parts, parts[1:])):
            still.append(ch)
    assert not still, (tag, "".join(still[:12]), len(still))
    print(f"{tag}: 11172자 폭·타점 같음, 되풀이하면 모두 모양이 바뀜")
text = ["하하하 까치가 떡을 읽었다. Orot 2026"]
assert shape(text, "") == shape(text, "ss03") != shape(text, "ss01") != shape(text, "ss02")
for tag in ("ss04", "ss01,ss04", "ss02,ss04"):   # 흔들려도 폭은 같고, 조금만, 글자마다 다르게 옮긴다
    moved = set()
    for ch, run in zip(syl, shape(syl, tag)):
        assert sum(q["ax"] for q in run) == A["hmtx"][cmap[ord(ch)]][0], (tag, ch)
        assert all(abs(q["dx"]) <= 16 and abs(q["dy"]) <= 30 for q in run), (tag, ch)
        moved |= {(q["dx"], q["dy"]) for q in run}
    assert len(moved) > 50, (tag, len(moved))
print("ss04: 폭 같음, 자리만 흔들림")

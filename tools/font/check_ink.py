#!/usr/bin/env python3
"""잉크 기능 검사. 사용: check_ink.py <원본.ttf> <기능.ttf>
기능을 끄면 원본과 같고, 켜도 폭과 타점이 같고, 같은 글자가 되풀이되면 모양이 바뀌는지 본다."""
import json
import subprocess
import sys
from collections import Counter
from fontTools.ttLib import TTFont

a, b = sys.argv[1:]
A, B = TTFont(a), TTFont(b)
order, cmap = B.getGlyphOrder(), A.getBestCmap()
assert cmap == B.getBestCmap()
for g in A.getGlyphOrder():
    assert A["hmtx"][g] == B["hmtx"][g] and A["glyf"][g] == B["glyf"][g], g
for g in order:
    assert not hasattr(B["glyf"][g], "xMin") or B["hmtx"][g][1] == B["glyf"][g].xMin, f"lsb {g}"


def shape(lines, feature):
    cmd = ["hb-shape", "--output-format=json", "--no-glyph-names", b] + ([f"--features={feature}"] if feature else [])
    out = subprocess.run(cmd, input="\n".join(lines), capture_output=True, text=True, check=True).stdout
    return [json.loads(x) for x in out.splitlines()]


# 치환표: 음절 -> 활자들, 찍힌 모양 -> 원래 활자
looks = [[t.ExtSubTable if t.LookupType == 7 else t for t in x.SubTable] for x in B["GSUB"].table.LookupList.Lookup]
split, origin = {}, {}
for subs in looks:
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

syl = [chr(u) for u in range(0xAC00, 0xD7A4)]
for ch, run in zip(syl, shape(syl, "")):
    assert [order[q["g"]] for q in run] == [cmap[ord(ch)]], ch
for tag in ("ss01", "ss02", "ss03"):
    still, runs = [], shape([ch * 4 for ch in syl], tag)
    assert len(runs) == len(syl)
    for ch, run in zip(syl, runs):
        assert sum(q["ax"] for q in run) == 4 * A["hmtx"][cmap[ord(ch)]][0], (tag, ch)
        parts = [[order[q["g"]] for q in run if q["cl"] == k] for k in range(4)]
        for p in parts:
            assert [origin.get(x, x) for x in p] == split[cmap[ord(ch)]], (tag, ch, p)
        if parts[1] == parts[2]:
            still.append(ch)
    assert not still, (tag, "".join(still[:12]), len(still))
    print(f"{tag}: 11172자 폭·타점 같음, 되풀이하면 모두 모양이 바뀜")

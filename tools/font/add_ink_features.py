#!/usr/bin/env python3
"""완성된 오롯 폰트에 잉크 기능을 더한다. 기능을 끄면 원래 글자 그대로다.

  ss01 잉크 번짐   ss02 덜 찍힘   ss03 고르지 않은 타격(깨끗함·번짐·덜 찍힘이 섞임)

켜면 음절을 활자로 풀고(폭 0인 활자들 + 종이 이동), 활자마다 다섯 상태 중 하나로 바꾼다.
다음 상태는 앞 활자의 상태와 지금 활자로 정해져, 같은 글자도 자리에 따라 다르게 찍힌다.

사용: add_ink_features.py <Orot*.ttf> <출력 폴더>
"""
import copy
import math
import os
import random
import sys
from multiprocessing import Pool

import pathops
from fontTools.feaLib.builder import addOpenTypeFeaturesFromString
from fontTools.pens.cu2quPen import Cu2QuPen
from fontTools.pens.transformPen import TransformPen
from fontTools.pens.ttGlyphPen import TTGlyphPen
from fontTools.ttLib import TTFont

N = 4
BLEED = [1.5, 3, 4, 6]                      # 번짐 폭
LIGHT = [(1, .14), (2, .30), (3, .50), (3, .80)]   # (가늘어짐, 빠진 정도)
MIX = [("clean", 0), ("bleed", 2), ("light", 1), ("bleed", 0), ("light", 2)]
GROUPS = (0, 1, 2, 4)
CYCLE = [0, 2, 1, 3, 4]                      # 심한 것(3)은 다섯 번에 한 번. 4는 1의 복사본
FEATURES = {"ss01": ("잉크 번짐", "Ink bleed", [("bleed", i) for i in CYCLE]),
            "ss02": ("덜 찍힘", "Light strike", [("light", i) for i in CYCLE]),
            "ss03": ("고르지 않은 타격", "Uneven strike", MIX)}


def union(a, b):
    out = pathops.op(a, b, pathops.PathOp.UNION, fix_winding=True)
    out.convertConicsToQuads()
    return out


def minus(a, b):
    out = pathops.op(a, b, pathops.PathOp.DIFFERENCE, fix_winding=True)
    out.convertConicsToQuads()
    return out


def rim(path, w):
    p = pathops.Path(path)
    p.stroke(w * 2, pathops.LineCap.ROUND_CAP, pathops.LineJoin.ROUND_JOIN, 4)
    p.convertConicsToQuads()
    return p


def blot(pen, rnd, x, y, r, stretch=1.0):
    """울퉁불퉁한 얼룩 하나."""
    n, turn = 6, rnd.random() * math.tau
    pts = [(x + math.cos(turn + k*math.tau/n) * r * stretch * rnd.uniform(.65, 1.25),
            y + math.sin(turn + k*math.tau/n) * r * rnd.uniform(.65, 1.25)) for k in range(n)]
    mid = [((a[0]+b[0])/2, (a[1]+b[1])/2) for a, b in zip(pts, pts[1:] + pts[:1])]
    pen.moveTo(mid[-1])
    for p, m in zip(pts, mid):
        pen.qCurveTo(p, m)
    pen.closePath()


def outline_points(path, step, rnd):
    at = None
    for verb, pts in path:                   # 낱낱의 직선·곡선
        if verb == pathops.PathVerb.MOVE or not pts:
            at = pts[-1] if pts else at
            continue
        end = pts[-1]
        n = max(1, round(math.dist(at, end) / step))
        for k in range(n):
            t = (k + rnd.random()) / n
            yield at[0] + (end[0]-at[0])*t, at[1] + (end[1]-at[1])*t
        at = end


def bleed(path, i, rnd):
    w = BLEED[i] + rnd.uniform(0, .3)
    fat = union(path, rim(path, w + 5))      # 넓혔다 좁혀 획이 만나는 구석에 잉크가 고이게
    fat = minus(fat, rim(fat, 5))
    spots = pathops.Path()
    pen = spots.getPen()
    for x, y in outline_points(path, 60, rnd):
        blot(pen, rnd, x, y, w + rnd.uniform(0, 4))
    spots.simplify(fix_winding=True)
    return union(fat, spots)


def light(path, i, rnd):
    thin, lost = LIGHT[i]
    thin += rnd.uniform(0, .3)
    out = minus(path, rim(path, thin))
    x0, y0, x1, y1 = path.bounds
    if max(x1 - x0, y1 - y0) < 130:          # 마침표 같은 점은 속이 비면 다른 글자로 보인다
        return out
    a = rnd.random() * math.tau              # 활자가 기울어 맞은 쪽: 반대편일수록 잉크가 덜 묻는다
    dx, dy = math.cos(a), math.sin(a)
    cx, cy, reach = (x0+x1)/2, (y0+y1)/2, max(1, abs(dx)*(x1-x0)/2 + abs(dy)*(y1-y0)/2)
    holes = pathops.Path()
    pen = holes.getPen()
    for _ in range(round((x1-x0) * (y1-y0) / 900)):
        x, y = rnd.uniform(x0, x1), rnd.uniform(y0, y1)
        tilt = (((x-cx)*dx + (y-cy)*dy) / reach + 1) / 2
        if rnd.random() < lost * (.35 + 1.5 * tilt**2):
            blot(pen, rnd, x, y, 4 + 14 * rnd.random()**2, rnd.uniform(1, 1.7))
    holes.simplify(fix_winding=True)
    return minus(out, holes)


def strike(fn, path, i, seed):
    """도형 연산이 드물게 실패하거나 모양을 잃으면 난수를 바꿔 다시 한다."""
    box = path.bounds
    for k in range(20):
        try:
            out = fn(path, i, random.Random(f"{seed}/{k}"))
        except pathops.PathOpsError:
            continue
        if out.bounds and max(abs(p - q) for p, q in zip(out.bounds, box)) < 30 and .45 < abs(out.area / path.area) < 1.9:
            return out
    raise RuntimeError(f"활자를 만들지 못함: {seed}")


def draw(font, glyph, dx=0):
    p = pathops.Path()
    font.getGlyphSet()[glyph].draw(TransformPen(p.getPen(glyphSet=font.getGlyphSet()), (1, 0, 0, 1, dx, 0)))
    p.simplify(fix_winding=True)
    p.convertConicsToQuads()
    return p


def clean_name(q):
    return f"s{int(q.glyphName.removeprefix('glyph'))}.{q.x}"


def to_glyph(path):
    tt = TTGlyphPen(None)
    path.draw(Cu2QuPen(tt, 1.0))
    return tt.glyph()


def add(job):
    src, out_dir = job
    font = TTFont(src)
    glyf, hmtx, cmap = font["glyf"], font["hmtx"], font.getBestCmap()
    order = list(font.getGlyphOrder())

    def put(name, glyph, width):
        glyf[name] = glyph
        glyph.recalcBounds(glyf)
        hmtx[name] = (width, getattr(glyph, "xMin", 0))    # Word·CoreText: lsb == xMin

    clean, moves, split = {}, {}, {}         # clean: 활자 -> 윤곽
    for u in range(0xAC00, 0xD7A4):
        name, seq = cmap[u], []
        for q in glyf[name].components:
            assert q.y == 0
            slug = clean_name(q)
            if slug not in clean:
                clean[slug] = draw(font, q.glyphName, q.x)
                put(slug, to_glyph(clean[slug]), 0)
            seq.append(slug)
        w = hmtx[name][0]
        if w not in moves:
            moves[w] = f"move.{w}"
            put(moves[w], TTGlyphPen(None).glyph(), w)
        split[name] = [*seq, moves[w]]
    blanks = [*moves.values(), cmap[0x20]]
    for u, name in cmap.items():
        if (u < 0x1100 or 0x3000 <= u < 0xAC00) and name not in clean and glyf[name].numberOfContours:
            clean[name] = draw(font, name)

    slugs = sorted(clean)
    made = {"clean": [slugs]}
    for kind, fn in (("bleed", bleed), ("light", light)):
        made[kind] = []
        for i in range(N):
            made[kind].append([f"{s}.{kind}{i}" for s in slugs])
            for s in slugs:
                put(f"{s}.{kind}{i}", to_glyph(strike(fn, clean[s], i, f"{s}{kind}{i}")), hmtx[s][0])
        made[kind].append([f"{s}.{kind}{N}" for s in slugs])
        for s in slugs:
            pen = TTGlyphPen(glyf)
            pen.addComponent(f"{s}.{kind}1", (1, 0, 0, 1, 0, 0))
            put(f"{s}.{kind}{N}", pen.glyph(), hmtx[s][0])
    font.setGlyphOrder(order + [g for g in glyf.keys() if g not in set(order)])
    font["maxp"].numGlyphs = len(font.getGlyphOrder())

    # 활자를 칠 때마다 상태를 미는 칸 수. 초성 1~2, 모음 1, 받침 4, 쌍자음·겹받침의 둘째 타격 0이면
    # 어떤 음절도 합이 5의 배수가 되지 않아, 같은 글자를 이어 쳐도 모양이 바뀐다.
    states5 = len(CYCLE)
    group = {}
    for u in range(0xAC00, 0xD7A4):
        k, seq = u - 0xAC00, split[cmap[u]][:-1]
        twin, pair = k // 588 in (1, 4, 8, 10, 13), k % 588 // 28 in (9, 10, 11, 14, 15, 16, 19)
        onset = 1 + random.Random("step" + seq[0]).randrange(2)
        steps = [onset] + [0] * twin + [1] * (1 + pair)
        steps += [4, 0][:len(seq) - len(steps)]
        for slug, n in zip(seq, steps, strict=True):
            assert group.setdefault(slug, n) == n, slug
        assert sum(steps) % states5
    for s in slugs:
        group.setdefault(s, 1 + random.Random("step" + s).randrange(2))
    first = next(iter(split))
    cls = lambda names: "[" + " ".join(names) + "]"
    fea = ["languagesystem DFLT dflt;", "languagesystem hang dflt;", "languagesystem latn dflt;",
           f"@BLANK = {cls(blanks)};", *(f"@G{g} = {cls([s for s in slugs if group[s] == g])};" for g in GROUPS),
           "lookup SPLIT {", "sub {} by {};".format(first, " ".join(split[first])), "} SPLIT;"]
    for tag, (ko, en, states) in FEATURES.items():
        rules = []
        for i, (kind, n) in enumerate(states):
            fea.append(f"@{tag}{i} = {cls(made[kind][n])};")
            fea.append(f"lookup {tag}_{i} {{ sub {cls(slugs)} by @{tag}{i}; }} {tag}_{i};")
        for gap in ("", "@BLANK ", "@BLANK @BLANK ", "@BLANK @BLANK @BLANK "):
            rules += [f"sub @{tag}{i} {gap}@G{g}' lookup {tag}_{(i + g) % states5};" for g in GROUPS for i in range(states5)]
        rules += [f"sub @G{g}' lookup {tag}_{g};" for g in GROUPS]
        fea += [f"feature {tag} {{", "featureNames {", f'name 3 1 0x412 "{ko}";', f'name 3 1 0x409 "{en}";', "};",
                "lookup SPLIT;", f"lookup {tag}_run {{", *rules, f"}} {tag}_run;", f"}} {tag};"]
    addOpenTypeFeaturesFromString(font, "\n".join(fea))
    # 음절 11,172개는 feaLib에 넣으면 느려서 직접 채운다. 표 하나가 64KB를 넘지 않게 나눈다.
    look = next(x for x in font["GSUB"].table.LookupList.Lookup if x.LookupType == 2)
    names = list(split)
    look.SubTable = [copy.copy(look.SubTable[0]) for _ in range(0, len(names), 2000)]
    for k, sub in enumerate(look.SubTable):
        sub.mapping = {n: split[n] for n in names[k*2000:(k+1)*2000]}
    look.SubTableCount = len(look.SubTable)

    for rec in font["name"].names:           # 깨끗한 원본과 함께 설치할 수 있게 이름을 나눈다
        if rec.nameID in (1, 3, 4, 6, 16):
            rec.string = rec.toUnicode() + ("Ink" if rec.nameID in (3, 6) else " Ink")
    os.makedirs(out_dir, exist_ok=True)
    out = os.path.join(out_dir, os.path.basename(src)[:-4] + "Ink.ttf")
    font.save(out)
    font = TTFont(out)
    font.flavor = "woff2"
    font.save(out[:-4] + ".woff2")
    print(f"{out}: 활자 {len(slugs)}종, 글리프 {len(order)} -> {len(font.getGlyphOrder())}, "
          f"TTF {os.path.getsize(out)/1024:.0f} KB, WOFF2 {os.path.getsize(out[:-4] + '.woff2')/1024:.0f} KB")


if __name__ == "__main__":
    *sources, out = sys.argv[1:]
    with Pool(2) as pool:
        pool.map(add, [(s, out) for s in sources])

#!/usr/bin/env python3
"""완성된 오롯 폰트에 잉크 기능을 더한다. 깨끗한 글자가 필요하면 원래 폰트를 쓴다.

  ss01 잉크 번짐   ss02 덜 찍힘   ss03 고르지 않은 타격(농도가 이어지며 진해졌다 옅어짐, 기본으로 켜짐)
  ss04 활자 흔들림(위의 어느 것과도 겹쳐 쓴다)

음절을 활자로 풀고(폭 0인 활자들 + 종이 이동), 활자마다 잉크 상태 하나로 바꾼다.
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
# 잉크 농도의 고리: 깨끗함 -> 가장 번짐 -> 깨끗함 -> 가장 덜 찍힘 -> 깨끗함. 이웃 칸은 농도가 한 단계만 다르다.
# 돌아오는 길은 같은 모양의 복사본이다. 글리프만 보고 고리의 어디인지 알아야 다음 칸을 정할 수 있다.
RING = [("clean", 0), *(("bleed", i) for i in range(N)), *(("bleed", f"{i}b") for i in (2, 1, 0)),
        ("clean", 1), *(("light", i) for i in range(N)), *(("light", f"{i}b") for i in (2, 1, 0))]
HABIT, SHAKE = (9, 17), (7, 13)              # 활자 흔들림의 폭 (가로, 세로)
CYCLE = [0, 2, 1, 3, 4]                      # 심한 것(3)은 다섯 번에 한 번. 4는 1의 복사본
FEATURES = {"ss01": ("잉크 번짐", "Ink bleed", [("bleed", i) for i in CYCLE]),
            "ss02": ("덜 찍힘", "Light strike", [("light", i) for i in CYCLE]),
            "ss03": ("고르지 않은 타격", "Uneven strike", RING)}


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
    edge = rim(path, 1)
    edge.simplify(fix_winding=True)
    stroke = 4 * abs(path.area / edge.area)  # 평균 획 두께. 가는 괄호가 깎여 사라지지 않게 한도를 둔다
    thin = min(thin + rnd.uniform(0, .3), .15 * stroke)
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
    most = max(1.9, 1 + abs(rim(path, 9).area / path.area))    # 『처럼 속이 빈 가는 글자는 번지면 두 배 넘게 넓어진다
    for k in range(20):
        try:
            out = fn(path, i, random.Random(f"{seed}/{k}"))
        except pathops.PathOpsError:
            continue
        if out.bounds and max(abs(p - q) for p, q in zip(out.bounds, box)) < 30 and .45 < abs(out.area / path.area) < most:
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


def steps(split, cmap, slugs, size, push, final):
    """활자마다 칠 때 상태를 미는 칸 수. 음절 하나의 합이 size의 배수가 아니어서, 같은 글자를 이어 쳐도 모양이 바뀐다."""
    group = {}
    pick = lambda s, xs: random.Random("step" + s).choice(xs)
    for u in range(0xAC00, 0xD7A4):
        k, seq = u - 0xAC00, split[cmap[u]][:-1]
        twin, pair = k // 588 in (1, 4, 8, 10, 13), k % 588 // 28 in (9, 10, 11, 14, 15, 16, 19)
        move = [pick(seq[0], push)] + [0] * twin + [1] * (1 + pair)
        move += [final[0], final[1]][:len(seq) - len(move)]
        for slug, n in zip(seq, move, strict=True):
            assert group.setdefault(slug, n) == n, slug
        assert sum(move) % size, chr(u)
    for s in slugs:                          # 로마자·부호는 한 활자라, 고리에서 거울 칸에 걸리지 않게 홀수로 민다
        group.setdefault(s, pick(s, [n for n in push if n % 2] if size % 2 == 0 else push))
    return group


def ink_name(name):
    """OrotSebeol-Serif-Bold.ttf -> OrotSebeol-SerifInk-Bold.ttf"""
    sets, face, *style = name[:-4].split("-")
    return "-".join([sets, face + "Ink", *style]) + ".ttf"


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
    made = {("clean", 0): slugs}

    def copy_set(kind, n, of):               # 모양은 같고 이름만 다른 활자
        made[kind, n] = [f"{s}.{kind}{n}" for s in slugs]
        for s in slugs:
            pen = TTGlyphPen(glyf)
            pen.addComponent(of(s), (1, 0, 0, 1, 0, 0))
            put(f"{s}.{kind}{n}", pen.glyph(), hmtx[s][0])

    copy_set("clean", 1, lambda s: s)
    for kind, fn in (("bleed", bleed), ("light", light)):
        for i in range(N):
            made[kind, i] = [f"{s}.{kind}{i}" for s in slugs]
            for s in slugs:
                put(f"{s}.{kind}{i}", to_glyph(strike(fn, clean[s], i, f"{s}{kind}{i}")), hmtx[s][0])
        for n, i in ((N, 1), ("0b", 0), ("1b", 1), ("2b", 2)):
            copy_set(kind, n, lambda s: f"{s}.{kind}{i}")
    font.setGlyphOrder(order + [g for g in glyf.keys() if g not in set(order)])
    font["maxp"].numGlyphs = len(font.getGlyphOrder())

    five, ring = steps(split, cmap, slugs, 5, (1, 2), (4, 0)), steps(split, cmap, slugs, len(RING), (1, 2, 3, -3), (-1, 1))
    first = next(iter(split))
    cls = lambda names: "[" + " ".join(names) + "]"
    fea = ["languagesystem DFLT dflt;", "languagesystem hang dflt;", "languagesystem latn dflt;",
           f"@BLANK = {cls(blanks)};",            "lookup SPLIT {", "sub {} by {};".format(first, " ".join(split[first])), "} SPLIT;",
           "lookup RESET {", *(f"sub {cls(made[key])} by {cls(slugs)};" for key in RING[1:]), "} RESET;"]
    for tag, (ko, en, states) in FEATURES.items():
        rules, size, group = [], len(states), ring if states is RING else five
        G = {g: f"@{tag}G{k}" for k, g in enumerate(sorted(set(group.values())))}
        fea += [f"{name} = {cls([s for s in slugs if group[s] == g])};" for g, name in G.items()]
        for i, key in enumerate(states):
            fea.append(f"@{tag}{i} = {cls(made[key])};")
            fea.append(f"lookup {tag}_{i} {{ sub {cls(slugs)} by @{tag}{i}; }} {tag}_{i};")
        for gap in ("", "@BLANK ", "@BLANK @BLANK ", "@BLANK @BLANK @BLANK "):
            rules += [f"sub @{tag}{i} {gap}{G[g]}' lookup {tag}_{(i + g) % size};" for g in G for i in range(size)]
        rules += [f"sub {G[g]}' lookup {tag}_{g % size};" for g in G]
        fea += [f"feature {tag} {{", "featureNames {", f'name 3 1 0x412 "{ko}";', f'name 3 1 0x409 "{en}";', "};",
                "lookup SPLIT;", "lookup RESET;" * (tag != "ss03"), f"lookup {tag}_run {{", *rules, f"}} {tag}_run;", f"}} {tag};"]
    # 활자 흔들림: 활자마다 늘 비켜 찍히는 버릇(닳고 휜 활자) + 칠 때마다의 흔들림(헐거운 활자대). 자리만 옮겨 잉크와 겹쳐 쓴다.
    fea += ["feature ss04 {", "featureNames {", 'name 3 1 0x412 "활자 흔들림";', 'name 3 1 0x409 "Loose typebars";', "};"]
    for s in slugs:
        habit = random.Random("habit" + s.split(".")[0])
        hx, hy = habit.uniform(-HABIT[0], HABIT[0]), habit.uniform(-HABIT[1], HABIT[1])
        for (kind, n) in made:
            g = s if (kind, n) == ("clean", 0) else f"{s}.{kind}{n}"
            hit = random.Random("shake" + g)
            fea.append(f"pos {g} <{round(hx + hit.uniform(-SHAKE[0], SHAKE[0]))} {round(hy + hit.uniform(-SHAKE[1], SHAKE[1]))} 0 0>;")
    fea.append("} ss04;")
    # 스타일 세트를 못 켜는 프로그램에서도 보이게 고르지 않은 타격은 처음부터 켜 둔다.
    # calt는 macOS가 한글에 적용하지 않아서 ccmp를 쓴다. ccmp를 먼저 끝내는 프로그램에서는 RESET이 되돌린 뒤 ss01·ss02를 찍는다.
    fea.append("feature ccmp { lookup SPLIT; lookup ss03_run; } ccmp;")
    addOpenTypeFeaturesFromString(font, "\n".join(fea))
    # 음절 11,172개는 feaLib에 넣으면 느려서 직접 채운다. 표 하나가 64KB를 넘지 않게 나눈다.
    look = next(x for x in font["GSUB"].table.LookupList.Lookup if x.LookupType == 2)
    names = list(split)
    look.SubTable = [copy.copy(look.SubTable[0]) for _ in range(0, len(names), 2000)]
    for k, sub in enumerate(look.SubTable):
        sub.mapping = {n: split[n] for n in names[k*2000:(k+1)*2000]}
    look.SubTableCount = len(look.SubTable)

    names = font["name"]                     # 깨끗한 원본과 함께 설치할 수 있게 가족 이름을 나눈다
    en, ko = names.getName(1, 3, 1, 0x409).toUnicode(), names.getName(1, 3, 1, 0x412).toUnicode()
    for rec in names.names:
        text = rec.toUnicode()
        if rec.nameID in (1, 4):
            rec.string = text.replace(en, en + " Ink").replace(ko, ko + " 잉크")
        elif rec.nameID in (3, 6):
            rec.string = text.replace("-", "Ink-", 1)
    os.makedirs(out_dir, exist_ok=True)
    out = os.path.join(out_dir, ink_name(os.path.basename(src)))
    font.save(out)
    font = TTFont(out)
    font.flavor = "woff2"
    font.save(out[:-4] + ".woff2")
    print(f"{out}: 활자 {len(slugs)}종, 글리프 {len(order)} -> {len(font.getGlyphOrder())}, "
          f"TTF {os.path.getsize(out)/1024:.0f} KB, WOFF2 {os.path.getsize(out[:-4] + '.woff2')/1024:.0f} KB")


if __name__ == "__main__":
    *sources, out = sys.argv[1:]
    with Pool() as pool:
        pool.map(add, [(s, out) for s in sources], chunksize=1)

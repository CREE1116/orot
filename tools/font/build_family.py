#!/usr/bin/env python3
"""오롯 패밀리: 타점 규칙(build_orot_noto.STYLES)은 그대로 두고 굵기·기울기·원본 서체만 바꾼다.

사용: build_family.py <출력 폴더> [이름...]     이름: Serif Serif-Bold Serif-Italic Serif-BoldItalic Song Slab Sans(각각 -Bold -Italic -BoldItalic) Batang

파일은 Orot{Sebeol,Nebeol}-<이름>.ttf. 세벌·네벌 뒤의 이름은 타자기화한 서체의 갈래다(남의 제품·예약 이름은 쓰지 않는다).
"""
import json
import math
import os
import sys
from multiprocessing import Pool

import pathops
from fontTools.misc.transform import Transform
from fontTools.pens.recordingPen import DecomposingRecordingPen
from fontTools.pens.svgPathPen import SVGPathPen
from fontTools.pens.transformPen import TransformPen
from fontTools.pens.ttGlyphPen import TTGlyphPen
from fontTools.ttLib import TTFont
from fontTools.varLib.instancer import instantiateVariableFont

import build_orot_noto as base

HERE = os.path.dirname(os.path.abspath(__file__))
SRC = os.path.join(HERE, "sources")
NOTO = ("NotoSerifKR_VF.ttf", {"wght": 200}, "Noto Serif KR (Copyright 2017-2024 Adobe / Google)")
TURN = 6             # 기울임: 헤드가 시계 방향으로 기운 각도(전단이 아니라 회전이라 가로획도 기운다)
# 활자대 끝의 헤드에는 글자가 위아래로 둘 새겨져 있고 시프트를 누르면 위 글자가 찍힌다.
# 헤드가 제 중심을 축으로 기울면 위 글자는 오른쪽, 아래 글자는 왼쪽으로 밀린다.
# 종이 여백으로 아래 글자를 제자리에 맞추므로, 위 글자만 두 글자 간격만큼의 호를 따라 옮기면 된다.
HEAD = 1000          # 헤드에 새긴 두 글자의 중심 간격 (활자대 사진 references/07에서 잰 값)
BODY = (290, 450)    # 글자 한 칸의 중심. 글씨의 중심과 다르다
# 시프트로 치는 받침. 3벌식은 세벌식 자판의 윗글쇠 ㄷㅈㅊㅋㅌㅍ, 4벌식은 초성과 받침이 한 헤드에 있는 배열이라 전부.
# 세벌식 자판은 ㅒ도 윗글쇠지만, 밀리면 다음 글자를 덮어 읽을 수 없으므로 아래에 둔다
UPPER = {"set3": (7, 22, 23, 24, 25, 26), "set4": range(1, 28)}
SETS = {"set3": ("Sebeol", "세벌"), "set4": ("Nebeol", "네벌")}
FACE_KO = {"Serif": "명조", "Slab": "슬래브", "Song": "송명", "Sans": "고딕", "Batang": "바탕"}
STRIKE = 18          # 볼드: 기본 활자 그대로 종이만 이만큼 비껴 한 번 더 친다. 살은 붙이지 않으므로 세로획만 굵어진다
# rise: 위아래로 겹쳐 가로획만 살찌우기, narrow: 쌍자음·겹받침 활자를 더 좁게, latin: 영문 살 더하기
# grow: 획 살 더하기, strike: 겹쳐치기 간격(같은 활자를 이만큼 비껴 한 번 더), stem: 목표 획 굵기(다른 원본용)
FACES = {
    "Serif":            dict(src=NOTO),
    "Serif-Bold":       dict(src=NOTO, strike=STRIKE, bold=True),
    "Serif-Italic":     dict(src=NOTO, italic=True),
    "Serif-BoldItalic": dict(src=NOTO, strike=STRIKE, bold=True, italic=True),
    "Song":   dict(src=("songmyung/SongMyung-Regular.ttf", None, "Song Myung (Copyright 2018 The SongMyung Project Authors)"), stem=40, rise=9, latin=4),
    "Slab":   dict(src=("hahmlet/Hahmlet_VF.ttf", {"wght": 300}, "Hahmlet (Copyright 2020 The Hahmlet Project Authors)"), stem=42),
    "Batang": dict(src=("nanummyeongjo/NanumMyeongjo-Regular.ttf", None, "a serif font Copyright (c) 2010, NHN Corporation"), stem=41, narrow=.94),
    "Sans":   dict(src=("ibmplexsanskr/IBMPlexSansKR-Light.ttf", None, "a sans font Copyright (c) 2017 IBM Corp."), stem=39, narrow=.92),
}
for _name in ("Song", "Slab", "Sans"):                # 같은 방법으로 볼드·기울임을 만든다
    _face = FACES[_name]
    _bold = dict(_face, strike=STRIKE, bold=True)
    FACES[f"{_name}-Bold"] = _bold
    FACES[f"{_name}-Italic"] = dict(_face, italic=True)
    FACES[f"{_name}-BoldItalic"] = dict(_bold, italic=True)


def area(glyph):
    p = pathops.Path()
    glyph.draw(p.getPen(), None)
    return abs(p.area)


def outline(src, ch):
    gs, p = src.getGlyphSet(), pathops.Path()
    rec = DecomposingRecordingPen(gs)
    gs[src.getBestCmap()[ord(ch)]].draw(rec)
    rec.replay(p.getPen())
    p.simplify(fix_winding=True)
    return p


def thickness(src, ch, axis):
    """글자 한가운데를 얇게 잘라 잰 획 굵기. axis 0: 세로획의 폭, 1: 가로획의 높이."""
    p = outline(src, ch)
    x0, y0, x1, y1 = p.bounds
    mx, my = (x0+x1)/2, (y0+y1)/2
    a, b, c, d = (x0-9, my-2, x1+9, my+2) if axis == 0 else (mx-2, y0-9, mx+2, y1+9)
    cut = pathops.Path()
    pen = cut.getPen()
    pen.moveTo((a, b)); pen.lineTo((c, b)); pen.lineTo((c, d)); pen.lineTo((a, d)); pen.closePath()
    box = pathops.op(p, cut, pathops.PathOp.INTERSECTION).bounds
    return box[2] - box[0] if axis == 0 else box[3] - box[1]


def shape_key(glyph):
    return tuple(map(tuple, glyph.coordinates)), tuple(glyph.endPtsOfContours)


def upper_slugs(font, style):
    """시프트로 치는 활자의 이름."""
    glyf, cmap = font["glyf"], font.getBestCmap()
    return {q.glyphName for j in UPPER[style] for q in glyf[cmap[0xAC00 + j]].components[2:]}


def swing(font, style):
    """헤드 위쪽 글자를 기운 만큼 옮긴다."""
    a, glyf = math.radians(TURN), font["glyf"]
    for name in upper_slugs(font, style):
        glyf[name].coordinates.translate((round(HEAD * math.sin(a)), round(HEAD * (math.cos(a) - 1))))
        glyf[name].recalcBounds(glyf)
    for name in font.getGlyphOrder():
        g = glyf[name]
        if g.isComposite():
            g.recalcBounds(glyf)
        if g.numberOfContours:
            font["hmtx"][name] = (font["hmtx"][name][0], g.xMin)


def export_lab(font, style, bones, spec, rise, path):
    """웹 체험용: 활자마다 살 붙이기 전 뼈대와 붙인 폭, 그리고 음절을 활자로 푸는 표."""
    glyf, cmap = font["glyf"], font.getBestCmap()
    ids, slugs = {}, []

    def slug(name):
        if name not in ids:
            body, d = bones[shape_key(glyf[name])]
            pen = SVGPathPen(None, ntos=lambda v: str(round(v)))
            if d > 0:
                body.draw(pen)
            else:                            # 깎아 낸 활자는 화면에서 흉내 낼 수 없어 완성 윤곽을 준다
                glyf[name].draw(pen, glyf)
            ids[name] = len(slugs)
            slugs.append([round(max(d, 0), 1), pen.getCommands()])
        return ids[name]

    hits = lambda c, v, j: [(slug(q.glyphName), q.x) for q in glyf[cmap[0xAC00 + c*588 + v*28 + j]].components]
    twins, (_, step, push), (_, cluster) = base.DOUBLE_CHO_SPEC, spec["twin"], spec["cluster"]
    lab = dict(rise=rise, body=BODY, step=step, push=push, cluster=cluster,
               adv=[font["hmtx"][cmap[0xAC00 + v*28]][0] for v in range(21)],
               cho=[[i for i, _ in hits(c, 0, 0)[:-1]] for c in range(19)],
               open=[[i for i, _ in hits(0, v, 0)[1:]] for v in range(21)],
               closed=[[i for i, _ in hits(0, v, 1)[1:-1]] for v in range(21)],
               jong=[[]] + [[i for i, _ in hits(0, 0, j)[2:]] for j in range(1, 28)])
    for c in range(19):                      # 표로 다시 조립한 것이 폰트와 같은지 전부 확인
        p = push if c in twins else 0
        for v in range(21):
            for j in range(28):
                want = [(i, k*step) for k, i in enumerate(lab["cho"][c])]
                want += [(i, p) for i in lab["closed" if j else "open"][v]] + [(i, p + k*cluster) for k, i in enumerate(lab["jong"][j])]
                assert want == hits(c, v, j), (c, v, j)
                assert font["hmtx"][cmap[0xAC00 + c*588 + v*28 + j]][0] == lab["adv"][v] + p
    lab.update(head=HEAD, upper=sorted(ids[x] for x in upper_slugs(font, style)), slugs=slugs)
    with open(path, "w") as f:
        json.dump(lab, f, separators=(",", ":"))


def cap_height(src):
    b = outline(src, "H").bounds
    return (b[3] - b[1]) / src["head"].unitsPerEm


def fill_missing(src, noto):
    """원본에 없는 글자(송명의 ` 와 기호)는 본명조에서 채운다."""
    have, spare, gs = src.getBestCmap(), noto.getBestCmap(), noto.getGlyphSet()
    k = src["head"].unitsPerEm / noto["head"].unitsPerEm
    for code in [*range(0x21, 0x7F), 0x25A1, *base.EXTRA_SYMBOLS]:
        if code in have or code not in spare:
            continue
        rec, tt = DecomposingRecordingPen(gs), TTGlyphPen(None)
        gs[spare[code]].draw(rec)
        rec.replay(TransformPen(tt, (k, 0, 0, k, 0, 0)))
        name = f"fill{code:04X}"
        src["glyf"][name] = tt.glyph()
        src["hmtx"][name] = (round(noto["hmtx"][spare[code]][0] * k), 0)
        for t in src["cmap"].tables:
            if t.isUnicode() and t.format != 14:
                t.cmap[code] = name


def build(job):
    face, style, out_dir = job
    o = FACES[face]
    file, axes, credit = o["src"]
    noto = instantiateVariableFont(TTFont(os.path.join(SRC, NOTO[0])), NOTO[1])
    src = TTFont(os.path.join(SRC, file))
    src = noto if o["src"] is NOTO else instantiateVariableFont(src, axes) if axes else src

    plain, grow, strike, rise = base.apply_weight_delta, o.get("grow", 0), o.get("strike", 0), o.get("rise", 0)
    spec = base.STYLES[style]
    for key in ("twin", "cluster"):
        spec[key] = (spec[key][0] * o.get("narrow", 1), *spec[key][1:])
    turn = TURN if o.get("italic") else 0

    if o["src"] is not NOTO:
        fill_missing(src, noto)
        v, h = thickness(src, "ㅣ", 0), thickness(src, "ㅡ", 1)
        base.calc_weight_delta = lambda sx, sy, target, extra=0.0: max(-12, min(14, (o["stem"] - (v*sx + h*sy)/2) / 2 + extra))
        scale, dy = base.NOTO_PROFILE["latin"][style]
        scale *= cap_height(noto) / cap_height(src)
        want = thickness(noto, "l", 0) * base.NOTO_PROFILE["latin"][style][0] + 2 * base.NOTO_PROFILE["latin_boost"]
        base.NOTO_PROFILE["latin"][style] = (scale, dy)
        base.NOTO_PROFILE["latin_boost"] = (want - thickness(src, "l", 0) * scale * 1000 / src["head"].unitsPerEm) / 2 + o.get("latin", 0)

    bones = {}                               # 최종 윤곽 -> (살 붙이기 전 뼈대, 붙인 폭)

    def ink(rec, transform, delta, join):
        # 도형 연산이 오류 없이 살만 빠뜨릴 때가 있다: 넓이가 테두리 절반만큼 변했는지 보고 폭을 조금 바꿔 다시 한다
        body = pathops.Path()
        rec.replay(TransformPen(body.getPen(), transform))
        body.simplify(fix_winding=True)
        for e in (0, .11, -.11, .23, -.23, .37, -.37, .6, -.6):
            d = max(.8, delta + grow + e) if delta + grow > 0 else min(-.8, delta + grow + e)
            edge = pathops.Path(body)
            edge.stroke(2*abs(d), base.NOTO_PROFILE["cap"], join, 3)
            edge.convertConicsToQuads()
            want = abs(body.area) + math.copysign(abs(edge.area)/2, d)
            g = plain(rec, transform, d, join)
            if abs(area(g) - want) < .12 * want:
                break
        else:
            raise RuntimeError(f"획에 살이 붙지 않음: {face} {style} 넓이 {area(g):.0f}, 기대 {want:.0f}")
        if not (strike or turn or rise):
            bones[shape_key(g)] = (body, d)
            return g
        # 영문은 제 폭의 한가운데를 축으로 돈다(대소문자를 헤드 위아래로 밀면 낱말이 끊어져 밀지 않는다)
        latin = transform[4] == 0 and transform[5] == base.NOTO_PROFILE["latin"][style][1]
        cx, cy = ((body.bounds[0] + body.bounds[2]) / 2 if latin else BODY[0]), BODY[1]
        spin = Transform().translate(cx, cy).rotate(-math.radians(turn)).translate(-cx, -cy)
        hits = pathops.Path()
        for x, y in {(-strike/2, -rise/2), (strike/2, rise/2)}:
            one = pathops.Path()
            g.draw(TransformPen(one.getPen(), Transform().translate(x, y).transform(spin)), None)
            hits = pathops.op(hits, one, pathops.PathOp.UNION, fix_winding=True)
        hits.convertConicsToQuads()
        tt = TTGlyphPen(None)
        hits.draw(base.Cu2QuPen(tt, 1.0))
        g = tt.glyph()
        bones[shape_key(g)] = (body, d)
        return g

    base.apply_weight_delta = ink
    sets, sets_ko = SETS[style]
    family = f"Orot {sets} {face.split('-')[0]}"
    family_ko = f"오롯{sets_ko} {FACE_KO[face.split('-')[0]]}"
    out = os.path.join(out_dir, f"Orot{sets}-{face}.ttf")
    os.makedirs(out_dir, exist_ok=True)
    base.build_orot_font(src, style, out, out[:-4] + ".woff2")

    # 굵기·기울기는 같은 패밀리의 스타일로, 원본이 다른 것은 별도 패밀리로 이름을 단다
    bold, italic = o.get("bold", False), o.get("italic", False)
    sub = {(0, 0): "Regular", (1, 0): "Bold", (0, 1): "Italic", (1, 1): "Bold Italic"}[bold, italic]
    ps = f"{family.replace(' ', '')}-{sub.replace(' ', '')}"
    font = TTFont(out)
    for rec in font["name"].names:
        new = {0: f"Copyright 2026 Orot Project. Derived from {credit}, licensed under SIL OFL 1.1.",
               1: family, 2: sub, 3: f"{ps}-1.600", 4: f"{family} {sub}", 6: ps,
               10: f"{family} (typewriter face derived from {credit})"}.get(rec.nameID)
        rec.string = new or rec.toUnicode()
    for i, text in ((1, family_ko), (2, sub), (4, f"{family_ko} {sub}")):
        font["name"].setName(text, i, 3, 1, 0x412)      # 한글 윈도우·macOS의 글꼴 목록에 뜨는 이름
    font["OS/2"].usWeightClass = 700 if bold else 400
    font["OS/2"].fsSelection = (bold << 5 | italic) or 0x40
    font["head"].macStyle = bold | italic << 1
    font["post"].italicAngle = -TURN if italic else 0
    font["hhea"].caretSlopeRise, font["hhea"].caretSlopeRun = (1000, round(math.tan(math.radians(TURN))*1000)) if italic else (1, 0)
    if italic:
        swing(font, style)
    font.save(out)
    if not (bold or italic):
        export_lab(font, style, bones, spec, rise, out[:-4] + ".json")
    font.flavor = "woff2"
    font.save(out[:-4] + ".woff2")


if __name__ == "__main__":
    out_dir, *names = sys.argv[1:]
    # 작업마다 새 프로세스: build가 base의 함수를 바꿔 끼우므로 섞이면 안 된다
    with Pool(max(2, os.cpu_count() - 2), maxtasksperchild=1) as pool:
        pool.map(build, [(n, s, out_dir) for n in names or FACES for s in ("set3", "set4")], chunksize=1)

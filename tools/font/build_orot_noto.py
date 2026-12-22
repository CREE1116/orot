#!/usr/bin/env python3
"""
Orot Official Noto Serif KR Typeface Builder (v1.5)
Derived from SIL OFL 1.1 Noto Serif KR (thin wght=200 skeleton + even outline growth via Skia).
Both styles follow the fixed strike points in STYLES (checked by check_rules.py).
Release packaging:
  - OrotSebeol-Serif (3벌식 타자기 명조)
  - OrotNebeol-Serif (4벌식 타자기 명조)
  - 11,172 Hangul syllables + 51 Compatibility Jamo + NFD Jamo (0x1100..0x11C2)
  - Full ASCII (incl. backtick `) + Korean editorial punctuation & symbols (scaled to the Hangul body)
  - Proper SIL OFL 1.1 license & Noto Serif KR attribution in the `name` table.
"""

import os
import sys
from multiprocessing import Pool
from typing import Dict, List, Tuple

import pathops
from fontTools.fontBuilder import FontBuilder
from fontTools.pens.boundsPen import BoundsPen
from fontTools.pens.cu2quPen import Cu2QuPen
from fontTools.pens.recordingPen import DecomposingRecordingPen
from fontTools.pens.transformPen import TransformPen
from fontTools.pens.ttGlyphPen import TTGlyphPen
from fontTools.ttLib import TTFont, newTable
from fontTools.ttLib.tables.ttProgram import Program
from fontTools.ttLib.tables._g_l_y_f import Glyph, GlyphComponent
from fontTools.varLib.instancer import instantiateVariableFont

UPM = 1000
ASCENT = 860
DESCENT = -180

CHO_CODES = [
    0x3131, 0x3132, 0x3134, 0x3137, 0x3138, 0x3139, 0x3141, 0x3142, 0x3143,
    0x3145, 0x3146, 0x3147, 0x3148, 0x3149, 0x314A, 0x314B, 0x314C, 0x314D, 0x314E,
]
DOUBLE_CHO_SPEC = {
    1:  0,  # ㄲ = ㄱ + ㄱ
    4:  3,  # ㄸ = ㄷ + ㄷ
    8:  7,  # ㅃ = ㅂ + ㅂ
    10: 9,  # ㅆ = ㅅ + ㅅ
    13: 12,  # ㅉ = ㅈ + ㅈ
}

JUNG_CODES = list(range(0x314F, 0x3164))
JONG_CODES = [
    None,
    0x3131, 0x3132, 0x3133, 0x3134, 0x3135, 0x3136, 0x3137, 0x3139, 0x313A,
    0x313B, 0x313C, 0x313D, 0x313E, 0x313F, 0x3140, 0x3141, 0x3142, 0x3144,
    0x3145, 0x3146, 0x3147, 0x3148, 0x314A, 0x314B, 0x314C, 0x314D, 0x314E,
]

COMPOUND_JONG_SPEC = {
    2:  (1,  1),  # ㄲ
    3:  (1,  19),  # ㄳ
    5:  (4,  22),  # ㄵ
    6:  (4,  27),  # ㄶ
    9:  (8,  1),  # ㄺ
    10: (8,  16),  # ㄻ
    11: (8,  17),  # ㄼ
    12: (8,  19),  # ㄽ
    13: (8,  25),  # ㄾ
    14: (8,  26),  # ㄿ
    15: (8,  27),  # ㅀ
    18: (17, 19),  # ㅄ
    20: (19, 19),  # ㅆ
}

STANDALONE_CLUSTER_SPEC = {
    0x3133: (0, 9,  0.84),
    0x3135: (2, 12, 0.86),
    0x3136: (2, 18, 0.88),
    0x313A: (5, 0,  0.88),
    0x313B: (5, 6,  0.90),
    0x313C: (5, 7,  0.90),
    0x313D: (5, 9,  0.88),
    0x313E: (5, 16, 0.90),
    0x313F: (5, 17, 0.90),
    0x3140: (5, 18, 0.90),
    0x3144: (7, 9,  0.88),
}

RIGHT_VOWELS = {0, 1, 2, 3, 4, 5, 6, 7, 20}
BOTTOM_VOWELS = {8, 12, 13, 17, 18}
MIXED_VOWELS = {9, 10, 11, 14, 15, 16, 19}
LEFT_TICK_VOWELS = {4, 5, 6, 7}

MIXED_DECOMP = {
    9: (8, 0), 10: (8, 1), 11: (8, 20),
    14: (13, 4), 15: (13, 5), 16: (13, 20), 19: (18, 20),
}

VOWEL_ADV = {
    0: 575, 1: 650, 2: 575, 3: 650, 4: 575, 5: 675, 6: 575, 7: 675,
    8: 480, 9: 600, 10: 665, 11: 550, 12: 480, 13: 480, 14: 600, 15: 680,
    16: 550, 17: 480, 18: 480, 19: 550, 20: 515,
}

EXTRA_SYMBOLS = [
    0x00A0, 0x00B7, 0x00D7, 0x00F7, 0x00B1,
    0x2013, 0x2014, 0x2018, 0x2019, 0x201C, 0x201D, 0x2026, 0x203B, 0x20A9,
    0x2190, 0x2191, 0x2192, 0x2193,
    0x25A0, 0x25A1, 0x25CB, 0x25CF,
    0x3001, 0x3002, 0x3008, 0x3009, 0x300A, 0x300B, 0x300C, 0x300D, 0x300E, 0x300F,
]

# 타자기 활자 프로필 (v1.3): 가장 가는 본명조를 골격으로 삼아 사방에 고르게 살(ink_boost)을 붙인다.
# 가는 가로획이 상대적으로 더 두꺼워져 대비가 줄고 부리가 무뎌진다. 번짐·요철은 넣지 않는다.
NOTO_PROFILE = {
    "base_wght": 200.0,
    "base_stem": 34.0,
    "ink_boost": 4.5,
    "max_delta": 10.5,
    "join": pathops.LineJoin.ROUND_JOIN,
    "cap": pathops.LineCap.BUTT_CAP,
    "latin_boost": 7.5,
    "latin": {"set3": (0.60, 300.0), "set4": (0.64, 235.0)},  # 배율, 기준선
}

# 타점 규칙: 활자 하나는 정해진 자리에만 찍힌다. 달라지는 것은 종이를 미는 양뿐이다.
# 그래서 가운데가 안 맞는 글자가 생기며, 그 어긋남이 이 서체의 핵심이다. 음절별로 보정하지 말 것.
# 규칙은 check_rules.py가 검사한다. 상자는 (왼쪽, 아래, 오른쪽, 위).
# 4벌식의 차이는 받침 없는 글자용 모음(open)이 한 벌 더 있는 것뿐이다.
STYLES = {
    "set3": {
        "cho": (24.0, 514.0, 344.0, 774.0), "cho_max": 340.0,
        "jong": (30.0, 116.0, 336.0, 326.0), "jong_max": 342.0,
        "vowels": {
            "closed": {"right": (390.0, 782.0), "o": (366.0, 472.0), "u": (364.0, 472.0), "eu": (404.0, 450.0)},
        },
        "bar": (18.0, 358.0),
        "twin": (0.66, 220, 154),       # 쌍자음: 활자 너비 비율, 두 번째 타격까지, 뒤 모음·받침을 미는 양
        "cluster": (0.64, 212),         # 겹받침: 활자 너비 비율, 두 번째 타격까지
        "standalone_vowel": (40.0, 390.0, 360.0, 782.0),
    },
    "set4": {
        "cho": (18.0, 504.0, 326.0, 752.0), "cho_max": 324.0,
        "jong": (44.0, 118.0, 350.0, 322.0), "jong_max": 340.0,
        "vowels": {
            "closed": {"right": (400.0, 755.0), "o": (356.0, 456.0), "u": (354.0, 456.0), "eu": (398.0, 444.0)},
            "open": {"right": (180.0, 755.0), "o": (300.0, 462.0), "u": (240.0, 440.0), "eu": (350.0, 396.0)},
        },
        "bar": (18.0, 366.0),
        "twin": (0.66, 216, 152),
        "cluster": (0.64, 212),
        "standalone_vowel": (40.0, 180.0, 360.0, 755.0),
    },
}
ADV_SCALE = 0.97    # 글자 폭은 받침이 올지 모르는 채로 정해진다


def apply_weight_delta(rec: DecomposingRecordingPen, transform: Tuple[float, float, float, float, float, float],
                       delta: float, join: pathops.LineJoin) -> Glyph:
    if abs(delta) < 0.8:
        tt_pen = TTGlyphPen(None)
        dst_pen = Cu2QuPen(tt_pen, max_err=1.0, reverse_direction=False)
        rec.replay(TransformPen(dst_pen, transform))
        return tt_pen.glyph()

    p = pathops.Path()
    p_pen = p.getPen()
    rec.replay(TransformPen(p_pen, transform))
    p.simplify(fix_winding=True)

    stroke_p = pathops.Path()
    stroke_p.addPath(p)
    stroke_p.stroke(
        width=abs(delta) * 2.0,
        cap=NOTO_PROFILE["cap"],
        join=join,
        miter_limit=3.0,
    )
    stroke_p.convertConicsToQuads()
    op = pathops.PathOp.UNION if delta > 0 else pathops.PathOp.DIFFERENCE
    out_p = pathops.op(p, stroke_p, op, fix_winding=True)
    out_p.convertConicsToQuads()

    tt_pen = TTGlyphPen(None)
    dst_pen = Cu2QuPen(tt_pen, max_err=1.0, reverse_direction=False)
    out_p.draw(dst_pen)
    return tt_pen.glyph()


def get_bounds(src_font: TTFont, code: int) -> Tuple[float, float, float, float]:
    cmap = src_font.getBestCmap()
    if code not in cmap:
        return (0.0, 0.0, 1.0, 1.0)
    glyph_set = src_font.getGlyphSet()
    rec = DecomposingRecordingPen(glyph_set)
    glyph_set[cmap[code]].draw(rec)
    bp = BoundsPen(glyph_set)
    rec.replay(bp)
    return bp.bounds if bp.bounds else (0.0, 0.0, 1.0, 1.0)


def measure_consonant_ref(src_font: TTFont) -> Tuple[float, float, float, float]:
    ref_codes = [0x3141, 0x3142, 0x3139]
    bounds = [get_bounds(src_font, c) for c in ref_codes]
    avg_w = sum(b[2] - b[0] for b in bounds) / len(bounds)
    avg_y0 = sum(b[1] for b in bounds) / len(bounds)
    avg_y1 = sum(b[3] for b in bounds) / len(bounds)
    return (avg_w, avg_y0, avg_y1, max(1.0, avg_y1 - avg_y0))


def calc_weight_delta(sx: float, sy: float, target_scale: float, extra: float = 0.0) -> float:
    eff_scale = 0.55 * sx + 0.45 * sy
    raw_delta = 0.5 * NOTO_PROFILE["base_stem"] * (target_scale - eff_scale) + NOTO_PROFILE["ink_boost"] + extra
    return max(-5.0, min(NOTO_PROFILE["max_delta"], raw_delta))


def glyph_bounds_x(g: Glyph) -> Tuple[int, int]:
    if g.numberOfContours <= 0 or not g.coordinates:
        return (0, 220)
    xs = [pt[0] for pt in g.coordinates]
    return (min(xs), max(xs))


def glyph_width(g: Glyph) -> int:
    x0, x1 = glyph_bounds_x(g)
    return max(100, x1 - x0)


def extract_uniform_consonant(
    src_font: TTFont,
    code: int,
    ref_metrics: Tuple[float, float, float, float],
    target_box: Tuple[float, float, float, float],
    target_scale: float,
    max_width_box: float = None,
    align_y: str = "top",
    extra_weight: float = 0.0,
    x_compress: float = 1.0,
) -> Glyph:
    cmap = src_font.getBestCmap()
    if code not in cmap:
        return Glyph()
    glyph_set = src_font.getGlyphSet()
    rec = DecomposingRecordingPen(glyph_set)
    glyph_set[cmap[code]].draw(rec)
    bp = BoundsPen(glyph_set)
    rec.replay(bp)
    if not bp.bounds:
        return Glyph()

    bx0, by0, bx1, by1 = bp.bounds
    bw = max(1.0, bx1 - bx0)

    ref_w, ref_y0, ref_y1, ref_h = ref_metrics
    tx0, ty0, tx1, ty1 = target_box
    tw = tx1 - tx0
    th = ty1 - ty0

    sy = th / ref_h
    sx = min(tw / ref_w, sy * 1.15) * x_compress
    max_w = (max_width_box if max_width_box is not None else (tw * 1.06)) * x_compress
    if bw * sx > max_w:
        sx = max_w / bw

    nw = bw * sx
    if x_compress < 0.99:
        dx = tx0 - bx0 * sx
    else:
        dx = (tx0 + (tw - nw) * 0.5) - bx0 * sx

    if align_y == "top":
        dy = ty1 - ref_y1 * sy
    elif align_y == "bottom":
        dy = ty0 - ref_y0 * sy
    else:
        dy = (ty0 + ty1) * 0.5 - ((ref_y0 + ref_y1) * 0.5) * sy

    delta = calc_weight_delta(sx, sy, target_scale, extra=extra_weight)
    return apply_weight_delta(rec, (sx, 0, 0, sy, dx, dy), delta, NOTO_PROFILE["join"])


def extract_fitted_vowel(
    src_font: TTFont,
    code: int,
    target_box: Tuple[float, float, float, float],
    target_scale: float,
    keep_aspect: bool = True,
    align_x: str = "center",
    align_y: str = "top",
    max_stretch: float = 1.25,
    extra_weight: float = 0.0,
) -> Glyph:
    cmap = src_font.getBestCmap()
    if code not in cmap:
        return Glyph()
    glyph_set = src_font.getGlyphSet()
    rec = DecomposingRecordingPen(glyph_set)
    glyph_set[cmap[code]].draw(rec)
    bp = BoundsPen(glyph_set)
    rec.replay(bp)
    if not bp.bounds:
        return Glyph()
    bx0, by0, bx1, by1 = bp.bounds
    bw = max(1.0, bx1 - bx0)
    bh = max(1.0, by1 - by0)

    tx0, ty0, tx1, ty1 = target_box
    tw = tx1 - tx0
    th = ty1 - ty0

    sx = tw / bw
    sy = th / bh
    if keep_aspect:
        s = min(sx, sy)
        sx = min(sx, s * max_stretch)
        sy = min(sy, s * max_stretch)

    nw = bw * sx
    nh = bh * sy

    if align_x == "left":
        dx = tx0 - bx0 * sx
    elif align_x == "right":
        dx = tx1 - bx1 * sx
    else:
        dx = (tx0 + (tw - nw) * 0.5) - bx0 * sx

    if align_y == "top":
        dy = ty1 - by1 * sy
    elif align_y == "bottom":
        dy = ty0 - by0 * sy
    else:
        dy = (ty0 + (th - nh) * 0.5) - by0 * sy

    delta = calc_weight_delta(sx, sy, target_scale, extra=extra_weight)
    return apply_weight_delta(rec, (sx, 0, 0, sy, dx, dy), delta, NOTO_PROFILE["join"])


def make_composite(component_names: List[str], x_offsets: List[int] = None) -> Glyph:
    g = Glyph()
    g.numberOfContours = -1
    g.components = []
    for i, name in enumerate(component_names):
        comp = GlyphComponent()
        comp.glyphName = name
        comp.x = x_offsets[i] if x_offsets else 0
        comp.y = 0
        comp.flags = 0x0002
        g.components.append(comp)
    return g


def build_orot_font(src: TTFont, style: str, out_ttf: str, out_woff2: str):
    src_upm = src["head"].unitsPerEm
    ref_cons = measure_consonant_ref(src)
    spec = STYLES[style]
    twin_squeeze, twin_step, twin_push = spec["twin"]
    cluster_squeeze, cluster_step = spec["cluster"]
    target_scale = 365.0 / ref_cons[3]

    if style == "set3":
        family = "Orot Sebeol Serif"
        ps_name = "OrotSebeolSerif-Regular"
        desc_ko = "Orot Sebeol Serif (3-set Typewriter Serif derived from Noto Serif KR)"
    else:
        family = "Orot Nebeol Serif"
        ps_name = "OrotNebeolSerif-Regular"
        desc_ko = "Orot Nebeol Serif (4-set Editorial Typewriter Serif derived from Noto Serif KR)"

    glyph_order = [".notdef"]
    glyf_map: Dict[str, Glyph] = {}
    metrics: Dict[str, Tuple[int, int]] = {}
    cmap: Dict[int, str] = {}

    glyf_map[".notdef"] = extract_fitted_vowel(src, 0x25A1, (80, 180, 420, 740), target_scale)
    metrics[".notdef"] = (500, 80)

    def add_cho_set(prefix: str, box: Tuple[float, float, float, float], max_w: float, ay: str):
        for idx, code in enumerate(CHO_CODES):
            if idx in DOUBLE_CHO_SPEC:
                continue
            n = f"{prefix}_{idx}"
            glyph_order.append(n)
            glyf_map[n] = extract_uniform_consonant(src, code, ref_cons, box, target_scale, max_width_box=max_w, align_y=ay)
            metrics[n] = (445, 0)
        for dbl_idx, base_idx in DOUBLE_CHO_SPEC.items():
            cn = f"{prefix}_t_{base_idx}"
            if cn not in glyf_map:
                glyph_order.append(cn)
                glyf_map[cn] = extract_uniform_consonant(
                    src, CHO_CODES[base_idx], ref_cons, box, target_scale,
                    max_width_box=max_w, align_y=ay, x_compress=twin_squeeze, extra_weight=-0.5
                )
                metrics[cn] = (350, 0)
            n = f"{prefix}_{dbl_idx}"
            glyph_order.append(n)
            glyf_map[n] = make_composite([cn, cn], [0, twin_step])
            metrics[n] = (445 + twin_push, 0)

    def add_jong_set(single_box: Tuple[float, float, float, float], max_single_w: float):
        for j in range(1, 28):
            if j in COMPOUND_JONG_SPEC:
                continue
            name = f"jong_{j}"
            glyph_order.append(name)
            glyf_map[name] = extract_uniform_consonant(
                src, JONG_CODES[j], ref_cons, single_box, target_scale,
                max_width_box=max_single_w, align_y="bottom"
            )
            metrics[name] = (460, 0)
        needed_singles = set()
        for j1, j2 in COMPOUND_JONG_SPEC.values():
            needed_singles.add(j1)
            needed_singles.add(j2)
        for j in sorted(needed_singles):
            cn = f"jong_c_{j}"
            glyph_order.append(cn)
            glyf_map[cn] = extract_uniform_consonant(
                src, JONG_CODES[j], ref_cons, single_box, target_scale,
                max_width_box=max_single_w, align_y="bottom", x_compress=cluster_squeeze, extra_weight=-1.0
            )
            metrics[cn] = (340, 0)

    add_cho_set("cho", spec["cho"], spec["cho_max"], "top")

    bar_x0, bar_x1 = spec["bar"]
    for prefix, rows in spec["vowels"].items():
        for v_idx, code in enumerate(JUNG_CODES):
            if v_idx in MIXED_DECOMP:
                continue
            if v_idx in RIGHT_VOWELS:
                y0, y1 = rows["right"]
                if v_idx == 20:
                    x0, x1, extra = 396.0, 456.0, -1.5
                elif v_idx in LEFT_TICK_VOWELS:
                    x0, x1, extra = 366.0, 595.0 if v_idx in (5, 7) else 512.0, -1.0
                else:
                    x0, x1, extra = 390.0, 576.0 if v_idx in (1, 3) else 520.0, -1.0
                # keep_aspect=False: 비율을 지키면 ㅏ·ㅓ·ㅣ의 아래 끝이 제각각이 된다
                g = extract_fitted_vowel(src, code, (x0, y0, x1, y1), target_scale, keep_aspect=False,
                                         align_x="left", align_y="top", extra_weight=extra)
            else:
                row, align = ("eu", "center") if v_idx == 18 else ("o", "bottom") if v_idx in (8, 12) else ("u", "top")
                y0, y1 = rows[row]
                g = extract_fitted_vowel(src, code, (bar_x0, y0, bar_x1, y1), target_scale, keep_aspect=True,
                                         align_y=align, max_stretch=1.80)
            name = f"jung_{prefix}_{v_idx}"
            glyph_order.append(name)
            glyf_map[name] = g
            metrics[name] = (VOWEL_ADV[v_idx], 0)

    add_jong_set(spec["jong"], spec["jong_max"])

    for code in range(0xAC00, 0xD7A4):
        c, rest = divmod(code - 0xAC00, 588)
        v, j = divmod(rest, 28)
        vowel = "open" if j == 0 and "open" in spec["vowels"] else "closed"
        if c in DOUBLE_CHO_SPEC:
            twin = f"cho_t_{DOUBLE_CHO_SPEC[c]}"
            hits, push = [(twin, 0), (twin, twin_step)], twin_push
        else:
            hits, push = [(f"cho_{c}", 0)], 0
        hits += [(f"jung_{vowel}_{x}", push) for x in MIXED_DECOMP.get(v, (v,))]
        if j in COMPOUND_JONG_SPEC:
            first, second = COMPOUND_JONG_SPEC[j]
            hits += [(f"jong_c_{first}", push), (f"jong_c_{second}", push + cluster_step)]
        elif j:
            hits.append((f"jong_{j}", push))
        name = f"uni{code:04X}"
        glyph_order.append(name)
        glyf_map[name] = make_composite([n for n, _ in hits], [x for _, x in hits])
        metrics[name] = (round(VOWEL_ADV[v] * ADV_SCALE) + push, 0)
        cmap[code] = name

    # 5. Compatibility Jamo + NFD Jamo
    standalone_v_box = spec["standalone_vowel"]
    prefix = "cho"
    for code in range(0x3131, 0x3164):
        name = f"uni{code:04X}"
        glyph_order.append(name)
        if code in CHO_CODES:
            idx = CHO_CODES.index(code)
            if idx in DOUBLE_CHO_SPEC:
                cn = f"cho_t_{DOUBLE_CHO_SPEC[idx]}"
                glyf_map[name] = make_composite([cn, cn], [0, twin_step])
                metrics[name] = (445 + twin_push, 0)
            else:
                glyf_map[name] = make_composite([f"{prefix}_{idx}"])
                metrics[name] = (445, 0)
        elif code in STANDALONE_CLUSTER_SPEC:
            c1, c2, ratio = STANDALONE_CLUSTER_SPEC[code]
            w1 = glyph_width(glyf_map[f"{prefix}_{c1}"])
            sh = max(165, round(w1 * ratio * 0.85))
            glyf_map[name] = make_composite([f"{prefix}_{c1}", f"{prefix}_{c2}"], [0, sh])
            metrics[name] = (445 + sh, 0)
        elif code in JUNG_CODES:
            glyf_map[name] = extract_fitted_vowel(src, code, standalone_v_box, target_scale, keep_aspect=True, align_x="center", align_y="center", max_stretch=1.22)
            metrics[name] = (450, 0)
        cmap[code] = name

    for idx, c_code in enumerate(CHO_CODES):
        cmap[0x1100 + idx] = f"uni{c_code:04X}"
    for idx, v_code in enumerate(JUNG_CODES):
        cmap[0x1161 + idx] = f"uni{v_code:04X}"
    for j in range(1, 28):
        cmap[0x11A8 + (j - 1)] = f"uni{JONG_CODES[j]:04X}"

    # 6. Native Noto Serif KR Latin + Digits + Full Editorial Punctuation (matched weight & optical scale)
    src_cmap = src.getBestCmap()
    src_hmtx = src["hmtx"]
    glyph_set = src.getGlyphSet()
    scale_lat, y_shift_lat = NOTO_PROFILE["latin"][style]
    scale_lat *= UPM / float(src_upm)
    for code in list(range(0x20, 0x7F)) + EXTRA_SYMBOLS:
        if code in cmap:
            continue
        name = f"u{code:04X}"
        if code in (0x20, 0x00A0):
            glyph_order.append(name)
            glyf_map[name] = Glyph()
            metrics[name] = (255, 0)
            cmap[code] = name
            continue
        if code not in src_cmap:
            continue
        gname = src_cmap[code]
        rec = DecomposingRecordingPen(glyph_set)
        glyph_set[gname].draw(rec)
        glyph_order.append(name)
        glyf_map[name] = apply_weight_delta(rec, (scale_lat, 0, 0, scale_lat, 0, y_shift_lat), NOTO_PROFILE["latin_boost"], NOTO_PROFILE["join"])
        metrics[name] = (round(src_hmtx[gname][0] * scale_lat) + 18, 0)
        cmap[code] = name

    fb = FontBuilder(UPM, isTTF=True)
    fb.setupGlyphOrder(glyph_order)
    fb.setupCharacterMap(cmap)
    fb.setupGlyf(glyf_map)

    glyf_table = fb.font["glyf"]
    for name in glyph_order:
        g = glyf_table[name]
        g.recalcBounds(glyf_table)
        adv, _ = metrics[name]
        lsb = g.xMin if hasattr(g, "xMin") and g.numberOfContours != 0 else 0
        metrics[name] = (adv, lsb)

    fb.setupHorizontalMetrics(metrics)
    fb.setupHorizontalHeader(ascent=ASCENT, descent=DESCENT)
    fb.setupNameTable({
        "copyright": "Copyright 2026 Orot Project. Derived from Noto Serif KR (Copyright 2017-2024 Adobe / Google), licensed under SIL OFL 1.1.",
        "familyName": family,
        "styleName": "Regular",
        "uniqueFontIdentifier": f"{ps_name}-1.600",
        "fullName": f"{family} Regular",
        "version": "Version 1.600",
        "psName": ps_name,
        "description": desc_ko,
        "licenseDescription": "SIL Open Font License, Version 1.1",
        "licenseInfoURL": "https://openfontlicense.org",
    })
    fb.font["head"].fontRevision = 1.600
    fb.setupOS2(
        version=4,
        sTypoAscender=ASCENT,
        sTypoDescender=DESCENT,
        sTypoLineGap=0,
        usWinAscent=880,
        usWinDescent=abs(DESCENT),
        usWeightClass=400,
        usWidthClass=5,
        fsType=0,
        fsSelection=0x0040,
        sxHeight=340,
        sCapHeight=460,
        achVendID="OROT",
        ulCodePageRange1=(1 << 0) | (1 << 19),  # Latin 1 (CP 1252) + Korean Wansung (CP 949) for MS Word
        ulCodePageRange2=0,
    )
    # Windows: 힌트 없는 윤곽을 모든 크기에서 부드럽게 그리게 한다
    gasp, prep = newTable("gasp"), newTable("prep")
    gasp.gaspRange = {0xFFFF: 15}
    prep.program = Program()
    prep.program.fromBytecode(b"\xb8\x01\xff\x85\xb0\x04\x8d")
    fb.font["gasp"], fb.font["prep"] = gasp, prep
    fb.setupPost(isFixedPitch=0, underlinePosition=-100, underlineThickness=45)
    fb.font["post"].formatType = 3.0
    fb.setupMaxp()
    os.makedirs(os.path.dirname(os.path.abspath(out_ttf)), exist_ok=True)
    fb.save(out_ttf)
    fb.font.flavor = "woff2"
    fb.save(out_woff2)
    print(f"Built {out_ttf} ({os.path.getsize(out_ttf)/1024:.1f} KB) | WOFF2 ({os.path.getsize(out_woff2)/1024:.1f} KB)")


def build_style(style: str, name: str, out_dir: str):
    root = os.path.dirname(os.path.abspath(__file__))
    out = os.path.join(out_dir, name)
    vf = TTFont(os.path.join(root, "sources", "NotoSerifKR_VF.ttf"))
    base_font = instantiateVariableFont(vf, {"wght": NOTO_PROFILE["base_wght"]})
    build_orot_font(base_font, style, out + ".ttf", out + ".woff2")


if __name__ == "__main__":
    # 후보를 만들 때는 출력 폴더를 인자로 준다. 생략하면 배포 폴더에 쓴다.
    out_dir = sys.argv[1] if len(sys.argv) > 1 else os.path.join(os.path.dirname(os.path.abspath(__file__)), "orot_noto_release")
    with Pool(2) as pool:
        pool.starmap(build_style, [("set3", "OrotSebeol-Serif", out_dir), ("set4", "OrotNebeol-Serif", out_dir)])

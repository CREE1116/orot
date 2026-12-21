#!/usr/bin/env python3
"""
OrotDirect (오롯 직결체) v0.6 — SIL OFL 1.1 Sculpted Korean Typewriter Display Font
True 1985 Gong Byeong-woo Jikgyeolsik (직결식 / 빨랫줄 탈네모틀) with sculpted metal-punch strokes.

v0.6 Typographic Craft Upgrades (eliminating the "assembled sticks" look):
  - Sculpted typewriter-punch strokes (subtle optical waist in the middle + ink-pool terminal flare
    + subtle angled entry shoulder/부리 on stems & bars — zero flat CAD rectangles!)
  - Higher editorial stroke contrast (horizontal 78% of vertical) + optical ink-traps at T-junctions
  - Sculpted vertical-tilted crest (세로 꼭지) on ㅎ & ㅊ instead of stacked horizontal sticks
  - Subtle corner projections on ㅂ / ㅁ / ㅍ and lively calligraphic modulation on ㄱ / ㅋ / ㅅ / ㅈ / ㅊ
  - Preserves authentic v0.5 Jikgyeolsik proportions (unified compact square Choseong, nimble ~490-width
    horizontal syllables, deep asymmetric jongseong drop) & zero-glitch Shapely CW/CCW TrueType union
"""

import argparse
import math
import os
from typing import Dict, List, Optional, Tuple

from fontTools.fontBuilder import FontBuilder
from fontTools.pens.recordingPen import DecomposingRecordingPen
from fontTools.pens.transformPen import TransformPen
from fontTools.pens.ttGlyphPen import TTGlyphPen
from fontTools.ttLib import TTFont
from fontTools.ttLib.tables._g_l_y_f import Glyph, GlyphComponent

from shapely.geometry import MultiPolygon, Polygon
from shapely.geometry.polygon import orient
from shapely.ops import unary_union

UPM = 1000
ASCENT = 860
DESCENT = -180
SPACE_ADV = 250

# Editorial typewriter contrast: horizontal strokes 78% of vertical stems
H_RATIO = 0.80

Pt = Tuple[float, float]
Box = Tuple[float, float, float, float]


# ---------------------------------------------------------------------------
# Sculpted Typewriter-Punch Stroke Engine (No Flat Sticks!)
# ---------------------------------------------------------------------------

def eval_cubic(p0: Pt, p1: Pt, p2: Pt, p3: Pt, t: float) -> Pt:
    mt = 1.0 - t
    mt2 = mt * mt
    t2 = t * t
    x = mt2 * mt * p0[0] + 3 * mt2 * t * p1[0] + 3 * mt * t2 * p2[0] + t2 * t * p3[0]
    y = mt2 * mt * p0[1] + 3 * mt2 * t * p1[1] + 3 * mt * t2 * p2[1] + t2 * t * p3[1]
    return (x, y)


def eval_cubic_tangent(p0: Pt, p1: Pt, p2: Pt, p3: Pt, t: float) -> Pt:
    mt = 1.0 - t
    dx = 3 * mt * mt * (p1[0] - p0[0]) + 6 * mt * t * (p2[0] - p1[0]) + 3 * t * t * (p3[0] - p2[0])
    dy = 3 * mt * mt * (p1[1] - p0[1]) + 6 * mt * t * (p2[1] - p1[1]) + 3 * t * t * (p3[1] - p2[1])
    return (dx, dy)


def optical_half_width(dx: float, dy: float, rv: float, rh: float) -> float:
    dist = math.hypot(dx, dy)
    if dist < 1e-6:
        return rv
    ux, uy = dx / dist, dy / dist
    return rv * (uy * uy) + rh * (ux * ux)


def add_sculpted_hline(
    shapes: List[Polygon],
    x0: float, x1: float, y: float, rh: float,
    left_flare: float = 0.10,
    right_flare: float = 0.14,
    waist: float = 0.08,
    slope: float = 0.0,
    steps: int = 12,
):
    """
    Sculpted horizontal stroke with subtle optical waist, typewriter ink-pool terminal flare,
    and optional gentle calligraphic lift (slope).
    """
    xa, xb = min(x0, x1), max(x0, x1)
    length = xb - xa
    if length < 4.0:
        return

    top_pts: List[Pt] = []
    bot_pts: List[Pt] = []
    for i in range(steps + 1):
        t = i / steps
        x = xa + length * t
        yc = y + slope * (t - 0.5)
        # Smooth waist in center, gentle ink flare near terminals
        end_w = (1.0 - t) * left_flare + t * right_flare
        profile = 1.0 - waist * math.sin(math.pi * t) + end_w * (abs(2 * t - 1) ** 2.2)
        hw = rh * profile
        # Subtle top-right ink bud on right terminal (부리)
        bud_top = (rh * 0.18 * (t ** 4)) if right_flare > 0.08 else 0.0
        top_pts.append((x, yc + hw + bud_top))
        bot_pts.append((x, yc - hw))

    poly = Polygon(top_pts + list(reversed(bot_pts))).buffer(0)
    if not poly.is_empty:
        f = min(rh * 0.28, length * 0.15)
        poly = poly.buffer(-f, join_style=2).buffer(f, quad_segs=3)
        if not poly.is_empty:
            shapes.append(poly)


def add_sculpted_vline(
    shapes: List[Polygon],
    x: float, y0: float, y1: float, rv: float,
    top_shoulder: float = 0.14,
    bot_flare: float = 0.09,
    waist: float = 0.07,
    steps: int = 12,
):
    """
    Sculpted vertical stem with subtle top-left entry shoulder (부리),
    gentle optical waist in the middle, and soft typewriter foot.
    """
    ya, yb = min(y0, y1), max(y0, y1)
    length = yb - ya
    if length < 4.0:
        return

    left_pts: List[Pt] = []
    right_pts: List[Pt] = []
    for i in range(steps + 1):
        t = i / steps  # 0 = bottom, 1 = top
        y = ya + length * t
        end_w = (1.0 - t) * bot_flare + t * (top_shoulder * 0.65)
        profile = 1.0 - waist * math.sin(math.pi * t) + end_w * (abs(2 * t - 1) ** 2.2)
        hw = rv * profile
        # Classic subtle Korean entry shoulder on top-left (부리)
        shoulder_l = rv * top_shoulder * (t ** 4.5)
        left_pts.append((x - hw - shoulder_l, y))
        right_pts.append((x + hw, y))

    poly = Polygon(left_pts + list(reversed(right_pts))).buffer(0)
    if not poly.is_empty:
        f = min(rv * 0.26, length * 0.15)
        poly = poly.buffer(-f, join_style=2).buffer(f, quad_segs=3)
        if not poly.is_empty:
            shapes.append(poly)


def add_sculpted_tick(
    shapes: List[Polygon],
    x_join: float, x_tip: float, y: float, rh: float,
):
    """
    Short vowel tick (ㅏ, ㅓ, ㅑ, ㅕ) with subtle ink-trap narrowing at the stem junction
    and firm ink-pressed flare at the outer tip.
    """
    steps = 8
    top_pts: List[Pt] = []
    bot_pts: List[Pt] = []
    for i in range(steps + 1):
        t = i / steps  # 0 = stem junction, 1 = outer tip
        x = x_join + (x_tip - x_join) * t
        # Narrower at junction (0.84) -> firm & slightly flared at tip (1.10)
        hw = rh * (0.84 + 0.26 * (t ** 1.4))
        top_pts.append((x, y + hw))
        bot_pts.append((x, y - hw))
    poly = Polygon(top_pts + list(reversed(bot_pts))).buffer(0)
    if not poly.is_empty:
        f = rh * 0.28
        poly = poly.buffer(-f, join_style=2).buffer(f, quad_segs=3)
        if not poly.is_empty:
            shapes.append(poly)


def add_sculpted_vtick(
    shapes: List[Polygon],
    x: float, y_join: float, y_tip: float, rv: float,
):
    """Short vertical vowel tick (ㅗ, ㅛ, ㅜ, ㅠ) with ink-trap at bar junction & firm tip."""
    steps = 8
    left_pts: List[Pt] = []
    right_pts: List[Pt] = []
    for i in range(steps + 1):
        t = i / steps  # 0 = bar junction, 1 = tip
        y = y_join + (y_tip - y_join) * t
        hw = rv * (0.85 + 0.22 * (t ** 1.4))
        left_pts.append((x - hw, y))
        right_pts.append((x + hw, y))
    poly = Polygon(left_pts + list(reversed(right_pts))).buffer(0)
    if not poly.is_empty:
        f = rv * 0.26
        poly = poly.buffer(-f, join_style=2).buffer(f, quad_segs=3)
        if not poly.is_empty:
            shapes.append(poly)


def add_cubic_stroke(
    shapes: List[Polygon],
    p0: Pt, p1: Pt, p2: Pt, p3: Pt,
    rv: float, rh: float,
    w_start: float = 1.0,
    w_mid: float = 0.92,
    w_end: float = 1.06,
    steps: int = 24,
):
    """Calligraphic-typewriter Bezier ribbon with waist & terminal ink modulation."""
    left_pts: List[Pt] = []
    right_pts: List[Pt] = []
    for i in range(steps + 1):
        t = i / steps
        px, py = eval_cubic(p0, p1, p2, p3, t)
        dx, dy = eval_cubic_tangent(p0, p1, p2, p3, t)
        dist = math.hypot(dx, dy)
        if dist < 1e-6:
            t_alt = min(1.0, t + 0.01) if t < 0.5 else max(0.0, t - 0.01)
            dx, dy = eval_cubic_tangent(p0, p1, p2, p3, t_alt)
            dist = math.hypot(dx, dy) + 1e-6
        nx, ny = -dy / dist, dx / dist
        base_w = optical_half_width(dx, dy, rv, rh)
        # Quadratic interpolation through (0, w_start), (0.5, w_mid), (1, w_end)
        mod = (1 - t) * (1 - t) * w_start + 2 * (1 - t) * t * w_mid + t * t * w_end
        w = base_w * mod
        left_pts.append((px + nx * w, py + ny * w))
        right_pts.append((px - nx * w, py - ny * w))
    poly = Polygon(left_pts + list(reversed(right_pts))).buffer(0)
    if not poly.is_empty:
        f = rv * 0.22
        poly = poly.buffer(-f, join_style=2).buffer(f, quad_segs=3)
        if not poly.is_empty:
            shapes.append(poly)


def add_sculpted_crest(shapes: List[Polygon], cx: float, y_top: float, y_bot: float, rv: float):
    """Sculpted slightly-tilted vertical crest (세로 꼭지) for ㅎ and ㅊ."""
    add_cubic_stroke(
        shapes,
        (cx - rv * 0.25, y_top),
        (cx - rv * 0.08, (y_top + y_bot) * 0.55),
        (cx + rv * 0.08, (y_top + y_bot) * 0.35),
        (cx + rv * 0.12, y_bot),
        rv * 0.98, rv * 0.85,
        w_start=1.10, w_mid=0.92, w_end=0.88, steps=12,
    )


def add_line_stroke(shapes: List[Polygon], p0: Pt, p1: Pt, rv: float, rh: float):
    add_cubic_stroke(
        shapes,
        p0,
        (p0[0] + (p1[0] - p0[0]) * 0.33, p0[1] + (p1[1] - p0[1]) * 0.33),
        (p0[0] + (p1[0] - p0[0]) * 0.67, p0[1] + (p1[1] - p0[1]) * 0.67),
        p1,
        rv, rh, w_start=1.0, w_mid=0.95, w_end=1.0, steps=10,
    )


def add_optical_oval(
    shapes: List[Polygon],
    cx: float, cy: float,
    rx: float, ry: float,
    rv: float, rh: float,
    steps: int = 44,
    super_n: float = 2.06,
):
    """Humanist typewriter ring with pronounced optical vertical-vs-horizontal contrast."""
    def super_pt(a: float, a_rx: float, a_ry: float) -> Pt:
        ca, sa = math.cos(a), math.sin(a)
        p = 2.0 / super_n
        sx = math.copysign(abs(ca) ** p, ca)
        sy = math.copysign(abs(sa) ** p, sa)
        return (cx + a_rx * sx, cy + a_ry * sy)

    outer_pts = [super_pt(2 * math.pi * i / steps, rx + rv, ry + rh) for i in range(steps)]
    irx = max(4.0, rx - rv * 0.96)
    iry = max(4.0, ry - rh * 0.90)  # noticeably sleeker top/bottom inner curve
    inner_pts = [super_pt(2 * math.pi * i / steps, irx, iry) for i in range(steps)]
    ring = Polygon(outer_pts, [inner_pts]).buffer(0)
    if not ring.is_empty:
        shapes.append(ring)


def shapes_to_ttglyph(shapes: List[Polygon], simplify_tol: float = 0.85) -> Glyph:
    if not shapes:
        return Glyph()

    merged = unary_union([s.buffer(0) for s in shapes if not s.is_empty])
    if merged.is_empty:
        return Glyph()

    polys: List[Polygon] = []
    if isinstance(merged, Polygon):
        polys = [merged]
    elif isinstance(merged, MultiPolygon):
        polys = list(merged.geoms)
    else:
        for g in getattr(merged, "geoms", []):
            if isinstance(g, Polygon):
                polys.append(g)

    tt_pen = TTGlyphPen(None)

    def draw_ring(coords):
        pts = [(round(x), round(y)) for x, y in coords[:-1]]
        clean: List[Tuple[int, int]] = []
        for pt in pts:
            if not clean or pt != clean[-1]:
                clean.append(pt)
        if len(clean) >= 2 and clean[0] == clean[-1]:
            clean.pop()
        # Drop strictly collinear points (100% lossless on straight segments)
        changed = True
        while changed and len(clean) >= 3:
            changed = False
            n = len(clean)
            next_clean: List[Tuple[int, int]] = []
            for i in range(n):
                p0 = clean[(i - 1) % n]
                p1 = clean[i]
                p2 = clean[(i + 1) % n]
                cross = (p1[0] - p0[0]) * (p2[1] - p0[1]) - (p1[1] - p0[1]) * (p2[0] - p0[0])
                if cross == 0:
                    changed = True
                else:
                    next_clean.append(p1)
            clean = next_clean
        if len(clean) < 3:
            return
        tt_pen.moveTo(clean[0])
        for pt in clean[1:]:
            tt_pen.lineTo(pt)
        tt_pen.closePath()

    for poly in polys:
        if poly.area < 4.0:
            continue
        p = poly.simplify(simplify_tol, preserve_topology=True)
        if p.is_empty or not isinstance(p, Polygon):
            p = poly
        p = orient(p, sign=-1.0)  # TrueType CW outer, CCW hole
        draw_ring(list(p.exterior.coords))
        for interior in p.interiors:
            if Polygon(interior).area >= 4.0:
                draw_ring(list(interior.coords))

    return tt_pen.glyph()


# ---------------------------------------------------------------------------
# Sculpted 1985 Jikgyeolsik Consonants (Warm Typewriter Punch Character)
# ---------------------------------------------------------------------------

def draw_consonant(shapes: List[Polygon], idx: int, box: Box, rv: float, is_jong: bool = False):
    x0, y0, x1, y1 = box
    w, h = x1 - x0, y1 - y0
    xm, ym = (x0 + x1) / 2.0, (y0 + y1) / 2.0
    rh = rv * H_RATIO

    def px(t: float) -> float: return x0 + w * t
    def py(t: float) -> float: return y0 + h * t

    top_y = y1 - rh
    bot_y = y0 + rh
    left_x = x0 + rv
    right_x = x1 - rv

    if idx == 0:  # ㄱ — gently lifted top bar + sculpted sweeping tail
        add_sculpted_hline(shapes, x0, x1, top_y, rh, left_flare=0.12, right_flare=0.16, slope=11.0)
        add_cubic_stroke(
            shapes,
            (right_x, top_y + 2.0),
            (right_x, py(0.56)),
            (right_x - w * 0.06, py(0.24)),
            (right_x - w * 0.16, y0),
            rv, rh, w_start=1.04, w_mid=0.92, w_end=1.04,
        )

    elif idx == 1:  # ㄲ
        gap = w * 0.035
        r2 = rv * 0.82
        draw_consonant(shapes, 0, (x0, y0, xm - gap * 0.2, y1), r2, is_jong)
        draw_consonant(shapes, 0, (xm + gap * 0.2, y0, x1, y1), r2, is_jong)

    elif idx == 2:  # ㄴ — sculpted stem + gently rising calligraphic base
        add_sculpted_vline(shapes, left_x, y0 + 2, y1, rv, top_shoulder=0.16, bot_flare=0.06)
        add_sculpted_hline(shapes, x0 + 2, x1, bot_y, rh, left_flare=0.04, right_flare=0.16, slope=12.0)

    elif idx == 3:  # ㄷ
        add_sculpted_hline(shapes, x0, x1, top_y, rh, left_flare=0.08, right_flare=0.16, slope=9.5)
        add_sculpted_vline(shapes, left_x, y0 + 2, y1 - 2, rv, top_shoulder=0.06, bot_flare=0.06)
        add_sculpted_hline(shapes, x0 + 2, x1 + 4, bot_y, rh, left_flare=0.04, right_flare=0.16, slope=11.0)

    elif idx == 4:  # ㄸ
        gap = w * 0.03
        r2 = rv * 0.80
        draw_consonant(shapes, 3, (x0, y0, xm - gap * 0.15, y1), r2, is_jong)
        draw_consonant(shapes, 3, (xm + gap * 0.15, y0, x1, y1), r2, is_jong)

    elif idx == 5:  # ㄹ — lively sculpted 3-bar serpentine with gentle slope
        r2 = rv * 0.88
        rh2 = r2 * H_RATIO
        lx, rx = x0 + r2, x1 - r2
        ty, by = y1 - rh2, y0 + rh2
        my = (ty + by) * 0.50
        add_sculpted_hline(shapes, x0, x1, ty, rh2, left_flare=0.10, right_flare=0.14, slope=9.5)
        add_sculpted_vline(shapes, rx, my - rh2, y1, r2, top_shoulder=0.05, bot_flare=0.05)
        add_sculpted_hline(shapes, x0, x1, my, rh2, left_flare=0.06, right_flare=0.08, slope=6.0)
        add_sculpted_vline(shapes, lx, y0, my + rh2, r2, top_shoulder=0.05, bot_flare=0.05)
        add_sculpted_hline(shapes, x0, x1 + 4, by, rh2, left_flare=0.04, right_flare=0.16, slope=11.0)

    elif idx == 6:  # ㅁ — subtle traditional bottom leg peek + optical waist
        pad = w * 0.03
        lx, rx = x0 + pad + rv, x1 - pad - rv
        add_sculpted_hline(shapes, x0 + pad, x1 - pad, top_y, rh, left_flare=0.08, right_flare=0.12)
        add_sculpted_hline(shapes, x0 + pad, x1 - pad, bot_y + 4, rh, left_flare=0.06, right_flare=0.08)
        add_sculpted_vline(shapes, lx, y0 - 4, y1, rv, top_shoulder=0.10, bot_flare=0.08)
        add_sculpted_vline(shapes, rx, y0 - 4, y1, rv, top_shoulder=0.06, bot_flare=0.08)

    elif idx == 7:  # ㅂ — classic subtle top & bottom leg projections + waisted bars
        pad = w * 0.03
        lx, rx = x0 + pad + rv, x1 - pad - rv
        my = py(0.51)
        add_sculpted_vline(shapes, lx, y0 - 5, y1 + 4, rv, top_shoulder=0.14, bot_flare=0.08)
        add_sculpted_vline(shapes, rx, y0 - 5, y1 + 4, rv, top_shoulder=0.10, bot_flare=0.08)
        add_sculpted_hline(shapes, lx, rx, my, rh * 0.92, left_flare=0.0, right_flare=0.0, waist=0.08)
        add_sculpted_hline(shapes, lx - 4, rx + 4, bot_y + 4, rh, left_flare=0.04, right_flare=0.06)

    elif idx == 8:  # ㅃ
        gap = w * 0.03
        r2 = rv * 0.76
        draw_consonant(shapes, 7, (x0, y0, xm - gap * 0.1, y1), r2, is_jong)
        draw_consonant(shapes, 7, (xm + gap * 0.1, y0, x1, y1), r2, is_jong)

    elif idx == 9:  # ㅅ — asymmetric calligraphic sweep (poised shoulder + flared feet)
        apex_x = xm + w * 0.02
        apex_y = y1 + 6.0
        split_y = py(0.55)
        add_cubic_stroke(
            shapes,
            (apex_x, apex_y),
            (apex_x - w * 0.03, split_y + h * 0.08),
            (px(0.24), py(0.24)),
            (px(0.02), y0 + rh * 0.30),
            rv * 0.98, rh * 1.04, w_start=1.10, w_mid=0.92, w_end=1.08,
        )
        add_cubic_stroke(
            shapes,
            (apex_x - w * 0.03, split_y + h * 0.02),
            (px(0.65), py(0.37)),
            (px(0.81), py(0.18)),
            (px(0.98), y0 + rh * 0.30),
            rv * 0.95, rh * 1.04, w_start=0.86, w_mid=0.95, w_end=1.10,
        )

    elif idx == 10:  # ㅆ
        gap = w * 0.015
        r2 = rv * 0.80
        draw_consonant(shapes, 9, (x0, y0, xm + gap, y1), r2, is_jong)
        draw_consonant(shapes, 9, (xm - gap, y0, x1, y1), r2, is_jong)

    elif idx == 11:  # ㅇ — crisp sculpted typewriter ring with strong optical contrast
        rx = min(w * 0.48 - rv, (h * 0.50 - rh + 7.0) * 1.06)
        ry = max(14.0, h * 0.50 - rh + 7.0)
        add_optical_oval(shapes, xm, ym, rx, ry, rv * 0.98, rh * 0.95)

    elif idx == 12:  # ㅈ — sculpted lifted roof + calligraphic legs
        add_sculpted_hline(shapes, x0, x1, top_y, rh, left_flare=0.10, right_flare=0.16, slope=11.0)
        split_y = py(0.53)
        add_cubic_stroke(
            shapes,
            (xm + w * 0.02, top_y),
            (xm - w * 0.02, split_y + h * 0.06),
            (px(0.23), py(0.23)),
            (px(0.02), y0 + rh * 0.30),
            rv * 0.96, rh * 1.02, w_start=0.96, w_mid=0.92, w_end=1.08,
        )
        add_cubic_stroke(
            shapes,
            (xm - w * 0.01, split_y + h * 0.02),
            (px(0.66), py(0.34)),
            (px(0.82), py(0.17)),
            (px(0.98), y0 + rh * 0.30),
            rv * 0.94, rh * 1.02, w_start=0.86, w_mid=0.94, w_end=1.10,
        )

    elif idx == 13:  # ㅉ
        gap = w * 0.01
        r2 = rv * 0.78
        draw_consonant(shapes, 12, (x0, y0, xm + gap, y1), r2, is_jong)
        draw_consonant(shapes, 12, (xm - gap, y0, x1, y1), r2, is_jong)

    elif idx == 14:  # ㅊ — sculpted vertical-tilted crest (세로 꼭지!) + poised ㅈ
        bar_y = py(0.67)
        add_sculpted_crest(shapes, xm, y1 + 8.0, bar_y + rh + 14.0, rv * 0.94)
        add_sculpted_hline(shapes, x0, x1, bar_y, rh * 0.96, left_flare=0.10, right_flare=0.16, slope=9.5)
        split_y = py(0.39)
        add_cubic_stroke(
            shapes,
            (xm + w * 0.01, bar_y),
            (xm - w * 0.02, split_y + h * 0.04),
            (px(0.23), py(0.19)),
            (px(0.02), y0 + rh * 0.30),
            rv * 0.94, rh * 1.0, w_start=0.94, w_mid=0.92, w_end=1.08,
        )
        add_cubic_stroke(
            shapes,
            (xm - w * 0.01, split_y + h * 0.02),
            (px(0.66), py(0.28)),
            (px(0.82), py(0.15)),
            (px(0.98), y0 + rh * 0.30),
            rv * 0.92, rh * 1.0, w_start=0.86, w_mid=0.94, w_end=1.08,
        )

    elif idx == 15:  # ㅋ
        add_sculpted_hline(shapes, x0, x1, top_y, rh, left_flare=0.12, right_flare=0.16, slope=11.0)
        add_cubic_stroke(
            shapes,
            (right_x, top_y + 2.0),
            (right_x, py(0.56)),
            (right_x - w * 0.06, py(0.24)),
            (right_x - w * 0.14, y0),
            rv, rh, w_start=1.04, w_mid=0.92, w_end=1.04,
        )
        add_sculpted_hline(shapes, x0 + w * 0.04, right_x, py(0.51), rh * 0.92, left_flare=0.10, right_flare=0.0, slope=8.5)

    elif idx == 16:  # ㅌ
        add_sculpted_hline(shapes, x0, x1, top_y, rh, left_flare=0.08, right_flare=0.16, slope=9.5)
        add_sculpted_vline(shapes, left_x, y0 + 2, y1 - 2, rv, top_shoulder=0.06, bot_flare=0.06)
        add_sculpted_hline(shapes, left_x, x1 - w * 0.06, py(0.50), rh * 0.90, left_flare=0.0, right_flare=0.14, slope=8.5)
        add_sculpted_hline(shapes, x0 + 2, x1 + 4, bot_y, rh, left_flare=0.04, right_flare=0.16, slope=11.0)

    elif idx == 17:  # ㅍ — sculpted wide bars + slightly tapering inner pillars
        add_sculpted_hline(shapes, x0, x1, top_y, rh, left_flare=0.10, right_flare=0.14, slope=8.5)
        add_sculpted_hline(shapes, x0 - 4, x1 + 4, bot_y, rh, left_flare=0.10, right_flare=0.14, slope=8.5)
        add_sculpted_vline(shapes, px(0.31), bot_y, top_y, rv * 0.92, top_shoulder=0.0, bot_flare=0.0)
        add_sculpted_vline(shapes, px(0.69), bot_y, top_y, rv * 0.92, top_shoulder=0.0, bot_flare=0.0)

    elif idx == 18:  # ㅎ — sculpted vertical-tilted crest (세로 꼭지!) + wide bar + sculpted ring
        r2 = rv * 0.90
        rh2 = r2 * H_RATIO
        bar_y = py(0.66)
        add_sculpted_crest(shapes, xm, y1 + 8.0, bar_y + rh2 + 12.0, r2 * 0.96)
        add_sculpted_hline(shapes, x0 - 4, x1 + 4, bar_y, rh2, left_flare=0.12, right_flare=0.16, slope=9.5)
        bowl_top = bar_y - rh2 - h * 0.06
        bowl_bot = y0
        bowl_cy = (bowl_top + bowl_bot) * 0.5
        bowl_ry = max(12.0, (bowl_top - bowl_bot) * 0.5 - rh2 + 5.0)
        bowl_rx = min(w * 0.39 - r2, bowl_ry * 1.16)
        add_optical_oval(shapes, xm, bowl_cy, bowl_rx, bowl_ry, r2 * 0.96, rh2 * 0.92)


JONG_MAP = {
    1: (0,),       2: (1,),       3: (0, 9),     4: (2,),       5: (2, 12),
    6: (2, 18),    7: (3,),       8: (5,),       9: (5, 0),     10: (5, 6),
    11: (5, 7),    12: (5, 9),    13: (5, 16),   14: (5, 17),   15: (5, 18),
    16: (6,),      17: (7,),      18: (7, 9),    19: (9,),      20: (10,),
    21: (11,),     22: (12,),     23: (14,),     24: (15,),     25: (16,),
    26: (17,),     27: (18,),
}


def draw_jongseong(shapes: List[Polygon], j_idx: int, single_box: Box, double_box: Box, rv: float):
    parts = JONG_MAP[j_idx]
    if len(parts) == 1:
        draw_consonant(shapes, parts[0], single_box, rv, is_jong=True)
    else:
        x0, y0, x1, y1 = double_box
        xm = (x0 + x1) / 2.0
        gap = (x1 - x0) * 0.032
        draw_consonant(shapes, parts[0], (x0, y0, xm - gap, y1), rv * 0.86, is_jong=True)
        draw_consonant(shapes, parts[1], (xm + gap, y0, x1, y1), rv * 0.86, is_jong=True)


RIGHT_VOWELS = {0, 1, 2, 3, 4, 5, 6, 7, 20}       # ㅏ ㅐ ㅑ ㅒ ㅓ ㅔ ㅕ ㅖ ㅣ
BOTTOM_VOWELS = {8, 12, 13, 17, 18}              # ㅗ ㅛ ㅜ ㅠ ㅡ
MIXED_VOWELS = {9, 10, 11, 14, 15, 16, 19}       # ㅘ ㅙ ㅚ ㅝ ㅞ ㅟ ㅢ


VOWEL_ADV = {
    0: 595,   # ㅏ
    1: 645,   # ㅐ
    2: 595,   # ㅑ
    3: 645,   # ㅒ
    4: 575,   # ㅓ
    5: 655,   # ㅔ
    6: 575,   # ㅕ
    7: 655,   # ㅖ
    8: 465,   # ㅗ
    9: 615,   # ㅘ
    10: 665,  # ㅙ
    11: 545,  # ㅚ
    12: 465,  # ㅛ
    13: 465,  # ㅜ
    14: 610,  # ㅝ
    15: 665,  # ㅞ
    16: 545,  # ㅟ
    17: 465,  # ㅠ
    18: 465,  # ㅡ
    19: 545,  # ㅢ
    20: 515,  # ㅣ
}


def draw_vowel(shapes: List[Polygon], v_idx: int, rv: float):
    """
    Sculpted Jikgyeolsik vowels:
    - Vertical stems carry subtle top-left 부리 (shoulder) + gentle waist + soft foot
    - Short vowel ticks taper subtly at the stem junction (ink trap) and flare at the tip
    - Horizontal bars carry subtle waist + right-end ink bud
    """
    rh = rv * H_RATIO

    vx = 460.0
    vx2 = 570.0
    y_top = 795.0
    y_bot = 215.0
    ym = 560.0
    tick = 92.0

    hx0, hx1 = 28.0, 434.0
    hxm = (hx0 + hx1) / 2.0
    hy_o = 310.0
    hy_u = 375.0
    hy_eu = 342.0

    mx0, mx1 = 20.0, 400.0
    mxm = (mx0 + mx1) / 2.0
    mvx = 475.0
    mvx2 = 585.0

    if v_idx == 0:  # ㅏ
        add_sculpted_vline(shapes, vx, y_bot, y_top, rv)
        add_sculpted_tick(shapes, vx, vx + tick, ym, rh)
    elif v_idx == 1:  # ㅐ
        add_sculpted_vline(shapes, vx, y_bot, y_top, rv)
        add_sculpted_hline(shapes, vx, vx2, ym, rh * 0.90, left_flare=0.0, right_flare=0.0)
        add_sculpted_vline(shapes, vx2, y_bot, y_top, rv)
    elif v_idx == 2:  # ㅑ
        add_sculpted_vline(shapes, vx, y_bot, y_top, rv)
        add_sculpted_tick(shapes, vx, vx + tick, ym + 52, rh)
        add_sculpted_tick(shapes, vx, vx + tick, ym - 52, rh)
    elif v_idx == 3:  # ㅒ
        add_sculpted_vline(shapes, vx, y_bot, y_top, rv)
        add_sculpted_hline(shapes, vx, vx2, ym + 52, rh * 0.90, left_flare=0.0, right_flare=0.0)
        add_sculpted_hline(shapes, vx, vx2, ym - 52, rh * 0.90, left_flare=0.0, right_flare=0.0)
        add_sculpted_vline(shapes, vx2, y_bot, y_top, rv)
    elif v_idx == 4:  # ㅓ
        sx = vx + 55
        add_sculpted_vline(shapes, sx, y_bot, y_top, rv)
        add_sculpted_tick(shapes, sx, sx - tick, ym, rh)
    elif v_idx == 5:  # ㅔ
        sx = vx + 35
        sx2 = vx2 + 35
        add_sculpted_vline(shapes, sx, y_bot, y_top, rv)
        add_sculpted_tick(shapes, sx, sx - 85, ym, rh)
        add_sculpted_vline(shapes, sx2, y_bot, y_top, rv)
    elif v_idx == 6:  # ㅕ
        sx = vx + 55
        add_sculpted_vline(shapes, sx, y_bot, y_top, rv)
        add_sculpted_tick(shapes, sx, sx - tick, ym + 52, rh)
        add_sculpted_tick(shapes, sx, sx - tick, ym - 52, rh)
    elif v_idx == 7:  # ㅖ
        sx = vx + 35
        sx2 = vx2 + 35
        add_sculpted_vline(shapes, sx, y_bot, y_top, rv)
        add_sculpted_tick(shapes, sx, sx - 85, ym + 52, rh)
        add_sculpted_tick(shapes, sx, sx - 85, ym - 52, rh)
        add_sculpted_vline(shapes, sx2, y_bot, y_top, rv)
    elif v_idx == 8:  # ㅗ
        add_sculpted_hline(shapes, hx0, hx1, hy_o, rh, slope=8.5)
        add_sculpted_vtick(shapes, hxm, hy_o, hy_o + 98, rv)
    elif v_idx == 9:  # ㅘ
        add_sculpted_hline(shapes, mx0, mx1, hy_o, rh, slope=8.5)
        add_sculpted_vtick(shapes, mxm, hy_o, hy_o + 95, rv)
        add_sculpted_vline(shapes, mvx, y_bot, y_top, rv)
        add_sculpted_tick(shapes, mvx, mvx + 88, ym, rh)
    elif v_idx == 10:  # ㅙ
        add_sculpted_hline(shapes, mx0, mx1, hy_o, rh, slope=8.5)
        add_sculpted_vtick(shapes, mxm, hy_o, hy_o + 95, rv)
        add_sculpted_vline(shapes, mvx, y_bot, y_top, rv)
        add_sculpted_hline(shapes, mvx, mvx2, ym, rh * 0.90, left_flare=0.0, right_flare=0.0)
        add_sculpted_vline(shapes, mvx2, y_bot, y_top, rv)
    elif v_idx == 11:  # ㅚ
        add_sculpted_hline(shapes, mx0, mx1, hy_o, rh, slope=8.5)
        add_sculpted_vtick(shapes, mxm, hy_o, hy_o + 95, rv)
        add_sculpted_vline(shapes, mvx, y_bot, y_top, rv)
    elif v_idx == 12:  # ㅛ
        add_sculpted_hline(shapes, hx0, hx1, hy_o, rh, slope=8.5)
        add_sculpted_vtick(shapes, hxm - 72, hy_o, hy_o + 98, rv)
        add_sculpted_vtick(shapes, hxm + 72, hy_o, hy_o + 98, rv)
    elif v_idx == 13:  # ㅜ
        add_sculpted_hline(shapes, hx0, hx1, hy_u, rh, slope=8.5)
        add_sculpted_vtick(shapes, hxm, hy_u, hy_u - 102, rv)
    elif v_idx == 14:  # ㅝ
        add_sculpted_hline(shapes, mx0, mx1, hy_u, rh, slope=8.5)
        add_sculpted_vtick(shapes, mxm, hy_u, hy_u - 98, rv)
        add_sculpted_vline(shapes, mvx + 35, y_bot, y_top, rv)
        add_sculpted_tick(shapes, mvx + 35, mvx - 45, ym, rh)
    elif v_idx == 15:  # ㅞ
        add_sculpted_hline(shapes, mx0, mx1, hy_u, rh, slope=8.5)
        add_sculpted_vtick(shapes, mxm, hy_u, hy_u - 98, rv)
        add_sculpted_vline(shapes, mvx + 15, y_bot, y_top, rv)
        add_sculpted_tick(shapes, mvx + 15, mvx - 48, ym, rh)
        add_sculpted_vline(shapes, mvx2 + 15, y_bot, y_top, rv)
    elif v_idx == 16:  # ㅟ
        add_sculpted_hline(shapes, mx0, mx1, hy_u, rh, slope=8.5)
        add_sculpted_vtick(shapes, mxm, hy_u, hy_u - 98, rv)
        add_sculpted_vline(shapes, mvx, y_bot, y_top, rv)
    elif v_idx == 17:  # ㅠ
        add_sculpted_hline(shapes, hx0, hx1, hy_u, rh, slope=8.5)
        add_sculpted_vtick(shapes, hxm - 72, hy_u, hy_u - 102, rv)
        add_sculpted_vtick(shapes, hxm + 72, hy_u, hy_u - 102, rv)
    elif v_idx == 18:  # ㅡ
        add_sculpted_hline(shapes, hx0, hx1, hy_eu, rh, slope=8.5)
    elif v_idx == 19:  # ㅢ
        add_sculpted_hline(shapes, mx0, mx1, hy_eu, rh, slope=8.5)
        add_sculpted_vline(shapes, mvx, y_bot, y_top, rv)
    elif v_idx == 20:  # ㅣ
        add_sculpted_vline(shapes, vx, y_bot, y_top, rv)


# ---------------------------------------------------------------------------
# Import Verified SIL OFL 1.1 Mono Latin (Roboto Mono default, swappable)
# ---------------------------------------------------------------------------

DEFAULT_LATIN_CANDIDATES = [
    "/usr/share/fonts/truetype/noto/NotoSansMono-Regular.ttf",
    "/usr/share/fonts/truetype/remy-style-packs/RobotoMono-Regular.ttf",
    "/Library/Fonts/IBMPlexMono-Regular.ttf",
    os.path.expanduser("~/Library/Fonts/IBMPlexMono-Regular.ttf"),
]


def find_latin_font(explicit_path: Optional[str]) -> str:
    if explicit_path and os.path.exists(explicit_path):
        return explicit_path
    for p in DEFAULT_LATIN_CANDIDATES:
        if os.path.exists(p):
            return p
    raise FileNotFoundError("No OFL monospace Latin base font found. Pass --latin-font <path>.")


def import_latin_glyphs(
    latin_path: str,
    target_cap: float = 640.0,
    y_shift: float = 115.0,
) -> Tuple[Dict[int, Tuple[Glyph, int]], str]:
    src = TTFont(latin_path)
    src_upm = src["head"].unitsPerEm
    g_H = src["glyf"]["H"]
    src_cap = float(g_H.yMax) if g_H.yMax > 0 else src_upm * 0.70
    scale = target_cap / src_cap
    glyph_set = src.getGlyphSet()
    src_cmap = src.getBestCmap()
    src_hmtx = src["hmtx"]

    family = src["name"].getDebugName(1) or os.path.basename(latin_path)

    codes = list(range(0x20, 0x7F)) + [
        0x00B7, 0x2013, 0x2014, 0x2018, 0x2019, 0x201C, 0x201D, 0x2026, 0x2192,
    ]

    result: Dict[int, Tuple[Glyph, int]] = {}
    for code in codes:
        if code == 0x20:
            result[code] = (Glyph(), SPACE_ADV)
            continue
        if code not in src_cmap:
            continue
        gname = src_cmap[code]
        rec = DecomposingRecordingPen(glyph_set)
        glyph_set[gname].draw(rec)

        # First transform at x=0 to measure ink bounds
        tt_pen = TTGlyphPen(None)
        t_pen = TransformPen(tt_pen, (scale, 0, 0, scale, 0, y_shift))
        rec.replay(t_pen)
        g = tt_pen.glyph()
        g.recalcBounds(None)

        src_adv = src_hmtx[gname][0]
        adv = round(src_adv * scale * 0.94)

        # Tighten monospace punctuation padding so Korean prose punctuation sits naturally!
        # Closing / trailing punctuation: very tight left sidebearing (no "입력기입니다 ." gap!)
        if code in (ord('.'), ord(','), ord(';'), ord(':'), ord('!'), ord('?'), ord(')'), ord(']'), ord('}'), 0x2019, 0x201D):
            if hasattr(g, "xMin") and g.numberOfContours != 0:
                gw = g.xMax - g.xMin
                target_lsb = 22 if code in (ord('.'), ord(','), ord(')'), ord(']'), ord('}')) else 38
                target_rsb = 70 if code in (ord('.'), ord(','), ord(';'), ord(':')) else 55
                dx = target_lsb - g.xMin
                tt_pen2 = TTGlyphPen(None)
                rec.replay(TransformPen(tt_pen2, (scale, 0, 0, scale, dx, y_shift)))
                g = tt_pen2.glyph()
                adv = round(target_lsb + gw + target_rsb)
        # Opening punctuation: tight right sidebearing
        elif code in (ord('('), ord('['), ord('{'), 0x2018, 0x201C):
            if hasattr(g, "xMin") and g.numberOfContours != 0:
                gw = g.xMax - g.xMin
                target_lsb = 55
                target_rsb = 24
                dx = target_lsb - g.xMin
                tt_pen2 = TTGlyphPen(None)
                rec.replay(TransformPen(tt_pen2, (scale, 0, 0, scale, dx, y_shift)))
                g = tt_pen2.glyph()
                adv = round(target_lsb + gw + target_rsb)
        # Middle dot (·): compact symmetric sidebearings so "오롯 · 남산" stays cohesive
        elif code == 0x00B7:
            if hasattr(g, "xMin") and g.numberOfContours != 0:
                gw = g.xMax - g.xMin
                pad = 68
                dx = pad - g.xMin
                tt_pen2 = TTGlyphPen(None)
                rec.replay(TransformPen(tt_pen2, (scale, 0, 0, scale, dx, y_shift)))
                g = tt_pen2.glyph()
                adv = round(gw + pad * 2)
        # Apostrophe / quote / hyphen / tilde / ellipsis: compact sidebearings
        elif code in (ord("'"), ord('"'), ord('-'), ord('~'), 0x2026):
            if hasattr(g, "xMin") and g.numberOfContours != 0:
                gw = g.xMax - g.xMin
                pad = 36 if code == 0x2026 else 44
                dx = pad - g.xMin
                tt_pen2 = TTGlyphPen(None)
                rec.replay(TransformPen(tt_pen2, (scale, 0, 0, scale, dx, y_shift)))
                g = tt_pen2.glyph()
                adv = round(gw + pad * 2)
        # Semi-proportional tightening for skinny mono letters (i, l, f, t, j, r, 1) so "Shift" isn't gappy
        elif code in (ord('i'), ord('l'), ord('f'), ord('t'), ord('j'), ord('r'), ord('1'), ord('I')):
            if hasattr(g, "xMin") and g.numberOfContours != 0:
                gw = g.xMax - g.xMin
                new_adv = round(adv * (0.80 if code in (ord('i'), ord('l'), ord('I')) else 0.88))
                target_lsb = max(24, round((new_adv - gw) * 0.5))
                dx = target_lsb - g.xMin
                tt_pen2 = TTGlyphPen(None)
                rec.replay(TransformPen(tt_pen2, (scale, 0, 0, scale, dx, y_shift)))
                g = tt_pen2.glyph()
                adv = new_adv

        result[code] = (g, adv)

    return result, family


# ---------------------------------------------------------------------------
# Build Complete Font (11,172 Hangul Composites + Compat Jamo + OFL Latin)
# ---------------------------------------------------------------------------

def make_composite(component_names: List[str]) -> Glyph:
    g = Glyph()
    g.numberOfContours = -1
    g.components = []
    for name in component_names:
        comp = GlyphComponent()
        comp.glyphName = name
        comp.x = 0
        comp.y = 0
        comp.flags = 0x0002  # ARGS_ARE_XY_VALUES only
        g.components.append(comp)
    return g


def build_font(ttf_path: str, woff2_path: str, latin_font_path: Optional[str] = None):
    glyph_order = [".notdef"]
    glyf_map: Dict[str, Glyph] = {}
    metrics: Dict[str, Tuple[int, int]] = {}
    cmap: Dict[int, str] = {}

    # .notdef
    nd_shapes: List[Polygon] = []
    add_sculpted_hline(nd_shapes, 80, 440, 740, 20)
    add_sculpted_hline(nd_shapes, 80, 440, 140, 20)
    add_sculpted_vline(nd_shapes, 102, 120, 760, 22)
    add_sculpted_vline(nd_shapes, 418, 120, 760, 22)
    glyf_map[".notdef"] = shapes_to_ttglyph(nd_shapes)
    metrics[".notdef"] = (520, 80)

    rv_cho = 31.5
    rv_jung = 32.5
    rv_jong = 29.0

    # 1. UNIFIED 1-set Choseong with subtle 1985 mechanical typebar strike rhythm (dx, dy)
    # Prevents large display sizes (72px-160px) from looking laser-aligned / CAD-rigid
    CHO_JITTER = [
        (0, 10),    # 0 ㄱ
        (-4, 6),    # 1 ㄲ
        (6, -8),    # 2 ㄴ
        (-5, 8),    # 3 ㄷ
        (-4, 4),    # 4 ㄸ
        (5, -6),    # 5 ㄹ
        (-6, -10),  # 6 ㅁ
        (4, 12),    # 7 ㅂ
        (2, 8),     # 8 ㅃ
        (-7, 14),   # 9 ㅅ
        (-5, 10),   # 10 ㅆ
        (7, -12),   # 11 ㅇ
        (-4, 10),   # 12 ㅈ
        (-2, 6),    # 13 ㅉ
        (5, 12),    # 14 ㅊ
        (-6, 6),    # 15 ㅋ
        (4, -6),    # 16 ㅌ
        (-5, -10),  # 17 ㅍ
        (6, 10),    # 18 ㅎ
    ]
    base_cho = (45.0, 460.0, 385.0, 780.0)
    for c in range(19):
        dx, dy = CHO_JITTER[c]
        cho_box = (base_cho[0] + dx, base_cho[1] + dy, base_cho[2] + dx, base_cho[3] + dy)
        name = f"cho_{c}"
        shapes: List[Polygon] = []
        draw_consonant(shapes, c, cho_box, rv_cho, is_jong=False)
        glyph_order.append(name)
        glyf_map[name] = shapes_to_ttglyph(shapes)
        metrics[name] = (490, 0)

    # 2. Jungseong components (21 vowels)
    for v in range(21):
        name = f"jung_{v}"
        shapes = []
        draw_vowel(shapes, v, rv_jung)
        glyph_order.append(name)
        glyf_map[name] = shapes_to_ttglyph(shapes)
        metrics[name] = (VOWEL_ADV[v], 0)

    # 3. Jongseong components — genuinely distinct B (horizontal vowel) vs R (vertical vowel) slots
    # plus per-jongseong mechanical strike rhythm so large display sizes keep live typewriter movement!
    JONG_JITTER = {
        1:  (-12, 10),  # ㄱ
        2:  (-8, 6),    # ㄲ
        3:  (-6, -4),   # ㄳ
        4:  (14, -12),  # ㄴ
        5:  (4, -8),    # ㄵ
        6:  (2, -10),   # ㄶ
        7:  (-10, 8),   # ㄷ
        8:  (10, -14),  # ㄹ
        9:  (-6, -6),   # ㄺ
        10: (4, -10),   # ㄻ
        11: (-4, -8),   # ㄼ
        12: (6, -6),    # ㄽ
        13: (-2, -10),  # ㄾ
        14: (4, -8),    # ㄿ
        15: (-4, -12),  # ㅀ
        16: (-14, -8),  # ㅁ
        17: (12, 10),   # ㅂ
        18: (-4, 6),    # ㅄ
        19: (-18, 12),  # ㅅ (distinct lively off-axis lean, e.g. 오롯)
        20: (-10, 8),   # ㅆ
        21: (14, -10),  # ㅇ
        22: (-12, 6),   # ㅈ
        23: (8, 10),    # ㅊ
        24: (-10, 4),   # ㅋ
        25: (10, -8),   # ㅌ
        26: (-8, -12),  # ㅍ
        27: (12, 8),    # ㅎ
    }
    # B slot (under ㅗ/ㅜ/ㅡ): deeper drop & subtle leftward offset vs right-shifted vowel bar
    # R slot (under ㅏ/ㅓ/ㅣ): crisp left-under-choseong anchor
    jong_slots = {
        "B": ((24.0, -92.0, 360.0, 196.0), (4.0, -100.0, 506.0, 210.0)),
        "R": ((42.0, -68.0, 382.0, 222.0), (14.0, -96.0, 520.0, 198.0)),
    }
    for slot, (s_box, d_box) in jong_slots.items():
        for j in range(1, 28):
            jdx, jdy = JONG_JITTER[j]
            sb = (s_box[0] + jdx, s_box[1] + jdy, s_box[2] + jdx, s_box[3] + jdy)
            # Slightly damp double-jong horizontal jitter so clusters never collide
            db = (d_box[0] + jdx * 0.5, d_box[1] + jdy, d_box[2] + jdx * 0.5, d_box[3] + jdy)
            name = f"jong_{slot}_{j}"
            shapes = []
            draw_jongseong(shapes, j, sb, db, rv_jong)
            glyph_order.append(name)
            glyf_map[name] = shapes_to_ttglyph(shapes)
            metrics[name] = (600, 0)

    # 4. All 11,172 precomposed Unicode Hangul syllables
    for code in range(0xAC00, 0xD7A4):
        s_idx = code - 0xAC00
        c = s_idx // 588
        v = (s_idx % 588) // 28
        j = s_idx % 28

        j_slot = "B" if v in BOTTOM_VOWELS else "R"
        comps = [f"cho_{c}", f"jung_{v}"]
        if j > 0:
            comps.append(f"jong_{j_slot}_{j}")

        adv = VOWEL_ADV[v]
        if j > 0:
            is_double_jong = len(JONG_MAP[j]) > 1
            if j_slot == "B":
                adv = max(adv, 550 if is_double_jong else 468)
            else:
                adv = max(adv, 608 if is_double_jong else 540)

        name = f"uni{code:04X}"
        glyph_order.append(name)
        glyf_map[name] = make_composite(comps)
        metrics[name] = (adv, 0)
        cmap[code] = name

    # 5. Compatibility Jamo (ㄱ..ㅎ) — locked to exact same cho_{idx} coordinates
    # so typing ㅇ → 오 → 옷, ㅎ → 하 → 한 never jumps vertically like a real typewriter!
    compat_cho = [
        0x3131, 0x3132, 0x3134, 0x3137, 0x3138, 0x3139, 0x3141, 0x3142, 0x3143,
        0x3145, 0x3146, 0x3147, 0x3148, 0x3149, 0x314A, 0x314B, 0x314C, 0x314D, 0x314E,
    ]
    for idx, code in enumerate(compat_cho):
        name = f"uni{code:04X}"
        glyph_order.append(name)
        glyf_map[name] = make_composite([f"cho_{idx}"])
        metrics[name] = (490, 0)
        cmap[code] = name

    # 6. Verified SIL OFL 1.1 Latin / Digits / Punctuation
    chosen_latin = find_latin_font(latin_font_path)
    latin_glyphs, latin_family = import_latin_glyphs(chosen_latin, target_cap=485.0, y_shift=305.0)

    if 0x2192 not in latin_glyphs:
        arr_shapes: List[Polygon] = []
        add_sculpted_hline(arr_shapes, 55, 465, 435, 26)
        add_line_stroke(arr_shapes, (335, 550), (468, 435), 28, 26)
        add_line_stroke(arr_shapes, (335, 320), (468, 435), 28, 26)
        latin_glyphs[0x2192] = (shapes_to_ttglyph(arr_shapes), 520)

    # Native sculpted CJK corner brackets 「 」 『 』
    # 「 (0x300C): top-left corner bracket
    b_shapes: List[Polygon] = []
    add_sculpted_hline(b_shapes, 120, 320, 775, 22, left_flare=0.04, right_flare=0.08, waist=0.04)
    add_sculpted_vline(b_shapes, 132, 470, 785, 24, top_shoulder=0.04, bot_flare=0.06, waist=0.04)
    latin_glyphs[0x300C] = (shapes_to_ttglyph(b_shapes), 355)

    # 」 (0x300D): bottom-right corner bracket
    b_shapes = []
    add_sculpted_hline(b_shapes, 35, 235, 110, 22, left_flare=0.08, right_flare=0.04, waist=0.04)
    add_sculpted_vline(b_shapes, 223, 100, 415, 24, top_shoulder=0.06, bot_flare=0.04, waist=0.04)
    latin_glyphs[0x300D] = (shapes_to_ttglyph(b_shapes), 355)

    # 『 (0x300E): double top-left corner bracket
    b_shapes = []
    add_sculpted_hline(b_shapes, 90, 340, 785, 18, left_flare=0.03, right_flare=0.06, waist=0.03)
    add_sculpted_vline(b_shapes, 100, 450, 795, 19, top_shoulder=0.03, bot_flare=0.05, waist=0.03)
    add_sculpted_hline(b_shapes, 165, 340, 710, 18, left_flare=0.03, right_flare=0.06, waist=0.03)
    add_sculpted_vline(b_shapes, 175, 450, 720, 19, top_shoulder=0.03, bot_flare=0.05, waist=0.03)
    add_sculpted_hline(b_shapes, 95, 180, 460, 17, left_flare=0.0, right_flare=0.0, waist=0.0)
    add_sculpted_vline(b_shapes, 330, 705, 790, 17, top_shoulder=0.0, bot_flare=0.0, waist=0.0)
    latin_glyphs[0x300E] = (shapes_to_ttglyph(b_shapes), 375)

    # 』 (0x300F): double bottom-right corner bracket
    b_shapes = []
    add_sculpted_hline(b_shapes, 35, 285, 100, 18, left_flare=0.06, right_flare=0.03, waist=0.03)
    add_sculpted_vline(b_shapes, 275, 90, 435, 19, top_shoulder=0.05, bot_flare=0.03, waist=0.03)
    add_sculpted_hline(b_shapes, 35, 210, 175, 18, left_flare=0.06, right_flare=0.03, waist=0.03)
    add_sculpted_vline(b_shapes, 200, 165, 435, 19, top_shoulder=0.05, bot_flare=0.03, waist=0.03)
    add_sculpted_hline(b_shapes, 195, 280, 425, 17, left_flare=0.0, right_flare=0.0, waist=0.0)
    add_sculpted_vline(b_shapes, 45, 95, 180, 17, top_shoulder=0.0, bot_flare=0.0, waist=0.0)
    latin_glyphs[0x300F] = (shapes_to_ttglyph(b_shapes), 375)

    for code, (g, adv) in sorted(latin_glyphs.items()):
        name = f"u{code:04X}"
        glyph_order.append(name)
        glyf_map[name] = g
        metrics[name] = (adv, 0)
        cmap[code] = name

    # Assemble TrueType font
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
        "familyName": "Orot Direct",
        "styleName": "Regular",
        "uniqueFontIdentifier": "OrotDirect-Regular-1.014",
        "fullName": "Orot Direct Regular",
        "version": "Version 1.014",
        "psName": "OrotDirect-Regular",
        "copyright": f"Copyright 2026 Orot Project (Latin based on {latin_family}). Licensed under SIL Open Font License 1.1.",
        "licenseDescription": "SIL Open Font License 1.1",
    })
    fb.font["head"].fontRevision = 1.014
    fb.setupOS2(
        version=4,
        sTypoAscender=ASCENT,
        sTypoDescender=DESCENT,
        sTypoLineGap=0,
        usWinAscent=ASCENT,
        usWinDescent=abs(DESCENT),
        usWeightClass=400,
        usWidthClass=5,
        fsType=0,           # 0 = Installable Embedding (required for Font Book!)
        fsSelection=0x0040, # REGULAR bit (required for Font Book!)
        sxHeight=366,
        sCapHeight=485,
        achVendID="OROT",
        ulUnicodeRange1=(1 << 0) | (1 << 28),
        ulUnicodeRange2=(1 << (52 - 32)) | (1 << (56 - 32)),
        ulCodePageRange1=(1 << 0) | (1 << 19),
    )
    fb.setupPost(isFixedPitch=0, underlinePosition=-100, underlineThickness=50)
    fb.font["post"].formatType = 3.0
    fb.setupMaxp()

    os.makedirs(os.path.dirname(os.path.abspath(ttf_path)), exist_ok=True)
    fb.save(ttf_path)

    os.makedirs(os.path.dirname(os.path.abspath(woff2_path)), exist_ok=True)
    fb.font.flavor = "woff2"
    fb.save(woff2_path)

    print(f"Latin base:  {latin_family} ({chosen_latin})")
    print(f"Built TTF:   {ttf_path} ({os.path.getsize(ttf_path) / 1024:.1f} KB)")
    print(f"Built WOFF2: {woff2_path} ({os.path.getsize(woff2_path) / 1024:.1f} KB)")


def render_preview(ttf_path: str, png_path: str):
    from PIL import Image, ImageDraw, ImageFont

    img = Image.new("RGB", (1600, 1280), (244, 244, 241))
    draw = ImageDraw.Draw(img)

    ink = (20, 20, 20)
    red = (214, 64, 38)
    muted = (90, 90, 86)

    f_xl = ImageFont.truetype(ttf_path, 185)
    f_hero = ImageFont.truetype(ttf_path, 96)
    f_lg = ImageFont.truetype(ttf_path, 52)
    f_md = ImageFont.truetype(ttf_path, 38)
    f_sm = ImageFont.truetype(ttf_path, 22)

    draw.text((48, 12), "오롯 한 ㅊㅂㄹ", fill=ink, font=f_xl)
    draw.text((48, 225), "오롯이 글씨 값이 Orot", fill=ink, font=f_hero)
    draw.text((48, 355), "동해물과 백두산이 마르고 닳도록", fill=ink, font=f_lg)
    draw.text((48, 440), "오롯이 우리 글씨로 shift가 값이 했다 ㅇㅇ", fill=red, font=f_md)
    draw.text((48, 510), "남산 위에 저 소나무 철갑을 두른 듯 · 삶은 달걀", fill=ink, font=f_md)
    draw.text((48, 575), "무궁화 삼천리 화려 강산 대한 사람 대한으로", fill=ink, font=f_md)

    draw.text((48, 665), "가나다라마바사아자차카타파하  까따빠싸짜", fill=ink, font=f_md)
    draw.text((48, 735), "고노도로모보소오조초코토포호  구누두루무부수우", fill=ink, font=f_md)
    draw.text((48, 805), "과궈왜웨외위늬  각난달람밥삿앙  닭삶값넓없했", fill=ink, font=f_md)

    draw.text((48, 900), "ABCDEFGHIJKLMNOPQRSTUVWXYZ 0123456789", fill=muted, font=f_md)
    draw.text((48, 965), "abcdefghijklmnopqrstuvwxyz .,!?-_'\"():/→", fill=muted, font=f_md)
    draw.text((48, 1060), "22pt: 오롯이 우리 글씨로 shift가 값이 했다 — Orot Direct v0.6", fill=ink, font=f_sm)

    os.makedirs(os.path.dirname(os.path.abspath(png_path)), exist_ok=True)
    img.save(png_path)
    print(f"Rendered preview: {png_path}")


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--ttf", default="OrotDirect.ttf")
    parser.add_argument("--woff2", default="OrotDirect.woff2")
    parser.add_argument("--latin-font", default=None)
    parser.add_argument("--preview", default=None)
    args = parser.parse_args()

    build_font(args.ttf, args.woff2, args.latin_font)
    if args.preview:
        render_preview(args.ttf, args.preview)


if __name__ == "__main__":
    main()

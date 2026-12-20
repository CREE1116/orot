#!/usr/bin/env python3
"""
OrotDirect (오롯 직결체) — Open-source (SIL OFL 1.1) Modern Korean Typewriter Display Font
Inspired by the 1985 Jikgyeolsik (직결식 / 빨랫줄 탈네모틀) aesthetic.

Generates:
  - site/assets/OrotDirect.woff2 (web font, all 11,172 Hangul + ASCII)
  - macos/OrotIM/Resources/OrotDirect.ttf (macOS app bundle font)
  - Optional preview PNG via --preview <path>
"""

import argparse
import math
import os
import sys
from typing import List, Tuple

import pathops
from fontTools.fontBuilder import FontBuilder
from fontTools.pens.cu2quPen import Cu2QuPen
from fontTools.pens.ttGlyphPen import TTGlyphPen
from fontTools.ttLib.tables._g_l_y_f import Glyph, GlyphComponent

UPM = 1000
ASCENT = 840
DESCENT = -160
HANGUL_ADV = 840
LATIN_ADV = 560
SPACE_ADV = 340

Pt = Tuple[float, float]


# ---------------------------------------------------------------------------
# Geometric Stroke Engine (rounded typewriter terminals + pathops union)
# ---------------------------------------------------------------------------

def add_capsule(path: pathops.Path, p0: Pt, p1: Pt, radius: float, steps: int = 10):
    """Add a crisp square-capped stroke segment between p0 and p1 (projecting square ends for flush 90-deg corners)."""
    x0, y0 = p0
    x1, y1 = p1
    dx, dy = x1 - x0, y1 - y0
    dist = math.hypot(dx, dy)
    if dist < 1e-3:
        sub = pathops.Path()
        sub.moveTo(x0 - radius, y0 - radius)
        sub.lineTo(x0 + radius, y0 - radius)
        sub.lineTo(x0 + radius, y0 + radius)
        sub.lineTo(x0 - radius, y0 + radius)
        sub.close()
        path.addPath(sub)
        return
    ux, uy = dx / dist, dy / dist
    nx, ny = -uy * radius, ux * radius
    ex, ey = ux * radius, uy * radius
    sub = pathops.Path()
    sub.moveTo(x0 - ex + nx, y0 - ey + ny)
    sub.lineTo(x1 + ex + nx, y1 + ey + ny)
    sub.lineTo(x1 + ex - nx, y1 + ey - ny)
    sub.lineTo(x0 - ex - nx, y0 - ey - ny)
    sub.close()
    path.addPath(sub)


def add_disc(path: pathops.Path, center: Pt, radius: float, steps: int = 20):
    cx, cy = center
    sub = pathops.Path()
    sub.moveTo(cx - radius, cy - radius)
    sub.lineTo(cx + radius, cy - radius)
    sub.lineTo(cx + radius, cy + radius)
    sub.lineTo(cx - radius, cy + radius)
    sub.close()
    path.addPath(sub)


def add_polyline(path: pathops.Path, points: List[Pt], radius: float):
    for i in range(len(points) - 1):
        add_capsule(path, points[i], points[i + 1], radius)


def add_oval_ring(path: pathops.Path, cx: float, cy: float, rx: float, ry: float, radius: float, steps: int = 36):
    outer = pathops.Path()
    inner = pathops.Path()
    for i in range(steps):
        a = 2 * math.pi * i / steps
        ox, oy = cx + (rx + radius) * math.cos(a), cy + (ry + radius) * math.sin(a)
        if i == 0:
            outer.moveTo(ox, oy)
        else:
            outer.lineTo(ox, oy)
    outer.close()
    irx, iry = max(1.0, rx - radius), max(1.0, ry - radius)
    for i in range(steps):
        a = -2 * math.pi * i / steps  # opposite winding for clean hole
        ix, iy = cx + irx * math.cos(a), cy + iry * math.sin(a)
        if i == 0:
            inner.moveTo(ix, iy)
        else:
            inner.lineTo(ix, iy)
    inner.close()
    ring = pathops.op(outer, inner, pathops.PathOp.DIFFERENCE)
    path.addPath(ring)


def add_arc(path: pathops.Path, cx: float, cy: float, rx: float, ry: float, a0_deg: float, a1_deg: float, radius: float, steps: int = 20):
    outer_pts = []
    inner_pts = []
    irx, iry = max(1.0, rx - radius), max(1.0, ry - radius)
    for i in range(steps + 1):
        a = math.radians(a0_deg + (a1_deg - a0_deg) * i / steps)
        outer_pts.append((cx + (rx + radius) * math.cos(a), cy + (ry + radius) * math.sin(a)))
        inner_pts.append((cx + irx * math.cos(a), cy + iry * math.sin(a)))
    sub = pathops.Path()
    sub.moveTo(*outer_pts[0])
    for pt in outer_pts[1:]:
        sub.lineTo(*pt)
    for pt in reversed(inner_pts):
        sub.lineTo(*pt)
    sub.close()
    # Normalize winding so union with straight capsules never leaves hairline seams
    fixed = pathops.simplify(sub, clockwise=True)
    path.addPath(fixed)


def path_to_ttglyph(raw_path: pathops.Path) -> Glyph:
    """Union overlapping strokes cleanly and convert to TrueType quadratic glyph."""
    if len(list(raw_path.segments)) == 0:
        return Glyph()
    unified = pathops.simplify(raw_path, clockwise=True)
    tt_pen = TTGlyphPen(None)
    cu2qu = Cu2QuPen(tt_pen, max_err=1.5, reverse_direction=False)
    unified.draw(cu2qu)
    return tt_pen.glyph()


# ---------------------------------------------------------------------------
# Jamo Drawing Primitives (normalized inside box (x0, y0, x1, y1))
# ---------------------------------------------------------------------------

def draw_consonant(path: pathops.Path, idx: int, box: Tuple[float, float, float, float], r: float):
    """Draw Korean consonant (choseong index 0..18) inside box (x0, y0, x1, y1)."""
    x0, y0, x1, y1 = box
    w, h = x1 - x0, y1 - y0
    xm, ym = (x0 + x1) / 2, (y0 + y1) / 2

    def px(t): return x0 + w * t
    def py(t): return y0 + h * t

    if idx == 0:  # ㄱ
        add_polyline(path, [(px(0.08), py(0.94)), (px(0.92), py(0.94)), (px(0.88), py(0.10))], r)
    elif idx == 1:  # ㄲ
        gap = w * 0.06
        draw_consonant(path, 0, (x0, y0, xm - gap * 0.3, y1), r * 0.86)
        draw_consonant(path, 0, (xm + gap * 0.3, y0, x1, y1), r * 0.86)
    elif idx == 2:  # ㄴ
        add_polyline(path, [(px(0.12), py(0.92)), (px(0.12), py(0.12)), (px(0.94), py(0.12))], r)
    elif idx == 3:  # ㄷ
        add_polyline(path, [(px(0.90), py(0.94)), (px(0.12), py(0.94)), (px(0.12), py(0.12)), (px(0.92), py(0.12))], r)
    elif idx == 4:  # ㄸ
        gap = w * 0.05
        draw_consonant(path, 3, (x0, y0, xm - gap * 0.3, y1), r * 0.85)
        draw_consonant(path, 3, (xm + gap * 0.3, y0, x1, y1), r * 0.85)
    elif idx == 5:  # ㄹ
        add_polyline(path, [
            (px(0.10), py(0.94)), (px(0.90), py(0.94)),
            (px(0.90), py(0.54)), (px(0.12), py(0.54)),
            (px(0.12), py(0.12)), (px(0.92), py(0.12)),
        ], r * 0.94)
    elif idx == 6:  # ㅁ
        add_polyline(path, [
            (px(0.14), py(0.92)), (px(0.86), py(0.92)),
            (px(0.86), py(0.12)), (px(0.14), py(0.12)), (px(0.14), py(0.92)),
        ], r)
    elif idx == 7:  # ㅂ
        add_capsule(path, (px(0.16), py(0.94)), (px(0.16), py(0.12)), r)
        add_capsule(path, (px(0.84), py(0.94)), (px(0.84), py(0.12)), r)
        add_capsule(path, (px(0.16), py(0.54)), (px(0.84), py(0.54)), r)
        add_capsule(path, (px(0.16), py(0.12)), (px(0.84), py(0.12)), r)
    elif idx == 8:  # ㅃ
        gap = w * 0.05
        draw_consonant(path, 7, (x0, y0, xm - gap * 0.2, y1), r * 0.82)
        draw_consonant(path, 7, (xm + gap * 0.2, y0, x1, y1), r * 0.82)
    elif idx == 9:  # ㅅ
        add_polyline(path, [(px(0.52), py(0.95)), (px(0.46), py(0.56)), (px(0.08), py(0.08))], r)
        add_polyline(path, [(px(0.49), py(0.58)), (px(0.92), py(0.08))], r)
    elif idx == 10:  # ㅆ
        gap = w * 0.04
        draw_consonant(path, 9, (x0, y0, xm + gap, y1), r * 0.84)
        draw_consonant(path, 9, (xm - gap, y0, x1, y1), r * 0.84)
    elif idx == 11:  # ㅇ
        add_oval_ring(path, xm, ym, w * 0.40, h * 0.40, r)
    elif idx == 12:  # ㅈ
        add_capsule(path, (px(0.08), py(0.94)), (px(0.92), py(0.94)), r)
        add_polyline(path, [(px(0.52), py(0.92)), (px(0.46), py(0.52)), (px(0.08), py(0.08))], r)
        add_polyline(path, [(px(0.50), py(0.54)), (px(0.92), py(0.08))], r)
    elif idx == 13:  # ㅉ
        gap = w * 0.03
        draw_consonant(path, 12, (x0, y0, xm + gap, y1), r * 0.82)
        draw_consonant(path, 12, (xm - gap, y0, x1, y1), r * 0.82)
    elif idx == 14:  # ㅊ
        add_capsule(path, (px(0.36), py(0.98)), (px(0.64), py(0.98)), r * 0.92)
        add_capsule(path, (px(0.08), py(0.76)), (px(0.92), py(0.76)), r)
        add_polyline(path, [(px(0.50), py(0.74)), (px(0.46), py(0.42)), (px(0.08), py(0.06))], r)
        add_polyline(path, [(px(0.50), py(0.44)), (px(0.92), py(0.06))], r)
    elif idx == 15:  # ㅋ
        add_polyline(path, [(px(0.08), py(0.94)), (px(0.92), py(0.94)), (px(0.88), py(0.10))], r)
        add_capsule(path, (px(0.10), py(0.54)), (px(0.88), py(0.54)), r)
    elif idx == 16:  # ㅌ
        add_polyline(path, [(px(0.90), py(0.94)), (px(0.12), py(0.94)), (px(0.12), py(0.12)), (px(0.92), py(0.12))], r)
        add_capsule(path, (px(0.12), py(0.53)), (px(0.86), py(0.53)), r)
    elif idx == 17:  # ㅍ
        add_capsule(path, (px(0.08), py(0.94)), (px(0.92), py(0.94)), r)
        add_capsule(path, (px(0.08), py(0.12)), (px(0.92), py(0.12)), r)
        add_capsule(path, (px(0.30), py(0.92)), (px(0.30), py(0.14)), r)
        add_capsule(path, (px(0.70), py(0.92)), (px(0.70), py(0.14)), r)
    elif idx == 18:  # ㅎ
        add_capsule(path, (px(0.34), py(0.98)), (px(0.66), py(0.98)), r * 0.92)
        add_capsule(path, (px(0.08), py(0.76)), (px(0.92), py(0.76)), r)
        add_oval_ring(path, xm, py(0.34), w * 0.34, h * 0.28, r * 0.95)


# Jongseong index (1..27) -> single or pair of choseong indices
JONG_MAP = {
    1: (0,),       # ㄱ
    2: (1,),       # ㄲ
    3: (0, 9),     # ㄳ
    4: (2,),       # ㄴ
    5: (2, 12),    # ㄵ
    6: (2, 18),    # ㄶ
    7: (3,),       # ㄷ
    8: (5,),       # ㄹ
    9: (5, 0),     # ㄺ
    10: (5, 6),    # ㄻ
    11: (5, 7),    # ㄼ
    12: (5, 9),    # ㄽ
    13: (5, 16),   # ㄾ
    14: (5, 17),   # ㄿ
    15: (5, 18),   # ㅀ
    16: (6,),      # ㅁ
    17: (7,),      # ㅂ
    18: (7, 9),    # ㅄ
    19: (9,),      # ㅅ
    20: (10,),     # ㅆ
    21: (11,),     # ㅇ
    22: (12,),     # ㅈ
    23: (14,),     # ㅊ
    24: (15,),     # ㅋ
    25: (16,),     # ㅌ
    26: (17,),     # ㅍ
    27: (18,),     # ㅎ
}


def draw_jongseong(path: pathops.Path, j_idx: int, box: Tuple[float, float, float, float], r: float):
    parts = JONG_MAP[j_idx]
    x0, y0, x1, y1 = box
    if len(parts) == 1:
        draw_consonant(path, parts[0], box, r)
    else:
        xm = (x0 + x1) / 2
        gap = (x1 - x0) * 0.05
        draw_consonant(path, parts[0], (x0, y0, xm - gap, y1), r * 0.86)
        draw_consonant(path, parts[1], (xm + gap, y0, x1, y1), r * 0.86)


# Vowel classification for 직결식 3-slot choseong placement
RIGHT_VOWELS = {0, 1, 2, 3, 4, 5, 6, 7, 20}       # ㅏ ㅐ ㅑ ㅒ ㅓ ㅔ ㅕ ㅖ ㅣ
BOTTOM_VOWELS = {8, 12, 13, 17, 18}              # ㅗ ㅛ ㅜ ㅠ ㅡ
MIXED_VOWELS = {9, 10, 11, 14, 15, 16, 19}       # ㅘ ㅙ ㅚ ㅝ ㅞ ㅟ ㅢ


def draw_vowel(path: pathops.Path, v_idx: int, has_jong: bool, r: float):
    """
    Draw vowel (jungseong 0..20) in 직결식 (빨랫줄 탈네모틀) coordinates.
    Top clothesline = 740.
    """
    # Vertical stem coordinates
    vx = 590.0
    vx2 = 710.0
    y_top = 740.0
    y_bot = 315.0 if has_jong else 270.0
    ym = (y_top + y_bot) / 2 + 12.0

    # Horizontal bar coordinates
    hx0, hx1 = 100.0, 740.0
    hxm = (hx0 + hx1) / 2
    hy = 345.0 if has_jong else 325.0

    # Mixed L-vowel coordinates
    mx0, mx1 = 110.0, 560.0
    mxm = (mx0 + mx1) / 2
    mhy = 345.0 if has_jong else 320.0
    mvx = 610.0
    mvx2 = 720.0

    if v_idx == 0:  # ㅏ
        add_capsule(path, (vx, y_top), (vx, y_bot), r)
        add_capsule(path, (vx, ym), (vx + 115, ym), r)
    elif v_idx == 1:  # ㅐ
        add_capsule(path, (vx, y_top), (vx, y_bot), r)
        add_capsule(path, (vx, ym), (vx2, ym), r)
        add_capsule(path, (vx2, y_top), (vx2, y_bot), r)
    elif v_idx == 2:  # ㅑ
        add_capsule(path, (vx, y_top), (vx, y_bot), r)
        add_capsule(path, (vx, ym + 56), (vx + 115, ym + 56), r)
        add_capsule(path, (vx, ym - 56), (vx + 115, ym - 56), r)
    elif v_idx == 3:  # ㅒ
        add_capsule(path, (vx, y_top), (vx, y_bot), r)
        add_capsule(path, (vx, ym + 56), (vx2, ym + 56), r)
        add_capsule(path, (vx, ym - 56), (vx2, ym - 56), r)
        add_capsule(path, (vx2, y_top), (vx2, y_bot), r)
    elif v_idx == 4:  # ㅓ
        add_capsule(path, (vx + 40, y_top), (vx + 40, y_bot), r)
        add_capsule(path, (vx - 68, ym), (vx + 40, ym), r)
    elif v_idx == 5:  # ㅔ
        add_capsule(path, (vx + 10, y_top), (vx + 10, y_bot), r)
        add_capsule(path, (vx - 80, ym), (vx + 10, ym), r)
        add_capsule(path, (vx2 + 10, y_top), (vx2 + 10, y_bot), r)
    elif v_idx == 6:  # ㅕ
        add_capsule(path, (vx + 40, y_top), (vx + 40, y_bot), r)
        add_capsule(path, (vx - 68, ym + 56), (vx + 40, ym + 56), r)
        add_capsule(path, (vx - 68, ym - 56), (vx + 40, ym - 56), r)
    elif v_idx == 7:  # ㅖ
        add_capsule(path, (vx + 10, y_top), (vx + 10, y_bot), r)
        add_capsule(path, (vx - 80, ym + 56), (vx + 10, ym + 56), r)
        add_capsule(path, (vx - 80, ym - 56), (vx + 10, ym - 56), r)
        add_capsule(path, (vx2 + 10, y_top), (vx2 + 10, y_bot), r)
    elif v_idx == 8:  # ㅗ
        add_capsule(path, (hx0, hy), (hx1, hy), r)
        add_capsule(path, (hxm, hy), (hxm, hy + 105), r)
    elif v_idx == 9:  # ㅘ
        add_capsule(path, (mx0, mhy), (mx1, mhy), r)
        add_capsule(path, (mxm, mhy), (mxm, mhy + 95), r)
        add_capsule(path, (mvx, y_top), (mvx, y_bot), r)
        add_capsule(path, (mvx, ym), (mvx + 105, ym), r)
    elif v_idx == 10:  # ㅙ
        add_capsule(path, (mx0, mhy), (mx1, mhy), r)
        add_capsule(path, (mxm, mhy), (mxm, mhy + 95), r)
        add_capsule(path, (mvx, y_top), (mvx, y_bot), r)
        add_capsule(path, (mvx, ym), (mvx2, ym), r)
        add_capsule(path, (mvx2, y_top), (mvx2, y_bot), r)
    elif v_idx == 11:  # ㅚ
        add_capsule(path, (mx0, mhy), (mx1, mhy), r)
        add_capsule(path, (mxm, mhy), (mxm, mhy + 95), r)
        add_capsule(path, (mvx + 35, y_top), (mvx + 35, y_bot), r)
    elif v_idx == 12:  # ㅛ
        add_capsule(path, (hx0, hy), (hx1, hy), r)
        add_capsule(path, (hxm - 85, hy), (hxm - 85, hy + 105), r)
        add_capsule(path, (hxm + 85, hy), (hxm + 85, hy + 105), r)
    elif v_idx == 13:  # ㅜ
        uy = hy + 65
        add_capsule(path, (hx0, uy), (hx1, uy), r)
        add_capsule(path, (hxm, uy), (hxm, uy - 105), r)
    elif v_idx == 14:  # ㅝ
        uy = mhy + 55
        add_capsule(path, (mx0, uy), (mx1, uy), r)
        add_capsule(path, (mxm, uy), (mxm, uy - 95), r)
        add_capsule(path, (mvx + 40, y_top), (mvx + 40, y_bot), r)
        add_capsule(path, (mvx - 50, ym), (mvx + 40, ym), r)
    elif v_idx == 15:  # ㅞ
        uy = mhy + 55
        add_capsule(path, (mx0, uy), (mx1, uy), r)
        add_capsule(path, (mxm, uy), (mxm, uy - 95), r)
        add_capsule(path, (mvx + 15, y_top), (mvx + 15, y_bot), r)
        add_capsule(path, (mvx - 55, ym), (mvx + 15, ym), r)
        add_capsule(path, (mvx2 + 15, y_top), (mvx2 + 15, y_bot), r)
    elif v_idx == 16:  # ㅟ
        uy = mhy + 55
        add_capsule(path, (mx0, uy), (mx1, uy), r)
        add_capsule(path, (mxm, uy), (mxm, uy - 95), r)
        add_capsule(path, (mvx + 35, y_top), (mvx + 35, y_bot), r)
    elif v_idx == 17:  # ㅠ
        uy = hy + 65
        add_capsule(path, (hx0, uy), (hx1, uy), r)
        add_capsule(path, (hxm - 85, uy), (hxm - 85, uy - 105), r)
        add_capsule(path, (hxm + 85, uy), (hxm + 85, uy - 105), r)
    elif v_idx == 18:  # ㅡ
        add_capsule(path, (hx0, hy + 30), (hx1, hy + 30), r)
    elif v_idx == 19:  # ㅢ
        add_capsule(path, (mx0, mhy + 25), (mx1, mhy + 25), r)
        add_capsule(path, (mvx + 35, y_top), (mvx + 35, y_bot), r)
    elif v_idx == 20:  # ㅣ
        add_capsule(path, (vx + 35, y_top), (vx + 35, y_bot), r)


# ---------------------------------------------------------------------------
# Typewriter Latin & Digits (matching rounded-terminal slab/typewriter weight)
# ---------------------------------------------------------------------------

def draw_ascii(ch: str, r: float = 31.0) -> Tuple[Glyph, int]:
    p = pathops.Path()
    x0, x1 = 90.0, 470.0
    xm = (x0 + x1) / 2
    y0, y_xh, y_cap = 110.0, 460.0, 720.0
    ym = (y0 + y_cap) / 2

    if ch == ' ':
        return Glyph(), SPACE_ADV
    elif ch == 'A':
        add_polyline(p, [(x0 + 10, y0), (xm, y_cap), (x1 - 10, y0)], r)
        add_capsule(p, (x0 + 75, y0 + 205), (x1 - 75, y0 + 205), r)
        # subtle typewriter feet
        add_capsule(p, (x0 - 16, y0), (x0 + 48, y0), r * 0.9)
        add_capsule(p, (x1 - 48, y0), (x1 + 16, y0), r * 0.9)
    elif ch == 'B':
        add_capsule(p, (x0 + 20, y0), (x0 + 20, y_cap), r)
        add_capsule(p, (x0 + 20, y_cap), (xm + 40, y_cap), r)
        add_arc(p, xm + 40, (y_cap + ym) / 2, 120, (y_cap - ym) / 2, -90, 90, r)
        add_capsule(p, (x0 + 20, ym), (xm + 50, ym), r)
        add_arc(p, xm + 50, (ym + y0) / 2, 130, (ym - y0) / 2, -90, 90, r)
        add_capsule(p, (x0 + 20, y0), (xm + 50, y0), r)
    elif ch == 'C':
        add_arc(p, xm + 20, ym, 185, (y_cap - y0) / 2, 42, 318, r)
    elif ch == 'D':
        add_capsule(p, (x0 + 20, y0), (x0 + 20, y_cap), r)
        add_capsule(p, (x0 + 20, y_cap), (xm + 20, y_cap), r)
        add_capsule(p, (x0 + 20, y0), (xm + 20, y0), r)
        add_arc(p, xm + 20, ym, 165, (y_cap - y0) / 2, -90, 90, r)
    elif ch == 'E':
        add_polyline(p, [(x1 - 15, y_cap), (x0 + 25, y_cap), (x0 + 25, y0), (x1 - 10, y0)], r)
        add_capsule(p, (x0 + 25, ym + 10), (x1 - 55, ym + 10), r)
    elif ch == 'F':
        add_polyline(p, [(x1 - 15, y_cap), (x0 + 25, y_cap), (x0 + 25, y0)], r)
        add_capsule(p, (x0 + 25, ym + 10), (x1 - 65, ym + 10), r)
    elif ch == 'G':
        add_arc(p, xm + 15, ym, 185, (y_cap - y0) / 2, 40, 345, r)
        add_polyline(p, [(xm + 20, ym), (x1 - 5, ym), (x1 - 5, y0 + 20)], r)
    elif ch == 'H':
        add_capsule(p, (x0 + 20, y0), (x0 + 20, y_cap), r)
        add_capsule(p, (x1 - 20, y0), (x1 - 20, y_cap), r)
        add_capsule(p, (x0 + 20, ym), (x1 - 20, ym), r)
    elif ch == 'I':
        add_capsule(p, (xm, y0), (xm, y_cap), r)
        add_capsule(p, (xm - 80, y_cap), (xm + 80, y_cap), r)
        add_capsule(p, (xm - 80, y0), (xm + 80, y0), r)
    elif ch == 'J':
        add_capsule(p, (xm - 60, y_cap), (x1 - 20, y_cap), r)
        add_capsule(p, (x1 - 65, y_cap), (x1 - 65, y0 + 130), r)
        add_arc(p, xm - 15, y0 + 130, 125, 130, 180, 360, r)
    elif ch == 'K':
        add_capsule(p, (x0 + 20, y0), (x0 + 20, y_cap), r)
        add_capsule(p, (x1 - 15, y_cap), (x0 + 25, ym - 30), r)
        add_capsule(p, (x0 + 95, ym + 25), (x1 - 10, y0), r)
    elif ch == 'L':
        add_polyline(p, [(x0 + 30, y_cap), (x0 + 30, y0), (x1 - 10, y0)], r)
    elif ch == 'M':
        add_polyline(p, [(x0, y0), (x0 + 15, y_cap), (xm, ym - 40), (x1 - 15, y_cap), (x1, y0)], r)
    elif ch == 'N':
        add_polyline(p, [(x0 + 20, y0), (x0 + 20, y_cap), (x1 - 20, y0), (x1 - 20, y_cap)], r)
    elif ch == 'O':
        add_oval_ring(p, xm, ym, 185, (y_cap - y0) / 2, r)
    elif ch == 'P':
        add_capsule(p, (x0 + 25, y0), (x0 + 25, y_cap), r)
        add_capsule(p, (x0 + 25, y_cap), (xm + 40, y_cap), r)
        add_capsule(p, (x0 + 25, ym - 20), (xm + 40, ym - 20), r)
        add_arc(p, xm + 40, (y_cap + ym - 20) / 2, 130, (y_cap - (ym - 20)) / 2, -90, 90, r)
    elif ch == 'Q':
        add_oval_ring(p, xm, ym, 185, (y_cap - y0) / 2, r)
        add_capsule(p, (xm + 45, y0 + 115), (x1 + 10, y0 - 20), r)
    elif ch == 'R':
        add_capsule(p, (x0 + 25, y0), (x0 + 25, y_cap), r)
        add_capsule(p, (x0 + 25, y_cap), (xm + 40, y_cap), r)
        add_capsule(p, (x0 + 25, ym - 15), (xm + 40, ym - 15), r)
        add_arc(p, xm + 40, (y_cap + ym - 15) / 2, 130, (y_cap - (ym - 15)) / 2, -90, 90, r)
        add_capsule(p, (xm + 20, ym - 15), (x1 - 10, y0), r)
    elif ch == 'S':
        add_arc(p, xm, y_cap - 145, 155, 145, 25, 270, r)
        add_arc(p, xm, y0 + 160, 165, 160, -155, 90, r)
    elif ch == 'T':
        add_capsule(p, (x0 - 5, y_cap), (x1 + 5, y_cap), r)
        add_capsule(p, (xm, y_cap), (xm, y0), r)
        add_capsule(p, (xm - 65, y0), (xm + 65, y0), r * 0.9)
    elif ch == 'U':
        add_capsule(p, (x0 + 20, y_cap), (x0 + 20, y0 + 165), r)
        add_capsule(p, (x1 - 20, y_cap), (x1 - 20, y0 + 165), r)
        add_arc(p, xm, y0 + 165, 170, 165, 180, 360, r)
    elif ch == 'V':
        add_polyline(p, [(x0 + 10, y_cap), (xm, y0), (x1 - 10, y_cap)], r)
    elif ch == 'W':
        add_polyline(p, [(x0 - 10, y_cap), (x0 + 85, y0), (xm, ym), (x1 - 85, y0), (x1 + 10, y_cap)], r)
    elif ch == 'X':
        add_capsule(p, (x0 + 15, y_cap), (x1 - 15, y0), r)
        add_capsule(p, (x1 - 15, y_cap), (x0 + 15, y0), r)
    elif ch == 'Y':
        add_polyline(p, [(x0 + 10, y_cap), (xm, ym + 10), (x1 - 10, y_cap)], r)
        add_capsule(p, (xm, ym + 10), (xm, y0), r)
    elif ch == 'Z':
        add_polyline(p, [(x0 + 10, y_cap), (x1 - 10, y_cap), (x0 + 10, y0), (x1 - 10, y0)], r)
    # Lowercase
    elif ch == 'a':
        add_arc(p, xm, y_xh - 85, 130, 85, 15, 155, r)
        add_capsule(p, (x1 - 35, y_xh - 85), (x1 - 35, y0), r)
        add_oval_ring(p, xm - 15, y0 + 105, 135, 105, r)
    elif ch == 'b':
        add_capsule(p, (x0 + 30, y_cap), (x0 + 30, y0), r)
        add_oval_ring(p, xm + 15, (y0 + y_xh) / 2, 155, (y_xh - y0) / 2, r)
    elif ch == 'c':
        add_arc(p, xm + 10, (y0 + y_xh) / 2, 160, (y_xh - y0) / 2, 42, 318, r)
    elif ch == 'd':
        add_capsule(p, (x1 - 30, y_cap), (x1 - 30, y0), r)
        add_oval_ring(p, xm - 15, (y0 + y_xh) / 2, 155, (y_xh - y0) / 2, r)
    elif ch == 'e':
        ey = (y0 + y_xh) / 2
        add_arc(p, xm, ey, 160, (y_xh - y0) / 2, 0, 322, r)
        add_capsule(p, (xm - 155, ey), (xm + 160, ey), r)
    elif ch == 'f':
        add_capsule(p, (xm - 20, y0), (xm - 20, y_cap - 110), r)
        add_arc(p, xm + 60, y_cap - 110, 80, 110, 45, 180, r)
        add_capsule(p, (x0 + 40, y_xh), (x1 - 55, y_xh), r)
    elif ch == 'g':
        add_oval_ring(p, xm - 10, (y0 + y_xh) / 2, 150, (y_xh - y0) / 2, r)
        add_capsule(p, (x1 - 35, y_xh), (x1 - 35, y0 - 70), r)
        add_arc(p, xm - 15, y0 - 70, 155, 115, 200, 360, r)
    elif ch == 'h':
        add_capsule(p, (x0 + 30, y_cap), (x0 + 30, y0), r)
        add_arc(p, xm + 10, y_xh - 125, 145, 125, 0, 180, r)
        add_capsule(p, (x1 - 30, y_xh - 125), (x1 - 30, y0), r)
    elif ch == 'i':
        add_capsule(p, (xm, y0), (xm, y_xh), r)
        add_capsule(p, (xm - 65, y0), (xm + 65, y0), r * 0.9)
        add_capsule(p, (xm - 55, y_xh), (xm, y_xh), r * 0.9)
        add_disc(p, (xm, y_cap - 45), r * 1.15)
    elif ch == 'j':
        add_capsule(p, (xm + 20, y_xh), (xm + 20, y0 - 65), r)
        add_arc(p, xm - 65, y0 - 65, 85, 100, 210, 360, r)
        add_disc(p, (xm + 20, y_cap - 45), r * 1.15)
    elif ch == 'k':
        add_capsule(p, (x0 + 30, y_cap), (x0 + 30, y0), r)
        add_capsule(p, (x1 - 30, y_xh), (x0 + 35, y0 + 135), r)
        add_capsule(p, (x0 + 105, y0 + 185), (x1 - 20, y0), r)
    elif ch == 'l':
        add_capsule(p, (xm, y_cap), (xm, y0), r)
        add_capsule(p, (xm - 65, y0), (xm + 65, y0), r * 0.9)
        add_capsule(p, (xm - 55, y_cap), (xm, y_cap), r * 0.9)
    elif ch == 'm':
        add_capsule(p, (x0, y_xh), (x0, y0), r)
        add_arc(p, x0 + 95, y_xh - 95, 95, 95, 0, 180, r)
        add_capsule(p, (xm, y_xh - 95), (xm, y0), r)
        add_arc(p, xm + 95, y_xh - 95, 95, 95, 0, 180, r)
        add_capsule(p, (x1, y_xh - 95), (x1, y0), r)
    elif ch == 'n':
        add_capsule(p, (x0 + 30, y_xh), (x0 + 30, y0), r)
        add_arc(p, xm + 10, y_xh - 125, 145, 125, 0, 180, r)
        add_capsule(p, (x1 - 30, y_xh - 125), (x1 - 30, y0), r)
    elif ch == 'o':
        add_oval_ring(p, xm, (y0 + y_xh) / 2, 160, (y_xh - y0) / 2, r)
    elif ch == 'p':
        add_capsule(p, (x0 + 30, y_xh), (x0 + 30, y0 - 175), r)
        add_oval_ring(p, xm + 15, (y0 + y_xh) / 2, 155, (y_xh - y0) / 2, r)
    elif ch == 'q':
        add_capsule(p, (x1 - 30, y_xh), (x1 - 30, y0 - 175), r)
        add_oval_ring(p, xm - 15, (y0 + y_xh) / 2, 155, (y_xh - y0) / 2, r)
    elif ch == 'r':
        add_capsule(p, (x0 + 60, y_xh), (x0 + 60, y0), r)
        add_arc(p, x0 + 185, y_xh - 110, 125, 110, 50, 180, r)
    elif ch == 's':
        ey = (y0 + y_xh) / 2
        add_arc(p, xm, y_xh - 85, 125, 85, 20, 270, r)
        add_arc(p, xm, y0 + 90, 135, 90, -160, 90, r)
    elif ch == 't':
        add_capsule(p, (xm - 20, y_cap - 80), (xm - 20, y0 + 95), r)
        add_arc(p, xm + 55, y0 + 95, 75, 95, 180, 315, r)
        add_capsule(p, (x0 + 45, y_xh), (x1 - 55, y_xh), r)
    elif ch == 'u':
        add_capsule(p, (x0 + 30, y_xh), (x0 + 30, y0 + 125), r)
        add_arc(p, xm, y0 + 125, 160, 125, 180, 360, r)
        add_capsule(p, (x1 - 30, y_xh), (x1 - 30, y0), r)
    elif ch == 'v':
        add_polyline(p, [(x0 + 20, y_xh), (xm, y0), (x1 - 20, y_xh)], r)
    elif ch == 'w':
        add_polyline(p, [(x0, y_xh), (x0 + 90, y0), (xm, y_xh - 90), (x1 - 90, y0), (x1, y_xh)], r)
    elif ch == 'x':
        add_capsule(p, (x0 + 30, y_xh), (x1 - 30, y0), r)
        add_capsule(p, (x1 - 30, y_xh), (x0 + 30, y0), r)
    elif ch == 'y':
        add_polyline(p, [(x0 + 25, y_xh), (xm, y0 + 10)], r)
        add_capsule(p, (x1 - 25, y_xh), (x0 + 70, y0 - 170), r)
    elif ch == 'z':
        add_polyline(p, [(x0 + 30, y_xh), (x1 - 30, y_xh), (x0 + 30, y0), (x1 - 30, y0)], r)
    # Digits
    elif ch == '0':
        add_oval_ring(p, xm, ym, 165, (y_cap - y0) / 2, r)
        add_capsule(p, (xm - 105, ym - 125), (xm + 105, ym + 125), r * 0.7)
    elif ch == '1':
        add_polyline(p, [(xm - 85, y_cap - 95), (xm + 10, y_cap), (xm + 10, y0)], r)
        add_capsule(p, (xm - 85, y0), (xm + 95, y0), r)
    elif ch == '2':
        add_arc(p, xm, y_cap - 145, 155, 145, -25, 175, r)
        add_polyline(p, [(xm + 140, y_cap - 205), (x0 + 20, y0), (x1 - 15, y0)], r)
    elif ch == '3':
        add_arc(p, xm - 10, y_cap - 145, 150, 145, -90, 165, r)
        add_arc(p, xm - 10, y0 + 160, 160, 160, -165, 90, r)
    elif ch == '4':
        add_polyline(p, [(xm + 85, y0), (xm + 85, y_cap), (x0 + 10, y0 + 205), (x1, y0 + 205)], r)
    elif ch == '5':
        add_polyline(p, [(x1 - 30, y_cap), (x0 + 35, y_cap), (x0 + 25, ym + 25)], r)
        add_arc(p, xm, y0 + 175, 165, 175, -160, 110, r)
    elif ch == '6':
        add_arc(p, xm + 15, ym + 30, 165, 275, 55, 210, r)
        add_oval_ring(p, xm, y0 + 165, 165, 165, r)
    elif ch == '7':
        add_polyline(p, [(x0 + 15, y_cap), (x1 - 15, y_cap), (xm - 45, y0)], r)
    elif ch == '8':
        add_oval_ring(p, xm, y_cap - 145, 140, 145, r)
        add_oval_ring(p, xm, y0 + 160, 165, 160, r)
    elif ch == '9':
        add_oval_ring(p, xm, y_cap - 165, 165, 165, r)
        add_arc(p, xm - 15, ym - 30, 165, 275, -125, 30, r)
    # Punctuation
    elif ch == '.':
        add_disc(p, (xm, y0 + 15), r * 1.2)
        return path_to_ttglyph(p), 300
    elif ch == ',':
        add_disc(p, (xm, y0 + 15), r * 1.15)
        add_capsule(p, (xm + 5, y0 + 5), (xm - 35, y0 - 85), r * 0.75)
        return path_to_ttglyph(p), 300
    elif ch == '-':
        add_capsule(p, (x0 + 45, ym - 35), (x1 - 45, ym - 35), r)
        return path_to_ttglyph(p), 460
    elif ch == '_':
        add_capsule(p, (x0, y0 - 60), (x1, y0 - 60), r)
        return path_to_ttglyph(p), 520
    elif ch == "'":
        add_capsule(p, (xm, y_cap), (xm - 10, y_cap - 150), r * 0.9)
        return path_to_ttglyph(p), 280
    elif ch == '`':
        add_capsule(p, (xm - 40, y_cap), (xm + 40, y_cap - 120), r * 0.9)
        return path_to_ttglyph(p), 360
    elif ch == '!':
        add_capsule(p, (xm, y_cap), (xm, y0 + 165), r)
        add_disc(p, (xm, y0 + 15), r * 1.2)
        return path_to_ttglyph(p), 320
    elif ch == '?':
        add_arc(p, xm, y_cap - 130, 130, 130, -70, 175, r)
        add_capsule(p, (xm, y_cap - 260), (xm, y0 + 165), r)
        add_disc(p, (xm, y0 + 15), r * 1.2)
    elif ch == '(':
        add_arc(p, xm + 110, ym, 160, 350, 135, 225, r)
        return path_to_ttglyph(p), 360
    elif ch == ')':
        add_arc(p, xm - 110, ym, 160, 350, -45, 45, r)
        return path_to_ttglyph(p), 360
    elif ch == '/':
        add_capsule(p, (x1 - 30, y_cap + 20), (x0 + 30, y0 - 40), r)
        return path_to_ttglyph(p), 460
    elif ch == ':':
        add_disc(p, (xm, y_xh - 50), r * 1.15)
        add_disc(p, (xm, y0 + 25), r * 1.15)
        return path_to_ttglyph(p), 300
    elif ch == '·':
        add_disc(p, (xm, ym), r * 1.25)
        return path_to_ttglyph(p), 340
    elif ch == '—' or ch == '–':
        add_capsule(p, (x0 - 20, ym - 30), (x1 + 20, ym - 30), r)
        return path_to_ttglyph(p), 560
    elif ch == '~':
        add_arc(p, xm - 95, ym - 20, 95, 55, 10, 175, r * 0.9)
        add_arc(p, xm + 95, ym - 20, 95, 55, 190, 355, r * 0.9)
        return path_to_ttglyph(p), 560
    elif ch == '+':
        add_capsule(p, (x0 + 45, ym - 20), (x1 - 45, ym - 20), r)
        add_capsule(p, (xm, ym - 165), (xm, ym + 125), r)
        return path_to_ttglyph(p), 520
    elif ch == '=':
        add_capsule(p, (x0 + 45, ym + 50), (x1 - 45, ym + 50), r)
        add_capsule(p, (x0 + 45, ym - 90), (x1 - 45, ym - 90), r)
        return path_to_ttglyph(p), 520
    elif ch == '"':
        add_capsule(p, (xm - 55, y_cap), (xm - 60, y_cap - 140), r * 0.85)
        add_capsule(p, (xm + 55, y_cap), (xm + 50, y_cap - 140), r * 0.85)
        return path_to_ttglyph(p), 380
    elif ch == '→':
        add_capsule(p, (x0 - 10, ym), (x1 + 10, ym), r * 0.9)
        add_polyline(p, [(x1 - 110, ym + 115), (x1 + 10, ym), (x1 - 110, ym - 115)], r * 0.9)
        return path_to_ttglyph(p), 640
    else:
        return Glyph(), SPACE_ADV

    return path_to_ttglyph(p), LATIN_ADV


# ---------------------------------------------------------------------------
# Build Complete Font (11,172 Hangul Composites + ASCII)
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
        comp.flags = 0x0002  # ARGS_ARE_XY_VALUES only (no size-dependent grid rounding)
        g.components.append(comp)
    return g


def build_font(ttf_path: str, woff2_path: str):
    glyph_order = [".notdef"]
    glyf_map = {}
    metrics = {}
    cmap = {}

    # .notdef
    nd = pathops.Path()
    add_polyline(nd, [(100, 100), (460, 100), (460, 700), (100, 700), (100, 100)], 22)
    glyf_map[".notdef"] = path_to_ttglyph(nd)
    metrics[".notdef"] = (560, 100)

    r_cho = 33.0
    r_jung = 34.0
    r_jong = 30.0

    # 1. Choseong components (3 slots: R=right-vowel, B=bottom-vowel, M=mixed-vowel)
    #    Notice all 3 hang from y_top = 740 (직결식 빨랫줄!)
    cho_boxes = {
        "R": (95.0, 355.0, 455.0, 740.0),    # beside ㅏ/ㅓ/ㅣ
        "B": (195.0, 480.0, 645.0, 740.0),   # above ㅗ/ㅜ/ㅡ
        "M": (105.0, 480.0, 475.0, 740.0),   # upper-left of ㅘ/ㅝ/ㅢ
    }
    for slot, box in cho_boxes.items():
        for c in range(19):
            name = f"cho_{slot}_{c}"
            p = pathops.Path()
            draw_consonant(p, c, box, r_cho if slot == "R" else r_cho * 0.92)
            glyph_order.append(name)
            glyf_map[name] = path_to_ttglyph(p)
            metrics[name] = (HANGUL_ADV, 0)

    # 2. Jungseong components (no-jong vs with-jong for subtle vertical breathing)
    for has_jong in (False, True):
        tag = "J" if has_jong else "N"
        for v in range(21):
            name = f"jung_{tag}_{v}"
            p = pathops.Path()
            draw_vowel(p, v, has_jong, r_jung)
            glyph_order.append(name)
            glyf_map[name] = path_to_ttglyph(p)
            metrics[name] = (HANGUL_ADV, 0)

    # 3. Jongseong components (1..27, stepping gracefully lower-right)
    jong_box = (210.0, 45.0, 685.0, 265.0)
    for j in range(1, 28):
        name = f"jong_{j}"
        p = pathops.Path()
        draw_jongseong(p, j, jong_box, r_jong)
        glyph_order.append(name)
        glyf_map[name] = path_to_ttglyph(p)
        metrics[name] = (HANGUL_ADV, 0)

    # 4. All 11,172 precomposed Unicode Hangul syllables as TrueType composites!
    for code in range(0xAC00, 0xD7A4):
        s_idx = code - 0xAC00
        c = s_idx // 588
        v = (s_idx % 588) // 28
        j = s_idx % 28

        slot = "R" if v in RIGHT_VOWELS else ("B" if v in BOTTOM_VOWELS else "M")
        v_tag = "J" if j > 0 else "N"
        comps = [f"cho_{slot}_{c}", f"jung_{v_tag}_{v}"]
        if j > 0:
            comps.append(f"jong_{j}")

        name = f"uni{code:04X}"
        glyph_order.append(name)
        glyf_map[name] = make_composite(comps)
        metrics[name] = (HANGUL_ADV, 0)
        cmap[code] = name

    # 5. Compatibility Jamo (ㄱ..ㅎ) for standalone display (e.g., ㅋㅋ, ㅇㅇ)
    compat_cho = [
        0x3131, 0x3132, 0x3134, 0x3137, 0x3138, 0x3139, 0x3141, 0x3142, 0x3143,
        0x3145, 0x3146, 0x3147, 0x3148, 0x3149, 0x314A, 0x314B, 0x314C, 0x314D, 0x314E,
    ]
    for idx, code in enumerate(compat_cho):
        name = f"uni{code:04X}"
        p = pathops.Path()
        draw_consonant(p, idx, (170.0, 210.0, 670.0, 710.0), 30.0)
        glyph_order.append(name)
        glyf_map[name] = path_to_ttglyph(p)
        metrics[name] = (HANGUL_ADV, 0)
        cmap[code] = name

    # 6. ASCII + select punctuation
    chars = (
        " ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz"
        "0123456789.,-_'`!?()/:·→—–~+=\""
    )
    for ch in chars:
        code = ord(ch)
        name = f"u{code:04X}"
        g, adv = draw_ascii(ch)
        glyph_order.append(name)
        glyf_map[name] = g
        metrics[name] = (adv, 0)
        cmap[code] = name

    # Assemble TrueType font
    fb = FontBuilder(UPM, isTTF=True)
    fb.setupGlyphOrder(glyph_order)
    fb.setupCharacterMap(cmap)
    fb.setupGlyf(glyf_map)

    # CoreText / MS Word 호환: 모든 글리프의 xMin을 계산해 hmtx LSB와 정확히 일치시킨다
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
        "uniqueFontIdentifier": "OrotDirect-Regular-0.2",
        "fullName": "Orot Direct Regular",
        "version": "Version 0.2",
        "psName": "OrotDirect-Regular",
        "copyright": "Copyright 2026 Orot Project. Licensed under SIL Open Font License 1.1.",
        "licenseDescription": "SIL Open Font License 1.1",
    })
    fb.font["head"].fontRevision = 0.2
    fb.setupOS2(
        sTypoAscender=ASCENT,
        sTypoDescender=DESCENT,
        usWinAscent=ASCENT,
        usWinDescent=abs(DESCENT),
        sxHeight=460,
        sCapHeight=720,
        achVendID="OROT",
        ulUnicodeRange1=(1 << 0) | (1 << 28),          # Basic Latin + Hangul Jamo
        ulUnicodeRange2=(1 << (52 - 32)) | (1 << (56 - 32)),  # Hangul Compat Jamo + Hangul Syllables
        ulCodePageRange1=(1 << 0) | (1 << 19),         # Latin 1 + Korean Wansung (for MS Word!)
    )
    fb.setupPost(isFixedPitch=0)
    fb.setupMaxp()

    os.makedirs(os.path.dirname(ttf_path), exist_ok=True)
    fb.save(ttf_path)

    os.makedirs(os.path.dirname(woff2_path), exist_ok=True)
    fb.font.flavor = "woff2"
    fb.save(woff2_path)

    print(f"Built TTF:   {ttf_path} ({os.path.getsize(ttf_path) / 1024:.1f} KB)")
    print(f"Built WOFF2: {woff2_path} ({os.path.getsize(woff2_path) / 1024:.1f} KB)")


def render_preview(ttf_path: str, png_path: str):
    from PIL import Image, ImageDraw, ImageFont

    img = Image.new("RGB", (1100, 440), (244, 244, 241))
    draw = ImageDraw.Draw(img)

    f_lg = ImageFont.truetype(ttf_path, 56)
    f_md = ImageFont.truetype(ttf_path, 36)
    f_sm = ImageFont.truetype(ttf_path, 24)

    draw.text((48, 36), "오롯 (Orot) — 직결식 타자기체", fill=(20, 20, 20), font=f_lg)
    draw.text((48, 128), "치던 흐름 그대로, 한/영도 오타도 알아서.", fill=(20, 20, 20), font=f_md)
    draw.text((48, 196), "shift가 · n-gram · 했다 · 값이 · ㅇㅇ", fill=(214, 64, 38), font=f_md)
    draw.text((48, 268), "가나다라마바사 아자차카타파하 0123456789", fill=(20, 20, 20), font=f_sm)
    draw.text((48, 320), "ABCDEFGHIJKLMNOPQRSTUVWXYZ abcdefghijklmnopqrstuvwxyz", fill=(85, 85, 82), font=f_sm)
    draw.text((48, 372), "한  A   디스코드에서 엔터를 눌러도 멀쩡하게 전송됩니다.", fill=(20, 20, 20), font=f_sm)

    os.makedirs(os.path.dirname(png_path), exist_ok=True)
    img.save(png_path)
    print(f"Rendered preview: {png_path}")


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--ttf", default="macos/OrotIM/Resources/OrotDirect.ttf")
    parser.add_argument("--woff2", default="site/assets/OrotDirect.woff2")
    parser.add_argument("--preview", default=None)
    args = parser.parse_args()

    build_font(args.ttf, args.woff2)
    if args.preview:
        render_preview(args.ttf, args.preview)


if __name__ == "__main__":
    main()

#!/usr/bin/env python3
"""타자기 규칙 검사 + 뭉침 보고. 사용: check_rules.py <Orot*.ttf>...

규칙(하나라도 어기면 종료 코드 1)
  1. 활자는 정해진 타점에만 찍힌다. 달라지는 것은 쌍자음 뒤에 종이를 더 미는 양 하나뿐이다.
  2. 두 번 찍는 활자(쌍자음, 겹받침)도 첫 자리와 둘째 자리 간격이 모든 글자에서 같다.
  3. 활자 벌 수: 3벌식 = 초1 중1 종1, 4벌식 = 초1 중2(받침 유무) 종1.
  4. 글자 폭은 받침이 올지 모르는 채로 정해진다(받침 유무와 무관).
보고(규칙은 아님): 서로 닿는 활자 쌍.
"""
import sys
from collections import Counter, defaultdict

import pathops
from fontTools.ttLib import TTFont

CHO = "ㄱㄲㄴㄷㄸㄹㅁㅂㅃㅅㅆㅇㅈㅉㅊㅋㅌㅍㅎ"
JUNG = "ㅏㅐㅑㅒㅓㅔㅕㅖㅗㅘㅙㅚㅛㅜㅝㅞㅟㅠㅡㅢㅣ"
JONG = " ㄱㄲㄳㄴㄵㄶㄷㄹㄺㄻㄼㄽㄾㄿㅀㅁㅂㅄㅅㅆㅇㅈㅊㅋㅌㅍㅎ"
SPLIT = dict(zip("ㄲㄸㅃㅆㅉㄳㄵㄶㄺㄻㄼㄽㄾㄿㅀㅄㅘㅙㅚㅝㅞㅟㅢ",
                 ["ㄱㄱ", "ㄷㄷ", "ㅂㅂ", "ㅅㅅ", "ㅈㅈ", "ㄱㅅ", "ㄴㅈ", "ㄴㅎ", "ㄹㄱ", "ㄹㅁ", "ㄹㅂ", "ㄹㅅ",
                  "ㄹㅌ", "ㄹㅍ", "ㄹㅎ", "ㅂㅅ", "ㅗㅏ", "ㅗㅐ", "ㅗㅣ", "ㅜㅓ", "ㅜㅔ", "ㅜㅣ", "ㅡㅣ"]))


def check(path):
    font = TTFont(path)
    cmap, glyf, hmtx = font.getBestCmap(), font["glyf"], font["hmtx"]
    slots, sets, widths = defaultdict(set), defaultdict(set), defaultdict(set)
    pairs, pushes = Counter(), set()
    examples = {}
    for s in range(11172):
        ch = chr(0xAC00 + s)
        c, v, j = CHO[s // 588], JUNG[s % 588 // 28], JONG[s % 28].strip()
        hits = [(q.glyphName, q.x) for q in glyf[cmap[0xAC00 + s]].components]
        roles = [("쌍초" if c in SPLIT else "초", x) for x in SPLIT.get(c, c)]
        roles += [("중", x) for x in SPLIT.get(v, v)]
        roles += [("겹종" if j in SPLIT else "종", x) for x in SPLIT.get(j, j)]
        assert len(hits) == len(roles), ch
        push = hits[2][1] if c in SPLIT else 0      # 쌍자음 뒤 첫 모음이 밀린 양
        pushes.add(push)
        for k, ((slug, x), (role, letter)) in enumerate(zip(hits, roles)):
            sets[role, letter].add(slug)
            second = role in ("쌍초", "겹종") and k and roles[k-1][0] == role
            slots[role, "둘째" if second else "첫째"].add(x - (push if role in ("중", "종", "겹종") else 0))
        widths[c in SPLIT, v].add(hmtx[cmap[0xAC00 + s]][0])
        for a in range(len(hits)):
            for b in range(a + 1, len(hits)):
                key = (hits[a][0], hits[b][0], hits[b][1] - hits[a][1])
                pairs[key] += 1
                examples.setdefault(key, (ch, roles[a][0] + roles[a][1], roles[b][0] + roles[b][1]))
    errors = [f"{r} {n} 타점 {len(x)}곳 {sorted(x)[:6]}" for (r, n), x in slots.items() if len(x) > 1]
    if len(pushes) > 2:
        errors.append(f"쌍자음 뒤 미는 양이 {len(pushes) - 1}가지")
    limit = 2 if "Nebeol" in path else 1
    errors += [f"{r}{x} 활자 {len(g)}벌" for (r, x), g in sets.items() if len(g) > (limit if r == "중" else 1)]
    loose = [k[1] for k, w in widths.items() if len(w) > 1]
    if loose:
        errors.append(f"받침에 따라 폭이 바뀌는 모음 {len(set(loose))}개")

    shapes = {}
    def shape(name, dx):
        if (name, dx) not in shapes:
            p = pathops.Path()
            pen = p.getPen(glyphSet=None)
            from fontTools.pens.transformPen import TransformPen
            glyf[name].draw(TransformPen(pen, (1, 0, 0, 1, dx, 0)), glyf)
            shapes[name, dx] = p
        return shapes[name, dx]
    touching = []
    for (a, b, dx), n in pairs.items():
        A, B = glyf[a], glyf[b]
        if B.xMin + dx > A.xMax or B.xMax + dx < A.xMin or B.yMin > A.yMax or B.yMax < A.yMin:
            continue
        area = abs(pathops.op(shape(a, 0), shape(b, dx), pathops.PathOp.INTERSECTION).area)
        if area > 1:
            touching.append((area, n, *examples[a, b, dx]))
    print(f"\n{path}\n  규칙: " + ("통과" if not errors else "위반\n    - " + "\n    - ".join(errors)))
    kinds = defaultdict(list)
    for area, n, ch, a, b in sorted(touching, reverse=True):
        kinds[a.rstrip(a[-1]) + "×" + b.rstrip(b[-1])].append(f"{ch}({a[-1]}{b[-1]} {area:.0f})")
    print(f"  닿는 활자 쌍 {len(touching)}")
    for k, x in kinds.items():
        print(f"    {k} {len(x)}: " + " ".join(x[:14]))
    return not errors


if __name__ == "__main__":
    sys.exit(0 if all([check(p) for p in sys.argv[1:]]) else 1)

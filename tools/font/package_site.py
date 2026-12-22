#!/usr/bin/env python3
"""패밀리를 웹 배포용으로 꾸린다. 사용: package_site.py <build_family 출력 폴더> <잉크 폰트 폴더>

site/assets/fonts/: 스타일별 WOFF2, 서체별 ZIP(TTF 4종 + OFL), 체험 데이터(JSON), fonts.css, fonts.js(용량표)
"""
import json
import os
import shutil
import sys
import zipfile

HERE = os.path.dirname(os.path.abspath(__file__))
SITE = os.path.join(HERE, "..", "..", "site", "assets")
OUT = os.path.join(SITE, "fonts")
FACES = {"Serif": os.path.join(SITE, "OFL.txt"),
         "Slab": os.path.join(HERE, "sources/hahmlet/OFL.txt"),
         "Song": os.path.join(HERE, "sources/songmyung/OFL.txt"),
         "Sans": os.path.join(HERE, "sources/ibmplexsanskr/OFL.txt")}
STYLES = {"": (400, "normal"), "-Bold": (700, "normal"), "-Italic": (400, "italic"), "-BoldItalic": (700, "italic")}

src, ink = sys.argv[1:]
os.makedirs(OUT, exist_ok=True)
css, sizes = [], {}
kb = lambda p: round(os.path.getsize(p) / 1024)
for sets in ("Sebeol", "Nebeol"):
    for face, ofl in FACES.items():
        name = f"Orot{sets}-{face}"
        with zipfile.ZipFile(os.path.join(OUT, name + ".zip"), "w", zipfile.ZIP_DEFLATED, compresslevel=9) as z:
            for style, (weight, slope) in STYLES.items():
                shutil.copy(os.path.join(src, name + style + ".woff2"), OUT)
                z.write(os.path.join(src, name + style + ".ttf"), name + style + ".ttf")
                css.append(f'@font-face{{font-family:"Orot {sets} {face}";src:url("{name}{style}.woff2") format("woff2");'
                           f"font-weight:{weight};font-style:{slope};font-display:swap}}")
                sizes[name + style] = kb(os.path.join(OUT, name + style + ".woff2"))
            text = open(ofl, encoding="utf-8").read()
            if "Orot Project" not in text:
                text = "Copyright 2026 Orot Project\n" + text
            z.writestr("OFL.txt", text)
        sizes[name + ".zip"] = kb(os.path.join(OUT, name + ".zip"))
        shutil.copy(os.path.join(src, name + ".json"), OUT)
    for face in FACES:                       # 체험용은 기본 스타일만. 나머지는 orot-fonts 배포본에 있다
        name = f"Orot{sets}-{face}Ink"
        shutil.copy(os.path.join(ink, name + ".woff2"), OUT)
        css.append(f'@font-face{{font-family:"Orot {sets} {face} Ink";src:url("{name}.woff2") format("woff2");font-display:swap}}')
        sizes[name] = kb(os.path.join(OUT, name + ".woff2"))
open(os.path.join(OUT, "fonts.css"), "w").write("\n".join(css) + "\n")
open(os.path.join(OUT, "fonts.js"), "w").write("window.OROT_KB=" + json.dumps(sizes) + ";\n")
print(sizes)

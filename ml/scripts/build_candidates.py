"""libhangul의 hanja.txt를 후보 창에서 바로 찾아 쓸 수 있게 줄여 정렬한다.

python3 ml/scripts/build_candidates.py hanja.txt > crates/orot-advisor/data/hanja.tsv
"""
import re
import sys
from collections import defaultdict

ONE, WORD = 90, 12  # 한 글자와 낱말에 보여 줄 가장 많은 후보 수

lines = open(sys.argv[1], encoding="utf-8").read().splitlines()
print("\n".join(l for l in lines if l.startswith("#")))
found = defaultdict(list)
for line in lines:
    if line.startswith("#") or line.count(":") != 2:
        continue
    key, hanja, note = line.split(":")
    # 접미사가 붙은 말(가강히:加强히)은 찾을 때 앞부분만으로 나온다
    if not re.fullmatch("[가-힣]{1,6}", key) or re.search("[ㄱ-ㅣ가-힣]", hanja):
        continue
    if len(found[key]) < (ONE if len(key) == 1 else WORD):
        found[key].append(f"{hanja} {note}".strip().replace("\t", " "))
for key in sorted(found):
    print(key, *found[key], sep="\t")

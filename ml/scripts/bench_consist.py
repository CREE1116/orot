"""같은 낱말이 조사만 바뀌어도 똑같이 읽히는지 잰다. 웹 봉인본에 자주 나온 영어 400개와 한글 600개.

사용: python3 ml/scripts/bench_consist.py 엔진@모델 ...   (spec은 bench_v2.py와 같다)"""
import re
import sys
from collections import Counter

import bench_v2 as b

FORMS = ["", "이", "은", "을", "에", "의", "도", "에서"]


def words() -> dict[str, list[str]]:
    web = [s for f in ("x1", "x2", "x3") for s in b.load_web(f)]
    en = Counter(w.lower() for s in web for w in re.findall(r"(?<![A-Za-z0-9])[A-Za-z]{2,8}(?![A-Za-z0-9])", s))
    ko = Counter(w for s in web for w in re.findall(r"([가-힣]{2,4})(?:은|는|을|를|에|의|도) ", s))
    return {"영어": [w for w, c in en.most_common(400) if c >= 5], "한글": [w for w, _ in ko.most_common(3000)][::5]}


if __name__ == "__main__":
    n = len(FORMS)
    for name, ws in words().items():
        for mode in ("KO", "EN"):
            cases = [["x", mode, b.to_keys(w + j) + " ", w + j + " ", "x"] for w in ws for j in FORMS]
            for spec in sys.argv[1:]:
                hit = [b.ok(c, p) for c, p in zip(cases, b.predict(spec, cases))]
                k = [sum(hit[i:i + n]) for i in range(0, len(hit), n)]
                print(f"{name} {mode}  모두 맞음 {100 * k.count(n) / len(k):5.1f}%  흔들림 {100 * sum(0 < x < n for x in k) / len(k):5.1f}%  {spec.rsplit('/', 1)[-1]}")

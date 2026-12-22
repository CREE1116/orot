"""orot/2 텍스트 모델을 웹 체험판용으로 작게 묶는다. 읽는 쪽은 crates/orot-wasm/src/lib.rs의 unpack.

    python3 ml/scripts/pack_web.py models/model_v16.orot site/assets/model.web.gz

줄을 정렬해 앞 줄과 겹치는 앞부분을 뺀 뒤, 키와 값을 따로 모아 gzip한다. 버리는 낱말은 없다.
낱말 점수는 소수 셋째 자리로 줄인다. 앱의 orot/3 눈금(0.0059)보다 촘촘하다.
"""
import gzip
import sys


def shared(a, b):
    n = 0
    while n < min(len(a), len(b), 90) and a[n] == b[n]:
        n += 1
    return n


def pack(text):
    out = [b"OROTWEB1\n"]
    for block in text.strip().split("\n["):
        name, *lines = block.lstrip("[").split("\n")
        rows = [line.split("\t", 1) for line in lines if line]
        if name.startswith(("KO_WORD", "EN_WORD")):
            rows = [[w, f"{float(v):.3f}".rstrip("0").rstrip(".")] for w, v in rows]
        if not name.startswith(("META", "WEIGHTS")):  # 이 둘은 순서에 뜻이 있다
            rows.sort(key=lambda r: r[0].encode())
        keys, prev = [], b""
        for row in rows:
            key = row[0].encode()
            n = shared(prev, key)
            keys.append(bytes([33 + n]) + key[n:] + b"\n")
            prev = key
        # 값이 없는 줄(조사 등)과 빈 값을 구분할 일은 없다
        vals = [(r[1] if len(r) > 1 else "").encode() + b"\n" for r in rows]
        out += [f"[{name}\t{len(rows)}\n".encode(), *keys, *vals]
    return b"".join(out)


if __name__ == "__main__":
    src, dst = sys.argv[1:]
    data = gzip.compress(pack(open(src, encoding="utf-8").read()), 9, mtime=0)
    open(dst, "wb").write(data)
    print(f"{len(data) / 1e6:.2f} MB")

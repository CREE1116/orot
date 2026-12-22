"""통합 단어 모델(crates/orot-ml/src/v6/word.rs)의 가중치를 bench_v2 dev로 배워 모델 파일에 적는다.

사용: python3 ml/scripts/fit_word.py TRAIN_WORD실행파일 입력.orot 출력.orot
TRAIN_WORD는 `cargo build --release -p orot-ml --example train_word`로 만든다."""
import io
import json
import re
import subprocess
import sys
import tempfile
from collections import Counter
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "ml/scripts"))
from bench_v2 import SYLL, text_to_keys  # noqa: E402
from tune_params import with_meta  # noqa: E402

lang=lambda t:'K' if re.search('[가-힣ㄱ-ㅣ]',t[-1]) else 'E'
P='.,!?~"\'():;'

def cases(out):
  for r in json.load(open(ROOT / 'ml/data/bench_v2/dev.json')):
      tr,m,k,g,c=r[:5]
      if c in ('맥락 순서','맥락 원형 순서'):continue  # 넣으면 pr을 → 게을 (ML_WORKLOG 13절)
      ks,gs=k.split(),g.split('\t')[0].split()  # 유행어의 정답 칸은 '친 그대로[탭]교정문'
      assert c!='slang' or len(ks)==len(gs),r
      if len(ks)!=len(gs):continue
      mode={'KO':'K','EN':'E'}[m];cl=lambda w:w.strip(P) if re.search('[A-Za-z가-힣ㄱ-ㅣ]$',w.strip(P)) else ''
      ok=lambda a,b:re.fullmatch('[A-Za-z_-]{1,30}',a) and re.fullmatch('[A-Za-z가-힣ㄱ-ㅣ_-]+',b)
      for i,(a,b) in enumerate(zip(ks,gs)):
          a2,b2=a.strip(P),b.strip(P);pv=cl(gs[i-1]) if i else ''
          if ok(a2,b2):print(tr+'/'+c,mode,pv,a2,b2,sep='\t', file=out)
          # 두 어절 창은 어절 하나로 못 정할 때 쓴다
          if i+1<len(ks) and ok(a,b) and ok(ks[i+1].strip(P),gs[i+1].strip(P)):
              print(tr+'/'+c,mode,pv,a+' '+ks[i+1].strip(P),b+' '+gs[i+1].strip(P),sep='\t', file=out)
          if b2:mode=lang(b2)


LEFT = set("qwertasdfgzxcvb")


def slip_kind(e: str, g: str) -> str:
    """친 키 e가 바른 키 g에서 어떤 손실수로 나왔나. 채널 밖이거나 맞게 쳤으면 빈 문자열."""
    if len(e) == len(g):
        d = [i for i in range(len(e)) if e[i] != g[i]]
        if d and all(e[i].lower() == g[i].lower() for i in d):
            return "LOST" if any(g[i].isupper() for i in d) else "GAIN"
        if len(d) == 2 and d[1] == d[0] + 1 and (e[d[0]], e[d[1]]) == (g[d[1]], g[d[0]]):
            return "SAME" if (e[d[0]].lower() in LEFT) == (e[d[1]].lower() in LEFT) else "CROSS"
    if len(e) == len(g) + 1 and any(e[:i] + e[i + 1:] == g and e[i].lower() in (e[i - 1:i] + e[i + 1:i + 2]).lower() for i in range(len(e))):
        return "DUP"
    return ""


def with_odds(rows: list[list[str]], rare: float = 0.25) -> list[list[str]]:
    """사례마다 '실제 타자 기록의 비율 / 문제집의 비율'을 붙인다. 문제집에는 드문 실수가 몇 배로 들어 있다."""
    real, n = Counter(), 0
    for ln in (ROOT / "ml/data/splits/train.jsonl").open(encoding="utf-8"):
        r = json.loads(ln)
        n += len(r["cor_sentence"].split())
        real.update(slip_kind(text_to_keys(t["err"]), text_to_keys(t["cor"])) for t in r["token_errors"] if SYLL.fullmatch(t["cor"]))
    size = Counter(r[0] for r in rows)
    kinds = [[slip_kind(a, text_to_keys(b)) for a, b in zip(r[3].split(), r[4].split()) if SYLL.fullmatch(b)] for r in rows]
    mass, total = Counter(), 0.0
    for r, ks in zip(rows, kinds):
        w = size[r[0]] ** -rare  # train_word의 --rare와 같아야 한다
        total += w * len(r[3].split())
        for k in ks:
            mass[k] += w
    odds = {k: real[k] / n / (mass[k] / total) for k in mass if k}
    print("실제/문제집:", {k: round(v, 3) for k, v in sorted(odds.items())})
    out = []
    for r, ks in zip(rows, kinds):
        w = 1.0
        for k in ks:
            w *= odds.get(k, 1.0)
        out.append([*r, f"{w:.5f}"])
    return out


if __name__ == "__main__":
    assert [slip_kind(*x) for x in (("dltdj", "dlTdj"), ("ehal", "ehla"), ("rp", "pr"), ("rkk", "rk"), ("rk", "rk"))] == ["LOST", "CROSS", "CROSS", "DUP", ""]
    tool, src, dst = sys.argv[1:]
    with tempfile.NamedTemporaryFile("w", suffix=".tsv", encoding="utf-8") as f:
        buf = io.StringIO()
        cases(buf)
        f.writelines("\t".join(r) + "\n" for r in with_odds([ln.split("\t") for ln in buf.getvalue().splitlines()]))
        f.flush()
        got = subprocess.run([tool, src, f.name, "--all"], text=True, stdout=subprocess.PIPE, check=True).stdout
    w = {k: float(v) for k, v in (x.split("\t") for x in got.splitlines() if x.startswith("w."))}
    Path(dst).write_text(with_meta(Path(src).read_text(encoding="utf-8"), w), encoding="utf-8")
    print(len(w), "개 가중치 →", dst)

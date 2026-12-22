"""FineWeb-2 한국어(ODC-BY) 웹 글을 문장으로 나누고 걸러 ml/data/web_ko/{train,x1,x2,x3,x4}.txt로 적는다.

봉인본(x1~x4)은 사이트 단위로 뗀다. 같은 사이트의 틀 문장이 양쪽에 들어가면 점수가 부풀려진다.
낱말 목록은 쓰지 않는다. 문장 꼴(마침 어미, 한글 비율, 덩어리 길이)로만 거른다.

사용: polars가 있는 파이썬으로 `python3.14 ml/scripts/web_corpus.py`"""
import re
import zlib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
SRC = ROOT / "ml/data/raw/fineweb2_kor/test_000_00000.parquet"
OUT = ROOT / "ml/data/web_ko"
CUT = re.compile(r"(?<=[.!?…])[\"'”’)\]]*\s+|\n+")
END = re.compile(r"(?:[다요죠까네지음임함됨군걸게자]|[ㅋㅎㅠㅜ])[.!?~…\"'”’)]*$")


def site(url: str) -> str:
    return re.sub(r"^https?://(?:www\.|m\.)?", "", url).split("/")[0].lower()


def split_of_site(s: str) -> str:
    h = zlib.crc32(b"web" + s.encode()) % 100
    return "x1" if h < 5 else "x2" if h < 10 else "x3" if h < 15 else "x4" if h < 20 else "train"


def is_sentence(s: str) -> bool:
    han = len(re.findall(r"[가-힣]", s))
    words = s.split()
    return (10 <= len(s) <= 200 and len(words) >= 3 and END.search(s) is not None
            and han >= 0.5 * len(re.sub(r"\s", "", s))
            and max(map(len, re.findall(r"[가-힣]+", s))) <= 9  # 띄어쓰기가 무너진 글
            and not re.search(r"https?:|www\.|[<>|{}=]|[\u3040-\u30ff\u4e00-\u9fff\ufffd]", s))


def main() -> None:
    import polars as pl

    d = pl.read_parquet(SRC, columns=["text", "url"])
    out: dict[str, dict[str, None]] = {"train": {}, "x4": {}, "x3": {}, "x1": {}, "x2": {}}
    total = 0
    for text, url in d.iter_rows():
        sents = [s.strip() for s in CUT.split(text) if re.search("[가-힣]", s)]
        total += len(sents)
        good = [s for s in sents if is_sentence(s)]
        if len(good) * 3 < len(sents):  # 대부분이 목록·광고 조각인 문서
            continue
        out[split_of_site(site(url))].update(dict.fromkeys(good))
    OUT.mkdir(parents=True, exist_ok=True)
    gone = set(out["train"])
    for k in ("x4", "x3", "x1", "x2"):  # 여러 사이트에 실린 같은 문장은 봉인본에서 뺀다
        out[k] = {s: None for s in out[k] if s not in gone}
        if k in ("x4", "x3"):
            gone |= out[k].keys()
    for k, v in out.items():
        (OUT / f"{k}.txt").write_text("\n".join(v) + "\n", encoding="utf-8")
        print(k, f"{len(v):,}")
    print("전체", f"{total:,}")


if __name__ == "__main__":
    assert is_sentence("이 노래는 정말 좋네요.") and not is_sentence("배송비 무료 이벤트")
    main()

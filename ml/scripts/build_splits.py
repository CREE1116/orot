#!/usr/bin/env python3
"""
AI Hub 71560 PC 쿼티 오탈자 데이터에서
정답 문장(cor_sentence) 기준 그룹 분할(Train 70% / Dev 15% / Test 15%)을 생성해
데이터 누수를 원천 차단한다.

출력: ml/data/splits/{train,dev,test}.jsonl
"""
from __future__ import annotations

import hashlib
import json
import re
from collections import Counter
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
EXTRACTED = ROOT / "ml" / "data" / "extracted"
SPLITS_DIR = ROOT / "ml" / "data" / "splits"

PUNCT_STRIP = ".,!?;:\"'()[]{}<>~·…-—–/\\"
HANGUL_RE = re.compile(r"^[가-힣ㄱ-ㅣ]+$")


def strip_punct(s: str) -> str:
    return s.strip().strip(PUNCT_STRIP).strip()


def split_bucket(cor_sentence: str) -> str:
    h = int(hashlib.sha256(cor_sentence.encode("utf-8")).hexdigest()[:8], 16) % 100
    if h < 70:
        return "train"
    if h < 85:
        return "dev"
    return "test"


def extract_token_errors(item: dict) -> list[dict]:
    """단일 한글 어절 오타 쌍만 추출 (앞뒤 문장부호 정리, 공백/띄어쓰기 제외)."""
    out = []
    ann = item["annotation"]
    err_tokens = ann["err_sentence"].split()
    for err in ann.get("errors", []):
        et_raw = (err.get("err_text") or "").strip()
        ct_raw = (err.get("cor_text") or "").strip()
        if not et_raw or not ct_raw or " " in et_raw or " " in ct_raw:
            continue
        et = strip_punct(et_raw)
        ct = strip_punct(ct_raw)
        if not et or not ct or et == ct:
            continue
        if not (HANGUL_RE.match(et) and HANGUL_RE.match(ct)):
            continue
        loc = err.get("err_location", -1)
        prev_words: list[str] = []
        if isinstance(loc, int) and 0 <= loc < len(err_tokens):
            prev_words = [strip_punct(w) for w in err_tokens[:loc] if strip_punct(w)]
        out.append({
            "err": et,
            "cor": ct,
            "prev_words": prev_words[-5:],
            "has_jamo": any("ㄱ" <= c <= "ㅣ" for c in et),
        })
    return out


def main() -> None:
    SPLITS_DIR.mkdir(parents=True, exist_ok=True)
    buckets: dict[str, list[dict]] = {"train": [], "dev": [], "test": []}
    unique_cor: dict[str, set[str]] = {"train": set(), "dev": set(), "test": set()}
    seen_ids: set[str] = set()
    err_counts = Counter()

    for sub in ("TL_typo", "VL_typo"):
        path = EXTRACTED / sub / "오탈자.json"
        raw = json.loads(path.read_text(encoding="utf-8"))
        for it in raw["data"]:
            meta = it.get("metadata_info", {})
            if meta.get("interface") != "pc" or meta.get("keyboard") != "쿼티":
                continue
            item_id = meta.get("id", "")
            if item_id in seen_ids:
                continue
            seen_ids.add(item_id)

            ann = it["annotation"]
            cor_sent = ann["cor_sentence"].strip()
            err_sent = ann["err_sentence"].strip()
            b = split_bucket(cor_sent)
            token_errs = extract_token_errors(it)
            unique_cor[b].add(cor_sent)
            err_counts[b] += len(token_errs)
            buckets[b].append({
                "id": item_id,
                "err_sentence": err_sent,
                "cor_sentence": cor_sent,
                "token_errors": token_errs,
            })

    # 누수 검증
    assert not (unique_cor["train"] & unique_cor["dev"])
    assert not (unique_cor["train"] & unique_cor["test"])
    assert not (unique_cor["dev"] & unique_cor["test"])

    for b in ("train", "dev", "test"):
        out_path = SPLITS_DIR / f"{b}.jsonl"
        with out_path.open("w", encoding="utf-8") as f:
            for row in buckets[b]:
                f.write(json.dumps(row, ensure_ascii=False) + "\n")
        print(
            f"{b:5s}: {len(buckets[b]):6,} sentences | "
            f"{len(unique_cor[b]):3d} unique cor_sentences | "
            f"{err_counts[b]:6,} single-token Hangul typos"
        )
    print("Leakage check passed (0 overlap across train/dev/test).")


if __name__ == "__main__":
    main()

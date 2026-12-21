#!/usr/bin/env python3
"""
오롯(Orot) v4 — 14개 순수 직교 피처 OOF Cost-Augmented Averaged Structured Perceptron 학습기.
"""
from __future__ import annotations

import json
import random
import re
import sys
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "ml"))

from orot_ml.hangul import keys_to_hangul, text_to_keys
from orot_ml.v4_decoder import (
    DEFAULT_WEIGHTS,
    FEATURE_NAMES,
    NUM_FEATURES,
    OrotV4Decoder,
)

HANGUL_ONLY_RE = re.compile(r"^[가-힣]+$")
EN_ONLY_RE = re.compile(r"^[a-z]+$")


def word_hash(w: str) -> int:
    h = 0
    for ch in w:
        h = (h * 31 + ord(ch)) & 0xFFFFFFFF
    return h


def build_oof_examples(rng: random.Random) -> list[tuple[str, str, str, list[tuple[str, str]], str]]:
    examples: list[tuple[str, str, str, list[tuple[str, str]], str]] = []

    ko_oof, ko_in = [], []
    for line in (ROOT / "ark/data/ko_50k.txt").read_text(encoding="utf-8").splitlines():
        parts = line.split()
        if len(parts) < 2:
            continue
        w, freq = parts[0], int(parts[1])
        if not HANGUL_ONLY_RE.match(w):
            continue
        h = word_hash(w) % 10
        if h == 1:
            ko_oof.append((w, freq))
        elif h != 0:
            ko_in.append((w, freq))

    en_oof, en_in = [], []
    for line in (ROOT / "ark/data/en_50k.txt").read_text(encoding="utf-8").splitlines():
        parts = line.split()
        if len(parts) < 2:
            continue
        w, freq = parts[0], int(parts[1])
        if not EN_ONLY_RE.match(w):
            continue
        h = word_hash(w) % 10
        if h == 1:
            en_oof.append((w, freq))
        elif h != 0:
            en_in.append((w, freq))

    # 1) OOV 정상 한국어 + 사전 내 한국어 -> Keep
    for w, _ in ko_oof[:700]:
        examples.append((text_to_keys(w), "KO", w, [], "keep_ko_oof"))
    for w, _ in rng.sample(ko_oof[700:], min(400, max(0, len(ko_oof) - 700))):
        examples.append((text_to_keys(w), "KO", w, [], "keep_ko_oof"))
    ko_sufs_keep = ["에게", "에서", "을", "를", "가", "이", "은", "는", "으로", "하고"]
    for w, _ in rng.sample(ko_oof[:2000], 150):
        if len(w) >= 2:
            sf = rng.choice(ko_sufs_keep)
            examples.append((text_to_keys(w + sf), "KO", w + sf, [], "keep_ko_oof_suf"))
    for w, _ in rng.sample(ko_in[:6000], 300):
        examples.append((text_to_keys(w), "KO", w, [], "keep_ko_in"))

    # 2) OOV 정상 영어 + 사전 내 영어 -> Keep
    for w, _ in en_oof[:450]:
        examples.append((w, "EN", w, [], "keep_en_oof"))
    for w, _ in rng.sample(en_in[:6000], 250):
        examples.append((w, "EN", w, [], "keep_en_in"))

    # 3) 한/영 전환 & 문맥 유지 균형
    en_ctx = [("hello", "EN"), ("world", "EN")]
    ko_ctx = [("오늘", "KO"), ("정말", "KO")]
    for w, _ in rng.sample(en_in[:3500], 200):
        examples.append((w, "EN", w, en_ctx, "keep_en_ctx"))
    for w, _ in rng.sample(ko_in[:3500], 200):
        examples.append((text_to_keys(w), "KO", w, ko_ctx, "keep_ko_ctx"))
    for w, _ in rng.sample(ko_in[:3500], 200):
        if len(text_to_keys(w)) >= 2:
            examples.append((text_to_keys(w), "EN", w, [], "switch"))
    en_all_set = {w.lower() for w, _ in en_in} | {w.lower() for w, _ in en_oof}
    ko_oof_sw = [w for w, _ in ko_oof[:3000] if len(text_to_keys(w)) >= 4 and text_to_keys(w).lower() not in en_all_set]
    for w in rng.sample(ko_oof_sw, min(200, len(ko_oof_sw))):
        examples.append((text_to_keys(w), "EN", w, [], "switch_ko_oof"))
    ko_2key = [w for w, _ in ko_in[:1500] if len(text_to_keys(w)) == 2 and text_to_keys(w) not in ("to", "do", "go", "so", "an", "in", "on", "is", "it", "of", "or", "no", "me", "my", "we", "he", "up", "by", "at", "as")]
    for w in rng.sample(ko_2key, min(80, len(ko_2key))):
        examples.append((text_to_keys(w), "EN", w, en_ctx, "switch_2key"))
    for w, _ in rng.sample(ko_in[:3500], 200):
        if len(text_to_keys(w)) >= 4:
            examples.append((text_to_keys(w), "EN", w, en_ctx, "switch_ctx"))
    for w, _ in rng.sample(en_in[:3500], 180):
        if len(w) >= 3:
            examples.append((w, "KO", w, [], "switch"))
    for w, _ in rng.sample(en_in[:3500], 180):
        if len(w) >= 4:
            examples.append((w, "KO", w, ko_ctx, "switch_ctx"))

    # 4) 합성 2구간 혼합어
    suffixes = ["가", "이", "를", "을", "에", "에서", "으로", "하고", "했다", "에다가", "는", "은"]
    en_pool = [w for w, _ in en_in[:3000] if len(w) >= 3]
    ko_short_pool = [w for w, _ in ko_in[:2000] if 2 <= len(w) <= 3]
    for _ in range(200):
        ew, sf = rng.choice(en_pool), rng.choice(suffixes)
        examples.append((ew + text_to_keys(sf), rng.choice(["EN", "KO"]), ew + sf, [], "mixed"))
    for _ in range(100):
        kw, ew = rng.choice(ko_short_pool), rng.choice(en_pool)
        examples.append((text_to_keys(kw) + ew, rng.choice(["EN", "KO"]), kw + ew, [], "mixed_ko_en"))
    for _ in range(50):
        ew = rng.choice(en_pool)
        examples.append((ew + "gotek", "EN", ew + "했다", [], "mixed"))
    abbr2_pool = ["pr", "mr", "ip", "ui", "os", "io", "ci", "cd", "ml", "ai", "id", "qa", "vm", "ux", "ts", "py"]
    for ab in abbr2_pool:
        for sf in rng.sample(suffixes[:8], 4):
            examples.append((ab + text_to_keys(sf), rng.choice(["EN", "KO"]), ab + sf, [], "mixed_2char"))

    # 5) 초성 채팅체
    for s in ["ㅋㅋ", "ㅎㅎ", "ㅠㅠ", "ㅇㅇ", "ㄱㄱ", "ㄹㅇ", "ㅈㅅ", "ㅇㅋ"]:
        sk = text_to_keys(s)
        for _ in range(4):
            examples.append((sk, "EN", s, [], "choseong"))
            examples.append((sk, "KO", s, [], "choseong"))

    # 6) AI Hub PC 쿼티 Train 오타
    train_rows = [
        json.loads(l)
        for l in (ROOT / "ml/data/splits/train.jsonl").read_text(encoding="utf-8").splitlines()
    ]
    t1_pool, t2_pool = [], []
    seen_typo = set()
    for row in train_rows:
        for te in row["token_errors"]:
            et, ct = te["err"], te["cor"]
            ek = text_to_keys(et)
            raw, viol = keys_to_hangul(ek)
            if raw == ct or (ek, ct) in seen_typo:
                continue
            seen_typo.add((ek, ct))
            prev = [(p, "KO") for p in te["prev_words"]]
            (t1_pool if viol else t2_pool).append((ek, "KO", ct, prev, "typo"))

    rng.shuffle(t1_pool)
    rng.shuffle(t2_pool)
    examples.extend(t1_pool[:700])
    examples.extend(t2_pool[:700])

    # 끝 2키 음절 반복 오타
    dup_pool = [w for w, _ in ko_in[:4000] if len(w) >= 3 and len(text_to_keys(w[-1])) == 2 and w[-1] != w[-2]]
    for w in rng.sample(dup_pool, min(35, len(dup_pool))):
        examples.append((text_to_keys(w + w[-1]), "KO", w, [], "typo_syll_dup"))

    rng.shuffle(examples)
    return examples


def asymmetric_cost(gold_text: str, keep_text: str, pred_text: str) -> float:
    if pred_text == gold_text:
        return 0.0
    if gold_text == keep_text:
        return 45.0  # 정상 입력 오탐 강력 보호 (목표 <= 0.10%)
    if pred_text == keep_text:
        return 1.0
    return 4.5


def main() -> None:
    rng = random.Random(42)
    t0 = time.perf_counter()
    dec = OrotV4Decoder(ROOT / "ml/models/orot_v2_oof.json")
    print(f"Loaded OOF v4 decoder + SymSpell ({len(dec.sym_words):,} words) in {time.perf_counter()-t0:.2f}s")

    examples = build_oof_examples(rng)
    print(f"Built {len(examples):,} OOF examples. Extracting K-best candidates...")

    t1 = time.perf_counter()
    dataset = []
    oracle_hits = 0
    for idx, (keys, mode, gold_text, prev, kind) in enumerate(examples):
        keep_text = keys_to_hangul(keys)[0] if mode == "KO" else keys
        hyps = dec.decode_kbest(keys, mode, prev, k=10)
        if not hyps:
            continue
        gold_h = next((h for h in hyps if h.text == gold_text), None)
        if gold_h is not None:
            oracle_hits += 1
            dataset.append((gold_h, keep_text, hyps, kind))
        if (idx + 1) % 1000 == 0:
            print(f"  extracted {idx+1:,}/{len(examples):,} ({time.perf_counter()-t1:.1f}s)")

    print(
        f"Extraction done in {time.perf_counter()-t1:.1f}s | "
        f"Oracle hit: {oracle_hits:,}/{len(examples):,} ({oracle_hits/len(examples)*100:.1f}%)"
    )

    w = list(DEFAULT_WEIGHTS)
    w_sum = [0.0] * NUM_FEATURES
    steps = 0
    lr = 0.025
    epochs = 30

    for ep in range(1, epochs + 1):
        rng.shuffle(dataset)
        updates = 0
        fp_cnt = 0
        keep_tot = 0
        for gold_h, keep_text, hyps, kind in dataset:
            if gold_h.text == keep_text:
                keep_tot += 1
            best_h = None
            best_val = float("-inf")
            best_raw_h = None
            best_raw_val = float("-inf")
            for h in hyps:
                s = sum(w[j] * h.feats[j] for j in range(NUM_FEATURES))
                if s > best_raw_val:
                    best_raw_val = s
                    best_raw_h = h
                aug = s + asymmetric_cost(gold_h.text, keep_text, h.text)
                if aug > best_val:
                    best_val = aug
                    best_h = h

            if best_raw_h is not None and gold_h.text == keep_text and best_raw_h.text != keep_text:
                fp_cnt += 1

            if best_h is not None and best_h.text != gold_h.text:
                step_lr = lr / (1.0 + 0.08 * ep)
                for j in range(NUM_FEATURES):
                    w[j] += step_lr * (gold_h.feats[j] - best_h.feats[j])
                w[0] = max(0.3, w[0])    # lm_prob > 0
                for ci in range(1, 7):
                    w[ci] = max(1.5, w[ci])  # 물리 채널 가중치 6종은 항상 양수
                w[7] = min(-0.5, w[7])   # num_edits < 0
                w[8] = min(-1.0, w[8])   # num_switches < 0
                w[9] = min(-1.0, w[9])   # broken_jamo < 0
                w[10] = max(0.1, w[10])  # ctx_word_bi > 0
                w[11] = max(0.1, w[11])  # ctx_mode > 0
                updates += 1

            steps += 1
            for j in range(NUM_FEATURES):
                w_sum[j] += w[j]

        if ep in (1, 5, 10, 20, 30):
            print(f"  epoch {ep:2d}: updates={updates:4d}, OOF_keep_FP={fp_cnt}/{keep_tot} ({fp_cnt/max(keep_tot,1)*100:.2f}%)")

    w_avg = [round(v / max(steps, 1), 4) for v in w_sum]
    print("\nPure OOF-learned v4 weights (14 orthogonal features, ZERO overrides):")
    for name, w0, w1 in zip(FEATURE_NAMES, DEFAULT_WEIGHTS, w_avg):
        print(f"  {name:16s}: {w0:7.3f} -> {w1:7.4f}")

    out_path = ROOT / "ml" / "models" / "orot_v4_weights.json"
    out_path.write_text(
        json.dumps({"feature_names": list(FEATURE_NAMES), "weights": w_avg}, indent=2),
        encoding="utf-8",
    )
    print(f"\nSaved v4 weights to {out_path.relative_to(ROOT)}")


if __name__ == "__main__":
    main()

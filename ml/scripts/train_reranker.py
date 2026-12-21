#!/usr/bin/env python3
"""
Step 3: Out-of-Fold (OOF) Cost-Augmented Averaged Structured Perceptron.

핵심:
  - LM/어휘 모델은 orot_v2_oof.json (word_hash % 10 == 1 제외)을 사용.
  - 판별 가중치 학습에는 word_hash % 10 == 1 인 **진짜 OOV 정상 한국어/영어 단어**를
    대량 포함시켜, 수동 가중치 보정(땜질) 0%로 lex_ko 폭주 방지 및 오탐 <= 0.10%를
    학습기 스스로 달성하게 한다!
  - 또한 소문자 2글자 영문 약어+조사 (pr을, ui가, os는 등)와 정상 2음절 한글(초기 등)을
    함께 학습시켜 en_2char_seg / en_broken_as_ko / en_key_adv 가중치를 데이터에서 자동 학습.
"""
from __future__ import annotations

import hashlib
import json
import random
import re
import sys
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "ml"))

from orot_ml.hangul import keys_to_hangul, text_to_keys
from orot_ml.lattice import (
    DEFAULT_WEIGHTS,
    FEATURE_NAMES,
    NUM_FEATURES,
    BeamLatticeDecoder,
)

HANGUL_ONLY_RE = re.compile(r"^[가-힣]+$")
EN_ONLY_RE = re.compile(r"^[a-z]+$")
PUNCT_STRIP = ".,!?;:\"'()[]{}<>~·…-—–/\\"


def word_hash(w: str) -> int:
    h = 0
    for ch in w:
        h = (h * 31 + ord(ch)) & 0xFFFFFFFF
    return h


def build_oof_examples(rng: random.Random) -> list[tuple[str, str, str, list[tuple[str, str]], str]]:
    examples: list[tuple[str, str, str, list[tuple[str, str]], str]] = []

    ko_oof: list[tuple[str, int]] = []
    ko_in: list[tuple[str, int]] = []
    for line in (ROOT / "ark/data/ko_50k.txt").read_text(encoding="utf-8").splitlines():
        parts = line.split()
        if len(parts) < 2:
            continue
        w, freq = parts[0], int(parts[1])
        if not HANGUL_ONLY_RE.match(w):
            continue
        h = word_hash(w) % 10
        if h == 1:
            ko_oof.append((w, freq))  # OOF: orot_v2_oof.json 이 절대 본 적 없는 정상 한국어!
        elif h != 0:
            ko_in.append((w, freq))

    en_oof: list[tuple[str, int]] = []
    en_in: list[tuple[str, int]] = []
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

    # 1) 진짜 OOV 정상 한국어 (빈도 상위 + 중위 골고루) -> Keep 정답!
    for w, _ in ko_oof[:700]:
        examples.append((text_to_keys(w), "KO", w, [], "keep_ko_oof"))
    for w, _ in rng.sample(ko_oof[700:], min(400, max(0, len(ko_oof) - 700))):
        examples.append((text_to_keys(w), "KO", w, [], "keep_ko_oof"))
    # 미등록 한글 + 조사 -> Keep (미드드에게 -> alemem에게 같은 가짜 영단어 오분절 원천 차단!)
    ko_sufs_keep = ["에게", "에서", "을", "를", "가", "이", "은", "는", "으로", "하고"]
    for w, _ in rng.sample(ko_oof[:2000], 150):
        if len(w) >= 2:
            sf = rng.choice(ko_sufs_keep)
            examples.append((text_to_keys(w + sf), "KO", w + sf, [], "keep_ko_oof_suf"))
    # 정상 한글 (사전 내)도 일부 포함
    for w, _ in rng.sample(ko_in[:6000], 300):
        examples.append((text_to_keys(w), "KO", w, [], "keep_ko_in"))

    # 2) 진짜 OOV 정상 영어 + 사전 내 영어 -> Keep 정답
    for w, _ in en_oof[:400]:
        examples.append((w, "EN", w, [], "keep_en_oof"))
    for w, _ in rng.sample(en_in[:6000], 250):
        examples.append((w, "EN", w, [], "keep_en_in"))

    # 3) 한/영 전환 & 문맥 유지 균형 학습 (문맥 급전환 + 동일 문맥 유지 균형!)
    en_ctx = [("hello", "EN"), ("world", "EN")]
    ko_ctx = [("오늘", "KO"), ("정말", "KO")]
    # 동일 문맥 유지 샘플 (ctx_align 부호 정상화)
    for w, _ in rng.sample(en_in[:3500], 200):
        examples.append((w, "EN", w, en_ctx, "keep_en_ctx"))
    for w, _ in rng.sample(ko_in[:3500], 200):
        examples.append((text_to_keys(w), "KO", w, ko_ctx, "keep_ko_ctx"))
    for w, _ in rng.sample(ko_in[:3500], 200):
        if len(text_to_keys(w)) >= 2:
            examples.append((text_to_keys(w), "EN", w, [], "switch"))
    # OOF(사전 미등록) 한글 단어를 영타로 친 경우 EN->KO 전환 학습
    en_all_set = {w.lower() for w, _ in en_in} | {w.lower() for w, _ in en_oof}
    ko_oof_switch_pool = [
        w for w, _ in ko_oof[:3000]
        if len(text_to_keys(w)) >= 4 and text_to_keys(w).lower() not in en_all_set
    ]
    for w in rng.sample(ko_oof_switch_pool, min(200, len(ko_oof_switch_pool))):
        examples.append((text_to_keys(w), "EN", w, [], "switch_ko_oof"))
    # 2키 한글(영어에 없는 키열: 로, 에, 아, 오, 네, 그, 나, 다, 가, 이 등) EN->KO 전환 학습
    ko_2key = [w for w, _ in ko_in[:1500] if len(text_to_keys(w)) == 2 and text_to_keys(w) not in ("to", "do", "go", "so", "an", "in", "on", "is", "it", "of", "or", "no", "me", "my", "we", "he", "up", "by", "at", "as")]
    for w in rng.sample(ko_2key, min(80, len(ko_2key))):
        examples.append((text_to_keys(w), "EN", w, en_ctx, "switch_2key"))
    # 앞 2단어가 EN인데 갑자기 한글 단어가 나오는 전환 (fantastic baby eostm 패턴!)
    for w, _ in rng.sample(ko_in[:3500], 200):
        if len(text_to_keys(w)) >= 4:
            examples.append((text_to_keys(w), "EN", w, en_ctx, "switch_ctx"))
    for w, _ in rng.sample(en_in[:3500], 180):
        if len(w) >= 3:
            examples.append((w, "KO", w, [], "switch"))
    # 앞 2단어가 KO인데 갑자기 영어 단어가 나오는 전환 (와우 fantastic 패턴!)
    for w, _ in rng.sample(en_in[:3500], 180):
        if len(w) >= 4:
            examples.append((w, "KO", w, ko_ctx, "switch_ctx"))

    # 4) 합성 섞어쓰기: 영어+조사 / 한글+영어 / 미등록(반복)한글+영어 / 2글자 약어+조사 / 오타 낀 섞어쓰기
    suffixes = ["가", "이", "를", "을", "에", "에서", "으로", "하고", "했다", "에다가", "는", "은"]
    en_pool = [w for w, _ in en_in[:3000] if len(w) >= 3]
    ko_short_pool = [w for w, _ in ko_in[:2000] if 2 <= len(w) <= 3]
    for _ in range(200):
        ew = rng.choice(en_pool)
        sf = rng.choice(suffixes)
        examples.append((ew + text_to_keys(sf), rng.choice(["EN", "KO"]), ew + sf, [], "mixed"))
    # 한글 단어 + 영어 단어 (이거git 등)
    for _ in range(100):
        kw = rng.choice(ko_short_pool)
        ew = rng.choice(en_pool)
        examples.append((text_to_keys(kw) + ew, rng.choice(["EN", "KO"]), kw + ew, [], "mixed_ko_en"))
    # 미등록(반복/신조어) 한글 + 영어 단어 (대대대댄dance 패턴!)
    repeat_sylls = ["대", "하", "오", "우", "아", "노", "바", "라", "두", "야", "가", "나"]
    for _ in range(100):
        s1 = rng.choice(repeat_sylls)
        s2 = rng.choice(repeat_sylls)
        oov_ko = s1 * rng.choice([2, 3]) + s2
        ew = rng.choice([w for w in en_pool if len(w) >= 4])
        examples.append((text_to_keys(oov_ko) + ew, rng.choice(["EN", "KO"]), oov_ko + ew, [], "mixed_oov_ko_en"))
    # 오타 낀 섞어쓰기 (영어 + 햇다 -> 했다)
    for _ in range(50):
        ew = rng.choice(en_pool)
        examples.append((ew + "gotek", "EN", ew + "했다", [], "mixed"))
    # 2글자 소문자 영문 약어 + 조사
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

    # 6) AI Hub PC 쿼티 Train 오타 (Tier 1 + Tier 2)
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
            if raw == ct:
                continue
            if (ek, ct) in seen_typo:
                continue
            seen_typo.add((ek, ct))
            prev = [(p, "KO") for p in te["prev_words"]]
            (t1_pool if viol else t2_pool).append((ek, "KO", ct, prev, "typo"))

    rng.shuffle(t1_pool)
    rng.shuffle(t2_pool)
    examples.extend(t1_pool[:550])
    examples.extend(t2_pool[:550])

    # 끝 2키 음절 반복 오타 합성 (예: 믿은게게 -> 믿은게, 출근했지지 -> 출근했지)
    dup_pool = [w for w, _ in ko_in[:4000] if len(w) >= 3 and len(text_to_keys(w[-1])) == 2 and w[-1] != w[-2]]
    for w in rng.sample(dup_pool, min(80, len(dup_pool))):
        examples.append((text_to_keys(w + w[-1]), "KO", w, [], "typo_syll_dup"))

    rng.shuffle(examples)
    return examples


def asymmetric_cost(gold_text: str, keep_text: str, pred_text: str) -> float:
    if pred_text == gold_text:
        return 0.0
    if gold_text == keep_text:
        return 26.0  # 정상 입력 오탐에 강력한 비대칭 페널티 (목표 <= 0.10%)
    if pred_text == keep_text:
        return 1.0
    return 4.5


def main() -> None:
    rng = random.Random(42)
    oof_model = ROOT / "ml/models/orot_v2_oof.json"
    dec = BeamLatticeDecoder(model_path=oof_model)
    examples = build_oof_examples(rng)
    print(f"Built {len(examples):,} OOF training examples. Extracting K-best lattices...")

    t0 = time.perf_counter()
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
            print(f"  extracted {idx+1:,}/{len(examples):,} ({time.perf_counter()-t0:.1f}s)")

    print(
        f"Extraction done in {time.perf_counter()-t0:.1f}s | "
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
                w[0] = max(0.3, w[0])   # key_lm > 0
                w[1] = max(0.2, w[1])   # syll_lm > 0
                w[2] = max(0.2, w[2])   # lex_ko > 0
                w[3] = max(0.2, w[3])   # lex_en > 0
                w[15] = min(-1.0, w[15])  # broken_jamo < 0
                w[16] = max(0.2, w[16])   # ctx_align > 0
                updates += 1

            steps += 1
            for j in range(NUM_FEATURES):
                w_sum[j] += w[j]

        if ep in (1, 5, 10, 20, 30):
            print(f"  epoch {ep:2d}: updates={updates:4d}, OOF_keep_FP={fp_cnt}/{keep_tot} ({fp_cnt/max(keep_tot,1)*100:.2f}%)")

    w_avg = [round(v / max(steps, 1), 4) for v in w_sum]
    print("\nPure OOF-learned discriminative weights (ZERO manual overrides):")
    for name, w0, w1 in zip(FEATURE_NAMES, DEFAULT_WEIGHTS, w_avg):
        print(f"  {name:16s}: {w0:7.3f} -> {w1:7.4f}")

    out_path = ROOT / "ml" / "models" / "orot_v2_weights.json"
    out_path.write_text(
        json.dumps({"feature_names": list(FEATURE_NAMES), "weights": w_avg}, indent=2),
        encoding="utf-8",
    )
    print(f"\nSaved weights to {out_path.relative_to(ROOT)}")


if __name__ == "__main__":
    main()

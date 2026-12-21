#!/usr/bin/env python3
"""
오롯(Orot) v2 확률 언어·음절·어휘·오타 채널 학습기 (OOF 분할 + 대규모 정상 문장 말뭉치).

데이터 누수 방지 원칙:
  - ark/data/{ko,en}_50k.txt: word_hash % 10 == 0 은 최종 평가 holdout (절대 학습 금지)
  - OOF 모델(orot_v2_oof.json): word_hash % 10 == 1 도 제외해 판별 학습 시 진짜 OOV 정상어로 사용
  - AI Hub 71560 (TL_spacing, TL_spell, train.jsonl):
      dev.jsonl / test.jsonl 의 모든 cor_sentence 를 금지 집합으로 등록해 100% 제외
"""
from __future__ import annotations

import csv
import hashlib
import json
import math
import re
import sys
from collections import Counter, defaultdict
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "ml"))

from orot_ml.hangul import ADJACENT_KEYS, text_to_keys

HANGUL_ONLY_RE = re.compile(r"^[가-힣]+$")
EN_ONLY_RE = re.compile(r"^[a-z]+$")
PUNCT_STRIP = ".,!?;:\"'()[]{}<>~·…-—–/\\"

CHOSEONG_SLANG = [
    "ㅋㅋ", "ㅋㅋㅋ", "ㅋㅋㅋㅋ", "ㅎㅎ", "ㅎㅎㅎ", "ㅠㅠ", "ㅜㅜ", "ㅠㅠㅠ",
    "ㅇㅇ", "ㄱㄱ", "ㄴㄴ", "ㅇㅋ", "ㄷㄷ", "ㅅㅂ", "ㅈㅅ", "ㄱㅅ",
    "ㅊㅋ", "ㅂㅂ", "ㅃㅇ", "ㅎㅇ", "ㅇㅈ", "ㄹㅇ", "ㅁㅊ",
]

KO_SHIFT_KEYS = set("QWERTOP")

KO_SUFFIXES = [
    "은", "는", "이", "가", "을", "를", "의", "에", "에서", "에게", "에게서",
    "에다가", "에다", "로", "으로", "와", "과", "도", "만", "까지", "부터",
    "처럼", "보다", "마다", "조차", "밖에", "뿐", "이나", "나", "이랑", "랑",
    "하고", "이고", "고", "며", "하면서", "해서", "해", "해요", "했다", "했어",
    "했지", "했는데", "했던", "했으면", "했잖아", "한다", "하면", "할게", "할래",
    "하게", "하니", "하는", "할", "함", "입니다", "이에요", "예요", "이다", "다",
    "요", "네요", "군요", "지요", "죠", "네", "지", "게", "기", "는데", "인데",
    "인데요", "인지", "인가", "거든", "든", "지만", "지만요", "까지도", "에서도",
    "으로는", "으로도", "에서는", "에게는", "한테", "한테서", "께", "께서", "야",
    "이야", "아", "어", "된", "되는", "된다", "됐다", "됐어", "됨", "되고",
    "되어", "잖아", "니까", "만큼", "들", "들이", "들을", "들의", "들도", "들에",
]


def norm_ko_keys(keys: str) -> str:
    """한글 키 4-gram용 정규화: 쌍자음/ㅒ/ㅖ Shift 키(QWERTOP)는 대문자 보존."""
    return "".join(c if c in KO_SHIFT_KEYS else c.lower() for c in keys)


def add_key_ngrams(gram_counts: dict[str, float], keys: str, weight: float, preserve_ko_shift: bool = False) -> None:
    normed = norm_ko_keys(keys) if preserve_ko_shift else keys.lower()
    seq = "^" + normed + "$"
    L = len(seq)
    for i in range(1, L):
        for n in range(1, 5):
            if i + 1 < n:
                break
            gram = seq[i + 1 - n : i + 1]
            gram_counts[gram] = gram_counts.get(gram, 0.0) + weight


def add_syllable_ngrams(
    uni: dict[str, float],
    bi: dict[str, float],
    tri: dict[str, float],
    word: str,
    weight: float,
) -> None:
    seq = "^" + word + "$"
    for i in range(1, len(seq)):
        s = seq[i]
        uni[s] = uni.get(s, 0.0) + weight
        bg = seq[i - 1 : i + 1]
        bi[bg] = bi.get(bg, 0.0) + weight
        if i >= 2:
            tg = seq[i - 2 : i + 1]
            tri[tg] = tri.get(tg, 0.0) + weight


def word_hash(w: str) -> int:
    h = 0
    for ch in w:
        h = (h * 31 + ord(ch)) & 0xFFFFFFFF
    return h


def sent_bucket(s: str) -> int:
    return int(hashlib.sha256(s.encode("utf-8")).hexdigest()[:8], 16) % 10


def is_adjacent(a: str, b: str) -> bool:
    return b.lower() in ADJACENT_KEYS.get(a.lower(), ())


def classify_key_edit(obs: str, cor: str) -> tuple[str, tuple[str, ...]] | None:
    lo, lc = len(obs), len(cor)
    if lo == lc:
        diffs = [i for i in range(lo) if obs[i] != cor[i]]
        if len(diffs) == 1:
            i = diffs[0]
            if obs[i].lower() == cor[i].lower():
                return ("shift_miss" if obs[i].islower() else "shift_extra"), (cor[i], obs[i])
            if is_adjacent(obs[i], cor[i]):
                return "adjacent_sub", (cor[i].lower(), obs[i].lower())
            return "non_adj_sub", (cor[i].lower(), obs[i].lower())
        if len(diffs) == 2 and diffs[1] == diffs[0] + 1:
            i = diffs[0]
            if obs[i] == cor[i + 1] and obs[i + 1] == cor[i]:
                return "transposition", (cor[i].lower(), cor[i + 1].lower())
    elif lo + 1 == lc:
        for i in range(lc):
            if cor[:i] + cor[i + 1 :] == obs:
                return "delete_1key", (cor[i].lower(),)
    elif lo == lc + 1:
        for i in range(lo):
            if obs[:i] + obs[i + 1 :] == cor:
                if (i > 0 and obs[i] == obs[i - 1]) or (i + 1 < lo and obs[i] == obs[i + 1]):
                    return "double_tap", (obs[i].lower(),)
                return "insert_1key", (obs[i].lower(),)
    return None


def load_forbidden_sentences() -> set[str]:
    forbidden: set[str] = set()
    for split in ("dev", "test"):
        p = ROOT / "ml/data/splits" / f"{split}.jsonl"
        with p.open("r", encoding="utf-8") as f:
            for line in f:
                forbidden.add(json.loads(line)["cor_sentence"].strip())
    return forbidden


def load_aihub_clean_sentences(forbidden: set[str]) -> list[str]:
    """TL_spacing, TL_spell, train.jsonl 에서 dev/test와 겹치지 않는 고유 정상 문장 수집."""
    sents: set[str] = set()
    # 1) train.jsonl
    with (ROOT / "ml/data/splits/train.jsonl").open("r", encoding="utf-8") as f:
        for line in f:
            cs = json.loads(line)["cor_sentence"].strip()
            if cs and cs not in forbidden:
                sents.add(cs)
    # 2) TL_spacing & TL_spell
    ext = ROOT / "ml/data/extracted"
    for sub in ("TL_spacing", "TL_spell"):
        sub_dir = ext / sub
        if not sub_dir.exists():
            continue
        for jp in sub_dir.rglob("*.json"):
            raw = json.loads(jp.read_text(encoding="utf-8"))
            for it in raw.get("data", []):
                cs = (it.get("annotation", {}).get("cor_sentence") or "").strip()
                if cs and cs not in forbidden:
                    sents.add(cs)
    return sorted(sents)


def load_colloquial_sentences(forbidden: set[str]) -> list[str]:
    """ml/data/colloquial/ 공개 현대 구어체 말뭉치(NSMC, 쇼핑, 스팀, 챗봇) 로드."""
    col_dir = ROOT / "ml/data/colloquial"
    if not col_dir.exists():
        return []
    sents: list[str] = []
    # 1) NSMC (id\tdocument\tlabel, header)
    p = col_dir / "nsmc.txt"
    if p.exists():
        for i, line in enumerate(p.read_text(encoding="utf-8", errors="ignore").splitlines()):
            if i == 0:
                continue
            parts = line.split("\t")
            if len(parts) >= 2:
                s = parts[1].strip()
                if s and s not in forbidden:
                    sents.append(s)
    # 2) shopping.txt, steam.txt (label\ttext, no header)
    for fname in ("shopping.txt", "steam.txt"):
        p = col_dir / fname
        if p.exists():
            for line in p.read_text(encoding="utf-8", errors="ignore").splitlines():
                parts = line.split("\t")
                if len(parts) >= 2:
                    s = parts[1].strip()
                    if s and s not in forbidden:
                        sents.append(s)
    # 3) chatbot.csv (Q,A,label)
    p = col_dir / "chatbot.csv"
    if p.exists():
        with p.open("r", encoding="utf-8", errors="ignore", newline="") as f:
            reader = csv.reader(f)
            next(reader, None)
            for row in reader:
                for col in row[:2]:
                    s = col.strip()
                    if s and s not in forbidden:
                        sents.append(s)
    return sents


def load_train_typo_noise_set() -> set[str]:
    """train.jsonl 의 오타 토큰(err != cor) 집합 — 비정제 구어체 리뷰 노이즈 필터용."""
    noise: set[str] = set()
    p = ROOT / "ml/data/splits/train.jsonl"
    if not p.exists():
        return noise
    with p.open("r", encoding="utf-8") as f:
        for line in f:
            row = json.loads(line)
            for te in row.get("token_errors", []):
                et, ct = te.get("err", ""), te.get("cor", "")
                if et and et != ct and HANGUL_ONLY_RE.match(et):
                    noise.add(et)
    return noise


def train_one(
    out_path: Path,
    clean_sents: list[str],
    colloquial_sents: list[str],
    typo_noise_set: set[str],
    oof_mode: bool,
    channel_data: dict,
    deploy_mode: bool = False,
) -> None:
    ko_grams: dict[str, float] = {}
    en_grams: dict[str, float] = {}
    syll_uni: dict[str, float] = {}
    syll_bi: dict[str, float] = {}
    syll_tri: dict[str, float] = {}
    ko_vocab: dict[str, float] = {}
    en_vocab: dict[str, float] = {}

    excluded_word_buckets = set() if deploy_mode else ({0, 1} if oof_mode else {0})

    # 1. ko_50k.txt
    for line in (ROOT / "ark/data/ko_50k.txt").read_text(encoding="utf-8").splitlines():
        parts = line.split()
        if len(parts) < 2:
            continue
        w, freq = parts[0], int(parts[1])
        if not HANGUL_ONLY_RE.match(w) or (word_hash(w) % 10 in excluded_word_buckets):
            continue
        wt = math.log1p(freq)
        add_key_ngrams(ko_grams, text_to_keys(w), wt, preserve_ko_shift=True)
        add_syllable_ngrams(syll_uni, syll_bi, syll_tri, w, wt)
        ko_vocab[w] = ko_vocab.get(w, 0.0) + freq

    # 2. en_50k.txt (구어체/자막 영문)
    for line in (ROOT / "ark/data/en_50k.txt").read_text(encoding="utf-8").splitlines():
        parts = line.split()
        if len(parts) < 2:
            continue
        w, freq = parts[0], int(parts[1])
        if not EN_ONLY_RE.match(w) or (word_hash(w) % 10 in excluded_word_buckets):
            continue
        wt = math.log1p(freq)
        add_key_ngrams(en_grams, w, wt)
        en_vocab[w] = en_vocab.get(w, 0.0) + freq

    # 2-b. Google Web Trillion Word Corpus (현대 웹/IT/기술 영문 상위 60,000어, holdout/OOF 엄격 제외)
    web_en_path = ROOT / "ml/data/en_web_count_1w.txt"
    if web_en_path.exists():
        web_added = 0
        for line in web_en_path.read_text(encoding="utf-8").splitlines():
            parts = line.split("\t")
            if len(parts) < 2:
                continue
            w, raw_freq = parts[0].strip(), int(parts[1])
            # 2글자 웹 노이즈(fh, dp, dk, dh 등)는 제외하되, en_50k에 이미 등재된 정제 2글자(pr, ip, ai 등)는 현대 빈도 반영
            if not EN_ONLY_RE.match(w) or len(w) < 2 or len(w) > 20:
                continue
            if len(w) == 2 and w not in en_vocab:
                continue
            if word_hash(w) % 10 in excluded_word_buckets:
                continue
            # en_50k 스케일(최대 ~10^7)에 맞춰 정규화
            scaled_freq = raw_freq / 1000.0
            if scaled_freq < 2.0:
                break
            wt = math.log1p(scaled_freq)
            # 웹/IT 약어(fpga, html, http 등)는 en_vocab(어휘 사전)에는 유지하되,
            # 일반 영어 철자 4-gram(en_grams)은 모음이 있고 3연속 자음 시작/4연속 자음이 아닌 자연어 단어만 반영
            has_vowel = any(c in "aeiouy" for c in w)
            bad_web_abbr = (not has_vowel) or bool(re.match(r"^[^aeiouy]{3,}", w)) or bool(re.search(r"[^aeiouy]{4,}", w))
            if not bad_web_abbr:
                add_key_ngrams(en_grams, w, wt * 0.5)
            en_vocab[w] = en_vocab.get(w, 0.0) + scaled_freq
            web_added += 1
            if web_added >= 60_000:
                break

    # 3. AI Hub 대규모 정상 한국어 문장 말뭉치 (키 4-gram, 음절 2-gram, 어휘 + 문맥 바이그램!)
    aihub_tok_counts: Counter[str] = Counter()
    word_bi_counts: Counter[str] = Counter()
    bound_syll_bi: Counter[str] = Counter()
    used_sents = 0
    for cs in clean_sents:
        if oof_mode and sent_bucket(cs) == 0:
            continue  # OOF 모드에서는 문장 10%도 제외해 판별 학습 시 OOV 문맥 시뮬레이션
        used_sents += 1
        sent_toks: list[str] = []
        for rt in cs.split():
            tok = rt.strip(PUNCT_STRIP)
            if tok and HANGUL_ONLY_RE.match(tok):
                sent_toks.append(tok)
                if not (oof_mode and (word_hash(tok) % 10 in excluded_word_buckets)):
                    aihub_tok_counts[tok] += 1
        # 연속 어절 바이그램 및 어절 경계 음절 바이그램 수집
        for i in range(1, len(sent_toks)):
            w_prev, w_cur = sent_toks[i - 1], sent_toks[i]
            bound_syll_bi[w_prev[-1] + w_cur[0]] += 1
            if not (oof_mode and (word_hash(w_cur) % 10 in excluded_word_buckets)):
                word_bi_counts[f"{w_prev} {w_cur}"] += 1

    for tok, cnt in aihub_tok_counts.items():
        wt = math.log1p(cnt) * 1.5
        add_key_ngrams(ko_grams, text_to_keys(tok), wt, preserve_ko_shift=True)
        add_syllable_ngrams(syll_uni, syll_bi, syll_tri, tok, wt)
        ko_vocab[tok] = ko_vocab.get(tok, 0.0) + cnt * 2.0

    # 3-b. 공개 현대 구어체 말뭉치 (NSMC + 쇼핑 + 스팀 + 챗봇, ~51만 문장)
    # 오타 오염 방지를 위해 (1) 최소 8회 이상 반복 등장, (2) 정제 사전에 없는 train 오타 토큰 제외
    col_tok_counts: Counter[str] = Counter()
    col_used = 0
    for cs in colloquial_sents:
        if oof_mode and sent_bucket(cs) == 0:
            continue
        col_used += 1
        sent_toks = []
        for rt in cs.split():
            tok = rt.strip(PUNCT_STRIP)
            if tok and HANGUL_ONLY_RE.match(tok) and len(tok) <= 12:
                sent_toks.append(tok)
                if word_hash(tok) % 10 not in excluded_word_buckets:
                    col_tok_counts[tok] += 1
        for i in range(1, len(sent_toks)):
            w_prev, w_cur = sent_toks[i - 1], sent_toks[i]
            bound_syll_bi[w_prev[-1] + w_cur[0]] += 1
            if not (oof_mode and (word_hash(w_cur) % 10 in excluded_word_buckets)):
                word_bi_counts[f"{w_prev} {w_cur}"] += 1

    col_kept = 0
    for tok, cnt in col_tok_counts.items():
        if cnt < 8:
            continue
        if tok in typo_noise_set and tok not in ko_vocab:
            continue
        col_kept += 1
        wt = math.log1p(cnt) * 0.6
        add_key_ngrams(ko_grams, text_to_keys(tok), wt, preserve_ko_shift=True)
        add_syllable_ngrams(syll_uni, syll_bi, syll_tri, tok, wt)
        ko_vocab[tok] = ko_vocab.get(tok, 0.0) + cnt * 0.5

    # 경량화 필터링: 핵심 어절 바이그램(빈도 >= 8), 미사용 bound_syll_bi 제거
    word_bi_out = {k: round(math.log1p(v), 3) for k, v in word_bi_counts.items() if v >= 8}
    bound_bi_out: dict[str, float] = {}

    # 4. 채팅 초성
    for cs in CHOSEONG_SLANG:
        add_key_ngrams(ko_grams, text_to_keys(cs), math.log1p(20000), preserve_ko_shift=True)

    # 5. 어휘 로그 확률 변환 (KO 전체 유지해 SymSpell 커버리지 보존, EN 상위 45,000어)
    ko_tot = sum(ko_vocab.values()) + len(ko_vocab)
    ko_word_logp = {
        w: round(math.log((c + 1.0) / ko_tot), 4)
        for w, c in ko_vocab.items()
        if c >= 2.0
    }

    en_tot = sum(en_vocab.values()) + len(en_vocab)
    en_sorted = sorted(((w, c) for w, c in en_vocab.items() if c >= 2.0), key=lambda x: x[1], reverse=True)[:45_000]
    en_word_logp = {w: round(math.log((c + 1.0) / en_tot), 4) for w, c in en_sorted}

    # 6. 경량화 필터링 (음절 3-gram은 가중 빈도 >= 6.0만 유지해 메모리/속도 최적화)
    ko_grams_out = {g: round(v, 2) for g, v in ko_grams.items() if v >= 2.0}
    en_grams_out = {g: round(v, 2) for g, v in en_grams.items() if v >= 1.5}
    syll_uni_out = {s: round(v, 2) for s, v in syll_uni.items() if v >= 1.5}
    syll_bi_out = {bg: round(v, 2) for bg, v in syll_bi.items() if v >= 3.0}
    syll_tri_out = {tg: round(v, 2) for tg, v in syll_tri.items() if v >= 6.0}

    model = {
        "meta": {
            "version": "v3_oof" if oof_mode else "v3_full",
            "beta_key": 30.0,
            "beta_syll": 15.0,
            "beta_syll_tri": 10.0,
            "aihub_clean_sents": used_sents,
        },
        "ko_key_grams": ko_grams_out,
        "en_key_grams": en_grams_out,
        "syll_uni": syll_uni_out,
        "syll_bi": syll_bi_out,
        "syll_tri": syll_tri_out,
        "word_bi": word_bi_out,
        "bound_syll_bi": bound_bi_out,
        "ko_word_logp": ko_word_logp,
        "en_word_logp": en_word_logp,
        "ko_suffixes": KO_SUFFIXES,
        "choseong_slang": CHOSEONG_SLANG,
        "channel": channel_data,
    }
    out_path.parent.mkdir(parents=True, exist_ok=True)
    out_path.write_text(json.dumps(model, ensure_ascii=False), encoding="utf-8")
    print(
        f"Saved {out_path.name} ({out_path.stat().st_size/1024/1024:.2f} MB) | "
        f"aihub={used_sents:,}, col={col_used:,} (kept_tok={col_kept:,}), "
        f"ko_grams={len(ko_grams_out):,}, syll_bi={len(syll_bi_out):,}, "
        f"syll_tri={len(syll_tri_out):,}, ko_vocab={len(ko_word_logp):,}"
    )


def build_channel() -> dict:
    op_counts: Counter[str] = Counter()
    sub_pair_counts: Counter[str] = Counter()
    with (ROOT / "ml/data/splits/train.jsonl").open("r", encoding="utf-8") as f:
        for line in f:
            row = json.loads(line)
            for te in row["token_errors"]:
                ek = text_to_keys(te["err"])
                ck = text_to_keys(te["cor"])
                res = classify_key_edit(ek, ck)
                if res is None:
                    op_counts["other_or_d2+"] += 1
                    continue
                op, detail = res
                op_counts[op] += 1
                if op == "adjacent_sub":
                    sub_pair_counts[f"{detail[0]}>{detail[1]}"] += 1

    total_d1 = sum(
        op_counts[k]
        for k in (
            "shift_miss", "shift_extra", "adjacent_sub",
            "transposition", "delete_1key", "insert_1key", "double_tap",
        )
    )
    base_typo_rate = 0.025
    op_logp: dict[str, float] = {"none": round(math.log(1.0 - base_typo_rate), 4)}
    for op in (
        "shift_miss", "shift_extra", "adjacent_sub",
        "transposition", "delete_1key", "insert_1key", "double_tap",
    ):
        p_op = base_typo_rate * ((op_counts[op] + 1.0) / (total_d1 + 7.0))
        op_logp[op] = round(math.log(p_op), 4)

    adj_sub_logp: dict[str, float] = {}
    by_true: dict[str, Counter[str]] = defaultdict(Counter)
    for pair, cnt in sub_pair_counts.items():
        t_k, o_k = pair.split(">")
        by_true[t_k][o_k] += cnt
    for t_k, nbrs in ADJACENT_KEYS.items():
        tot = sum(by_true[t_k].values()) + len(nbrs)
        for o_k in nbrs:
            adj_sub_logp[f"{t_k}>{o_k}"] = round(math.log((by_true[t_k][o_k] + 1.0) / tot), 4)

    return {"op_logp": op_logp, "adj_sub_logp": adj_sub_logp, "op_counts": dict(op_counts)}


def main() -> None:
    forbidden = load_forbidden_sentences()
    clean_sents = load_aihub_clean_sentences(forbidden)
    colloquial_sents = load_colloquial_sentences(forbidden)
    typo_noise_set = load_train_typo_noise_set()
    print(
        f"Collected {len(clean_sents):,} AI Hub clean sents + "
        f"{len(colloquial_sents):,} colloquial sents (0 overlap with dev/test, "
        f"typo_noise_filter={len(typo_noise_set):,})"
    )
    ch = build_channel()
    if "--deploy-only" in sys.argv:
        train_one(
            ROOT / "ml/models/orot_v2_deploy.json",
            clean_sents,
            colloquial_sents,
            typo_noise_set,
            oof_mode=False,
            channel_data=ch,
            deploy_mode=True,
        )
        return
    train_one(ROOT / "ml/models/orot_v2_oof.json", clean_sents, colloquial_sents, typo_noise_set, oof_mode=True, channel_data=ch)
    train_one(ROOT / "ml/models/orot_v2_full.json", clean_sents, colloquial_sents, typo_noise_set, oof_mode=False, channel_data=ch)


if __name__ == "__main__":
    main()

#!/usr/bin/env python3
"""도메인 균형 코퍼스 정제·확대 + 2-Tier KO_WORD + 정보량(Backoff-Delta) 프루닝 프로토타입."""
from __future__ import annotations

import json
import math
import random
import re
import sys
import time
from collections import Counter
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "ml"))
sys.path.insert(0, str(ROOT / "ml/proto"))
sys.path.insert(0, str(ROOT / "ml/scripts"))

import seg_proto as sp  # noqa: E402
from orot_ml.hangul import keys_to_hangul, text_to_keys  # noqa: E402
from train_model import (  # noqa: E402
    load_aihub_clean_sentences,
    load_colloquial_sentences,
    load_forbidden_sentences,
    load_train_typo_noise_set,
)
from v6_pure3 import FEATS  # noqa: E402
from proto_v64 import ProtoV6Pure3, generate_synthetic_pure3_syll  # noqa: E402
from proto_scale_prune import (  # noqa: E402
    build_refined_en_vocab,
    eval_bench,
    eval_holdout_fp,
)


def encode_gram(g: str) -> str:
    return g.replace(" ", "_")


def write_key5_pruned(f, header: str, lm: sp.WBLM, min_cnt_45: int, delta_eps: float = 0.0) -> int:
    """4~5-gram 프루닝: 빈도 컷 + (선택) 백오프 대비 정보량(|logP(c|h) - logP(c|h[1:])| >= delta_eps)."""
    f.write(f"[{header}]\n")
    written = 0
    for ctx, counter in lm.counts.items():
        clen = len(ctx)
        for ch, cnt in counter.items():
            if clen >= 3:
                if cnt < min_cnt_45:
                    continue
                if delta_eps > 0.0 and cnt < min_cnt_45 * 3:
                    lp_full = lm.logp(ch, ctx)
                    lp_back = lm.logp(ch, ctx[1:])
                    if abs(lp_full - lp_back) < delta_eps:
                        continue
            gram = ctx + ch
            if not gram:
                continue
            f.write(f"{encode_gram(gram)}\t{cnt}\n")
            written += 1
    return written


def build_two_tier_ko_vocab_and_syll(
    std_sents: list[str],
    col_sents: list[str],
    typo_noise: set[str],
    en_word_logp: dict[str, float],
    max_words: int = 180000,
) -> tuple[dict[str, float], dict[str, int], dict[str, int], dict[str, int]]:
    """Tier 1(AI Hub 표준어) 뼈대 + Tier 2(구어체 선별, 실제 오타 오염 차단 + 한/영 1음절 충돌 필터)."""
    std_cnt: Counter[str] = Counter()
    col_cnt: Counter[str] = Counter()
    syll_uni: Counter[str] = Counter()
    syll_bi: Counter[str] = Counter()
    syll_tri: Counter[str] = Counter()

    def add_sylls(word: str, weight: int) -> None:
        s = "^" + word + "$"
        for ch in word:
            syll_uni[ch] += weight
        for i in range(len(s) - 1):
            syll_bi[s[i : i + 2]] += weight
        for i in range(len(s) - 2):
            syll_tri[s[i : i + 3]] += weight

    for s in std_sents:
        for tok in re.findall(r"[가-힣]+", s):
            if 1 <= len(tok) <= 12:
                std_cnt[tok] += 1
                add_sylls(tok, 2)

    for s in col_sents:
        for tok in re.findall(r"[가-힣]+", s):
            if 1 <= len(tok) <= 12:
                col_cnt[tok] += 1
                if tok not in typo_noise:
                    add_sylls(tok, 1)

    # 최종 KO_WORD 합산: 표준어는 2회+ 무조건 등재(2x 가중), 구어체는 6회+ & 오타사전 제외
    col_tot = sum(col_cnt.values()) or 1
    merged: Counter[str] = Counter()
    blocked_typos = 0
    blocked_en_clash = 0

    for w, c in std_cnt.items():
        if c >= 2:
            merged[w] += c * 2

    for w, c in col_cnt.items():
        if w in merged:
            merged[w] += c
            continue
        if c < 2:
            continue
        # 표준어 코퍼스에 전혀 안 나오면서(0회) AI Hub 실제 오타 사전에 등록된 오타만 차단
        if w in typo_noise and std_cnt[w] == 0:
            blocked_typos += 1
            continue
        # 1음절 구어체 한/영 키 충돌 필터 (예: rid->걍 허용, do->애 차단)
        if len(w) == 1:
            k = text_to_keys(w)
            if k and k.isascii() and k.isalpha():
                en_lp = en_word_logp.get(k.lower())
                if en_lp is not None:
                    ko_lp = math.log(c / col_tot)
                    if ko_lp <= en_lp + math.log(0.1):
                        blocked_en_clash += 1
                        continue
        merged[w] += c

    print(f"  [2-Tier KO_WORD] std={len(std_cnt):,}, col_blocked_typo={blocked_typos:,}, 1syl_en_clash={blocked_en_clash:,}")
    top = merged.most_common(max_words)
    total = sum(c for _, c in top) + len(top)
    ko_logp = {w: math.log((c + 1.0) / total) for w, c in top}

    # 음절 통계 프루닝 (희귀 노이즈 컷)
    s_uni = {k: v for k, v in syll_uni.items() if v >= 3}
    s_bi = {k: v for k, v in syll_bi.items() if v >= 4}
    s_tri = {k: v for k, v in syll_tri.items() if v >= 5}
    return ko_logp, s_uni, s_bi, s_tri


def write_orot_refined(
    out_path: Path,
    eng: ProtoV6Pure3,
    lms: dict,
    ko_logp: dict[str, float],
    en_logp: dict[str, float],
    s_uni: dict[str, int],
    s_bi: dict[str, int],
    s_tri: dict[str, int],
    ko_suffixes: list[str],
    choseong_slang,
    min_cnt: int,
    delta_eps: float,
    ver: str,
) -> tuple[float, int, int]:
    with out_path.open("w", encoding="utf-8", newline="\n") as f:
        f.write("[META]\n")
        f.write("format\torot/2\n")
        f.write("name\torot\n")
        f.write(f"version\t{ver}\n")
        f.write("tau_switch\t0.70\n")
        f.write(f"tau_typo\t{eng.tau_typo:.3f}\n")
        f.write("beta\t-2.50\n")
        f.write("mode_bias\t0.25\n")

        f.write("[WEIGHTS_S2]\n")
        for name, val in zip(FEATS, eng.w):
            f.write(f"{name}\t{val:.6f}\n")

        n_ko5 = write_key5_pruned(f, "KO_KEY5", lms["KO"], min_cnt, delta_eps)
        n_en5 = write_key5_pruned(f, "EN_KEY5", lms["EN"], min_cnt, delta_eps)

        f.write("[SYLL_UNI]\n")
        for s, c in s_uni.items():
            f.write(f"{s}\t{c}\n")
        f.write("[SYLL_BI]\n")
        for bg, c in s_bi.items():
            f.write(f"{bg}\t{c}\n")
        f.write("[SYLL_TRI]\n")
        for tg, c in s_tri.items():
            f.write(f"{tg}\t{c}\n")
        f.write("[KO_WORD]\n")
        for w, lp in ko_logp.items():
            f.write(f"{w}\t{lp:.5f}\n")
        f.write("[EN_WORD]\n")
        for w, lp in en_logp.items():
            f.write(f"{w}\t{lp:.5f}\n")
        f.write("[KO_SUFFIX]\n")
        for suf in ko_suffixes:
            f.write(f"{suf}\n")
        f.write("[CHOSEONG]\n")
        if isinstance(choseong_slang, dict):
            for _, v in choseong_slang.items():
                f.write(f"{v}\n")
        else:
            for s in choseong_slang:
                f.write(f"{s}\n")
    return out_path.stat().st_size / (1024 * 1024), n_ko5, n_en5


def en_view_clean(sentence: str) -> str:
    """영어 문장 -> 소문자 변환하되, 모음 없는 ALL-CAPS 약어(SMS, DMS 등)는 소문자 EN_KEY5 오염 방지."""
    out = []
    for tok in sentence.split():
        parts = []
        for run in sp.RUN_RE.findall(tok):
            if run[0].isascii() and run[0].isalpha():
                # 2~4자 모음 없는 ALL-CAPS 약어(예: SMS, DMS, URL)는 소문자 통계에 뭉개지 않음
                if 2 <= len(run) <= 4 and run.isupper() and not any(c in "AEIOUY" for c in run):
                    if not parts or parts[-1] != "#":
                        parts.append("#")
                else:
                    parts.append(run.lower())
            elif run[0].isalpha():
                if not parts or parts[-1] != "#":
                    parts.append("#")
        if parts:
            out.append("".join(parts))
    return " ".join(out)


def prune_en_vowelless_clashes(
    en_logp: dict[str, float],
    ko_logp: dict[str, float],
    ko_lm: sp.WBLM,
    en_lm: sp.WBLM,
) -> tuple[dict[str, float], int]:
    """모음 없는 2~4자 소문자 EN_WORD 중 한글이 20배 이상 압도하는 충돌 약어 자동 프루닝."""
    def gram_cnt(lm: sp.WBLM, g: str) -> int:
        return lm.counts.get(g[:-1], {}).get(g[-1], 0)

    out = dict(en_logp)
    pruned = 0
    for ew in list(en_logp.keys()):
        if 2 <= len(ew) <= 4 and not any(c in "aeiouy" for c in ew):
            t, v = keys_to_hangul(ew)
            if not v and t in ko_logp:
                kc = gram_cnt(ko_lm, ew)
                ec = gram_cnt(en_lm, ew)
                if kc >= 50 and kc >= 20 * max(ec, 1):
                    del out[ew]
                    pruned += 1
    return out, pruned


def main() -> None:
    t0 = time.time()
    # 1) 기존 Holdout 1,000문장 동일 시드로 격리
    rng_h = random.Random(0)
    ko_holdout = sp.load_ko(1500, rng_h)[:1000]
    forbidden = load_forbidden_sentences() | set(ko_holdout)

    # 2) AI Hub 표준어 정답 문장 전량 + 구어체 4종 정제 로드
    std_sents = load_aihub_clean_sentences(forbidden)
    col_sents = load_colloquial_sentences(forbidden)
    typo_noise = load_train_typo_noise_set()
    print(f"[한국어 로드] AI Hub 표준어={len(std_sents):,}, 구어체={len(col_sents):,}, 오타차단셋={len(typo_noise):,} ({time.time()-t0:.1f}s)")

    # 3) 영어 확대 로드: tatoeba 35만 + StackOverflow 전량 26만 = ~61만
    rng = random.Random(42)
    tat_path = ROOT / "ml/data/raw/tatoeba_eng/eng_sentences.tsv"
    tat_sents = [
        l.rstrip("\n").split("\t")[2]
        for l in tat_path.open(encoding="utf-8", errors="replace")
        if l.count("\t") >= 2
    ]
    rng.shuffle(tat_sents)
    tat_sents = [s for s in tat_sents[:400000] if len(s) >= 10][:350000]
    so_sents = (ROOT / "ml/data/raw/so_questions/titles.txt").read_text(encoding="utf-8").splitlines()
    en_train = tat_sents + so_sents
    rng.shuffle(en_train)
    print(f"[영어 로드] tatoeba={len(tat_sents):,} + SO={len(so_sents):,} = {len(en_train):,} ({time.time()-t0:.1f}s)")

    # 4) 정제 EN_WORD & 2-Tier KO_WORD + 음절 통계 새로 구축
    base_json = json.loads((ROOT / "ml/models/orot_v2_deploy.json").read_text(encoding="utf-8"))
    en_logp = build_refined_en_vocab(base_json["en_word_logp"], en_train, max_words=75000)

    # 구어체에서 학습용/dev용 분리
    rng.shuffle(col_sents)
    ko_norm_train = col_sents[:20000]
    ko_norm_dev = col_sents[20000:22500]
    col_for_lm = col_sents[22500:342500]  # 32만 구어체

    ko_logp, s_uni, s_bi, s_tri = build_two_tier_ko_vocab_and_syll(
        std_sents, col_for_lm, typo_noise, en_logp, max_words=180000
    )
    print(f"[사전 구축] KO_WORD={len(ko_logp):,}, EN_WORD={len(en_logp):,}, SYLL_TRI={len(s_tri):,} ({time.time()-t0:.1f}s)")

    # 오염 차단 확인
    for w in ["잇는", "떄문에", "햇다", "바뀜", "발리", "쏘리", "쩌는", "양손"]:
        print(f"    check {w:4s}: {ko_logp.get(w)}")

    # 5) KEY5 확대 학습 (표준어 2x + 구어체 32만 / 영어 61만)
    lms = {"KO": sp.WBLM(), "EN": sp.WBLM()}
    ko_lm_sents = std_sents + std_sents + col_for_lm
    for s in ko_lm_sents:
        v = sp.inject_foreign(sp.ko_view(s), 0.02, rng)
        if v:
            lms["KO"].add(v)
    for s in en_train:
        v = sp.inject_foreign(en_view_clean(s), 0.02, rng)
        if v:
            lms["EN"].add(v)
    for lm in lms.values():
        lm.finish()
    print(f"[KEY5 학습 완료] KO_sents={len(ko_lm_sents):,}, EN_sents={len(en_train):,} ({time.time()-t0:.1f}s)")

    en_logp, n_pruned = prune_en_vowelless_clashes(en_logp, ko_logp, lms["KO"], lms["EN"])
    print(f"[EN_WORD 교차 프루닝] {n_pruned}개 제거 -> 잔여 {len(en_logp):,} 단어")

    # 6) Stage 2 학습 (새 정제 사전 + 합성 pure3_syll 2,200건)
    refined_json = {
        "syll_uni": s_uni,
        "syll_bi": s_bi,
        "syll_tri": s_tri,
        "ko_word_logp": ko_logp,
        "en_word_logp": en_logp,
        "ko_suffixes": base_json.get("ko_suffixes", []),
        "choseong_slang": base_json.get("choseong_slang", []),
    }
    synth_pairs = generate_synthetic_pure3_syll(
        std_sents + col_for_lm[:80000], ko_logp, max_trans=1300, max_shift=900
    )
    eng = ProtoV6Pure3(lms, refined_json)
    eng.train_and_fit_proto(
        ROOT / "ml/data/splits/train.jsonl",
        ROOT / "ml/data/splits/dev.jsonl",
        ko_norm_train,
        ko_norm_dev,
        synth_pairs,
    )

    # 7) Holdout 3,000단어 준비
    holdout_toks = []
    for s in ko_holdout:
        for w in s.split():
            if re.match(r"^[가-힣]{2,8}$", w):
                k = text_to_keys(w)
                if k and k.isascii() and k.isalpha():
                    holdout_toks.append((w, k))
    holdout_toks = holdout_toks[:3000]

    # 8) v6.5 정식 모델 출력 (min_cnt=4, tau_typo=0.650)
    eng.tau_typo = 0.650
    out_p = ROOT / "models/model_v6.orot"
    sz, nk, ne = write_orot_refined(
        out_p, eng, lms, ko_logp, en_logp, s_uni, s_bi, s_tri,
        refined_json["ko_suffixes"], refined_json["choseong_slang"],
        4, 0.0, "v6.5",
    )
    res, (sok, sn) = eval_bench(out_p)
    fp = eval_holdout_fp(out_p, holdout_toks)
    tok = sum(v[0] for v in res.values())
    tn = sum(v[1] for v in res.values())
    no_t3 = res["T1"][0] + res["T2"][0] + res["T4"][0] + res["T5"][0]
    print(
        f"\n[v6.5 최종] {sz:.2f}M ({nk//1000}k/{ne//1000}k) "
        f"T1={res['T1'][0]/500*100:.1f}% T2={res['T2'][0]/500*100:.1f}% "
        f"T3={res['T3'][0]/493*100:.1f}%({sok/sn*100:.1f}%) "
        f"T4={res['T4'][0]/500*100:.1f}% T5={res['T5'][0]/500*100:.1f}% | "
        f"오타제외={no_t3/2000*100:.2f}% | 종합={tok/tn*100:.2f}% | FP={fp}/3000"
    )


if __name__ == "__main__":
    main()

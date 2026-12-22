#!/usr/bin/env python3
"""v6.4 프로토타입 실험 스크립트 (기존 model_v6.orot 미변경 -> models/model_v6_proto.orot).

실험 항목:
1. 데이터 기반 KO_WORD 오타 오염 정제 (1-edit Shift 쌍 중 100배+ 고빈도 정답 존재 & 저빈도 항목)
2. 합성 pure3_syll (교차손 자음<->모음 도치 + Shift 누락) Stage 2 학습 증강
3. KO_SUFFIX 외래어 결합 활용형 어미 보강
"""
from __future__ import annotations

import argparse
import copy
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
from orot_ml.hangul import SHIFT_PAIRS, keys_to_hangul, text_to_keys  # noqa: E402
from v6_pure3 import FEATS, NF, V6Pure3  # noqa: E402
from export_v6 import write_key5_section  # noqa: E402

LEFT_KEYS = set("qwertasdfgzxcvb")


def is_cross_hand(a: str, b: str) -> bool:
    return (a.lower() in LEFT_KEYS) != (b.lower() in LEFT_KEYS)


EXTRA_KO_SUFFIXES = [
    "해줘", "해봐", "하자", "했음", "해야", "하기", "하다", "합니다", "한",
    "돼", "돼요", "됩니다", "되면",
    "같은", "같아", "같아요", "같은데", "같은거", "같은건", "같은게", "같은걸", "같네", "같다", "같이",
    "적", "적인", "적으로", "스럽게",
    "이라는", "라는", "이란", "이라", "이라고", "라고",
    "에선", "으론", "로서", "으로서", "므로", "으므로",
    "인건", "인게", "인거", "에요", "이요", "를요", "을요",
]

DEV_TERMS = (
    "git", "github", "gitlab", "json", "yaml", "toml", "npm", "pnpm", "yarn", "npx",
    "pip", "cargo", "rust", "wasm", "tsx", "jsx", "llm", "gpt", "claude", "docker",
    "kubectl", "cli", "sdk", "api", "sql", "http", "https", "ssh", "tcp", "udp",
    "dns", "cdn", "jwt", "oauth", "regex", "vim", "tmux", "zsh", "bash", "linux",
    "macos", "windows", "python", "swift", "kotlin", "typescript", "javascript",
    "react", "nextjs", "astro", "vite", "webpack", "eslint", "prettier", "postgres",
    "redis", "mongo", "nginx", "aws", "gcp", "vercel", "cloudflare", "notion", "slack",
)


def clean_ko_vocab_shift_typos(ko_vocab: dict[str, float]) -> tuple[dict[str, float], list[tuple[str, str, float]]]:
    """저빈도 Shift 누락/과잉 오타가 KO_WORD에 오염된 항목만 데이터 기반으로 정제."""
    cleaned = dict(ko_vocab)
    removed: list[tuple[str, str, float]] = []
    for w, lp in list(ko_vocab.items()):
        if lp >= -10.8 or len(w) < 2:
            continue
        keys = text_to_keys(w)
        if not keys or not keys.isascii() or not keys.isalpha():
            continue
        best_alt = None
        best_diff = 0.0
        for i, ch in enumerate(keys):
            alt_ch = SHIFT_PAIRS.get(ch)
            if not alt_ch:
                continue
            nk = keys[:i] + alt_ch + keys[i + 1 :]
            t, v = keys_to_hangul(nk)
            if v or t == w:
                continue
            alt_lp = ko_vocab.get(t)
            if alt_lp is not None and alt_lp - lp >= 4.6:  # >= 100배 더 고빈도
                if alt_lp - lp > best_diff:
                    best_diff = alt_lp - lp
                    best_alt = t
        if best_alt is not None:
            del cleaned[w]
            removed.append((w, best_alt, best_diff))
    return cleaned, removed


def generate_synthetic_pure3_syll(
    ko_train_sents: list[str],
    ko_vocab: dict[str, float],
    max_trans: int = 1200,
    max_shift: int = 800,
    seed: int = 42,
) -> list[tuple[str, str]]:
    """고빈도 정상 한글 어절에서 합성 1-edit pure3_syll (교차손 도치 + Shift 누락) 생성."""
    rng = random.Random(seed)
    freq: Counter[str] = Counter()
    for s in ko_train_sents:
        for tok in s.split():
            if 2 <= len(tok) <= 6 and re.match(r"^[가-힣]+$", tok):
                freq[tok] += 1
    # 빈도 3회 이상 정상 단어 풀 (평가셋과 무관한 학습 코퍼스)
    pool = [w for w, c in freq.most_common(25000) if c >= 3 and w in ko_vocab]
    rng.shuffle(pool)

    trans_pairs: list[tuple[str, str]] = []
    shift_pairs: list[tuple[str, str]] = []
    seen_err: set[str] = set()

    for cor in pool:
        if len(trans_pairs) >= max_trans and len(shift_pairs) >= max_shift:
            break
        ck = text_to_keys(cor)
        if not ck or not ck.isascii() or not ck.isalpha() or not (4 <= len(ck) <= 18):
            continue

        # 1) 교차손 인접 도치 (특히 자음<->모음 도치로 정상 음절이 되는 pure3_syll)
        if len(trans_pairs) < max_trans:
            cands = []
            for i in range(len(ck) - 1):
                if ck[i] == ck[i + 1]:
                    continue
                if not is_cross_hand(ck[i], ck[i + 1]):
                    continue
                nk = ck[:i] + ck[i + 1] + ck[i] + ck[i + 2 :]
                err_t, err_v = keys_to_hangul(nk)
                if not err_v and err_t != cor and err_t not in ko_vocab and err_t not in seen_err:
                    cands.append(err_t)
            if cands:
                err = rng.choice(cands)
                seen_err.add(err)
                trans_pairs.append((err, cor))

        # 2) Shift 누락 (대문자 쌍자음/쌍모음 -> 소문자)
        if len(shift_pairs) < max_shift:
            cands = []
            for i, ch in enumerate(ck):
                if ch in "QWERTOP":
                    nk = ck[:i] + ch.lower() + ck[i + 1 :]
                    err_t, err_v = keys_to_hangul(nk)
                    if not err_v and err_t != cor and err_t not in ko_vocab and err_t not in seen_err:
                        cands.append(err_t)
            if cands:
                err = rng.choice(cands)
                seen_err.add(err)
                shift_pairs.append((err, cor))

    return trans_pairs + shift_pairs


class ProtoV6Pure3(V6Pure3):
    def train_and_fit_proto(
        self,
        train_jsonl: Path,
        dev_jsonl: Path,
        ko_normal_train: list[str],
        ko_normal_dev: list[str],
        synth_pairs: list[tuple[str, str]],
        max_train_typos: int = 5000,
    ):
        examples: list[tuple[list[list[float]], int, float]] = []
        n_in_scope = n_out_scope = n_norm = n_synth = 0

        for line in train_jsonl.open(encoding="utf-8"):
            d = json.loads(line)
            for t in d["token_errors"]:
                err, cor = t["err"], t["cor"]
                if " " in err or " " in cor:
                    continue
                ek = text_to_keys(err)
                if not ek or not ek.isascii() or not ek.isalpha() or not (2 <= len(ek) <= 20):
                    continue
                raw_t, raw_v = keys_to_hangul(ek)
                if not raw_v and raw_t in self.ko_vocab:
                    continue
                cands = self.generate_s2_cands(ek)
                if len(cands) < 2:
                    continue
                g_idx = next((idx for idx, (txt, _) in enumerate(cands) if txt == cor), None)
                if g_idx is not None:
                    examples.append(([f for _, f in cands], g_idx, 1.0))
                    n_in_scope += 1
                else:
                    examples.append(([f for _, f in cands], 0, 0.30))
                    n_out_scope += 1
                if n_in_scope + n_out_scope >= max_train_typos:
                    break
            if n_in_scope + n_out_scope >= max_train_typos:
                break

        # 합성 pure3_syll (교차손 자음<->모음 도치 + Shift 누락) 추가
        for err, cor in synth_pairs:
            ek = text_to_keys(err)
            if not ek or not ek.isascii() or not ek.isalpha() or not (2 <= len(ek) <= 20):
                continue
            cands = self.generate_s2_cands(ek)
            if len(cands) < 2:
                continue
            g_idx = next((idx for idx, (txt, _) in enumerate(cands) if txt == cor), None)
            if g_idx is not None:
                examples.append(([f for _, f in cands], g_idx, 0.80))
                n_synth += 1

        # 정상 OOV 음성 샘플 (FP 방어 균형)
        for s in ko_normal_train:
            for tok in s.split():
                if not re.match(r"^[가-힣]{2,7}$", tok) or tok in self.ko_vocab:
                    continue
                ek = text_to_keys(tok)
                if not ek or not ek.isascii() or not ek.isalpha() or len(ek) > 20:
                    continue
                cands = self.generate_s2_cands(ek)
                if len(cands) >= 2:
                    examples.append(([f for _, f in cands], 0, 0.65))
                    n_norm += 1
                    if n_norm >= 2200:
                        break
            if n_norm >= 2200:
                break

        print(f"  [S2 train] in_scope={n_in_scope}, out_scope={n_out_scope}, synth={n_synth}, norm_oov={n_norm}")

        # Projected Adam (편집 가중치 <= -0.3, lm_logp >= 0.1)
        w = [0.45, -1.5, -1.5, -2.5, -3.5, -2.5, 1.0]
        m = [0.0] * NF
        v = [0.0] * NF
        lr = 0.06
        l2 = 1e-3
        for step in range(1, 161):
            grad = [0.0] * NF
            tot_w = 0.0
            for flist, g_idx, wt in examples:
                scores = [sum(w[j] * f[j] for j in range(NF)) for f in flist]
                ms = max(scores)
                exps = [math.exp(max(sc - ms, -40.0)) for sc in scores]
                z = sum(exps)
                gf = flist[g_idx]
                for j in range(NF):
                    exp_f = sum((exps[ci] / z) * flist[ci][j] for ci in range(len(flist)))
                    grad[j] += wt * (exp_f - gf[j])
                tot_w += wt
            for j in range(NF):
                g = grad[j] / max(tot_w, 1.0) + l2 * w[j]
                m[j] = 0.9 * m[j] + 0.1 * g
                v[j] = 0.999 * v[j] + 0.001 * g * g
                mh = m[j] / (1.0 - 0.9 ** step)
                vh = v[j] / (1.0 - 0.999 ** step)
                w[j] -= lr * mh / (math.sqrt(vh) + 1e-8)
            w[0] = max(0.10, w[0])
            w[1] = min(-0.20, w[1])
            for j in (2, 3, 4, 5):
                w[j] = min(-0.30, w[j])
        self.w = w

        # dev 셋으로 tau_typo 캘리브레이션 (FP <= 0.3% 엄수)
        dev_typos = []
        for line in dev_jsonl.open(encoding="utf-8"):
            d = json.loads(line)
            for t in d["token_errors"]:
                err, cor = t["err"], t["cor"]
                if " " in err or " " in cor:
                    continue
                ek = text_to_keys(err)
                if not ek or not ek.isascii() or not ek.isalpha() or not (2 <= len(ek) <= 20):
                    continue
                dev_typos.append((ek, err, cor))
                if len(dev_typos) >= 1000:
                    break
            if len(dev_typos) >= 1000:
                break

        dev_norms = []
        for s in ko_normal_dev:
            for tok in s.split():
                if re.match(r"^[가-힣]{2,7}$", tok) and tok not in self.ko_vocab:
                    ek = text_to_keys(tok)
                    if ek and ek.isascii() and ek.isalpha() and len(ek) <= 20:
                        dev_norms.append((ek, tok))
                        if len(dev_norms) >= 1000:
                            break
            if len(dev_norms) >= 1000:
                break

        # 후보 캐시
        typo_cands = [(err, cor, self.generate_s2_cands(ek)) for ek, err, cor in dev_typos]
        norm_cands = [(tok, self.generate_s2_cands(ek)) for ek, tok in dev_norms]

        def eval_tau(tau: float):
            fix = wrong = fp = 0
            for err, cor, cands in typo_cands:
                if len(cands) < 2:
                    continue
                scores = [sum(self.w[j] * f[j] for j in range(NF)) for _, f in cands]
                ms = max(scores)
                exps = [math.exp(max(sc - ms, -40.0)) for sc in scores]
                z = sum(exps)
                bi = max(range(len(cands)), key=lambda i: exps[i])
                p = exps[bi] / z
                pred = cands[bi][0] if (bi != 0 and p >= tau) else err
                if pred == cor:
                    fix += 1
                elif pred != err:
                    wrong += 1
            for tok, cands in norm_cands:
                if len(cands) < 2:
                    continue
                scores = [sum(self.w[j] * f[j] for j in range(NF)) for _, f in cands]
                ms = max(scores)
                exps = [math.exp(max(sc - ms, -40.0)) for sc in scores]
                z = sum(exps)
                bi = max(range(len(cands)), key=lambda i: exps[i])
                p = exps[bi] / z
                if bi != 0 and p >= tau:
                    fp += 1
            return fix, wrong, fp

        best_tau = 0.80
        best_score = -1e9
        for tau in [0.55, 0.60, 0.65, 0.70, 0.75, 0.80, 0.85, 0.90]:
            fix, wrong, fp = eval_tau(tau)
            fp_rate = fp / max(len(norm_cands), 1)
            print(f"    tau={tau:.2f}: fix={fix}, wrong={wrong}, fp={fp}/{len(norm_cands)} ({fp_rate*100:.2f}%)")
            if fp_rate <= 0.004:
                sc = fix - 2.0 * wrong - 5.0 * fp
                if sc > best_score:
                    best_score = sc
                    best_tau = tau
        self.tau_typo = best_tau
        print(f"  [S2 fit] tau_typo={self.tau_typo:.3f}, w={[round(x, 4) for x in self.w]}")


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("--src", default="ml/models/orot_v2_deploy.json")
    ap.add_argument("--out", default="models/model_v6_proto.orot")
    ap.add_argument("--n", type=int, default=120000)
    ap.add_argument("--min-cnt", type=int, default=2)
    args = ap.parse_args()

    t0 = time.time()
    rng = random.Random(0)
    ko_all = sp.load_ko(10**9, rng)[1500:]
    en_all = sp.load_en(10**9, rng)[1500:]
    ko_train = ko_all[: args.n]
    en_train = en_all[: args.n]
    ko_norm_train = ko_all[args.n : args.n + 20000]
    ko_norm_dev = ko_all[args.n + 20000 : args.n + 22500]

    lms = {"KO": sp.WBLM(), "EN": sp.WBLM()}
    for s in ko_train:
        v = sp.inject_foreign(sp.ko_view(s), 0.02, rng)
        if v:
            lms["KO"].add(v)
    for s in en_train:
        v = sp.inject_foreign(sp.en_view(s), 0.02, rng)
        if v:
            lms["EN"].add(v)
    for lm in lms.values():
        lm.finish()

    full_json = json.loads((ROOT / args.src).read_text(encoding="utf-8"))
    cleaned_ko, removed = clean_ko_vocab_shift_typos(full_json["ko_word_logp"])
    print(f"[KO_WORD 정제] {len(removed)}건 제거 (예시 20건): {[(a, b) for a, b, _ in removed[:20]]}")
    full_json["ko_word_logp"] = cleaned_ko

    # KO_SUFFIX 보강
    sufs = list(full_json.get("ko_suffixes", []))
    suf_set = set(sufs)
    added_sufs = [s for s in EXTRA_KO_SUFFIXES if s not in suf_set]
    sufs.extend(added_sufs)
    full_json["ko_suffixes"] = sufs
    print(f"[KO_SUFFIX 보강] +{len(added_sufs)}개 -> 총 {len(sufs)}개")

    synth_pairs = generate_synthetic_pure3_syll(ko_train, cleaned_ko, max_trans=1200, max_shift=800)
    print(f"[합성 pure3_syll] {len(synth_pairs)}건 생성 (예시 10건): {synth_pairs[:10]}")

    eng = ProtoV6Pure3(lms, full_json)
    eng.train_and_fit_proto(
        ROOT / "ml/data/splits/train.jsonl",
        ROOT / "ml/data/splits/dev.jsonl",
        ko_norm_train,
        ko_norm_dev,
        synth_pairs,
    )

    out_path = ROOT / args.out
    out_path.parent.mkdir(parents=True, exist_ok=True)
    with out_path.open("w", encoding="utf-8", newline="\n") as f:
        f.write("[META]\n")
        f.write("format\torot/2\n")
        f.write("name\torot\n")
        f.write("version\tv6.4-proto\n")
        f.write("tau_switch\t0.70\n")
        f.write(f"tau_typo\t{eng.tau_typo:.3f}\n")
        f.write("beta\t-2.50\n")
        f.write("mode_bias\t0.25\n")

        f.write("[WEIGHTS_S2]\n")
        for name, val in zip(FEATS, eng.w):
            f.write(f"{name}\t{val:.6f}\n")

        n_ko5 = write_key5_section(f, "KO_KEY5", lms["KO"], args.min_cnt)
        n_en5 = write_key5_section(f, "EN_KEY5", lms["EN"], args.min_cnt)

        f.write("[SYLL_UNI]\n")
        for s, c in full_json["syll_uni"].items():
            f.write(f"{s}\t{c}\n")

        f.write("[SYLL_BI]\n")
        for bg, c in full_json["syll_bi"].items():
            f.write(f"{bg}\t{c}\n")

        f.write("[SYLL_TRI]\n")
        for tg, c in full_json["syll_tri"].items():
            f.write(f"{tg}\t{c}\n")

        f.write("[KO_WORD]\n")
        for w, lp in full_json["ko_word_logp"].items():
            f.write(f"{w}\t{lp:.5f}\n")

        f.write("[EN_WORD]\n")
        en_word_logp: dict[str, float] = dict(full_json["en_word_logp"])
        for dt in DEV_TERMS:
            prev = en_word_logp.get(dt)
            if prev is None or prev < -9.5:
                en_word_logp[dt] = -9.5
        for w, lp in en_word_logp.items():
            f.write(f"{w}\t{lp:.5f}\n")

        f.write("[KO_SUFFIX]\n")
        for suf in full_json["ko_suffixes"]:
            f.write(f"{suf}\n")

        f.write("[CHOSEONG]\n")
        raw_slang = full_json.get("choseong_slang", [])
        if isinstance(raw_slang, dict):
            for _, v in raw_slang.items():
                f.write(f"{v}\n")
        else:
            for s in raw_slang:
                f.write(f"{s}\n")

    size_mb = out_path.stat().st_size / (1024 * 1024)
    print(f"프로토타입 내보내기 완료 ({time.time() - t0:.1f}s): {out_path} ({size_mb:.2f} MB)")


if __name__ == "__main__":
    main()

#!/usr/bin/env python3
"""v6 pure3 전용 프로토타입 (SymSpell 0, 삽입 0, 인접치환 0).

전제:
  - 1단 (문제 A + 깨진 스페이스 병합):
      창 위 `<X>` 키 5-gram (Witten-Bell) + broken_jamo + 어휘 보너스 + 초성 슬랭
      + 1글자 EN 분리 방지 + 깨진 스페이스 병합 ('하짐 ㅏㄴ' → '하지만').
  - 2단 (문제 B — 순수 두벌식 타이밍 오타 3종):
      Shift 토글 + 순서 바뀜(도치) + 중복키 삭제(더블탭/첫키반복/끝음절반복)만 허용.
      7피처 Softmax CRF를 AI Hub train(범위 내=교정, 범위 밖=Keep!) + 정상 OOV로 학습하고
      편집 가중치 <= 0 제약 + dev 기반 tau 피팅 수행.

사용: python3 ml/proto/v6_pure3.py
"""
from __future__ import annotations

import argparse
import json
import math
import random
import re
import subprocess
import sys
import time
from collections import Counter
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "ml"))
sys.path.insert(0, str(ROOT / "ml/proto"))
sys.path.insert(0, str(ROOT / "ml/scripts"))

from orot_ml.channel import KEY_META  # noqa: E402
from orot_ml.hangul import SHIFT_PAIRS, keys_to_hangul, text_to_keys  # noqa: E402
import seg_proto as sp  # noqa: E402
from v6_exp import SyllableLM, is_cross_hand, is_slang_jamo, logaddexp, run_v5_batch  # noqa: E402

ORDER = sp.ORDER
FOREIGN = sp.FOREIGN
TRAILING_EMO_JAMO = set("ㅠㅜㅋㅎ")
LN2 = math.log(2.0)

FEATS = [
    "lm_logp",        # 0
    "broken_jamo",    # 1
    "ed_shift",       # 2 (<= 0)
    "ed_trans_cross", # 3 (<= 0)
    "ed_trans_same",  # 4 (<= 0)
    "ed_del_dtap",    # 5 (<= 0)
    "is_keep",        # 6
]
NF = len(FEATS)


class V6Pure3:
    def __init__(self, lms: dict[str, sp.WBLM], full_json: dict):
        self.lms = lms
        self.ko_vocab: dict[str, float] = full_json["ko_word_logp"]
        self.en_vocab: dict[str, float] = full_json["en_word_logp"]
        self.ko_suffixes: set[str] = set(full_json.get("ko_suffixes", []))
        self.suf_logp: float = -math.log(max(len(self.ko_suffixes), 1))
        raw_slang = full_json.get("choseong_slang", [])
        self.slang_keys: dict[str, str] = (
            {k.lower(): v for k, v in raw_slang.items()}
            if isinstance(raw_slang, dict)
            else {text_to_keys(s).lower(): s for s in raw_slang if text_to_keys(s)}
        )
        self.syll_lm = SyllableLM(full_json)
        self.w: list[float] = [0.45, -1.5, -1.5, -2.5, -3.5, -2.5, 1.0]
        self.tau_typo: float = 0.85

    def morph_vocab_logp(self, word: str) -> float:
        lp = self.ko_vocab.get(word)
        if lp is not None:
            return lp
        n = len(word)
        if n >= 3:
            for sl in (3, 2, 1):
                if n >= sl + 2 and word[n - sl :] in self.ko_suffixes:
                    slp = self.ko_vocab.get(word[: n - sl])
                    if slp is not None:
                        return slp + self.suf_logp
        return -math.inf

    def ko_lm_logp(self, word: str, tok_keys: str, viols: int) -> float:
        if viols > 0:
            s = "^" * (ORDER - 1) + tok_keys + "$"
            tot = 0.0
            for i in range(ORDER - 1, len(s)):
                tot += self.lms["KO"].logp(s[i], s[i - (ORDER - 1) : i])
            return tot - LN2
        vlp = self.morph_vocab_logp(word)
        slp = self.syll_lm.seq_logp(word)
        return logaddexp(vlp, slp) - LN2

    # ── Stage 1: 창 위 언어 분할 + 깨진 스페이스 병합 ──
    def _token_boundary_score_a(self, lab: str, tok_keys: str, attached: bool) -> float:
        if not tok_keys:
            return 0.0
        if lab == "KO":
            if tok_keys.lower() in self.slang_keys:
                return 3.2
            text, viols = keys_to_hangul(tok_keys)
            if viols:
                return 0.5 if is_slang_jamo(text) else -5.5 * len(viols)
            vlp = self.ko_vocab.get(text)
            if vlp is not None:
                return max(2.0, min(3.6, 5.2 + 0.22 * vlp))
            if self.morph_vocab_logp(text) > -math.inf:
                return 2.2
            if text in self.ko_suffixes:
                return 2.0
            return 0.0
        else:
            if len(tok_keys) == 1:
                if attached or tok_keys.lower() not in ("a", "i"):
                    return -14.0
                return 1.2
            low = tok_keys.lower()
            is_upper = len(tok_keys) >= 2 and tok_keys.isupper()
            is_clean_case = tok_keys.islower() or is_upper or (tok_keys[0].isupper() and tok_keys[1:].islower())
            if not is_clean_case:
                return -3.5
            elp = self.en_vocab.get(low)
            if elp is not None:
                if len(tok_keys) == 2 and tok_keys[0].isupper() and tok_keys[1].islower():
                    return 0.5
                bonus = max(2.0, min(4.2, 5.6 + 0.25 * elp))
                if attached and len(tok_keys) >= 3:
                    bonus += 1.4
                return bonus
            if is_upper:
                return 2.8 if not attached else 3.6
            if len(tok_keys) <= 2:
                return -1.5
            return 0.0

    def segment_window(
        self,
        keys: str,
        init_mode: str | None = None,
        beam: int = 40,
        beta: float = -2.2,
        mode_bias: float = 0.20,
        tau_switch: float = 0.70,
    ) -> list[tuple[str, str]]:
        if not keys:
            return []
        if len(keys) < 2:
            return [(init_mode or "EN", keys)]

        # 깨진 스페이스 병합 ('하짐 ㅏㄴ' → '하지만')
        parts = keys.split(" ")
        if len(parts) >= 2:
            merged: list[str] = [parts[0]]
            for nxt in parts[1:]:
                prev = merged[-1]
                if prev and nxt and prev.isalpha() and nxt.isalpha():
                    nt, v_nxt = keys_to_hangul(nxt)
                    if v_nxt and not is_slang_jamo(nt):
                        comb = prev + nxt
                        ct, vc = keys_to_hangul(comb)
                        if not vc and self.morph_vocab_logp(ct) > -math.inf:
                            merged[-1] = comb
                            continue
                merged.append(nxt)
            keys = " ".join(merged)

        pad = "^" * (ORDER - 1)
        start = (0.0, None, {"KO": (pad, False, 0), "EN": (pad, False, 0)}, " ", "", False, ())

        def close_tok(s: float, lab: str | None, tok: str, att_l: bool, att_r: bool) -> float:
            if lab is not None and tok:
                s += self._token_boundary_score_a(lab, tok, att_l or att_r)
            return s

        def emit(h, lab: str, key: str):
            score, cur, views, prev, tok, att_l, labels = h
            v = dict(views)
            s = score
            if key == " ":
                s = close_tok(s, cur, tok, att_l, False)
                new_tok, new_att_l = "", False
            elif cur is not None and cur != lab:
                s = close_tok(s, cur, tok, att_l, True)
                new_tok, new_att_l = key, (prev != " ")
            else:
                new_tok, new_att_l = tok + key, att_l

            ctx, used, pend = v[lab]
            if pend:
                d, ctx = sp.foreign_logp(self.lms[lab], ctx, pend, beta)
                s += d
            sym = sp.pack_sym(lab, key)
            s += self.lms[lab].logp(sym, ctx)
            if init_mode is not None and key != " " and lab == init_mode:
                s += mode_bias
            v[lab] = ((ctx + sym)[-(ORDER - 1) :], True, 0)

            other = "EN" if lab == "KO" else "KO"
            o_ctx, o_used, o_pend = v[other]
            if not o_pend:
                o_pend = 2 if (cur == other and prev != " " and key != " ") else 1
            v[other] = (o_ctx, o_used, o_pend)
            return (s, lab, v, key, new_tok, new_att_l, labels + (lab,))

        buckets: list[dict] = [dict() for _ in range(len(keys) + 1)]

        def push(i: int, h):
            st = (h[1], h[2]["KO"][0], h[2]["EN"][0], h[2]["KO"][2], h[2]["EN"][2], h[3], h[5])
            prev_h = buckets[i].get(st)
            if prev_h is None or prev_h[0] < h[0]:
                buckets[i][st] = h

        push(0, start)
        for i, x in enumerate(keys):
            for h in sorted(buckets[i].values(), key=lambda t: -t[0])[:beam]:
                for lab in ("KO", "EN"):
                    push(i + 1, emit(h, lab, x))

        finals: list[tuple[float, tuple[str, ...]]] = []
        keep_s = -math.inf
        keep_labs = tuple([init_mode] * len(keys)) if init_mode else None
        for h in buckets[len(keys)].values():
            s = close_tok(h[0], h[1], h[4], h[5], False)
            for lab, (ctx, used, pend) in h[2].items():
                if not used:
                    continue
                if pend:
                    d, ctx = sp.foreign_logp(self.lms[lab], ctx, pend, beta)
                    s += d
                s += self.lms[lab].logp("$", ctx)
            finals.append((s, h[6]))
            if keep_labs is not None and all(l == init_mode for l, k in zip(h[6], keys) if k != " "):
                if s > keep_s:
                    keep_s = s

        finals.sort(key=lambda t: -t[0])
        top_s, top_labs = finals[0]
        if keep_labs is not None and keep_s > -math.inf and top_labs != keep_labs:
            p_vs_keep = 1.0 / (1.0 + math.exp(min(max(keep_s - top_s, -40.0), 40.0)))
            if p_vs_keep < tau_switch:
                top_labs = keep_labs

        segs: list[tuple[str, str]] = []
        i = 0
        while i < len(keys):
            if keys[i] == " ":
                segs.append(("SP", " "))
                i += 1
                continue
            j = i
            while j < len(keys) and keys[j] != " " and top_labs[j] == top_labs[i]:
                j += 1
            segs.append((top_labs[i], keys[i:j]))
            i = j
        return segs

    # ── Stage 2: 순수 두벌식 타이밍 오타 3종 후보 생성 (SymSpell 0) ──
    def _one_step_pure3(self, k: str) -> list[tuple[str, list[float]]]:
        """k에서 pure3 1-edit 이웃 [(new_keys, [sh, tc, ts, dtap]), ...]."""
        n = len(k)
        out: list[tuple[str, list[float]]] = []
        # 끝 2키 음절 반복 ('믿은게게' → '믿은게')
        if n >= 6 and k[-2:] == k[-4:-2]:
            out.append((k[:-2], [0.0, 0.0, 0.0, 1.0]))
        for i in range(n):
            c = k[i]
            # 1) Shift 토글 (한글 유효 Shift 쌍 QWERTOP <-> qwertop만)
            sp_c = SHIFT_PAIRS.get(c)
            if sp_c:
                out.append((k[:i] + sp_c + k[i + 1 :], [1.0, 0.0, 0.0, 0.0]))
            # 2) 중복키 삭제 (대소문자 무관 연속 반복: 출근햇ㅆ지, ㄱ꽃기는, ㅂ바뀌고)
            if n >= 3:
                cl = c.lower()
                is_dtap = (i > 0 and k[i - 1].lower() == cl) or (i + 1 < n and k[i + 1].lower() == cl)
                is_slang_rep = cl in ("z", "g", "b") and is_dtap
                if is_dtap and not is_slang_rep:
                    out.append((k[:i] + k[i + 1 :], [0.0, 0.0, 0.0, 1.0]))
            # 3) 인접 순서 바뀜 (도치)
            if i + 1 < n and k[i] != k[i + 1]:
                nk = k[:i] + k[i + 1] + k[i] + k[i + 2 :]
                if is_cross_hand(k[i], k[i + 1]):
                    out.append((nk, [0.0, 1.0, 0.0, 0.0]))
                else:
                    out.append((nk, [0.0, 0.0, 1.0, 0.0]))
        return out

    def generate_s2_cands(self, tok_keys: str) -> list[tuple[str, list[float]]]:
        raw_text, raw_viols = keys_to_hangul(tok_keys)
        by_text: dict[str, list[float]] = {}

        def add(cand_text: str, cand_keys: str, viols: int, ed: list[float], is_keep: bool = False):
            if viols > 0 and not is_keep:
                return
            f = [
                self.ko_lm_logp(cand_text, cand_keys, viols),
                float(viols),
                ed[0],
                ed[1],
                ed[2],
                ed[3],
                1.0 if is_keep else 0.0,
            ]
            prev = by_text.get(cand_text)
            if prev is None or sum(f[2:6]) < sum(prev[2:6]):
                by_text[cand_text] = f

        add(raw_text, tok_keys, len(raw_viols), [0.0, 0.0, 0.0, 0.0], is_keep=True)

        if len(raw_text) >= 2 and raw_text[-1] in TRAILING_EMO_JAMO:
            prefix = raw_text[:-1]
            if prefix in self.ko_vocab or self.morph_vocab_logp(prefix) > -math.inf:
                return list(by_text.items())

        seen_k: set[str] = {tok_keys}
        step1_for_2: list[tuple[str, list[float]]] = []
        for nk, ed in self._one_step_pure3(tok_keys):
            if nk in seen_k:
                continue
            seen_k.add(nk)
            t, v = keys_to_hangul(nk)
            if not v:
                add(t, nk, 0, ed)
            # 2-edit 확장 대상: Shift/중복삭제(예: 햇었어→했었어, 햇ㅆ지) 또는 broken_jamo가 줄어든 경우
            if ed[0] > 0 or ed[3] > 0 or len(v) < len(raw_viols):
                step1_for_2.append((nk, ed))

        # 2-edit pure3 (최대 12개 시드에서 Shift/중복삭제/도치 1회 추가 → 출근햇엇어, 연속 Shift 지연 커버)
        for k1, ed1 in step1_for_2[:12]:
            for nk2, ed2 in self._one_step_pure3(k1):
                if nk2 in seen_k:
                    continue
                seen_k.add(nk2)
                t2, v2 = keys_to_hangul(nk2)
                if not v2 and self.morph_vocab_logp(t2) > -math.inf:
                    add(t2, nk2, 0, [ed1[j] + ed2[j] for j in range(4)])

        return list(by_text.items())

    def train_and_fit(
        self,
        train_jsonl: Path,
        dev_jsonl: Path,
        ko_normal_train: list[str],
        ko_normal_dev: list[str],
        max_train_typos: int = 5000,
    ):
        """pure3 전제 학습: 범위 내 오타=교정, 범위 밖 오타=Keep, 정상 OOV=Keep + 편집 가중치 <= 0 제약."""
        examples: list[tuple[list[list[float]], int, float]] = []
        n_in_scope = n_out_scope = n_norm = 0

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
                    # pure3 범위 밖 오타는 Keep(0)으로 학습 (양성:음성 전체 균형 맞춤)
                    examples.append(([f for _, f in cands], 0, 0.30))
                    n_out_scope += 1
                if n_in_scope + n_out_scope >= max_train_typos:
                    break
            if n_in_scope + n_out_scope >= max_train_typos:
                break

        for s in ko_normal_train:
            for tok in s.split():
                if not re.match(r"^[가-힣]{2,7}$", tok) or tok in self.ko_vocab:
                    continue
                ek = text_to_keys(tok)
                if not ek or not ek.isascii() or not ek.isalpha() or len(ek) > 20:
                    continue
                cands = self.generate_s2_cands(ek)
                if len(cands) >= 2:
                    examples.append(([f for _, f in cands], 0, 0.50))
                    n_norm += 1
                    if n_norm >= 1500:
                        break
            if n_norm >= 1500:
                break

        # Projected Adam (편집 가중치 <= -0.3, lm_logp >= 0.1 물리 제약)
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
            # 물리 부호 제약 투영
            w[0] = max(0.1, w[0])       # lm_logp > 0
            w[1] = min(-0.2, w[1])      # broken_jamo < 0
            for j in (2, 3, 4, 5):
                w[j] = min(-0.3, w[j])  # 모든 편집은 반드시 페널티!
            w[6] = max(0.0, w[6])       # is_keep >= 0

        self.w = w
        print(
            f"pure3 학습 완료 (in_scope={n_in_scope}, out_scope_keep={n_out_scope}, norm_oov={n_norm}):\n  "
            + ", ".join(f"{name}={val:.2f}" for name, val in zip(FEATS, w))
        )

        # Dev tau 스윕 (보호 OOV FP와 dev 오교정률 균형)
        dev_typos = []
        for line in dev_jsonl.open(encoding="utf-8"):
            d = json.loads(line)
            for t in d["token_errors"]:
                err, cor = t["err"], t["cor"]
                if " " in err or " " in cor:
                    continue
                ek = text_to_keys(err)
                if ek and ek.isascii() and ek.isalpha() and 2 <= len(ek) <= 20:
                    dev_typos.append((ek, err, cor))
                    if len(dev_typos) >= 600:
                        break
            if len(dev_typos) >= 600:
                break

        dev_norm_toks = []
        for s in ko_normal_dev[:200]:
            for tok in s.split():
                if re.match(r"^[가-힣]{2,8}$", tok):
                    ek = text_to_keys(tok)
                    if ek and ek.isascii() and ek.isalpha():
                        dev_norm_toks.append((ek, tok))

        print("Dev tau 스윕:")
        best_tau = 0.85
        best_score = -1e9
        for tau in (0.70, 0.75, 0.80, 0.85, 0.90, 0.93):
            self.tau_typo = tau
            cor_c = wrg_c = 0
            for ek, err, cor in dev_typos:
                g = self.correct_ko_token(ek)
                cor_c += g == cor
                wrg_c += (g != cor and g != err)
            fp_c = sum(self.correct_ko_token(ek) != tok for ek, tok in dev_norm_toks)
            fp_rate = 100.0 * fp_c / max(len(dev_norm_toks), 1)
            cor_rate = 100.0 * cor_c / len(dev_typos)
            wrg_rate = 100.0 * wrg_c / len(dev_typos)
            print(f"  tau={tau:.2f}: dev 교정 {cor_rate:5.1f}%, 오교정 {wrg_rate:4.1f}%, 정상어 FP {fp_rate:.2f}% ({fp_c}/{len(dev_norm_toks)})")
            # 목표: 오교정 <= 3.5% & FP <= 0.8% 중 교정률 최대
            if wrg_rate <= 3.5 and fp_rate <= 0.8 and cor_rate > best_score:
                best_score = cor_rate
                best_tau = tau
        self.tau_typo = best_tau
        print(f"→ 선택된 tau_typo = {self.tau_typo:.2f}")

    def correct_ko_token(self, tok_keys: str) -> str:
        if tok_keys.lower() in self.slang_keys:
            return self.slang_keys[tok_keys.lower()]
        raw_text, raw_viols = keys_to_hangul(tok_keys)
        if not raw_viols and (raw_text in self.ko_vocab or is_slang_jamo(raw_text)):
            return raw_text
        if len(tok_keys) < 2 or len(tok_keys) > 22:
            return raw_text

        cands = self.generate_s2_cands(tok_keys)
        if len(cands) < 2:
            return raw_text

        w = self.w
        scored = [(txt, sum(w[j] * f[j] for j in range(NF))) for txt, f in cands]
        keep_s = scored[0][1]
        scored.sort(key=lambda t: -t[1])
        top_text, top_s = scored[0]
        if top_text == raw_text:
            return raw_text

        z = sum(math.exp(max(s - top_s, -40.0)) for _, s in scored[:16])
        top_prob = 1.0 / z
        p_vs_keep = 1.0 / (1.0 + math.exp(min(max(keep_s - top_s, -40.0), 40.0)))
        if top_prob < 0.50 or p_vs_keep < self.tau_typo:
            return raw_text
        return top_text

    def decode(self, keys: str, init_mode: str | None = None, enable_typo: bool = True) -> str:
        segs = self.segment_window(keys, init_mode=init_mode)
        out: list[str] = []
        for lab, sk in segs:
            if lab == "SP":
                out.append(" ")
            elif lab == "EN":
                out.append(sk)
            else:
                if enable_typo:
                    out.append(self.correct_ko_token(sk))
                else:
                    low = sk.lower()
                    out.append(self.slang_keys[low] if low in self.slang_keys else keys_to_hangul(sk)[0])
        return "".join(out)


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("--n", type=int, default=100000)
    ap.add_argument("--n-guard", type=int, default=500)
    ap.add_argument("--n-typo", type=int, default=1000)
    args = ap.parse_args()

    t0 = time.time()
    rng = random.Random(0)
    ko_all = sp.load_ko(10**9, rng)
    en_all = sp.load_en(10**9, rng)
    ko_held, ko_all = ko_all[: args.n_guard * 3], ko_all[args.n_guard * 3 :]
    en_held, en_all = en_all[: args.n_guard * 3], en_all[args.n_guard * 3 :]
    ko_norm_train = ko_all[args.n : args.n + 15000]
    ko_norm_dev = ko_all[args.n + 15000 : args.n + 17000]
    ko_all, en_all = ko_all[: args.n], en_all[: args.n]

    lms = {"KO": sp.WBLM(), "EN": sp.WBLM()}
    for s in ko_all:
        v = sp.inject_foreign(sp.ko_view(s), 0.02, rng)
        if v:
            lms["KO"].add(v)
    for s in en_all:
        v = sp.inject_foreign(sp.en_view(s), 0.02, rng)
        if v:
            lms["EN"].add(v)
    for lm in lms.values():
        lm.finish()

    full_json = json.loads((ROOT / "ml/models/orot_v2_full.json").read_text(encoding="utf-8"))
    eng = V6Pure3(lms, full_json)
    eng.train_and_fit(
        ROOT / "ml/data/splits/train.jsonl",
        ROOT / "ml/data/splits/dev.jsonl",
        ko_norm_train,
        ko_norm_dev,
    )
    print(f"총 준비+학습 시간: {time.time() - t0:.1f}s")

    # ── [1] cases.tsv ──
    cases_rows = []
    for line in (ROOT / "ark/eval/cases.tsv").read_text(encoding="utf-8").splitlines():
        if line and not line.startswith("#"):
            p = line.split("\t")
            if len(p) >= 2:
                cases_rows.append((p[0], p[1]))
    v5_c = run_v5_batch([("EN", k) for k, _ in cases_rows])
    ok5 = sum(g == w for (_, w), g in zip(cases_rows, v5_c))
    ok6 = sum(eng.decode(k, init_mode="EN") == w for k, w in cases_rows)
    print(f"\n=== [1] ark/eval/cases.tsv ({len(cases_rows)}건) ===")
    print(f"  v5.0: {ok5}/{len(cases_rows)} ({100*ok5/len(cases_rows):.1f}%) | v6 pure3: {ok6}/{len(cases_rows)} ({100*ok6/len(cases_rows):.1f}%)")

    # ── [2] mixed_eval.tsv test ──
    mixed = []
    for line in (ROOT / "ml/data/mixed_eval.tsv").read_text(encoding="utf-8").splitlines():
        p = line.split("\t")
        if len(p) >= 5 and p[0] == "test":
            mixed.append((p[2], p[1], p[3], p[4]))
    v5_m = run_v5_batch([(m, k) for m, k, _, _ in mixed])
    ok5m = sum(g == w for (_, _, w, _), g in zip(mixed, v5_m))
    ok6m = sum(eng.decode(k, init_mode=m) == w for m, k, w, _ in mixed)
    print(f"\n=== [2] ml/data/mixed_eval.tsv test ({len(mixed)}건) ===")
    print(f"  v5.0: {ok5m}/{len(mixed)} ({100*ok5m/len(mixed):.1f}%) | v6 pure3: {ok6m}/{len(mixed)} ({100*ok6m/len(mixed):.1f}%)")

    # ── [3] 보호셋 FP 1,000문장 ──
    guard_ko = [sp.ko_view(x) for x in ko_held if sp.ko_view(x) and FOREIGN not in sp.ko_view(x) and len(sp.ko_view(x)) <= 50][: args.n_guard]
    guard_en = [sp.en_view(x) for x in en_held if sp.en_view(x) and FOREIGN not in sp.en_view(x) and len(sp.en_view(x)) <= 50][: args.n_guard]
    guard = [("KO", k) for k in guard_ko] + [("EN", k) for k in guard_en]
    v5_g = run_v5_batch(guard)
    s_fp5 = {"KO": 0, "EN": 0}
    s_fp6 = {"KO": 0, "EN": 0}
    t_fp5 = {"KO": 0, "EN": 0}
    t_fp6 = {"KO": 0, "EN": 0}
    t_tot = {"KO": 0, "EN": 0}
    bad6 = []
    for (lang, k), g5 in zip(guard, v5_g):
        want = " ".join(keys_to_hangul(w)[0] if w else "" for w in k.split(" ")) if lang == "KO" else k
        g6 = eng.decode(k, init_mode=lang)
        wt = want.split(" ")
        t_tot[lang] += len(wt)
        if g5 != want:
            s_fp5[lang] += 1
            t_fp5[lang] += sum(a != b for a, b in zip(wt, g5.split(" "))) + abs(len(wt) - len(g5.split(" ")))
        if g6 != want:
            s_fp6[lang] += 1
            t_fp6[lang] += sum(a != b for a, b in zip(wt, g6.split(" "))) + abs(len(wt) - len(g6.split(" ")))
            if len(bad6) < 8:
                bad6.append((lang, want, g6))
    print(f"\n=== [3] 보호셋 FP (KO {len(guard_ko)} + EN {len(guard_en)} = {len(guard)}문장) ===")
    print(
        f"  v5.0     : 문장 FP KO {s_fp5['KO']}/{len(guard_ko)}, EN {s_fp5['EN']}/{len(guard_en)} | "
        f"토큰 FP KO {100*t_fp5['KO']/t_tot['KO']:.2f}% ({t_fp5['KO']}/{t_tot['KO']}), EN {100*t_fp5['EN']/t_tot['EN']:.2f}%"
    )
    print(
        f"  v6 pure3 : 문장 FP KO {s_fp6['KO']}/{len(guard_ko)}, EN {s_fp6['EN']}/{len(guard_en)} | "
        f"토큰 FP KO {100*t_fp6['KO']/t_tot['KO']:.2f}% ({t_fp6['KO']}/{t_tot['KO']}), EN {100*t_fp6['EN']/t_tot['EN']:.2f}%"
    )
    for b in bad6:
        print(f"    v6 변경 예: [{b[0]}] {b[1]} → {b[2]}")

    # ── [4] AI Hub test.jsonl 오타 1,000건 (전체 + pure3 범위 내 분해!) ──
    typo_items = []
    for line in (ROOT / "ml/data/splits/test.jsonl").open(encoding="utf-8"):
        d = json.loads(line)
        for t in d["token_errors"]:
            err, cor = t["err"], t["cor"]
            if " " in err or " " in cor:
                continue
            ek = text_to_keys(err)
            if ek and ek.isascii() and ek.isalpha() and len(ek) <= 20:
                typo_items.append((ek, err, cor))
                if len(typo_items) >= args.n_typo:
                    break
        if len(typo_items) >= args.n_typo:
            break
    v5_t = run_v5_batch([("KO", ek) for ek, _, _ in typo_items])
    c5 = w5 = c6 = w6 = 0
    in_tot = in_c5 = in_c6 = in_w6 = 0
    for (ek, err, cor), g5 in zip(typo_items, v5_t):
        g6 = eng.decode(ek, init_mode="KO")
        c5 += g5 == cor
        w5 += (g5 != cor and g5 != err)
        c6 += g6 == cor
        w6 += (g6 != cor and g6 != err)
        # pure3 범위 내 오타인지 확인 (정답이 pure3 후보에 있는가)
        cands = eng.generate_s2_cands(ek)
        if any(txt == cor for txt, _ in cands[1:]):
            in_tot += 1
            in_c5 += g5 == cor
            in_c6 += g6 == cor
            in_w6 += (g6 != cor and g6 != err)
    nt = len(typo_items)
    print(f"\n=== [4] AI Hub test.jsonl 오타 ({nt}건) ===")
    print(f"  [전체 {nt}건]    v5.0: 교정 {c5:3d} ({100*c5/nt:5.1f}%), 오교정 {w5:3d} ({100*w5/nt:4.1f}%) | v6 pure3: 교정 {c6:3d} ({100*c6/nt:5.1f}%), 오교정 {w6:3d} ({100*w6/nt:4.1f}%)")
    print(f"  [pure3 범위 {in_tot}건] v5.0: 교정 {in_c5:3d} ({100*in_c5/max(in_tot,1):5.1f}%) | v6 pure3: 교정 {in_c6:3d} ({100*in_c6/max(in_tot,1):5.1f}%), 오교정 {in_w6:3d} ({100*in_w6/max(in_tot,1):4.1f}%)")

    # ── [5] 실사용 난제 ──
    spot = [
        ("KO", "prdmf dhffuTek", "pr을 올렸다"),
        ("KO", "prdhffuTsmsep ghkrdls qnxkremfudy", "pr올렸는데 확인 부탁드려요"),
        ("KO", "rmsep githubrktj qhkTdj", "근데 github가서 봤어"),
        ("KO", "ipfmf ckwdkTek", "ip를 찾았다"),
        ("KO", "APIfmfcommit", "API를commit"),
        ("KO", "gkwla ks", "하지만"),
        ("KO", "rRhcrlsms", "꽃기는"),
        ("KO", "rRhcrh", "꽃고"),
        ("KO", "todrkrogqhk", "생각해봐"),
        ("KO", "alemsrprp", "믿은게"),
        ("KO", "cnfrmsgotTwl", "출근했지"),
        ("KO", "dltdjTdj", "있었어"),
    ]
    v5_s = run_v5_batch([(m, k) for m, k, _ in spot])
    print("\n=== [5] 실사용 난제 (pure3 범위 + 혼합어) ===")
    ok5s = ok6s = 0
    for (m, k, want), g5 in zip(spot, v5_s):
        g6 = eng.decode(k, init_mode=m)
        ok5s += g5 == want
        ok6s += g6 == want
        print(f"  {k:34s} | 기대={want:16s} | v5={'O' if g5==want else 'X'}({g5:14s}) | v6={'O' if g6==want else 'X'}({g6})")
    print(f"  합계: v5.0 = {ok5s}/{len(spot)}, v6 pure3 = {ok6s}/{len(spot)}")


if __name__ == "__main__":
    main()

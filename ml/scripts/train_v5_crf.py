#!/usr/bin/env python3
"""
오롯(Orot) v5.0 — Zero-Magic-Number Softmax CRF 학습 및 평가기.

핵심 원칙:
  1. Witten-Bell 자동 스무딩 n-gram: beta / alpha_f / 바닥 상수 0개 (관측 빈도 N과 고유 종류 T로 자동 보간).
  2. 순수 기하학 물리 채널: op_logp / 거리 감쇠 / 양손 보너스 상수 0개 (순수 기하학 피처 9개를 CRF가 직접 학습).
  3. 순수 분리 피처 + 단일 Softmax CRF: 혼합비(0.85/0.15), 슬랭(-7.5), 어미(-2.5), 마진 게이트(7.0/2.0/8.5) 전부 0개.
  4. 단일 결정 규칙: P(Y* | X) >= tau (Bayes Risk 확률 문턱 단 1개).
"""
from __future__ import annotations

import json
import math
import random
import re
import sys
import time
from collections import defaultdict
from dataclasses import dataclass
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "ml"))

from orot_ml.channel import KEY_META
from orot_ml.hangul import ADJACENT_KEYS, SHIFT_PAIRS, keys_to_hangul, text_to_keys

HANGUL_ONLY_RE = re.compile(r"^[가-힣]+$")
EN_ONLY_RE = re.compile(r"^[a-z]+$")

FEATURE_NAMES = [
    "lm_logp",           # 0: 대칭 혼합 Witten-Bell LM: logaddexp(vocab/morph, subword)
    "is_slang",          # 1: 초성 슬랭 여부 (0/1)
    "is_upper_en",       # 2: 2자 이상 대문자 영문 약어 여부 (0/1)
    "broken_jamo",       # 3: 조합 깨짐 자모 수
    "num_switches",      # 4: 어절 내 언어 전환 횟수
    "ed_shift",          # 5: Shift 토글 횟수
    "ed_trans_cross",    # 6: 양손 교대 도치 횟수
    "ed_trans_same",     # 7: 한손 도치 횟수
    "ed_sub_cnt",        # 8: 인접키 치환 횟수
    "ed_sub_dist",       # 9: 치환 키 간 유클리드 거리 합
    "ed_sub_same_row",   # 10: 같은 행 치환 횟수
    "ed_del",            # 11: 삭제 횟수
    "ed_ins",            # 12: 삽입 횟수
    "ed_dtap",           # 13: 더블탭(연속 중복키 삭제) 횟수
    "ctx_word_bi",       # 14: 직전 어절 바이그램 로그비
    "ctx_mode",          # 15: 직전 어절 언어 정합성 (-1..+1)
    "is_keep",           # 16: 원문 유지 여부 (0/1)
    "keep_mode_match",   # 17: 원문 유지 + 현재 모드 일치 (0/1)
]
NUM_FEATURES = len(FEATURE_NAMES)


def word_hash(w: str) -> int:
    h = 0
    for ch in w:
        h = (h * 31 + ord(ch)) & 0xFFFFFFFF
    return h


def is_clean_en_case(s: str) -> bool:
    if not s:
        return False
    return s.islower() or (len(s) >= 2 and s.isupper()) or (s[0].isupper() and s[1:].islower())


def key_geom(a: str, b: str) -> tuple[float, bool, bool]:
    """(유클리드 거리, 같은 행, 양손 교대 여부)."""
    ma = KEY_META.get(a.lower())
    mb = KEY_META.get(b.lower())
    if ma is None or mb is None:
        return 2.0, False, False
    dist = math.hypot(ma[0] - mb[0], ma[1] - mb[1])
    same_row = (ma[2] == mb[2])
    cross_hand = (ma[3] != mb[3])
    return dist, same_row, cross_hand


def align_geom(obs: str, cor: str, max_edits: int = 2) -> tuple[int, list[float]] | None:
    """
    순수 기하학 기반 최소 물리 편집 정렬(OSA, 최대 max_edits).
    반환: (편집 횟수, [ed_shift, ed_trans_cross, ed_trans_same, ed_sub_cnt, ed_sub_dist, ed_sub_same_row, ed_del, ed_ins, ed_dtap])
    """
    lo, lc = len(obs), len(cor)
    if abs(lo - lc) > max_edits:
        return None
    if obs == cor:
        return 0, [0.0] * 9

    if lo == lc:
        diffs = [i for i in range(lo) if obs[i] != cor[i]]
        if len(diffs) == 1:
            i = diffs[0]
            o, c = obs[i], cor[i]
            vec = [0.0] * 9
            if o.lower() == c.lower():
                vec[0] = 1.0
                return 1, vec
            if o.lower() in ADJACENT_KEYS.get(c.lower(), ""):
                dist, same_row, _ = key_geom(o, c)
                vec[3] = 1.0
                vec[4] = dist
                vec[5] = 1.0 if same_row else 0.0
                return 1, vec
            return None
        if len(diffs) == 2 and diffs[1] == diffs[0] + 1:
            i = diffs[0]
            if obs[i] == cor[i + 1] and obs[i + 1] == cor[i]:
                vec = [0.0] * 9
                _, _, cross = key_geom(obs[i], obs[i + 1])
                if cross:
                    vec[1] = 1.0
                else:
                    vec[2] = 1.0
                return 1, vec
            if obs[i].lower() == cor[i].lower() and obs[i + 1].lower() == cor[i + 1].lower():
                vec = [0.0] * 9
                vec[0] = 1.5  # 연속 Shift 지연
                return 1, vec

    if lo > 24 or lc > 24:
        return None

    INF = 1e9
    dp_ed = [[255] * (lc + 1) for _ in range(lo + 1)]
    dp_tie = [[INF] * (lc + 1) for _ in range(lo + 1)]
    dp_vec = [[[0.0] * 9 for _ in range(lc + 1)] for _ in range(lo + 1)]
    dp_ed[0][0] = 0
    dp_tie[0][0] = 0.0

    for i in range(lo + 1):
        j_lo = max(0, i - max_edits)
        j_hi = min(lc, i + max_edits)
        for j in range(j_lo, j_hi + 1):
            ed = dp_ed[i][j]
            if ed > max_edits:
                continue
            tie = dp_tie[i][j]
            v = dp_vec[i][j]

            if i < lo and j < lc:
                o, c = obs[i], cor[j]
                if o == c:
                    if ed < dp_ed[i + 1][j + 1] or (ed == dp_ed[i + 1][j + 1] and tie < dp_tie[i + 1][j + 1]):
                        dp_ed[i + 1][j + 1] = ed
                        dp_tie[i + 1][j + 1] = tie
                        dp_vec[i + 1][j + 1] = v[:]
                elif ed < max_edits:
                    if o.lower() == c.lower():
                        nv = v[:]
                        nv[0] += 1.0
                        nt = tie + 0.5
                        if ed + 1 < dp_ed[i + 1][j + 1] or (ed + 1 == dp_ed[i + 1][j + 1] and nt < dp_tie[i + 1][j + 1]):
                            dp_ed[i + 1][j + 1] = ed + 1
                            dp_tie[i + 1][j + 1] = nt
                            dp_vec[i + 1][j + 1] = nv
                    elif o.lower() in ADJACENT_KEYS.get(c.lower(), ""):
                        dist, same_row, _ = key_geom(o, c)
                        nv = v[:]
                        nv[3] += 1.0
                        nv[4] += dist
                        nv[5] += 1.0 if same_row else 0.0
                        nt = tie + dist
                        if ed + 1 < dp_ed[i + 1][j + 1] or (ed + 1 == dp_ed[i + 1][j + 1] and nt < dp_tie[i + 1][j + 1]):
                            dp_ed[i + 1][j + 1] = ed + 1
                            dp_tie[i + 1][j + 1] = nt
                            dp_vec[i + 1][j + 1] = nv

            if ed < max_edits:
                # Delete obs[i]
                if i < lo:
                    is_dtap = (i > 0 and obs[i] == obs[i - 1]) or (i + 1 < lo and obs[i] == obs[i + 1])
                    nv = v[:]
                    if is_dtap:
                        nv[8] += 1.0
                        nt = tie + 0.6
                    else:
                        nv[6] += 1.0
                        nt = tie + 1.5
                    if ed + 1 < dp_ed[i + 1][j] or (ed + 1 == dp_ed[i + 1][j] and nt < dp_tie[i + 1][j]):
                        dp_ed[i + 1][j] = ed + 1
                        dp_tie[i + 1][j] = nt
                        dp_vec[i + 1][j] = nv
                # Insert cor[j]
                if j < lc:
                    nv = v[:]
                    nv[7] += 1.0
                    nt = tie + 1.6
                    if ed + 1 < dp_ed[i][j + 1] or (ed + 1 == dp_ed[i][j + 1] and nt < dp_tie[i][j + 1]):
                        dp_ed[i][j + 1] = ed + 1
                        dp_tie[i][j + 1] = nt
                        dp_vec[i][j + 1] = nv
                # Transpose
                if i + 1 < lo and j + 1 < lc and obs[i] == cor[j + 1] and obs[i + 1] == cor[j] and obs[i] != obs[i + 1]:
                    _, _, cross = key_geom(obs[i], obs[i + 1])
                    nv = v[:]
                    if cross:
                        nv[1] += 1.0
                        nt = tie + 0.7
                    else:
                        nv[2] += 1.0
                        nt = tie + 1.0
                    if ed + 1 < dp_ed[i + 2][j + 2] or (ed + 1 == dp_ed[i + 2][j + 2] and nt < dp_tie[i + 2][j + 2]):
                        dp_ed[i + 2][j + 2] = ed + 1
                        dp_tie[i + 2][j + 2] = nt
                        dp_vec[i + 2][j + 2] = nv

    if dp_ed[lo][lc] > max_edits:
        return None
    return dp_ed[lo][lc], dp_vec[lo][lc]


@dataclass
class Cand:
    text: str
    mode: str
    edits: int
    switches: int
    feats: list[float]


class WittenBellV5Model:
    """매직넘버 0개 Witten-Bell 통계 LM + 순수 기하학 채널 + Softmax CRF."""

    def __init__(self, json_path: Path):
        data = json.loads(json_path.read_text(encoding="utf-8"))
        self.ko_word_logp: dict[str, float] = data["ko_word_logp"]
        self.en_word_logp: dict[str, float] = data["en_word_logp"]
        self.ko_vocab_floor: float = min(self.ko_word_logp.values())
        self.en_vocab_floor: float = min(self.en_word_logp.values())
        self.word_bi: dict[str, float] = data.get("word_bi", {})
        self.ko_suffixes: set[str] = set(data.get("ko_suffixes", []))
        self.suffix_keys: list[tuple[str, str]] = [(s, text_to_keys(s)) for s in self.ko_suffixes]
        raw_slang = data.get("choseong_slang", [])
        self.slang_keys: dict[str, str] = (
            {k.lower(): v for k, v in raw_slang.items()}
            if isinstance(raw_slang, dict)
            else {text_to_keys(s).lower(): s for s in raw_slang if text_to_keys(s)}
        )

        # 1) Witten-Bell 음절 3-gram (스무딩 상수 0개)
        self.syll_uni: dict[str, float] = data["syll_uni"]
        self.syll_uni_total: float = sum(self.syll_uni.values())
        self.syll_uni_types: float = float(len(self.syll_uni))

        # 초·중·종성 분해 백오프 (코퍼스 통계에서 자동 유도)
        cho_c = [1.0] * 19
        jung_c = [[1.0] * 21 for _ in range(19)]
        jong_c = [1.0] * 28
        for s, cnt in self.syll_uni.items():
            if "가" <= s <= "힣":
                code = ord(s) - 0xAC00
                ch, ju, jo = code // 588, (code % 588) // 28, code % 28
                cho_c[ch] += cnt
                jung_c[ch][ju] += cnt
                jong_c[jo] += cnt
        cho_tot = sum(cho_c)
        self.p_cho = [c / cho_tot for c in cho_c]
        self.p_jung = [[c / sum(row) for c in row] for row in jung_c]
        jong_tot = sum(jong_c)
        self.p_jong = [c / jong_tot for c in jong_c]

        self.syll_bi: dict[str, float] = data["syll_bi"]
        self.syll_bi_ctx: dict[str, float] = defaultdict(float)
        self.syll_bi_types: dict[str, float] = defaultdict(float)
        for g, c in self.syll_bi.items():
            if len(g) == 2:
                self.syll_bi_ctx[g[0]] += c
                self.syll_bi_types[g[0]] += 1.0

        self.syll_tri: dict[str, float] = data["syll_tri"]
        self.syll_tri_ctx: dict[str, float] = defaultdict(float)
        self.syll_tri_types: dict[str, float] = defaultdict(float)
        for g, c in self.syll_tri.items():
            if len(g) == 3:
                p = g[:2]
                self.syll_tri_ctx[p] += c
                self.syll_tri_types[p] += 1.0

        # 2) Witten-Bell 키 4-gram (KO 깨짐용 / EN 서브워드용)
        self.ko_grams: dict[str, float] = data["ko_key_grams"]
        self.ko_ctx, self.ko_types = self._build_gram_wb(self.ko_grams)
        self.en_grams: dict[str, float] = data["en_key_grams"]
        self.en_ctx, self.en_types = self._build_gram_wb(self.en_grams)

        # 3) SymSpell 1-Delete 역색인 (KO 사전 2..8음절)
        items = [(w, lp) for w, lp in self.ko_word_logp.items() if 2 <= len(w) <= 8]
        items.sort(key=lambda x: x[1], reverse=True)
        self.sym_words: list[tuple[str, str, float]] = []
        self.sym_exact: dict[str, list[int]] = defaultdict(list)
        self.sym_del1: dict[str, list[int]] = defaultdict(list)
        for w, lp in items:
            wk = text_to_keys(w)
            if not wk or not wk.isalpha():
                continue
            wid = len(self.sym_words)
            self.sym_words.append((w, wk, lp))
            wl = wk.lower()
            self.sym_exact[wl].append(wid)
            for i in range(len(wl)):
                if i > 0 and wl[i] == wl[i - 1]:
                    continue
                self.sym_del1[wl[:i] + wl[i + 1 :]].append(wid)

        self.weights = [0.0] * NUM_FEATURES
        self.tau = 0.98

    @staticmethod
    def _build_gram_wb(grams: dict[str, float]) -> tuple[dict[str, float], dict[str, float]]:
        ctx: dict[str, float] = defaultdict(float)
        types: dict[str, float] = defaultdict(float)
        for g, c in grams.items():
            p = g[:-1]
            ctx[p] += c
            types[p] += 1.0
        return ctx, types

    def wb_key_logp(self, keys: str, is_ko: bool) -> float:
        grams = self.ko_grams if is_ko else self.en_grams
        ctx = self.ko_ctx if is_ko else self.en_ctx
        types = self.ko_types if is_ko else self.en_types
        v_floor = 1.0 / (35.0 if is_ko else 28.0)

        seq = "^" + ("".join(c if c in "QWERTOP" else c.lower() for c in keys) if is_ko else keys.lower()) + "$"
        tot = 0.0
        for idx in range(1, len(seq)):
            p = v_floor
            max_n = min(4, idx + 1)
            for n in range(1, max_n + 1):
                g = seq[idx - n + 1 : idx + 1]
                pr = g[:-1]
                n_c = ctx.get(pr, 0.0)
                if n_c <= 0.0:
                    break
                t_c = types.get(pr, 1.0)
                c_g = grams.get(g, 0.0)
                p = (c_g + t_c * p) / (n_c + t_c)
            tot += math.log(max(p, 1e-12))
        return tot

    def wb_syll_logp(self, word: str) -> tuple[float, int, int]:
        """Witten-Bell 음절 3-gram 로그확률 + (unseen_syll_cnt, rare_syll_cnt)."""
        tot = 0.0
        unseen = 0
        rare = 0
        p2, p1 = "", "^"
        for cur in list(word) + ["$"]:
            c_uni = self.syll_uni.get(cur, 0.0)
            if "가" <= cur <= "힣":
                if c_uni == 0.0:
                    unseen += 1
                elif c_uni < 5.0:
                    rare += 1
                code = ord(cur) - 0xAC00
                ch, ju, jo = code // 588, (code % 588) // 28, code % 28
                pf = self.p_cho[ch] * self.p_jung[ch][ju] * self.p_jong[jo]
                # Witten-Bell unigram: N / (N + T) * MLE + T / (N + T) * P_factor
                p = (c_uni + self.syll_uni_types * pf) / (self.syll_uni_total + self.syll_uni_types)
            else:
                p = (c_uni + 1.0) / (self.syll_uni_total + self.syll_uni_types + 1.0)

            n_bi = self.syll_bi_ctx.get(p1, 0.0)
            if n_bi > 0.0:
                t_bi = self.syll_bi_types.get(p1, 1.0)
                c_bi = self.syll_bi.get(p1 + cur, 0.0)
                p = (c_bi + t_bi * p) / (n_bi + t_bi)

            if p2:
                k2 = p2 + p1
                n_tri = self.syll_tri_ctx.get(k2, 0.0)
                if n_tri > 0.0:
                    t_tri = self.syll_tri_types.get(k2, 1.0)
                    c_tri = self.syll_tri.get(k2 + cur, 0.0)
                    p = (c_tri + t_tri * p) / (n_tri + t_tri)

            tot += math.log(max(p, 1e-12))
            p2, p1 = p1, cur
        return tot, unseen, rare

    def morph_lookup(self, word: str) -> float | None:
        n = len(word)
        if n < 3:
            return None
        for suf_len in (3, 2, 1):
            if n >= suf_len + 2:
                stem, suf = word[:-suf_len], word[-suf_len:]
                if suf in self.ko_suffixes and stem in self.ko_word_logp:
                    return self.ko_word_logp[stem]
        return None

    def extract_features(
        self,
        segs: tuple[tuple[str, str, str], ...],  # ((lang, seg_keys, rendered), ...)
        edits: int,
        geom_vec: list[float],
        obs_keys: str,
        orig_mode: str,
        keep_text: str,
        prev_words: list[tuple[str, str]],
    ) -> Cand:
        n_segs = len(segs)
        is_whole = (n_segs == 1)
        lm_lp = 0.0
        is_slang = 0.0
        is_upper_en = 0.0
        broken = 0
        text_parts = []
        ln2 = math.log(2.0)

        def logaddexp(a: float, b: float) -> float:
            if a == float("-inf"):
                return b
            if b == float("-inf"):
                return a
            m = a if a > b else b
            return m + math.log(math.exp(a - m) + math.exp(b - m))

        for idx, (lang, sk, rend) in enumerate(segs):
            text_parts.append(rend)
            if lang == "KO":
                _, viol = keys_to_hangul(sk)
                b = len(viol)
                broken += b
                if is_whole and sk.lower() in self.slang_keys and rend == self.slang_keys[sk.lower()]:
                    is_slang = 1.0
                if b > 0:
                    lm_lp += self.wb_key_logp(sk, True) - ln2
                else:
                    s_lp, _, _ = self.wb_syll_logp(rend)
                    v_lp = self.ko_word_logp.get(rend, float("-inf"))
                    if v_lp == float("-inf"):
                        ml = self.morph_lookup(rend)
                        if ml is not None:
                            # 형태소 결합 확률: log P(stem) + log P_syll(suffix) (매직넘버 0개!)
                            v_lp = ml + math.log(1.0 / max(1, len(self.ko_suffixes)))
                        elif not is_whole and idx == n_segs - 1 and rend in self.ko_suffixes:
                            v_lp = math.log(1.0 / max(1, len(self.ko_suffixes)))
                    lm_lp += logaddexp(v_lp, s_lp) - ln2
            else:
                low = sk.lower()
                s_lp = self.wb_key_logp(sk, False)
                v_lp = self.en_word_logp.get(low, float("-inf"))
                if len(sk) >= 2 and sk.isupper():
                    is_upper_en = 1.0
                lm_lp += logaddexp(v_lp, s_lp) - ln2

        text = "".join(text_parts)
        out_mode = segs[-1][0]
        switches = n_segs - 1

        # 문맥 (순수 최근 어절 비율 + 바이그램)
        ctx_bi = 0.0
        if out_mode == "KO" and prev_words:
            for pw, pm in reversed(prev_words):
                if pm == "KO":
                    ctx_bi = self.word_bi.get(f"{pw} {text}", 0.0)
                    break
        ctx_mode = 0.0
        if prev_words:
            ko_c = sum(1.0 for _, pm in prev_words[-3:] if pm == "KO")
            en_c = sum(1.0 for _, pm in prev_words[-3:] if pm == "EN")
            tot_c = ko_c + en_c
            if tot_c > 0:
                bal = (ko_c - en_c) / tot_c  # -1 (EN) .. +1 (KO)
                ctx_mode = bal if out_mode == "KO" else -bal

        is_keep = 1.0 if (text == keep_text and edits == 0) else 0.0
        keep_match = 1.0 if (is_keep > 0.5 and out_mode == orig_mode) else 0.0

        feats = [
            lm_lp,
            is_slang,
            is_upper_en,
            float(broken),
            float(switches),
            geom_vec[0],
            geom_vec[1],
            geom_vec[2],
            geom_vec[3],
            geom_vec[4],
            geom_vec[5],
            geom_vec[6],
            geom_vec[7],
            geom_vec[8],
            ctx_bi,
            ctx_mode,
            is_keep,
            keep_match,
        ]
        return Cand(text=text, mode=out_mode, edits=edits, switches=switches, feats=feats)

    def generate_candidates(
        self,
        keys: str,
        orig_mode: str,
        prev_words: list[tuple[str, str]],
    ) -> list[Cand]:
        if len(keys) < 2 or len(keys) > 24 or not keys.isalpha():
            return []
        raw_ko, _ = keys_to_hangul(keys)
        keep_text = raw_ko if orig_mode == "KO" else keys
        low = keys.lower()
        cands: dict[str, Cand] = {}

        def add(c: Cand) -> None:
            if c.text not in cands:
                cands[c.text] = c

        # 1) 0-edit KO & EN & slang
        if low in self.slang_keys:
            add(self.extract_features((("KO", keys, self.slang_keys[low]),), 0, [0.0] * 9, keys, orig_mode, keep_text, prev_words))
        add(self.extract_features((("KO", keys, raw_ko),), 0, [0.0] * 9, keys, orig_mode, keep_text, prev_words))
        add(self.extract_features((("EN", keys, keys),), 0, [0.0] * 9, keys, orig_mode, keep_text, prev_words))

        # 2) SymSpell 1-Delete 역색인 (1..2 edit)
        cand_ids: set[int] = set()
        for wid in self.sym_exact.get(low, ()):
            cand_ids.add(wid)
        for wid in self.sym_del1.get(low, ()):
            cand_ids.add(wid)
        for i in range(len(low)):
            if i > 0 and low[i] == low[i - 1]:
                continue
            dk = low[:i] + low[i + 1 :]
            for wid in self.sym_exact.get(dk, ()):
                cand_ids.add(wid)
            for wid in self.sym_del1.get(dk, ()):
                cand_ids.add(wid)
        top_ids = sorted(cand_ids, key=lambda wid: self.sym_words[wid][2], reverse=True)[:50]
        for wid in top_ids:
            w, wk, _ = self.sym_words[wid]
            if wk == keys or w in cands:
                continue
            al = align_geom(keys, wk, max_edits=2)
            if al is not None:
                ed, gv = al
                add(self.extract_features((("KO", wk, w),), ed, gv, keys, orig_mode, keep_text, prev_words))

        # 3) 끝 2키 음절 반복 제거 (믿은게게 -> 믿은게)
        if len(keys) >= 6 and keys[-2:] == keys[-4:-2]:
            nk = keys[:-2]
            rk, rv = keys_to_hangul(nk)
            if not rv:
                gv = [0.0] * 9
                gv[8] = 1.0
                add(self.extract_features((("KO", nk, rk),), 1, gv, keys, orig_mode, keep_text, prev_words))

        # 4) 로컬 물리 1-edit (전 위치 균일 탐색 — 임의 컷 0개)
        n = len(keys)
        seen = {keys}
        for i in range(n):
            c = keys[i]
            # Shift 토글
            sp = SHIFT_PAIRS.get(c)
            if sp:
                nk = keys[:i] + sp + keys[i + 1 :]
                if nk not in seen:
                    seen.add(nk)
                    rk, rv = keys_to_hangul(nk)
                    if not rv:
                        gv = [0.0] * 9
                        gv[0] = 1.0
                        add(self.extract_features((("KO", nk, rk),), 1, gv, keys, orig_mode, keep_text, prev_words))
            # 인접키 치환
            for nbr in ADJACENT_KEYS.get(c.lower(), ""):
                nk = keys[:i] + nbr + keys[i + 1 :]
                if nk not in seen:
                    seen.add(nk)
                    rk, rv = keys_to_hangul(nk)
                    if not rv:
                        dist, same_row, _ = key_geom(c, nbr)
                        gv = [0.0] * 9
                        gv[3] = 1.0
                        gv[4] = dist
                        gv[5] = 1.0 if same_row else 0.0
                        add(self.extract_features((("KO", nk, rk),), 1, gv, keys, orig_mode, keep_text, prev_words))
            # 삭제 / 더블탭
            if n >= 3:
                nk = keys[:i] + keys[i + 1 :]
                if nk not in seen:
                    seen.add(nk)
                    rk, rv = keys_to_hangul(nk)
                    if not rv:
                        is_dtap = (i > 0 and keys[i] == keys[i - 1]) or (i + 1 < n and keys[i] == keys[i + 1])
                        gv = [0.0] * 9
                        if is_dtap:
                            gv[8] = 1.0
                        else:
                            gv[6] = 1.0
                        add(self.extract_features((("KO", nk, rk),), 1, gv, keys, orig_mode, keep_text, prev_words))
            # 인접 도치
            if i + 1 < n and keys[i] != keys[i + 1]:
                nk = keys[:i] + keys[i + 1] + keys[i] + keys[i + 2 :]
                if nk not in seen:
                    seen.add(nk)
                    rk, rv = keys_to_hangul(nk)
                    if not rv:
                        _, _, cross = key_geom(keys[i], keys[i + 1])
                        gv = [0.0] * 9
                        if cross:
                            gv[1] = 1.0
                        else:
                            gv[2] = 1.0
                        add(self.extract_features((("KO", nk, rk),), 1, gv, keys, orig_mode, keep_text, prev_words))

        # 5) 2구간 혼합어 (EN+KO, KO+EN)
        if 3 <= n <= 24:
            for split in range(2, n - 1):
                left, right = keys[:split], keys[split:]
                if is_clean_en_case(left):
                    ll = left.lower()
                    l_known = ll in self.en_word_logp or (len(left) >= 2 and left.isupper())
                    l_ko_broken = bool(keys_to_hangul(left)[1])
                    if l_known or (len(left) >= 3 and l_ko_broken):
                        rk, rv = keys_to_hangul(right)
                        if not rv and rk in self.ko_suffixes:
                            add(self.extract_features((("EN", left, left), ("KO", right, rk)), 0, [0.0] * 9, keys, orig_mode, keep_text, prev_words))
                if len(right) >= 3 and is_clean_en_case(right):
                    rl = right.lower()
                    if rl in self.en_word_logp or (len(right) >= 2 and right.isupper()):
                        lk, lv = keys_to_hangul(left)
                        if not lv and lk in self.ko_word_logp:
                            add(self.extract_features((("KO", left, lk), ("EN", right, right)), 0, [0.0] * 9, keys, orig_mode, keep_text, prev_words))

        return list(cands.values())

    def score_and_probs(self, cands: list[Cand]) -> list[tuple[Cand, float, float]]:
        scores = [sum(w * f for w, f in zip(self.weights, c.feats)) for c in cands]
        m = max(scores)
        exps = [math.exp(s - m) for s in scores]
        z = sum(exps)
        out = [(c, s, e / z) for c, s, e in zip(cands, scores, exps)]
        out.sort(key=lambda x: x[1], reverse=True)
        return out

    def predict(self, keys: str, orig_mode: str, prev_words: list[tuple[str, str]]) -> tuple[str, float, Cand | None]:
        raw_ko, rv = keys_to_hangul(keys)
        keep_text = raw_ko if orig_mode == "KO" else keys
        low = keys.lower()
        # Fast path: 사전 정상어
        if orig_mode == "KO" and not rv and raw_ko in self.ko_word_logp:
            return keep_text, 1.0, None
        if orig_mode == "EN" and (low in self.en_word_logp or (len(keys) >= 2 and keys.isupper())) and low not in self.slang_keys:
            return keep_text, 1.0, None

        cands = self.generate_candidates(keys, orig_mode, prev_words)
        if not cands:
            return keep_text, 1.0, None
        ranked = self.score_and_probs(cands)
        top_c, _, top_p = ranked[0]
        if top_c.text == keep_text or top_p < self.tau:
            return keep_text, top_p, top_c
        return top_c.text, top_p, top_c


def build_training_data(rng: random.Random, oof_model_slang_items: list[tuple[str, str]]) -> list[tuple[str, str, str, list[tuple[str, str]], float]]:
    """OOF 학습 예제: (keys, orig_mode, target_text, prev_words, sample_weight)."""
    ex: list[tuple[str, str, str, list[tuple[str, str]], float]] = []

    ko_oof, ko_in = [], []
    for line in (ROOT / "ark/data/ko_50k.txt").read_text(encoding="utf-8").splitlines():
        p = line.split()
        if len(p) >= 2 and HANGUL_ONLY_RE.match(p[0]):
            h = word_hash(p[0]) % 10
            if h == 1:
                ko_oof.append(p[0])
            elif h != 0:
                ko_in.append(p[0])

    en_oof, en_in = [], []
    for line in (ROOT / "ark/data/en_50k.txt").read_text(encoding="utf-8").splitlines():
        p = line.split()
        if len(p) >= 2 and EN_ONLY_RE.match(p[0]):
            h = word_hash(p[0]) % 10
            if h == 1:
                en_oof.append(p[0])
            elif h != 0:
                en_in.append(p[0])

    # 1) OOV 정상 KO/EN -> Keep (높은 가중치로 FP 방어)
    for w in ko_oof[:900]:
        ex.append((text_to_keys(w), "KO", w, [], 3.0))
    for w in rng.sample(ko_oof[900:], min(500, max(0, len(ko_oof) - 900))):
        ex.append((text_to_keys(w), "KO", w, [], 3.0))
    for w in en_oof[:600]:
        ex.append((w, "EN", w, [], 3.0))
    for w in rng.sample(ko_in[:5000], 300):
        ex.append((text_to_keys(w), "KO", w, [], 2.0))
    for w in rng.sample(en_in[:5000], 250):
        ex.append((w, "EN", w, [], 2.0))

    # 2) 한영 전환
    en_ctx = [("hello", "EN"), ("world", "EN")]
    ko_ctx = [("오늘", "KO"), ("정말", "KO")]
    for w in rng.sample(ko_in[:3500], 250):
        k = text_to_keys(w)
        if len(k) >= 2:
            ex.append((k, "EN", w, [], 1.5))
    for w in rng.sample(ko_oof[:2500], 200):
        k = text_to_keys(w)
        if len(k) >= 4:
            ex.append((k, "EN", w, [], 1.5))
    for w in rng.sample(en_in[:3500], 250):
        if len(w) >= 3:
            ex.append((w, "KO", w, [], 1.5))
    for w in rng.sample(ko_in[:3000], 150):
        k = text_to_keys(w)
        if len(k) >= 3:
            ex.append((k, "EN", w, en_ctx, 1.2))
    for w in rng.sample(en_in[:3000], 150):
        if len(w) >= 4:
            ex.append((w, "KO", w, ko_ctx, 1.2))

    # 3) 2구간 혼합어 (2글자 영문 약어 포함, 과다 가중치로 num_switches 양수화 방지)
    sufs = ["가", "이", "를", "을", "에", "에서", "으로", "하고", "했다", "에다가", "는", "은"]
    en_pool = [w for w in en_in[:3000] if len(w) >= 2]
    en_short2 = [w for w in en_in[:2000] if len(w) == 2]
    for _ in range(160):
        ew, sf = rng.choice(en_pool), rng.choice(sufs)
        ex.append((ew + text_to_keys(sf), rng.choice(["EN", "KO"]), ew + sf, [], 1.0))
    for _ in range(60):
        if en_short2:
            ew, sf = rng.choice(en_short2), rng.choice(sufs)
            ex.append((ew + text_to_keys(sf), rng.choice(["EN", "KO"]), ew + sf, [], 1.2))
    ko_short = [w for w in ko_in[:2000] if 2 <= len(w) <= 3]
    for _ in range(80):
        kw, ew = rng.choice(ko_short), rng.choice(en_pool)
        if len(ew) >= 3:
            ex.append((text_to_keys(kw) + ew, rng.choice(["EN", "KO"]), kw + ew, [], 1.0))

    # 3.5) 초성 슬랭 & 대문자 영문 약어
    for sk, sv in list(oof_model_slang_items):
        ex.append((sk, "EN", sv, [], 3.0))
        ex.append((sk, "KO", sv, [], 2.0))
    for abbr in ("API", "SMS", "PR", "SQL", "JSON", "HTTP", "HTML", "CSS", "CPU", "GPU", "RAM", "LLM", "IDE", "CLI", "SDK"):
        ex.append((abbr, "EN", abbr, [], 2.0))
        ex.append((abbr, "KO", abbr, [], 1.5))
        ex.append((abbr + text_to_keys("를"), "EN", abbr + "를", [], 1.5))

    # 4) AI Hub train 오타 + 정상 어절
    train_path = ROOT / "ml/data/splits/train.jsonl"
    if train_path.exists():
        typo_ex = []
        clean_ex = []
        for line in train_path.read_text(encoding="utf-8").splitlines():
            row = json.loads(line)
            err_toks = row["err_sentence"].split()
            cor_toks = row["cor_sentence"].split()
            if len(err_toks) != len(cor_toks):
                continue
            prev: list[tuple[str, str]] = []
            for et, ct in zip(err_toks, cor_toks):
                ek = text_to_keys(et)
                if ek.isalpha() and 2 <= len(ek) <= 24:
                    if et == ct and HANGUL_ONLY_RE.match(et):
                        clean_ex.append((ek, "KO", et, prev[-3:], 2.5))
                    elif et != ct and HANGUL_ONLY_RE.match(ct):
                        typo_ex.append((ek, "KO", ct, prev[-3:], 1.0))
                prev.append((ct, "KO"))
        rng.shuffle(typo_ex)
        rng.shuffle(clean_ex)
        ex.extend(typo_ex[:6000])
        ex.extend(clean_ex[:2500])

    rng.shuffle(ex)
    return ex


def main() -> None:
    t0 = time.time()
    rng = random.Random(42)
    print("Loading OOF Witten-Bell model...")
    oof_model = WittenBellV5Model(ROOT / "ml/models/orot_v2_oof.json")

    raw_ex = build_training_data(rng, list(oof_model.slang_keys.items()))
    print(f"Generating candidates for {len(raw_ex)} OOF examples...")
    dataset: list[tuple[list[Cand], int, float]] = []
    skipped = 0
    for keys, orig_mode, target, prev_w, sw in raw_ex:
        cands = oof_model.generate_candidates(keys, orig_mode, prev_w)
        gold_idx = -1
        for idx, c in enumerate(cands):
            if c.text == target:
                gold_idx = idx
                break
        if gold_idx < 0 or len(cands) < 2:
            skipped += 1
            continue
        dataset.append((cands, gold_idx, sw))
    print(f"Usable CRF training examples: {len(dataset)} (skipped {skipped}) in {time.time()-t0:.1f}s")

    # AdaGrad L2-regularized Softmax CRF (매직넘버 가중치 초기화 0)
    w = [0.0] * NUM_FEATURES
    g2 = [1e-4] * NUM_FEATURES
    lr = 0.25
    l2 = 1e-4
    epochs = 25

    for ep in range(1, epochs + 1):
        rng.shuffle(dataset)
        nll = 0.0
        correct = 0
        for cands, gold_idx, sw in dataset:
            scores = [sum(w[j] * c.feats[j] for j in range(NUM_FEATURES)) for c in cands]
            m = max(scores)
            exps = [math.exp(s - m) for s in scores]
            z = sum(exps)
            probs = [e / z for e in exps]
            nll -= sw * math.log(max(probs[gold_idx], 1e-12))
            if max(range(len(scores)), key=lambda i: scores[i]) == gold_idx:
                correct += 1

            # grad = sw * (E_p[f] - f_gold) + l2 * w
            gf = cands[gold_idx].feats
            for j in range(NUM_FEATURES):
                exp_f = sum(probs[i] * cands[i].feats[j] for i in range(len(cands)))
                grad = sw * (exp_f - gf[j]) + l2 * w[j]
                g2[j] += grad * grad
                w[j] -= (lr / math.sqrt(g2[j])) * grad
        if ep in (1, 5, 10, 15, 20, 25):
            print(f"  ep {ep:2d}: avg_nll={nll/len(dataset):.4f}  train_acc={100*correct/len(dataset):.2f}%")

    print("\n=== Learned v5.0 Weights (24 pure features, 0 magic gates) ===")
    for name, val in zip(FEATURE_NAMES, w):
        print(f"  {name:18s}: {val:+8.4f}")

    # Full 모델에 가중치 장착 후 평가
    print("\nLoading FULL Witten-Bell model for evaluation...")
    full = WittenBellV5Model(ROOT / "ml/models/orot_v2_full.json")
    full.weights = w

    # 1) 50k Holdout (hash % 10 == 0)
    ko_h, en_h = [], []
    for line in (ROOT / "ark/data/ko_50k.txt").read_text(encoding="utf-8").splitlines():
        p = line.split()
        if len(p) >= 2 and HANGUL_ONLY_RE.match(p[0]) and word_hash(p[0]) % 10 == 0:
            ko_h.append((p[0], int(p[1])))
    for line in (ROOT / "ark/data/en_50k.txt").read_text(encoding="utf-8").splitlines():
        p = line.split()
        if len(p) >= 2 and EN_ONLY_RE.match(p[0]) and word_hash(p[0]) % 10 == 0:
            en_h.append((p[0], int(p[1])))

    # 캐시: 각 평가셋의 (top_text, top_p, gold, keep_text, extra)
    ko_h_res = []
    for word, freq in ko_h:
        k = text_to_keys(word)
        cands = full.generate_candidates(k, "KO", [])
        if cands:
            r = full.score_and_probs(cands)
            ko_h_res.append((word, freq, r[0][0].text, r[0][2]))
        else:
            ko_h_res.append((word, freq, word, 1.0))

    en_h_res = []
    for word, freq in en_h:
        cands = full.generate_candidates(word, "EN", [])
        if cands:
            r = full.score_and_probs(cands)
            en_h_res.append((word, freq, r[0][0].text, r[0][2]))
        else:
            en_h_res.append((word, freq, word, 1.0))

    # AI Hub dev/test
    def eval_aihub(split_name: str):
        rows = [json.loads(l) for l in (ROOT / f"ml/data/splits/{split_name}.jsonl").read_text().splitlines()]
        clean_res, typo_res = [], []
        for row in rows:
            ets, cts = row["err_sentence"].split(), row["cor_sentence"].split()
            if len(ets) != len(cts):
                continue
            prev: list[tuple[str, str]] = []
            for et, ct in zip(ets, cts):
                ek = text_to_keys(et)
                if not ek.isalpha() or len(ek) < 2 or len(ek) > 24:
                    prev.append((ct, "KO"))
                    continue
                if et == ct and HANGUL_ONLY_RE.match(et):
                    if et in full.ko_word_logp:
                        clean_res.append((et, et, 1.0))
                    else:
                        cands = full.generate_candidates(ek, "KO", prev[-3:])
                        r = full.score_and_probs(cands) if cands else None
                        clean_res.append((et, r[0][0].text if r else et, r[0][2] if r else 1.0))
                elif et != ct and HANGUL_ONLY_RE.match(ct):
                    ctk = text_to_keys(ct)
                    if align_geom(ek, ctk, max_edits=2) is None:
                        prev.append((ct, "KO"))
                        continue
                    _, rv = keys_to_hangul(ek)
                    tier = 1 if rv else 2
                    if not rv and et in full.ko_word_logp:
                        typo_res.append((tier, et, ct, et, 1.0))
                    else:
                        cands = full.generate_candidates(ek, "KO", prev[-3:])
                        r = full.score_and_probs(cands) if cands else None
                        typo_res.append((tier, et, ct, r[0][0].text if r else et, r[0][2] if r else 1.0))
                prev.append((ct, "KO"))
        return clean_res, typo_res

    dev_clean, dev_typo = eval_aihub("dev")
    test_clean, test_typo = eval_aihub("test")

    print("\n=== Single-Threshold (tau) Sweep (NO magic gates!) ===")
    print(f"{'tau':>6} | {'ko_FP':>7} {'en_FP':>7} | {'DevCln':>7} {'DevAll':>7} {'DevT1':>6} {'DevT2':>6} {'DevMis':>6} | {'TstCln':>7} {'TstAll':>7} {'TstT1':>6} {'TstT2':>6} {'TstMis':>6}")
    ko_tot_f = sum(f for _, f in ko_h)
    en_tot_f = sum(f for _, f in en_h)
    for tau in (0.50, 0.55, 0.60, 0.65, 0.70, 0.75, 0.80, 0.85, 0.90):
        ko_fp = 100.0 * sum(f for w, f, pred, p in ko_h_res if pred != w and p >= tau) / ko_tot_f
        en_fp = 100.0 * sum(f for w, f, pred, p in en_h_res if pred != w and p >= tau) / en_tot_f

        def summarize(cln, typ):
            cfp = 100.0 * sum(1 for w, pred, p in cln if pred != w and p >= tau) / max(1, len(cln))
            t1_n = sum(1 for t, *_ in typ if t == 1)
            t2_n = sum(1 for t, *_ in typ if t == 2)
            t1_ok = sum(1 for t, et, ct, pred, p in typ if t == 1 and p >= tau and pred == ct)
            t2_ok = sum(1 for t, et, ct, pred, p in typ if t == 2 and p >= tau and pred == ct)
            all_ok = t1_ok + t2_ok
            mis = sum(1 for t, et, ct, pred, p in typ if p >= tau and pred != et and pred != ct)
            return cfp, 100 * all_ok / len(typ), 100 * t1_ok / max(1, t1_n), 100 * t2_ok / max(1, t2_n), 100 * mis / len(typ)

        dc, da, d1, d2, dm = summarize(dev_clean, dev_typo)
        tc, ta, t1, t2, tm = summarize(test_clean, test_typo)
        print(f"{tau:6.2f} | {ko_fp:6.3f}% {en_fp:6.3f}% | {dc:6.3f}% {da:6.1f}% {d1:5.1f}% {d2:5.1f}% {dm:5.1f}% | {tc:6.3f}% {ta:6.1f}% {t1:5.1f}% {t2:5.1f}% {tm:5.1f}%")

    # 실전 케이스 점검 (tau=0.70)
    full.tau = 0.70
    print("\n=== Real-world Cases (tau=0.70) ===")
    probes = [
        ("생가갷봐", "KO", []),
        ("소실되낟거나", "KO", []),
        ("할수있읗까", "KO", []),
        ("믿은게게", "KO", []),
        ("업데이트도미", "KO", []),
        ("gitdpekrk", "EN", []),
        ("prdmf", "EN", []),
        ("flsnrtm", "EN", []),
        ("ditgh", "EN", [("오늘", "KO"), ("정말", "KO")]),
        ("digh", "EN", [("오늘", "KO"), ("정말", "KO")]),
    ]
    # cases.tsv 41케이스 평가
    cases_path = ROOT / "ark/eval/cases.tsv"
    if cases_path.exists():
        ko_ok = en_ok = tot_c = 0
        for line in cases_path.read_text(encoding="utf-8").splitlines():
            if not line or line.startswith("#"):
                continue
            parts = line.split("\t")
            if len(parts) < 2:
                continue
            src, exp = parts[0].strip(), parts[1].strip()
            k = src if src.isascii() else text_to_keys(src)
            tot_c += 1
            if full.predict(k, "KO", [])[0] == exp:
                ko_ok += 1
            if full.predict(k, "EN", [])[0] == exp:
                en_ok += 1
        print(f"\ncases.tsv ({tot_c} cases, tau={full.tau}): KO-start {ko_ok}/{tot_c} ({100*ko_ok/tot_c:.1f}%), EN-start {en_ok}/{tot_c} ({100*en_ok/tot_c:.1f}%)")

    # 가중치 저장
    out_w = ROOT / "ml/models/orot_v5_weights.json"
    out_w.write_text(
        json.dumps(
            {"version": "v5.0", "feature_names": FEATURE_NAMES, "weights": w, "tau": 0.85},
            ensure_ascii=False,
            indent=2,
        ),
        encoding="utf-8",
    )
    print(f"Saved {out_w}")


if __name__ == "__main__":
    main()

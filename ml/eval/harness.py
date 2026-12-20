#!/usr/bin/env python3
"""
오롯(Orot) ML 트랙 통합 평가 하네스.

측정 지표 (우선순위 순):
  1. [1순위] 정상 입력 오탐률 (False Positive Rate, 목표 <= 0.1%)
     - AI Hub dev/test 정답 문장의 정상 한국어 어절 (문맥 포함)
     - ark/data/ko_50k.txt 홀드아웃 10% (빈도 가중)
     - ark/data/en_50k.txt 홀드아웃 10% (빈도 가중)
  2. 한/영 전환 · 섞어쓰기 · 초성 · 문맥 (ark/eval/cases.tsv 41건)
  3. 두벌식 오타 교정률 (AI Hub dev/test PC 쿼티 단일 한글 어절, Tier1/Tier2 분리)
  4. 추론 지연시간 (µs / word)
"""
from __future__ import annotations

import json
import math
import re
import sys
import time
from collections import defaultdict
from dataclasses import dataclass
from pathlib import Path
from typing import Protocol

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "ml"))

from orot_ml.hangul import is_complete_hangul, keys_to_hangul, text_to_keys

PUNCT_STRIP = ".,!?;:\"'()[]{}<>~·…-—–/\\"
HANGUL_ONLY_RE = re.compile(r"^[가-힣]+$")
EN_ONLY_RE = re.compile(r"^[a-z]+$")


@dataclass
class Advice:
    text: str
    mode: str        # "KO" or "EN"
    reason: str      # "Keep" | "AutoLangSwitch" | "MixedLang" | "Choseong" | "TypoCorrection"
    score: float = 0.0


class WordAdvisor(Protocol):
    name: str

    def advise_word_end(
        self,
        keys: str,
        mode: str,
        prev_words: list[tuple[str, str]],  # [(text, mode), ...]
        app_profile: str = "Normal",
    ) -> Advice: ...


# ------------------------------------------------------------------
# Baseline 1: 기존 ark/model/keymodel.tsv (docs/MODEL.md 규칙 충실 재현)
# ------------------------------------------------------------------
class LegacyKeyModelAdvisor:
    name = "Baseline1_LegacyKeyModel"

    def __init__(self, tsv_path: Path | None = None) -> None:
        tsv_path = tsv_path or (ROOT / "ark" / "model" / "keymodel.tsv")
        self.gram_ko: dict[str, float] = {}
        self.gram_en: dict[str, float] = {}
        self.ctx_ko: dict[str, float] = defaultdict(float)
        self.ctx_en: dict[str, float] = defaultdict(float)
        for line in tsv_path.read_text(encoding="utf-8").splitlines():
            if not line:
                continue
            parts = line.split("\t")
            if len(parts) != 3:
                continue
            gram, ko_s, en_s = parts
            ko, en = float(ko_s), float(en_s)
            self.gram_ko[gram] = ko
            self.gram_en[gram] = en
            ctx = gram[:-1]
            self.ctx_ko[ctx] += ko
            self.ctx_en[ctx] += en
        self.beta = 30.0
        self.end_margin = 1.0
        self.context_bias = 3.0

    def _key_prob(self, seq: str, idx: int, is_ko: bool) -> float:
        p = 1.0 / 28.0
        g_map = self.gram_ko if is_ko else self.gram_en
        c_map = self.ctx_ko if is_ko else self.ctx_en
        for n in range(1, 5):
            if idx + 1 < n:
                break
            gram = seq[idx + 1 - n : idx + 1]
            ctx = gram[:-1]
            c_g = g_map.get(gram, 0.0)
            c_c = c_map.get(ctx, 0.0)
            p = (c_g + self.beta * p) / (c_c + self.beta)
        return p

    def score_keys(self, keys: str, end: bool = True) -> float:
        seq = "^" + keys.lower() + ("$" if end else "")
        total = 0.0
        for i in range(1, len(seq)):
            p_ko = self._key_prob(seq, i, True)
            p_en = self._key_prob(seq, i, False)
            total += math.log(p_ko) - math.log(p_en)
        return total

    def advise_word_end(
        self,
        keys: str,
        mode: str,
        prev_words: list[tuple[str, str]],
        app_profile: str = "Normal",
    ) -> Advice:
        default_text = keys_to_hangul(keys)[0] if mode == "KO" else keys
        if not keys or not re.fullmatch(r"[A-Za-z]+", keys):
            return Advice(default_text, mode, "Keep", 0.0)
        s = self.score_keys(keys, end=True)
        if prev_words:
            prev_mode = prev_words[-1][1]
            s += self.context_bias if prev_mode == "KO" else -self.context_bias
        if mode == "KO":
            if len(keys) >= 2 and s < -self.end_margin:
                return Advice(keys, "EN", "AutoLangSwitch", s)
        else:
            ko_text, violations = keys_to_hangul(keys)
            if s > self.end_margin and not violations:
                return Advice(ko_text, "KO", "AutoLangSwitch", s)
        return Advice(default_text, mode, "Keep", s)


# ------------------------------------------------------------------
# Baseline 2: 사용자가 만든 세그먼트 DP 프로토타입
# ------------------------------------------------------------------
class SegmentProtoAdvisor:
    name = "Baseline2_SegmentProto"

    KO_SUFFIX = set("""
    은 는 이 가 을 를 의 에 에서 에게 에게서 에다가 에다 로 으로 와 과 도 만
    까지 부터 처럼 보다 마다 조차 밖에 뿐 이나 나 이랑 랑 하고 이고 고 며
    하면서 해서 해 해요 했다 했어 한다 하면 입니다 이에요 예요 이다 다 요
    네요 군요 지요 죠 네 지 게 기 는데 인데 인데요 거든 든 지만 지만요
    """.split())

    KO_WORDS = set("""
    아 봐봐 안녕 감사합니다 오늘 내일 지금 여기 이거 그거 뭐 왜 어떻게 그리고
    하지만 그래서 그런데 사람 시간 문제 생각 사용 개발 코드 함수 변수 파일
    이름 값 결과 확인 수정 추가 삭제 변경 실행 오류 데이터 모델 학습 변환
    입력 출력 화면 설정 기능 방법 부분 전체 다른 같은 새로운 필요한 가능한
    많이 조금 정말 진짜 그냥 일단 먼저 나중에 다시 계속 바로 이미 아직
    한글 영어 한국어 전환 키보드 컴퓨터 프로그램 서비스 사용자 주인님
    """.split())

    EN_WORDS = set("""
    ai sms api url http https json xml sql css html js ts py rust swift java
    git github gitlab commit push pull merge rebase branch checkout clone fetch
    deploy build run test code data file model models server client app mac
    macos iphone keyboard input output error bug fix issue release version
    update main master dev develop feature hotfix tag log diff status add
    remove delete create read write open close start stop user users name
    value result function variable class object string int float bool true
    false null return import export async await hello world send please thanks
    the and for with from this that what why how when can could should would
    python kotlin golang docker linux ubuntu windows chrome slack notion
    token tokens prompt agent agents training inference dataset datasets
    """.split())

    SWITCH_COST = -2.5
    SEGMENT_COST = -0.8
    MARGIN = 1.5

    def _en_score(self, keys: str) -> float | None:
        low = keys.lower()
        if low in self.EN_WORDS:
            return 6.0 + 0.3 * len(keys)
        if keys.isupper() and len(keys) >= 2:
            return 5.0 + 0.3 * len(keys)
        if (
            len(keys) >= 4
            and re.search(r"[aeiou]", low)
            and not re.search(r"[^aeiou]{4,}", low)
        ):
            return 0.5 + 0.3 * len(keys)
        return None

    def _ko_score(self, keys: str, is_whole: bool, is_last: bool) -> float | None:
        text, violations = keys_to_hangul(keys)
        if violations:
            return None
        if text in self.KO_SUFFIX:
            return (6.0 + 0.3 * len(keys)) if is_last else None
        if text in self.KO_WORDS:
            return 6.0 + 0.3 * len(keys)
        if is_whole:
            return 1.0 + 0.3 * len(keys)
        return None

    def advise_word_end(
        self,
        keys: str,
        mode: str,
        prev_words: list[tuple[str, str]],
        app_profile: str = "Normal",
    ) -> Advice:
        default_text = keys_to_hangul(keys)[0] if mode == "KO" else keys
        n = len(keys)
        if n == 0 or not re.fullmatch(r"[A-Za-z]+", keys):
            return Advice(default_text, mode, "Keep", 0.0)

        neg = float("-inf")
        dp: list[list[tuple[float, list[tuple[int, str]] | None]]] = [
            [(neg, None)] * 3 for _ in range(n + 1)
        ]
        dp[0][2] = (0.0, [])
        for i in range(n):
            for last in range(3):
                base, segs = dp[i][last]
                if base == neg or segs is None:
                    continue
                for j in range(i + 1, n + 1):
                    piece = keys[i:j]
                    is_whole = i == 0 and j == n
                    is_last = j == n
                    for label in (1, 0):
                        if last == label:
                            continue
                        s = (
                            self._en_score(piece)
                            if label == 1
                            else self._ko_score(piece, is_whole, is_last)
                        )
                        if s is None:
                            continue
                        rendered = piece if label == 1 else keys_to_hangul(piece)[0]
                        if is_whole and label == 0 and rendered in self.KO_SUFFIX:
                            s -= 4.0
                        add = s + self.SEGMENT_COST
                        if last != 2 and last != label:
                            add += self.SWITCH_COST
                        cand_score = base + add
                        if cand_score > dp[j][label][0]:
                            dp[j][label] = (cand_score, segs + [(label, rendered)])

        best_score, best_segs = max((dp[n][0], dp[n][1]), key=lambda x: x[0])
        if best_segs is None:
            return Advice(default_text, mode, "Keep", 0.0)

        pure: list[tuple[float, list[tuple[int, str]]]] = []
        s_en = self._en_score(keys)
        if s_en is not None:
            pure.append((s_en + self.SEGMENT_COST, [(1, keys)]))
        s_ko = self._ko_score(keys, True, True)
        if s_ko is not None:
            ko_t = keys_to_hangul(keys)[0]
            if ko_t in self.KO_SUFFIX:
                s_ko -= 4.0
            pure.append((s_ko + self.SEGMENT_COST, [(0, ko_t)]))
        pure.append((0.0, [(-1, default_text)]))
        pure_score, pure_segs = max(pure, key=lambda x: x[0])
        margin = best_score - pure_score
        if len(best_segs) > 1 and margin <= self.MARGIN:
            best_segs = pure_segs

        result = "".join(t for _, t in best_segs)
        last_lbl = best_segs[-1][0]
        out_mode = "EN" if last_lbl == 1 else ("KO" if last_lbl == 0 else mode)
        if result == default_text:
            return Advice(result, out_mode, "Keep", margin)
        reason = "MixedLang" if len(best_segs) > 1 else "AutoLangSwitch"
        return Advice(result, out_mode, reason, margin)


# ------------------------------------------------------------------
# 평가 데이터 로더
# ------------------------------------------------------------------
def word_hash(w: str) -> int:
    h = 0
    for ch in w:
        h = (h * 31 + ord(ch)) & 0xFFFFFFFF
    return h


def load_freq_holdout(path: Path, is_ko: bool) -> list[tuple[str, str, int]]:
    """ark/data/{ko,en}_50k.txt에서 해시 % 10 == 0 인 홀드아웃 10% 로드."""
    items = []
    for line in path.read_text(encoding="utf-8").splitlines():
        parts = line.split()
        if len(parts) < 2:
            continue
        w, freq = parts[0], int(parts[1])
        if is_ko and not HANGUL_ONLY_RE.match(w):
            continue
        if not is_ko and not EN_ONLY_RE.match(w):
            continue
        if word_hash(w) % 10 != 0:
            continue
        keys = text_to_keys(w) if is_ko else w
        items.append((w, keys, freq))
    return items


def load_cases_tsv(path: Path) -> list[tuple[str, str, str]]:
    cases = []
    for line in path.read_text(encoding="utf-8").splitlines():
        if not line or line.startswith("#"):
            continue
        parts = line.split("\t")
        if len(parts) >= 3:
            cases.append((parts[0], parts[1], parts[2]))
    return cases


def load_split_jsonl(path: Path) -> list[dict]:
    rows = []
    with path.open("r", encoding="utf-8") as f:
        for line in f:
            rows.append(json.loads(line))
    return rows


# ------------------------------------------------------------------
# 통합 평가 실행기
# ------------------------------------------------------------------
def evaluate(advisor: WordAdvisor, split_name: str = "dev") -> dict:
    t0 = time.perf_counter()
    total_calls = 0

    # 1) ark/eval/cases.tsv (41건) — KO 모드 시작 & EN 모드 시작
    cases = load_cases_tsv(ROOT / "ark" / "eval" / "cases.tsv")
    case_ok_ko = 0
    case_ok_en = 0
    cat_stats: dict[str, list[int]] = defaultdict(lambda: [0, 0])  # [pass_both, total]

    for src_keys, expected, cat in cases:
        toks = src_keys.split()
        exp_toks = expected.split()
        for start_mode in ("KO", "EN"):
            cur_mode = start_mode
            prev: list[tuple[str, str]] = []
            outs = []
            for tk in toks:
                adv = advisor.advise_word_end(tk, cur_mode, prev)
                total_calls += 1
                outs.append(adv.text)
                prev.append((adv.text, adv.mode))
                cur_mode = adv.mode
            ok = " ".join(outs) == expected
            if start_mode == "KO":
                case_ok_ko += int(ok)
                ok_ko = ok
            else:
                case_ok_en += int(ok)
                ok_en = ok
        cat_stats[cat][1] += 1
        if ok_ko and ok_en:
            cat_stats[cat][0] += 1

    # 2) 정상 입력 오탐률 (50k holdout, 빈도 가중)
    ko_hold = load_freq_holdout(ROOT / "ark" / "data" / "ko_50k.txt", is_ko=True)
    en_hold = load_freq_holdout(ROOT / "ark" / "data" / "en_50k.txt", is_ko=False)

    ko_fp_w, ko_tot_w = 0, 0
    for w, keys, freq in ko_hold:
        adv = advisor.advise_word_end(keys, "KO", [])
        total_calls += 1
        ko_tot_w += freq
        if adv.text != w:
            ko_fp_w += freq

    en_fp_w, en_tot_w = 0, 0
    for w, keys, freq in en_hold:
        adv = advisor.advise_word_end(keys, "EN", [])
        total_calls += 1
        en_tot_w += freq
        if adv.text != w:
            en_fp_w += freq

    # 3) AI Hub split — 정상 문장 오탐률 + 두벌식 오타 교정률
    split_rows = load_split_jsonl(ROOT / "ml" / "data" / "splits" / f"{split_name}.jsonl")

    # 정상 문장 (고유 cor_sentence 기준으로 평가해 과다 중복 방지)
    seen_cor: set[str] = set()
    cor_tok_total, cor_tok_fp = 0, 0
    for row in split_rows:
        cs = row["cor_sentence"]
        if cs in seen_cor:
            continue
        seen_cor.add(cs)
        prev = []
        for raw_tok in cs.split():
            tok = raw_tok.strip(PUNCT_STRIP)
            if not tok or not HANGUL_ONLY_RE.match(tok):
                continue
            keys = text_to_keys(tok)
            adv = advisor.advise_word_end(keys, "KO", prev)
            total_calls += 1
            cor_tok_total += 1
            if adv.text != tok:
                cor_tok_fp += 1
            prev.append((tok, "KO"))

    # 오타 교정률 (단일 한글 어절 오타 전체)
    # 단, 원시 키열을 두벌식 조합기에 통과시킨 결과가 이미 정답과 같은 아티팩트는 제외
    t1_tot = t1_fix = t1_wrong = 0
    t2_tot = t2_fix = t2_wrong = 0
    for row in split_rows:
        for te in row["token_errors"]:
            et, ct = te["err"], te["cor"]
            ek = text_to_keys(et)
            raw_rendered, raw_viol = keys_to_hangul(ek)
            if raw_rendered == ct:
                continue
            prev = [(pw, "KO") for pw in te["prev_words"]]
            adv = advisor.advise_word_end(ek, "KO", prev)
            total_calls += 1
            if raw_viol:
                t1_tot += 1
                if adv.text == ct:
                    t1_fix += 1
                elif adv.text != raw_rendered:
                    t1_wrong += 1
            else:
                t2_tot += 1
                if adv.text == ct:
                    t2_fix += 1
                elif adv.text != raw_rendered:
                    t2_wrong += 1

    elapsed_us = (time.perf_counter() - t0) * 1e6 / max(total_calls, 1)

    res = {
        "name": advisor.name,
        "split": split_name,
        "fp_aihub_cor": cor_tok_fp / max(cor_tok_total, 1),
        "fp_aihub_counts": (cor_tok_fp, cor_tok_total),
        "fp_ko_50k": ko_fp_w / max(ko_tot_w, 1),
        "fp_en_50k": en_fp_w / max(en_tot_w, 1),
        "cases_ko_start": (case_ok_ko, len(cases)),
        "cases_en_start": (case_ok_en, len(cases)),
        "cases_by_cat": dict(cat_stats),
        "typo_t1": (t1_fix, t1_wrong, t1_tot),
        "typo_t2": (t2_fix, t2_wrong, t2_tot),
        "typo_all": (t1_fix + t2_fix, t1_wrong + t2_wrong, t1_tot + t2_tot),
        "us_per_word": elapsed_us,
    }
    print_report(res)
    return res


def print_report(r: dict) -> None:
    print(f"\n{'='*72}")
    print(f"MODEL: {r['name']}  (split={r['split']}, avg {r['us_per_word']:.1f} µs/word in Python)")
    print(f"{'='*72}")
    fp_c, fp_n = r["fp_aihub_counts"]
    print(f"[1순위] 정상 입력 오탐률 (목표 <= 0.10%):")
    print(f"  - AI Hub 정답 문장 KO 어절 : {r['fp_aihub_cor']*100:6.3f}%  ({fp_c}/{fp_n})")
    print(f"  - ko_50k holdout (빈도가중): {r['fp_ko_50k']*100:6.3f}%")
    print(f"  - en_50k holdout (빈도가중): {r['fp_en_50k']*100:6.3f}%")

    ck, cn = r["cases_ko_start"]
    ce, _ = r["cases_en_start"]
    print(f"\n[한/영·섞어쓰기·초성·문맥] ark/eval/cases.tsv ({cn}건):")
    print(f"  - KO 모드 시작: {ck}/{cn} ({ck/cn*100:.1f}%) | EN 모드 시작: {ce}/{cn} ({ce/cn*100:.1f}%)")
    cat_str = ", ".join(f"{k}:{v[0]}/{v[1]}" for k, v in r["cases_by_cat"].items())
    print(f"  - 양쪽 모드 모두 정답: {cat_str}")

    f1, w1, n1 = r["typo_t1"]
    f2, w2, n2 = r["typo_t2"]
    fa, wa, na = r["typo_all"]
    print(f"\n[두벌식 오타 교정률] AI Hub {r['split']} (n={na:,}):")
    print(f"  - Tier1 (조합 깨짐) : 교정 {f1/max(n1,1)*100:5.1f}% ({f1}/{n1}) | 오교정 {w1/max(n1,1)*100:4.1f}%")
    print(f"  - Tier2 (완성형)    : 교정 {f2/max(n2,1)*100:5.1f}% ({f2}/{n2}) | 오교정 {w2/max(n2,1)*100:4.1f}%")
    print(f"  - 전체              : 교정 {fa/max(na,1)*100:5.1f}% ({fa}/{na}) | 오교정 {wa/max(na,1)*100:4.1f}%")


if __name__ == "__main__":
    from orot_ml.decoder import OrotDecoder

    split = sys.argv[1] if len(sys.argv) > 1 else "dev"
    evaluate(LegacyKeyModelAdvisor(), split)
    evaluate(OrotDecoder(), split)

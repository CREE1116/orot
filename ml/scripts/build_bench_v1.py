#!/usr/bin/env python3
"""균형 잡힌 5개 부문 표준 벤치마크(`ml/data/bench_v1/`, 부문당 500건 = 총 2,500건) 생성기.

모든 트랙은 동일한 4컬럼 TSV 규격을 사용한다:
  init_mode \t keys \t gold \t category

- Track 1 (500건): 한↔영 자동 전환 (EN->KO 250 + KO->EN 250, Holdout 코퍼스)
- Track 2 (500건): 한영 섞어쓰기 (mixed_eval.tsv test에서 5개 카테고리 각 100건)
- Track 3 (500건): 두벌식 물리 타이밍 오타 pure3 (AI Hub test.jsonl에서 500건)
- Track 4 (500건): 컴퓨터·개발 실사용 (10개 카테고리 각 50건, KO/EN 및 문맥 혼합)
- Track 5 (500건): 정상어 보존 가드 (Holdout KO 250 + Holdout EN 250)
"""
from __future__ import annotations

import json
import random
import sys
from collections import defaultdict
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "ml"))
sys.path.insert(0, str(ROOT / "ml/proto"))

import seg_proto as sp
from orot_ml.hangul import SHIFT_PAIRS, keys_to_hangul, text_to_keys

OUT_DIR = ROOT / "ml/data/bench_v1"


def is_pure3_reachable(err_keys: str, cor_text: str) -> bool:
    """1-edit pure3(Shift/도치/중복삭제)로 cor_text에 도달 가능한지 검사."""
    n = len(err_keys)
    cands = set()
    if n >= 6 and err_keys[-2:] == err_keys[-4:-2]:
        cands.add(err_keys[:-2])
    for i in range(n):
        c = err_keys[i]
        sp_c = SHIFT_PAIRS.get(c)
        if sp_c:
            cands.add(err_keys[:i] + sp_c + err_keys[i + 1 :])
        if n >= 3:
            cl = c.lower()
            is_dtap = (i > 0 and err_keys[i - 1].lower() == cl) or (
                i + 1 < n and err_keys[i + 1].lower() == cl
            )
            if is_dtap and cl not in ("z", "g", "b"):
                cands.add(err_keys[:i] + err_keys[i + 1 :])
        if i + 1 < n and err_keys[i] != err_keys[i + 1]:
            cands.add(err_keys[:i] + err_keys[i + 1] + err_keys[i] + err_keys[i + 2 :])
    for ck in cands:
        t, v = keys_to_hangul(ck)
        if not v and t == cor_text:
            return True
    return False


def write_tsv(path: Path, rows: list[tuple[str, str, str, str]]) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    with path.open("w", encoding="utf-8", newline="\n") as f:
        f.write("# init_mode\tkeys\tgold\tcategory\n")
        for m, k, g, c in rows:
            f.write(f"{m}\t{k}\t{g}\t{c}\n")
    print(f"Wrote {path.relative_to(ROOT)}: {len(rows)} cases")


def main() -> None:
    rng = random.Random(2026)
    ko_holdout = sp.load_ko(1500, random.Random(0))[:1000]
    en_holdout = sp.load_en(1500, random.Random(0))[:1000]

    # ── Track 1: 한↔영 자동 전환 (500건: EN->KO 250 + KO->EN 250) ──
    ko_words = []
    seen_ko = set()
    for s in ko_holdout:
        for w in s.split():
            if len(w) >= 2 and all("가" <= ch <= "힣" for ch in w) and w not in seen_ko:
                ks = text_to_keys(w)
                if ks and ks.isalpha() and 4 <= len(ks) <= 18:
                    seen_ko.add(w)
                    ko_words.append((w, ks))
    en_words = []
    seen_en = set()
    for s in en_holdout:
        for w in s.split():
            if w.isalpha() and w.isascii() and 3 <= len(w) <= 16 and w.lower() not in seen_en:
                seen_en.add(w.lower())
                en_words.append(w)

    rng.shuffle(ko_words)
    rng.shuffle(en_words)
    t1: list[tuple[str, str, str, str]] = []
    for w, ks in ko_words[:250]:
        t1.append(("EN", ks + " ", w + " ", "en_to_ko"))
    for w in en_words[:250]:
        t1.append(("KO", w + " ", w + " ", "ko_to_en"))
    write_tsv(OUT_DIR / "track1_switch.tsv", t1)

    # ── Track 2: 한영 섞어쓰기 (500건: mixed_eval test 5카테고리 × 100건) ──
    by_cat: dict[str, list[tuple[str, str, str, str]]] = defaultdict(list)
    for line in (ROOT / "ml/data/mixed_eval.tsv").read_text(encoding="utf-8").splitlines():
        parts = line.split("\t")
        if len(parts) >= 5 and parts[0] == "test":
            _, k, m, g, cat = parts[:5]
            by_cat[cat].append((m, k + " ", g + " ", cat))
    t2: list[tuple[str, str, str, str]] = []
    for cat in sorted(by_cat):
        items = by_cat[cat]
        rng.shuffle(items)
        t2.extend(items[:100])
    write_tsv(OUT_DIR / "track2_mixed.tsv", t2)

    # ── Track 3: 두벌식 타이밍 오타 pure3 (500건, AI Hub test.jsonl) ──
    t3: list[tuple[str, str, str, str]] = []
    seen_t3 = set()
    with (ROOT / "ml/data/splits/test.jsonl").open(encoding="utf-8") as f:
        for line in f:
            if len(t3) >= 500:
                break
            row = json.loads(line)
            for te in row.get("token_errors", []):
                if len(t3) >= 500:
                    break
                err, cor = te["err"], te["cor"]
                if (err, cor) in seen_t3:
                    continue
                ek = text_to_keys(err)
                if not ek or not ek.isalpha() or not (3 <= len(ek) <= 20):
                    continue
                if is_pure3_reachable(ek, cor):
                    seen_t3.add((err, cor))
                    cat = "pure3_jamo" if te.get("has_jamo") else "pure3_syll"
                    t3.append(("KO", ek + " ", cor + " ", cat))
    write_tsv(OUT_DIR / "track3_typo.tsv", t3)

    # ── Track 4: 컴퓨터·개발 실사용 (500건: 10카테고리 × 50건) ──
    verbs = ["get", "set", "fetch", "load", "save", "parse", "render", "handle", "update", "create", "delete", "check", "build", "init", "sync", "run", "find", "map", "sort", "open"]
    nouns = ["User", "Data", "Config", "State", "Token", "Model", "Engine", "Cache", "Event", "Query", "Index", "Store", "Item", "Node", "File", "Path", "Key", "Mode", "Text", "List"]
    josa = [("dp", "에"), ("dptj", "에서"), ("dmfh", "으로"), ("fh", "로"), ("dmf", "을"), ("fmf", "를"), ("rk", "가"), ("sms", "는")]
    exts = ["rs", "py", "ts", "tsx", "js", "md", "html", "css", "json", "toml", "yaml", "sh", "sql", "txt"]
    dirs = ["src", "docs", "crates", "tests", "scripts", "assets", "components", "utils", "config", "models"]
    domains = ["github.com", "google.com", "naver.com", "openai.com", "rust-lang.org", "docs.rs", "npmjs.com", "apple.com", "cloudflare.com", "vercel.com"]
    cli_cmds = [
        "git status", "git commit -m", "git push origin", "git pull rebase", "git checkout main",
        "cargo test --release", "cargo build --release", "cargo check --workspace",
        "npm run dev", "npm install react", "npm run build", "npx tsc --noEmit",
        "docker compose up", "docker build -t", "python3 main.py", "pip install numpy",
        "brew install cask", "curl -sL", "ssh root@server", "ls -la",
        "mkdir -p build", "rm -rf dist", "cat README.md", "grep -rn error",
        "chmod +x install.sh",
    ]
    t4: list[tuple[str, str, str, str]] = []

    # 4-1. camelCase / PascalCase (50)
    for i in range(50):
        v, n1 = verbs[i % len(verbs)], nouns[(i * 3) % len(nouns)]
        ident = (v.capitalize() + n1) if i % 3 == 0 else (v + n1)
        m = "KO" if i % 2 == 0 else "EN"
        t4.append((m, ident + " ", ident + " ", "camelCase"))

    # 4-2. camel+조사 (50)
    for i in range(50):
        v, n1 = verbs[(i * 2) % len(verbs)], nouns[(i * 5) % len(nouns)]
        ident = (v.capitalize() + n1) if i % 2 == 0 else (v + n1)
        jk, jko = josa[i % len(josa)]
        m = "KO" if i % 2 == 0 else "EN"
        t4.append((m, ident + jk + " ", ident + jko + " ", "camel+josa"))

    # 4-3. snake_case (50)
    for i in range(50):
        a, b = verbs[(i * 3) % len(verbs)], nouns[(i * 7) % len(nouns)].lower()
        ident = f"{a}_{b}"
        m = "KO" if i % 2 == 0 else "EN"
        t4.append((m, ident + " ", ident + " ", "snake_case"))

    # 4-4. kebab-case (50: EN 40 + KO hyphen guard 10)
    for i in range(40):
        a, b = verbs[(i * 5) % len(verbs)], nouns[(i * 3) % len(nouns)].lower()
        ident = f"{a}-{b}"
        m = "KO" if i % 2 == 0 else "EN"
        t4.append((m, ident + " ", ident + " ", "kebab-case"))
    ko_hyph = [("한글", "단어"), ("자동", "전환"), ("오타", "교정"), ("입력", "방식"), ("설정", "메뉴"),
               ("문맥", "기반"), ("실시간", "처리"), ("개발", "환경"), ("사용자", "경험"), ("성능", "측정")]
    for a, b in ko_hyph:
        t4.append(("KO", f"{text_to_keys(a)}-{text_to_keys(b)} ", f"{a}-{b} ", "kebab-case"))

    # 4-5. filename (50)
    fnames = ["README", "index", "package", "Cargo", "main", "lib", "config", "model", "style", "schema",
              "router", "client", "server", "worker", "helper", "parser", "engine", "deploy", "build", "setup",
              "docker", "license", "readme", "types", "utils"]
    for i in range(50):
        fn = f"{fnames[i % len(fnames)]}.{exts[i % len(exts)]}"
        m = "KO" if i % 2 == 0 else "EN"
        t4.append((m, fn + " ", fn + " ", "filename"))

    # 4-6. path (50)
    for i in range(50):
        d1 = dirs[i % len(dirs)]
        fn = f"{fnames[(i * 2) % len(fnames)]}.{exts[(i * 3) % len(exts)]}"
        pth = f"{d1}/{fn}"
        m = "KO" if i % 2 == 0 else "EN"
        t4.append((m, pth + " ", pth + " ", "path"))

    # 4-7. url (50)
    for i in range(50):
        dom = domains[i % len(domains)]
        sub = dirs[(i * 3) % len(dirs)]
        if i % 3 == 0:
            u = f"https://{dom}/{sub}"
        elif i % 3 == 1:
            u = f"www.{dom}"
        else:
            u = f"localhost:{3000 + (i % 9) * 100}"
        m = "KO" if i % 2 == 0 else "EN"
        t4.append((m, u + " ", u + " ", "url"))

    # 4-8. email (50)
    users = ["admin", "dev", "hello", "contact", "support", "info", "team", "user", "test", "work",
             "kim", "lee", "park", "choi", "jung", "min", "jun", "seo", "han", "yoon",
             "alex", "chris", "sam", "jordan", "taylor"]
    for i in range(50):
        em = f"{users[i % len(users)]}@{domains[i % len(domains)]}"
        m = "KO" if i % 2 == 0 else "EN"
        t4.append((m, em + " ", em + " ", "email"))

    # 4-9. cli (50)
    for i in range(50):
        cmd = cli_cmds[i % len(cli_cmds)]
        m = "KO" if i % 2 == 0 else "EN"
        t4.append((m, cmd + " ", cmd + " ", "cli"))

    # 4-10. mixed_ctx & typo_ctx (50)
    ctx_pairs = [
        ("KO", "dhsmf gitdptj ", "오늘 git에서 "),
        ("EN", "gitdptj ", "git에서 "),
        ("KO", "dhsmf gitdtpj ", "오늘 git에서 "),
        ("EN", "gitdtpj ", "git에서 "),
        ("KO", "prdmf dhffuTek ", "pr을 올렸다 "),
        ("KO", "githubrktj qhkTdj ", "github가서 봤어 "),
        ("KO", "APIfmfcommit ", "API를commit "),
        ("KO", "dhsmf user_id qhk ", "오늘 user_id 봐 "),
        ("KO", "README.md qhkTek ", "README.md 봤다 "),
        ("KO", "dkssud, git qhk! ", "안녕, git 봐! "),
    ]
    for i in range(50):
        m, k, g = ctx_pairs[i % len(ctx_pairs)]
        t4.append((m, k, g, "mixed_ctx"))

    write_tsv(OUT_DIR / "track4_computer.tsv", t4)

    # ── Track 5: 정상어 보존 / 오탐 방어 (500건: KO 250 + EN 250) ──
    t5: list[tuple[str, str, str, str]] = []
    for w, ks in ko_words[250:500]:
        t5.append(("KO", ks + " ", w + " ", "guard_ko"))
    for w in en_words[250:500]:
        t5.append(("EN", w + " ", w + " ", "guard_en"))
    write_tsv(OUT_DIR / "track5_guard.tsv", t5)


if __name__ == "__main__":
    main()

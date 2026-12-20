#!/usr/bin/env python3
"""
AI Hub 71560 (인터페이스별 고빈도 오류 교정 데이터) 중
오탈자(TL_오탈자, VL_오탈자) 및 자동생성오류(TL_자동생성오류) 라벨링 데이터만
선별 다운로드·병합·압축해제하는 스크립트.

macOS에서 aihubshell의 GNU sort/find 호환성 문제로 .part 병합이 0바이트로
깨지는 문제를 피하기 위해 Python 표준 라이브러리로 안전하게 병합합니다.
"""
from __future__ import annotations

import os
import re
import shutil
import subprocess
import tarfile
import unicodedata
import zipfile
from collections import defaultdict
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
DATA_DIR = ROOT / "ml" / "data"
RAW_DIR = DATA_DIR / "raw"
EXTRACTED_DIR = DATA_DIR / "extracted"

DATASET_KEY = "71560"
# 485540: TL_오탈자.zip (8 MB)
# 485552: VL_오탈자.zip (1 MB)
# 485542: TL_자동생성오류.zip (4 MB)
FILE_KEYS = "485540,485552,485542"
DOWNLOAD_URL = f"https://api.aihub.or.kr/down/0.6/{DATASET_KEY}.do?fileSn={FILE_KEYS}"


def load_api_key() -> str:
    key = os.environ.get("AIHUB_APIKEY", "").strip()
    if key:
        return key
    env_path = ROOT / ".env"
    if env_path.exists():
        for line in env_path.read_text(encoding="utf-8").splitlines():
            line = line.strip()
            if not line or line.startswith("#") or "=" not in line:
                continue
            k, v = line.split("=", 1)
            if k.strip() == "AIHUB_APIKEY":
                return v.strip().strip('"').strip("'")
    raise RuntimeError("AIHUB_APIKEY가 환경변수 또는 .env에 설정되어 있지 않습니다.")


def download_tar(api_key: str, dest_tar: Path) -> None:
    dest_tar.parent.mkdir(parents=True, exist_ok=True)
    cmd = [
        "curl", "-fL", "-sS",
        "-H", f"apikey:{api_key}",
        "-o", str(dest_tar),
        DOWNLOAD_URL,
    ]
    print(f"[1/4] Downloading AI Hub {DATASET_KEY} (fileSn={FILE_KEYS})...")
    subprocess.run(cmd, check=True)
    print(f"      Downloaded {dest_tar.stat().st_size / (1024 * 1024):.2f} MB")


def extract_and_merge(tar_path: Path, raw_dir: Path) -> list[Path]:
    print("[2/4] Extracting tar archive...")
    with tarfile.open(tar_path, "r") as tf:
        tf.extractall(path=raw_dir)
    tar_path.unlink(missing_ok=True)

    print("[3/4] Merging .part* files...")
    groups: dict[Path, list[tuple[int, Path]]] = defaultdict(list)
    part_re = re.compile(r"^(.*)\.part(\d+)$")
    for p in raw_dir.rglob("*.part*"):
        if not p.is_file():
            continue
        m = part_re.match(p.name)
        if not m:
            continue
        base_name, idx = m.group(1), int(m.group(2))
        groups[p.parent / base_name].append((idx, p))

    zips: list[Path] = []
    for out_path, parts in sorted(groups.items()):
        parts.sort(key=lambda x: x[0])
        with out_path.open("wb") as out_f:
            for _, part_p in parts:
                with part_p.open("rb") as in_f:
                    shutil.copyfileobj(in_f, out_f)
                part_p.unlink()
        size_mb = out_path.stat().st_size / (1024 * 1024)
        print(f"      Merged {out_path.name} ({size_mb:.2f} MB)")
        zips.append(out_path)
    return zips


def extract_zips(zips: list[Path], extracted_dir: Path) -> None:
    print("[4/4] Extracting zip files...")
    extracted_dir.mkdir(parents=True, exist_ok=True)
    name_map = {
        "TL_오탈자.zip": "TL_typo",
        "VL_오탈자.zip": "VL_typo",
        "TL_자동생성오류.zip": "TL_auto",
    }
    for zp in zips:
        norm_name = unicodedata.normalize("NFC", zp.name)
        sub = name_map.get(norm_name, zp.stem)
        target = extracted_dir / sub
        if target.exists():
            shutil.rmtree(target)
        target.mkdir(parents=True, exist_ok=True)
        with zipfile.ZipFile(zp, "r") as zf:
            zf.extractall(target)
            print(f"      {norm_name} -> {target.relative_to(ROOT)} ({len(zf.namelist())} files)")


def main() -> None:
    api_key = load_api_key()
    if RAW_DIR.exists():
        shutil.rmtree(RAW_DIR)
    RAW_DIR.mkdir(parents=True, exist_ok=True)
    tar_path = RAW_DIR / "download.tar"
    download_tar(api_key, tar_path)
    zips = extract_and_merge(tar_path, RAW_DIR)
    extract_zips(zips, EXTRACTED_DIR)
    print("Done.")


if __name__ == "__main__":
    main()

<div align="center">

<img width="108" alt="Orot" src="site/assets/AppIcon.svg" />

# Orot (오롯)

**Thoughts in one unbroken flow — a lightweight macOS Korean/English IME**

Dubeolsik typo mitigation · Discord & Electron stability · Seamless KO/EN switching — powered by a cross-platform Rust core and a thin Swift `InputMethodKit` shell.

[![Website](https://img.shields.io/badge/Website-cree1116.github.io/orot-15803D?style=for-the-badge)](https://cree1116.github.io/orot/)
[![Platform](https://img.shields.io/badge/macOS-Apple_Silicon-1d1d1f?style=for-the-badge&logo=apple&logoColor=white)](#install)
[![Core](https://img.shields.io/badge/Core-Rust-b7410e?style=for-the-badge&logo=rust&logoColor=white)](#architecture)

<b>English</b> · <a href="README.ko.md">한국어</a> &nbsp;|&nbsp;
<a href="https://cree1116.github.io/orot/">Website</a> ·
<a href="#install">Install</a> ·
<a href="docs/DESIGN.md">Design Doc</a> ·
<a href="docs/ML_HANDOFF.md">ML Track</a>

</div>

---

## Three Core Goals

1. **Dubeolsik Typo Mitigation** — Quietly fixes frequent Shift misses (`햇다` → `했다`), transpositions, and adjacent key slips with an explainable, non-neural probabilistic model. **Never corrupting valid input (false positive ≤ 0.1%)** is priority #1.
2. **Discord & Electron Stability** — Auto-detects Discord (Slate), Slack, Notion, and VS Code, eliminating `compositionend` / `keydown` races on `Space`, `Enter`, and navigation keys to prevent dropped, duplicated, or split syllables.
3. **Seamless KO/EN Switching** — 0ms `Caps Lock` switching with a single locked input source and an instant menubar `한` / `A` indicator. Handles mixed tokens (`shift가`), connectors (`n-gram`, `don't`), and choseong (`ㅇㅇ`) naturally.

## Everyday Details

- **Backtick (`` ` ``) instead of `₩` in Korean mode** (`Shift` still produces `~`).
- **Caps Lock**: tap for 0ms KO/EN switch; hold 0.5s to toggle Caps Lock (produces double consonants/vowels when active in Korean).
- **Single locked input source + menubar `한` / `A`**: skips slow macOS input source switching with zero mid-word commit flicker.
- **Smart mid-word switching**: reverts only when Orot auto-switched the word; otherwise commits the prefix cleanly and switches from the next key (`shift` + Caps Lock + `가` → `shift가`).
- **Native macOS `⌫` & `ESC` to English**: jamo-by-jamo for the active syllable, whole-syllable for preceding ones; `ESC` switches to English for Vim/terminal users.
- **100% local · < 1ms/key**: zero network requests, zero telemetry.

---

## Install

> macOS (Apple Silicon) · Rust + Swift Command Line Tools

```sh
git clone https://github.com/CREE1116/orot.git
cd orot
cargo test
./macos/install.sh
```

1. Open **System Settings → Keyboard → Input Sources → Edit → `+`** and add **Korean → Orot**.
2. Turn off **"Use the Caps Lock key to switch to and from ABC"** and keep **Orot** as your active input source.
3. Click the menubar `한` / `A` icon to open **Orot Settings…** or save privacy-safe **Diagnostic Logs (`diag.tsv`)**.

---

## Architecture (2-Track)

```text
Swift IMK (macos/OrotIM) ── C FFI (crates/orot-ffi) ──▶ Rust Core (crates/orot-core) ── Advisor trait ──▶ Non-Neural ML (crates/orot-ml)
```

- [crates/orot-core](crates/orot-core): Cross-platform Rust core (Dubeolsik composer, macOS backspace, Electron-safe engine, `Advisor` trait, ring-buffer diagnostics)
- [crates/orot-ffi](crates/orot-ffi): Static C FFI bridge (`liborot_ffi.a`, `orot.h`)
- [macos/OrotIM](macos/OrotIM): Thin Swift `InputMethodKit` shell, app detector, HID Caps Lock mapper, menubar `한`/`A`, Settings & Onboarding UI
- [docs/DESIGN.md](docs/DESIGN.md) · [docs/ML_HANDOFF.md](docs/ML_HANDOFF.md) · [docs/MODEL.md](docs/MODEL.md)

## Data Attribution

Word frequency lists in `ark/data` are from [hermitdave/FrequencyWords](https://github.com/hermitdave/FrequencyWords) (OpenSubtitles 2018), CC-BY-SA 4.0.

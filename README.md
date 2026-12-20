<div align="center">

<img width="108" alt="Orot" src="site/assets/AppIcon.svg" />

# Orot (오롯)

**Type in Korean and English without breaking your flow.**

No subscriptions, no cloud uploads. Orot quietly handles language switching, common Korean typing slips, and Discord/Electron glitches — 100% locally on your Mac.

[![Website](https://img.shields.io/badge/Website-cree1116.github.io/orot-15803D?style=for-the-badge)](https://cree1116.github.io/orot/)
[![Platform](https://img.shields.io/badge/macOS-Apple_Silicon-1d1d1f?style=for-the-badge&logo=apple&logoColor=white)](#install)

<b>English</b> · <a href="README.ko.md">한국어</a> &nbsp;|&nbsp;
<a href="https://cree1116.github.io/orot/">Website</a> ·
<a href="#install">Install</a> ·
<a href="#for-developers">For Developers</a>

</div>

---

## Why Orot?

Built to fix the three most annoying parts of typing Korean on macOS at the same time:

- **Effortless Korean/English switching**: Zero delay, zero dropped keys on `Caps Lock`. Keep your Mac locked to Orot alone and see `한` / `A` right in your menu bar.
- **Fewer everyday Korean typos**: Gently catches common Dubeolsik slips like missed Shift keys (`햇다` → `했다`) without ever messing up words you typed right.
- **Less broken Korean in Discord, Slack, and Notion**: Reduces the infamous last-character duplication, disappearing syllables, and split letters when hitting Space or Enter in Electron apps.

## How it types

| What you type | What Orot enters |
| :--- | :--- |
| Typing `dkssud` while stuck in English | `안녕` |
| Typing `shiftrk` without switching | `shift가` |
| Missing Shift on `햇다` | `했다` |
| Hyphenated words like `n-gram` or `don't` | Stays intact as `n-gram`, `don't` |
| `shift` → Caps Lock → `가` | Keeps `shift` intact and outputs `shift가` |
| Pressing `Enter` right after `안녕` in Discord | Sends `안녕` cleanly without duplication or loss |

## Everyday details

- **Backtick (`` ` ``) instead of `₩` in Korean mode**: No more broken code blocks or terminal commands (`Shift` still types `~`).
- **Caps Lock**: Tap for instant switching, hold 0.5s for real Caps Lock. While Caps Lock is on, Korean mode types double consonants/vowels effortlessly.
- **Familiar macOS Backspace (`⌫`)**: Deletes the active character jamo-by-jamo and earlier characters whole.
- **ESC to English**: One tap returns to English for Vim and terminal users.
- **100% on your Mac**: Nothing you type ever leaves your computer. Works completely offline.

---

## Install

> macOS (Apple Silicon) · Early source install

```sh
git clone https://github.com/CREE1116/orot.git
cd orot
./macos/install.sh
```

1. Open **System Settings → Keyboard → Input Sources → Edit → `+`** and add **Korean → Orot**.
2. Turn off **"Use the Caps Lock key to switch to and from ABC"** and keep **Orot** selected.
3. Click `한` / `A` in the menu bar anytime to open **Orot Settings…**.

---

<details>
<summary id="for-developers"><strong>For Developers (Architecture & Docs)</strong></summary>

- **Core**: Cross-platform Rust (`crates/orot-core`, `crates/orot-ffi`) — Dubeolsik composer, Electron-safe engine, non-neural ML `Advisor` trait, privacy-safe diagnostics ring buffer.
- **macOS Shell**: Thin Swift `InputMethodKit` (`macos/OrotIM`) — app profile detection, HID Caps Lock remapping, menubar UI, Settings & Onboarding.
- **Docs**: [docs/DESIGN.md](docs/DESIGN.md) · [docs/ML_HANDOFF.md](docs/ML_HANDOFF.md) · [docs/MODEL.md](docs/MODEL.md)
- **Data**: Word frequency lists in `ark/data` are from [hermitdave/FrequencyWords](https://github.com/hermitdave/FrequencyWords) (OpenSubtitles 2018), CC-BY-SA 4.0.

</details>

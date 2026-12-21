<div align="center">

<img width="96" alt="Orot" src="site/assets/AppIcon.svg" />

# Orot (오롯)

**Think, uninterrupted.**

[![Website](https://img.shields.io/badge/Try_Live-cree1116.github.io/orot-141413?style=for-the-badge)](https://cree1116.github.io/orot/)
[![Release](https://img.shields.io/badge/Release-v0.4.0-D64026?style=for-the-badge)](https://github.com/CREE1116/orot/releases/latest)
[![Platform](https://img.shields.io/badge/macOS-Apple_Silicon-1d1d1f?style=for-the-badge&logo=apple&logoColor=white)](#install)

<a href="README.md">한국어</a> · <b>English</b> &nbsp;|&nbsp;
<a href="#behavior">Behavior</a> ·
<a href="#install">Install</a> ·
<a href="#model--personalization--updates">Model & Updates</a> ·
<a href="#docs">Docs</a>

</div>

---

A 100% local macOS Korean/English input method.  
Handles KO/EN switching, Dubeolsik typo care, and Discord/Electron Korean glitch mitigation inside one Rust engine.

## Behavior

| Input | Output | Note |
| :--- | :--- | :--- |
| `dkssud` in English mode | `안녕` | Auto KO/EN switch |
| `shiftrk`, `prdmf` | `shift가`, `pr을` | Mixed KO/EN words |
| `gotek` (missed Shift) | `했다` | Dubeolsik typo fix |
| `n-gram`, `don't`, `foo_bar` | Kept intact | Connector punctuation stays in token |
| `shift` → `Caps Lock` → `rk` | `shift가` | Preserves manual prefix and switches from next key |
| `Caps Lock` on auto-changed word | Reverted | Only flips words Orot auto-changed |
| `ㅇㅇ`, `ㅋㅋ` | Kept intact | Choseong abbreviations preserved |
| `안녕` + `Enter` in Discord | `안녕` | Synchronous boundary commit |

### Key behavior

- **`Caps Lock`**: Tap = KO/EN switch (0ms) · hold `0.5s` = Caps Lock · while active in Korean = double consonants/vowels (`ㅃㅉㄸㄲㅆㅒㅖ`)
- **Korean mode `` ` ``**: Outputs `` ` `` instead of `₩` (`Shift` = `~`)
- **`⌫`**: Jamo-by-jamo on the active syllable, whole syllable before it (`값이` = 3 strokes)
- **`ESC`**: Switch to English (toggleable)
- **Single input source**: Keep macOS locked to **Orot**; menu bar shows `한` / `A`

---

## Install

### Homebrew (recommended)
```sh
brew tap CREE1116/orot https://github.com/CREE1116/orot
brew install --cask orot
```

### DMG
Download `OrotIM-0.4.0-macos.dmg` from the [latest release](https://github.com/CREE1116/orot/releases/latest) and run `install.command`, or copy `OrotIM.app` into `~/Library/Input Methods/`.

### Build from source
```sh
git clone https://github.com/CREE1116/orot.git
cd orot
./macos/install.sh
```

### Setup
1. **System Settings → Keyboard → Input Sources → Edit → `+`** → add **Korean → Orot**
2. Turn off **"Use the Caps Lock key to switch to and from ABC"**
3. Click `한` / `A` in the menu bar to open **Orot Settings…**

> **Not showing up in System Settings?** Log out and log back in after running `install.sh` / `install.command`.  
> **Still seeing Electron glitches?** Enable *Electron 1-syllable safe mode* in Settings (trades ML whole-word context for aggressive flushing) or export `diag.tsv`.

---

## Model · Personalization · Updates

- **`.orot` hot-swap**: Drop a new `model.orot` at `~/Library/Application Support/orot/model.orot` or pick one via Settings → `교체…` to reload without restart. Identified by `[META]` (`name`/`version`) inside the file; invalid files safely keep the current model.
- **On-device personalization**: Stored locally at `~/Library/Application Support/orot/personal.tsv`. Backspacing an auto-changed word feeds the full original key sequence back to reduce repeats. Manage entries via **배운 단어 보기…** (search, delete, reset).
- **Update alerts**: Checks GitHub Releases 10s after launch and every 6 hours. Lets you hot-swap `model.orot` directly or open the latest DMG.
- **Privacy**: Keystrokes, learned words, and diagnostics never leave your machine. (Auto update check only queries GitHub Releases and can be toggled off.)

---

## Docs

- [Architecture & Porting Guide (`docs/ARCHITECTURE.md`)](docs/ARCHITECTURE.md) — crate layout, key pipeline, macOS IMK notes, Linux(Fcitx5/IBus) & Windows(TSF) porting
- [`.orot` Format & FFI Spec (`docs/OROT_FORMAT.md`)](docs/OROT_FORMAT.md) — section schema, atomic hot-swap rules, `orot.h` API
- [Design (`docs/DESIGN.md`)](docs/DESIGN.md) · [Model (`docs/MODEL.md`)](docs/MODEL.md) · [ML Handoff (`docs/ML_HANDOFF.md`)](docs/ML_HANDOFF.md) · [Font Handoff (`docs/FONT_HANDOFF.md`)](docs/FONT_HANDOFF.md)

**Data**: Word frequency lists in `ark/data` are from [hermitdave/FrequencyWords](https://github.com/hermitdave/FrequencyWords) (OpenSubtitles 2018, CC-BY-SA 4.0).

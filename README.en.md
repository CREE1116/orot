<div align="center">

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/assets/banner-dark.png" />
  <source media="(prefers-color-scheme: light)" srcset="docs/assets/banner-light.png" />
  <img alt="Orot (오롯) — Think, uninterrupted." src="docs/assets/banner-light.png" width="100%" />
</picture>

<br />

[![Try Live](https://img.shields.io/badge/Try_Live-cree1116.github.io/orot-141413?style=for-the-badge)](https://cree1116.github.io/orot/)
[![Release](https://img.shields.io/badge/Release-v0.8.0-D64026?style=for-the-badge)](https://github.com/CREE1116/orot/releases/latest)
[![Platforms](https://img.shields.io/badge/macOS_·_Windows-Linux_(Experimental)-242422?style=for-the-badge)](#platforms)
[![Typeface](https://img.shields.io/badge/Orot_Typeface-SIL_OFL_1.1-575652?style=for-the-badge)](https://cree1116.github.io/orot-fonts/)

<a href="README.md">한국어</a> · <b>English</b> &nbsp;|&nbsp;
<a href="#at-a-glance">Demo</a> ·
<a href="#platforms">Platforms</a> ·
<a href="#install">Install</a> ·
<a href="#model--personalization--privacy">Model &amp; Privacy</a> ·
<a href="#orot-typeface">Typeface</a> ·
<a href="#docs">Docs</a>

</div>

---

> **Think, uninterrupted.**  
> **Orot (오롯이)** *[adv.]* Whole, complete, without a missing piece.  
> A **100% local** Korean/English IME powered by a single pure-std Rust core (`orot-core` · `orot-ml`), supporting **macOS** and **Windows** today, with an experimental **Linux** build.

<br />

## At a Glance

<p align="center">
  <img src="docs/assets/demo.gif" alt="Orot Demo — Auto KO/EN switching, Dubeolsik typo care, mixed words" width="840" />
</p>

<p align="center">
  <sub>Try the real Rust → WebAssembly engine live in your browser → <a href="https://cree1116.github.io/orot/"><b>cree1116.github.io/orot</b></a></sub>
</p>

### Core Behavior (Shared Across All Platforms)

Orot edits quietly only when confident, and leaves ambiguous text untouched.

| Input | Output | Behavior |
| :--- | :--- | :--- |
| `tordrkr`, `dkssud` in English mode | `생각`, `안녕` | Auto KO/EN switching |
| `prdmf`, `githubdptj` without switching | `pr을`, `github에서` | Mixed English + Korean particles |
| `gotek` (missed Shift) | `했다` | Dubeolsik typo correction |
| `n-gram`, `don't`, `foo_bar`, URLs | Kept intact | Preserves identifiers, punctuation & URLs |
| `ㅋㅋ`, `ㅇㅇ`, `ㄹㅇ` | Kept intact | Preserves Hangul chat slang |
| `jfshea`, `githubjcnt` in Sebeolsik Final | `안녕`, `github에서` | Pick the layout in settings; the same model decides (typo repair is Dubeolsik only) |
| Hanja key after `학교` (`⌥Return` on Mac) | `學校`, `🏫` … | Turns the word being typed, or selected text, into Hanja, symbols or emoji, or flips KO/EN again (`ㅗ디ㅣㅐ` → `hello`) |
| `⌫` or language key after auto-edit | Reverted + learned | Immediately remembered so it won't repeat |

### Accuracy

| Category (%) | **Orot 0.7.0** | Orot 0.6.12 (`v16.1`) | Araso (`5cee732`, fixSlips) | Araso (`5cee732`, default) |
| :--- | :---: | :---: | :---: | :---: |
| Word switching (`switch`) | 99.1 | 99.2 | **99.6** | **99.6** |
| Mixed Korean-English (`mixed`) | **97.5** | **97.5** | 75.8 | 76.4 |
| Typo correction (`typo`) | **78.2** | 75.7 | 32.7 | 0.0 |
| Code and identifiers (`code`) | **99.5** | **99.5** | 92.4 | 92.4 |
| Hard inputs (`hard`) | **96.7** | 95.8 | 78.2 | 70.3 |
| Clean input guard (`guard`) | 99.7 | **99.8** | 99.3 | 99.4 |
| **8-track mean (`TrackMean`)** | **96.3** | 95.9 | 84.7 | 79.7 |

Measured on the held-out `x4` split (30,644 cases) under identical conditions. Araso edges ahead slightly on plain switching, while Orot leads on mixed KO/EN, typo correction, code/identifiers, hard inputs, clean false positives (`0.15%` vs `0.42%`), and latency (`56.5 µs/w` vs `822.2 µs/w`). Full tables separated by language and typo mechanism are in [docs/BENCHMARK_BAYES_MBR.md](docs/BENCHMARK_BAYES_MBR.md) (previous results in [docs/BENCHMARK.md](docs/BENCHMARK.md)).

---

## Interface & Feel

<p align="center">
  <img src="docs/assets/ui-showcase.png" alt="Orot UI — macOS Settings, Windows TSF IME, Local Personalization" width="860" />
</p>

## Platforms

Orot shares one Rust core and `.orot` model across every desktop shell.

| Platform | Status | Native Shell | Installation | Notes |
| :--- | :---: | :--- | :--- | :--- |
| **macOS** | ✅ Available | InputMethodKit (`OrotIM.app`) | Homebrew Cask / DMG / Source | macOS 13 or later, Apple silicon and Intel. Single input source, `한`/`A` menu bar, key details, Electron fix |
| **Windows** | ✅ Available | TSF (`orot_tsf.dll` + `orot-daemon`) | Installer (`.exe`) | x64 and ARM64 (beta). Switch via `Win + Space`, auto-start daemon on login |
| **Linux** | 🧪 Experimental | Fcitx5 addon | `.deb` | Wayland · X11, [install guide](linux/README.md) |

---

## Install

### macOS

#### Homebrew (recommended)
```sh
brew tap CREE1116/orot https://github.com/CREE1116/orot
brew install --cask orot
```

#### DMG / Build from source
- **DMG**: Download `OrotIM-0.8.0-macos.dmg` from the [latest release](https://github.com/CREE1116/orot/releases/latest), open it, and double-click `OrotIM` to install. Later updates install from the menu bar → 업데이트 확인… (Check for updates).
- **From source**:
  ```sh
  git clone https://github.com/CREE1116/orot.git && cd orot
  ./macos/install.sh
  ```

#### Setup (macOS)
1. **System Settings → Keyboard → Input Sources → Edit → `+`** → add **Korean → Orot**
2. Turn off **"Use the Caps Lock key to switch to and from ABC"**
3. Click `한` / `A` in the menu bar to open **Orot Settings…**

<details>
<summary><b>macOS-specific key details &amp; troubleshooting</b></summary>

- **`Caps Lock`**: Tap = KO/EN switch (0ms) · hold `0.5s` = Caps Lock · while active in Korean = double consonants/vowels (`ㅃㅉㄸㄲㅆㅒㅖ`)
- **Korean mode `` ` ``**: Outputs `` ` `` instead of `₩` (`Shift` = `~`)
- **`⌫`**: Jamo-by-jamo on the active syllable, whole syllable before it
- **`⌥Return`**: Opens Hanja, symbol and emoji candidates while composing or with text selected; otherwise the app gets the key (toggleable)
- **`ESC`**: Switch to English immediately (toggleable for Vim/IDEs)
- **Electron final-syllable fix**: Synchronously commits composition before Space/Enter in Discord, Slack, and Notion to reduce duplicated final syllables. (Optionally enable *Electron 1-syllable safe mode* in Settings.)
- **Not appearing in Input Sources?** Log out and log back in after installing to refresh the system cache.

</details>

---

### Windows

#### Installer (recommended)
1. Download and run **`OrotIM-0.8.0-windows-x64-setup.exe`** from the [latest release](https://github.com/CREE1116/orot/releases/latest).  
   *(Registers the TSF input method and sets `orot-daemon` to start automatically on login.)*
2. Select **`오롯 (Orot)`** from the taskbar language indicator or press **`Win + Space`**.

3. Open settings from **오롯 설정** (Orot Settings) in the Start menu or the tray icon. When a new version is out you get a notification and can install it from there.

---

### Linux (experimental)

Fcitx5 package for Ubuntu 24.04 and Debian 13. Download `fcitx5-orot_0.8.0_amd64.deb` (`arm64` on ARM) from the [latest release](https://github.com/CREE1116/orot/releases/latest).

```sh
sudo apt install ./fcitx5-orot_0.8.0_amd64.deb
fcitx5 -r -d
```

See [linux/README.md](linux/README.md) for usage and building from source. Register **only Orot** in Fcitx5, or the language key will not work properly.

---

## Model · Personalization · Privacy

- **`.orot` hot-swap**: Drop in a new `model.orot` without reinstalling the app.
  - macOS: `~/Library/Application Support/orot/model.orot` (or Settings → 일반 → 모델 파일)
  - Windows: `%APPDATA%\Orot\model.orot`
  - On restart, both use whichever is newer: this file or the model inside the app.
- **Small, fast model file**: values are packed into bits and repeated prefixes are stored once, so the 6.6 MB file is read directly through `mmap`. See the [format document](docs/OROT_FORMAT.md) (Korean).
- **Learns the words you use**: Names and terms you have typed at least twice inform conversion and typo correction. Words you delete right away are not learned, and unused ones fade. Nothing typed in a terminal is learned. Review or delete the words on macOS and Windows, or turn learning off in Settings on any platform.
- **Your own words and snippets**: Add a word and it is recognized right away; add an expansion and it becomes a snippet (`ㅈㅅ` → `죄송합니다`). In manual mode only Hangul abbreviations expand.
- **Export and import**: Learned words, snippets and settings move in one file shared by macOS and Windows. On Linux, [put the file in place yourself](linux/README.md).
- **Remembers what you undo**: Undoing an auto-edit with `⌫` or the language key records the original key sequence locally (`personal.tsv`) so Orot won't touch that word again.
- **Privacy (0 byte)**: Keystrokes, learned words, and diagnostic logs never leave your machine. (The update check only queries GitHub Releases. You can turn it off on macOS; Windows checks once at login.)

---

## Orot Typeface

We also release **Orot Sebeol** (3-set) and **Orot Nebeol** (4-set), Hangul typefaces built under the typewriter rule that every slug always strikes the same spot, free under **SIL OFL 1.1**. Each comes in Serif, Slab, Song and Sans with Regular, Bold, Italic and Bold Italic, plus **Ink** fonts whose ink pools and runs dry as you type, alongside our own gothic **Orot Direct**. One WOFF2 with all 11,172 syllables is 24–42 KB.

👉 [Explore Specimens & Download (`cree1116.github.io/orot-fonts`)](https://cree1116.github.io/orot-fonts/)

---

## Docs

- [Architecture & Porting Guide (`docs/ARCHITECTURE.md`)](docs/ARCHITECTURE.md) — crate layout, key pipeline, macOS IMK · Windows TSF · Linux (Fcitx5) porting
- [`.orot` Format & FFI Spec (`docs/OROT_FORMAT.md`)](docs/OROT_FORMAT.md) — compression and layout, sections, model replacement rules, `orot.h` API
- [ML architecture (`docs/ML_ARCHITECTURE.md`)](docs/ML_ARCHITECTURE.md) · [Benchmarks (`docs/BENCHMARK.md`)](docs/BENCHMARK.md) · [ML work log (`docs/ML_WORKLOG.md`)](docs/ML_WORKLOG.md)
- History: [First design (`docs/DESIGN.md`)](docs/DESIGN.md) · [Old model (`docs/MODEL.md`)](docs/MODEL.md)

<sub>**Data**: Word frequency lists in `ark/data` are based on [hermitdave/FrequencyWords](https://github.com/hermitdave/FrequencyWords) (OpenSubtitles 2018, CC-BY-SA 4.0).</sub>

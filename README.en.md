<div align="center">

<img width="96" alt="Orot" src="site/assets/AppIcon.svg" />

# Orot (오롯)

**Think, uninterrupted.**

<a href="README.md">한국어</a> · <b>English</b> &nbsp;|&nbsp;
<a href="https://cree1116.github.io/orot/">Try it live</a> ·
<a href="https://github.com/CREE1116/orot/releases/latest">Download</a> ·
<a href="#install">Install</a>

</div>

---

- **Seamless KO/EN** — `dkssud` → `안녕`, `shiftrk` → `shift가`
- **Typo care** — `햇다` → `했다`, never touches valid input
- **Electron-safe** — Reduces dropped, duplicated, and split Korean in Discord/Slack/Notion
- **Details** — `` ` `` instead of `₩` · `Caps Lock` tap to switch / hold for Caps · `ESC` to English · 100% local

---

## Install

### Homebrew
```sh
brew tap CREE1116/orot https://github.com/CREE1116/orot
brew install --cask orot
```

### DMG
Download the `.dmg` from the [latest release](https://github.com/CREE1116/orot/releases/latest) and run `install.command`.

Add **Korean → Orot** in **System Settings → Keyboard → Input Sources**, and turn off **"Use the Caps Lock key to switch to and from ABC"**.

> **Hot-swap models (`.orot`)** — Replace `~/Library/Application Support/orot/model.orot` or use Settings → `교체…` with zero restart.  
> **Update alerts** — Automatically checks GitHub Releases for new app/model versions.

---

<details>
<summary><strong>For Developers</strong></summary>

- **Core**: Rust (`crates/orot-core`, `crates/orot-ml`, `crates/orot-ffi`, `crates/orot-wasm`)
- **macOS Shell**: Swift `InputMethodKit` (`macos/OrotIM`)
- **Docs**: [DESIGN.md](docs/DESIGN.md) · [ML_HANDOFF.md](docs/ML_HANDOFF.md) · [MODEL.md](docs/MODEL.md)
- **Data**: `ark/data` — [hermitdave/FrequencyWords](https://github.com/hermitdave/FrequencyWords) (CC-BY-SA 4.0)

</details>

<p align="center">
  <img src="docs/media/en/banner.png" alt="SteamInRust" width="100%">
</p>

<p align="center">
  <a href="#download"><b>Download</b></a> ·
  <a href="#screenshots"><b>Screenshots</b></a> ·
  <a href="#performance"><b>Benchmarks</b></a> ·
  <a href="#build-from-source"><b>Build</b></a> ·
  <a href="docs/parity.md"><b>Parity</b></a> ·
  <a href="https://boosty.to/32tq"><b>Support</b></a> ·
  <a href="README.ru.md"><b>Русский</b></a>
</p>

<p align="center">
  <a href="https://github.com/madonchik123/SteamInRust/releases/latest"><img alt="Release" src="https://img.shields.io/github/v/release/madonchik123/SteamInRust?style=flat-square&color=4F8CFF"></a>
  <a href="https://github.com/madonchik123/SteamInRust/actions/workflows/ci.yml"><img alt="CI" src="https://img.shields.io/github/actions/workflow/status/madonchik123/SteamInRust/ci.yml?branch=main&style=flat-square&label=CI"></a>
  <img alt="Platform" src="https://img.shields.io/badge/Windows%2010%2F11%20%C2%B7%20macOS%2011%2B-4F8CFF?style=flat-square">
  <img alt="License: MIT" src="https://img.shields.io/badge/license-MIT-2FB36B?style=flat-square">
</p>

<p align="center">
  <img src="docs/media/en/store.png" alt="SteamInRust store page" width="100%">
</p>

# SteamInRust

A native, unofficial Steam desktop client written in Rust with [egui](https://github.com/emilk/egui). No Chromium, no `steamwebhelper.exe` swarm—one GPU-rendered process that talks directly to Steam's servers.

- **Single process, low footprint** — ~104 MB idle private memory in v0.21.0 vs ~1 GB for Steam, ~2.5 s cold start.
- **Full desktop client** — Store, Library, Downloads, Cloud saves, Friends & Chat, Groups, Inventory, Market, Community, Profiles, Screenshots, Broadcasts, and Support.
- **Native Shift+Tab overlay** — Drawn directly inside D3D11/D3D12 games on Windows; floating window overlay on macOS and other renderers.
- **Big Picture mode** — Controller-driven TV UI with right-stick & drag scrolling, Guide/Xbox mouse chords, power menu, and screensaver.
- **Idle farming** — Accumulate playtime on multiple games without launching them, with stop-after timers and pause-on-launch.
- **Windows & macOS** — Native universal macOS builds (Apple Silicon & Intel) with Steam Play support (CrossOver / Wine + DXVK).
- **Anti-cheat safe** — Games using VAC, EAC, or BattlEye launch through the official Steam client.
- **Extensible** — Custom themes ([docs/themes.md](docs/themes.md)) and sandboxed Rhai plugins ([docs/plugin-api.md](docs/plugin-api.md)).
- **Built-in bug reports** — Error toasts, failed launches, and crashes capture scrubbed logs (`steamclient.log` included) for one-click GitHub issue drafts.
- **7 languages** — English, Russian, Simplified Chinese, Spanish, Brazilian Portuguese, German, and French.

---

## Download

Grab binaries from [GitHub Releases](https://github.com/madonchik123/SteamInRust/releases/latest):

| File | Platform |
| --- | --- |
| `SteamInRust-Setup-<version>.exe` | **Windows 10/11 (64-bit)** — user-level installer with auto-updates |
| `SteamInRust-<version>-portable.zip` | **Windows 10/11 (64-bit)** — portable archive (no auto-update) |
| `SteamInRust-<version>-macos.dmg` | **macOS 11+ (Apple Silicon & Intel)** — universal binary, drag to Applications, auto-updates |
| `SHA256SUMS*.txt` | SHA-256 checksums for verification |

> **Unsigned binaries:** On Windows SmartScreen, click **More info → Run anyway**. On macOS, **right-click → Open → Open** (or allow in **System Settings → Privacy & Security → Open Anyway**).

---

## Screenshots

<table>
  <tr>
    <td width="50%">
      <img src="docs/media/en/library.png" alt="Library">
      <p align="center"><sub><b>Library</b> — recent games, collections, dynamic filters</sub></p>
    </td>
    <td width="50%">
      <img src="docs/media/en/community.png" alt="Community">
      <p align="center"><sub><b>Community</b> — activity feed, screenshots, reviews</sub></p>
    </td>
  </tr>
  <tr>
    <td width="50%">
      <img src="docs/media/en/profile.png" alt="Profiles">
      <p align="center"><sub><b>Profiles</b> — animated backgrounds, badges, showcases</sub></p>
    </td>
    <td width="50%">
      <img src="docs/media/en/inventory.png" alt="Inventory">
      <p align="center"><sub><b>Inventory</b> — live Market prices and order history</sub></p>
    </td>
  </tr>
  <tr>
    <td width="50%">
      <img src="docs/media/en/startup-race.gif" alt="Start-up race">
      <p align="center"><sub><b>Start-up</b> — SteamInRust vs Steam side by side</sub></p>
    </td>
    <td width="50%">
      <img src="docs/media/en/bigpicture.gif" alt="Big Picture">
      <p align="center"><sub><b>Big Picture</b> — controller-first TV interface</sub></p>
    </td>
  </tr>
</table>

<sub>Captured with <code>--demo</code> sample data in the default SteamInRust theme (based on <a href="https://www.figma.com/community/file/1302616100790619521/steam-redesign">Steam Redesign</a> by Juxtopposed).</sub>

---

## Performance

Measured on Ryzen 5 5600, 16 GB RAM, Windows 11 (median of 3 runs, both clients opening on the library):

| Metric | Steam | SteamInRust | Delta |
| --- | ---: | ---: | ---: |
| Cold start → first window | 6.3 s | **2.5 s** | **2.5× faster** |
| Cold start → main window | 11.4 s | **2.4 s** | **4.8× faster** |
| Cold start → library drawn | 19.1 s | **9.6 s** | **2× faster** |
| Idle memory (private bytes) | 1,016 MB | **104 MB** | **9.8× less** |
| Idle CPU | 7.7 % | **0.08–0.31 %** | **25–96× less** |
| Processes | 8 | **1** | **7 fewer** |
| Binary size | 1,084 MB | **42.3 MB** | **25× smaller** |
| Open Store | 1.84 s | **0.81 s** | **2.3× faster** |
| Open game page | 0.75 s | **0.03 s** | **25× faster** |
| Open Friends & Chat | 1.21 s | **0.05 s** | **24× faster** |

Full methodology, warm starts, and version history: [docs/benchmarks.md](docs/benchmarks.md).

---

## Safety & Privacy

- Credentials are stored in **Windows Credential Manager** / **macOS Keychain**.
- Connects directly to Steam's official servers—no third-party backend or telemetry.
- Bug reports stay local until you review and click **Open GitHub issue**; SteamIDs, tokens, and home paths are scrubbed automatically.
- Anti-cheat games (VAC, EAC, BattlEye) always launch through the official Steam client.

---

## Build from Source

Requires Rust (stable), `cmake` (for `opusic-sys` voice codec), and platform dev tools (MinGW/MSVC on Windows, Xcode Command Line Tools on macOS).

```bash
git clone https://github.com/madonchik123/SteamInRust.git
cd SteamInRust

# Run without signing in using sample data
cargo run -p steam-rs -- --demo

# Run tests
cargo test -p i18n
cargo test -p client --lib launch
cargo test -p steam-rs
```

---

## Documentation

| Doc | Contents |
| --- | --- |
| [docs/parity.md](docs/parity.md) | Area-by-area feature coverage vs official Steam |
| [docs/steam-compatibility.md](docs/steam-compatibility.md) | `steamclient` DLL/dylib, anti-cheat handling, macOS Steam Play |
| [docs/benchmarks.md](docs/benchmarks.md) | Benchmark methodology, ranges, and history |
| [docs/plugin-api.md](docs/plugin-api.md) | Rhai plugin authoring guide |
| [docs/themes.md](docs/themes.md) | Custom theme format and tokens |
| [CHANGELOG.md](CHANGELOG.md) | Release history |

---

## Support

If you find SteamInRust useful, you can support development on [Boosty](https://boosty.to/32tq).

## License

MIT — see [LICENSE](LICENSE). SteamInRust is an unofficial open-source project and is not affiliated with, endorsed, or sponsored by Valve Corporation.

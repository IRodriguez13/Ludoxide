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
  <a href="https://github.com/IRodriguez13/Rusteam/actions/workflows/ci.yml"><img alt="CI" src="https://img.shields.io/github/actions/workflow/status/IRodriguez13/Rusteam/ci.yml?branch=dev&style=flat-square&label=CI"></a>
  <img alt="Platform: Linux" src="https://img.shields.io/badge/platform-Linux-4F8CFF?style=flat-square">
  <img alt="License: GPL-2.0-or-later AND MIT" src="https://img.shields.io/badge/license-GPL--2.0--or--later%20AND%20MIT-2FB36B?style=flat-square">
</p>

<p align="center">
  <img src="docs/media/en/store.png" alt="SteamInRust store page" width="100%">
</p>

# SteamInRust

A native, unofficial Steam desktop client written in Rust with [egui](https://github.com/emilk/egui). No Chromium, no `steamwebhelper` swarm—one GPU-rendered process that talks directly to Steam's servers.

- **Made for Linux** — This fork works on native Linux support and performance. It's in progress: see [what's missing](#whats-missing-on-linux).
- **Single process, low footprint** — ~130 MB with its window open, vs ~1 GB for Steam in the tray.
- **Full desktop client** — Store, Library, Downloads, Cloud saves, Friends & Chat, Groups, Inventory, Market, Community, Profiles, Screenshots, Broadcasts, and Support.
- **Big Picture mode** — Controller-driven TV UI with right-stick & drag scrolling, power menu, and screensaver.
- **Idle farming** — Accumulate playtime on multiple games without launching them, with stop-after timers and pause-on-launch.
- **Anti-cheat safe** — Games using VAC, EAC, or BattlEye launch through the official Steam client.
- **Extensible** — Custom themes ([docs/themes.md](docs/themes.md)) and sandboxed Rhai plugins ([docs/plugin-api.md](docs/plugin-api.md)).
- **Built-in bug reports** — Error toasts, failed launches, and crashes capture scrubbed logs (`steamclient.log` included) for one-click GitHub issue drafts.
- **7 languages** — English, Russian, Simplified Chinese, Spanish, Brazilian Portuguese, German, and French.

---

## Download

There's no Linux package yet: for now, [build it from source](#build-from-source), it's one command. An AppImage and a Flatpak are planned.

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
    <td colspan="2">
      <img src="docs/media/en/bigpicture.gif" alt="Big Picture">
      <p align="center"><sub><b>Big Picture</b> — controller-first TV interface</sub></p>
    </td>
  </tr>
</table>

<sub>Captured with <code>--demo</code> sample data in the default SteamInRust theme (based on <a href="https://www.figma.com/community/file/1302616100790619521/steam-redesign">Steam Redesign</a> by Juxtopposed).</sub>

---

## Performance

Measured on Linux Mint 22.3 (X11), Ryzen 5 5600G with its built-in graphics. One run each, so take them as a rough size:

| | Memory (PSS + swap) | Idle CPU (one core) | Processes |
| --- | ---: | ---: | ---: |
| Steam, in the tray | 1032–1064 MB | 0.60–1.28 % | 12 |
| **SteamInRust**, library with 10 games | **129 MB** | **0.10 %** | **1** |
| **SteamInRust**, library with 2010 games | **166 MB** | **0.1 %** | **1** |

It isn't a like-for-like race: Steam was signed in and had been running for hours, SteamInRust had just started with sample data.

Some of the work behind it:

- **Memory** — Tuning the system's allocator took the app's own memory from 72 to 55 MB in the library.
- **Pictures** — Resized with SIMD: 29 Steam images went from 114 to 42 ms.

Repeat it with `make measure`. Full methodology and history: [docs/benchmarks.md](docs/benchmarks.md).

---

## Safety & Privacy

- Credentials are stored in your desktop's keyring (**Secret Service**: GNOME Keyring, KWallet).
- Connects directly to Steam's official servers—no third-party backend or telemetry.
- Bug reports stay local until you review and click **Open GitHub issue**; SteamIDs, tokens, and home paths are scrubbed automatically.
- Anti-cheat games (VAC, EAC, BattlEye) always launch through the official Steam client.

---

## Build from Source

Requires Rust 1.95 or newer (`rustup update stable`), a C compiler, `cmake` and a few system libraries. On Debian, Ubuntu and Mint:

```bash
sudo apt install build-essential pkg-config cmake libudev-dev libssl-dev libdbus-1-dev
```

Trailers play with the GStreamer of your system, loaded only when you open one. If they don't play:

```bash
sudo apt install gstreamer1.0-plugins-base gstreamer1.0-plugins-good gstreamer1.0-plugins-bad gstreamer1.0-libav
```

```bash
git clone -b dev https://github.com/IRodriguez13/Rusteam.git
cd Rusteam

make demo      # try it with sample data, without signing in
make run       # use it with your account
make release   # optimized build: target/release/steam-rs
```

| Command | With cargo | What it does |
| --- | --- | --- |
| `make build` | `cargo +stable build --locked --workspace` | Build everything (debug) |
| `make release` | `cargo +stable build --locked --release -p steam-rs` | Build the app, optimized |
| `make run` | `cargo +stable run --locked -p steam-rs` | Run it with your account |
| `make demo` | `cargo +stable run --locked -p steam-rs -- --demo --separate --no-local` | Run it with sample data |
| `make test` | `cargo +stable test --locked --workspace --no-fail-fast` | Run every test |
| `make check` | `cargo +stable check --locked --workspace --all-targets` | Look for compile errors, without building |
| `make buttons PAGE=store:cart` | — | Press everything on a page and list what does nothing |
| `make measure` | — | Memory and idle CPU, small and large library |

`make` alone lists them all, and `ARGS` passes options on: `make demo ARGS="--lang=es"`.

### What's missing on Linux

- **Games** — Native games and Proton aren't ready: play through the official Steam client meanwhile.
- **Voice chat** — It has no sound yet.
- **Wayland** — Built in, but untested; X11 is what's tested.

The plan, step by step: [docs/plan-linux.md](docs/plan-linux.md) (in Spanish).

---

## Documentation

| Doc | Contents |
| --- | --- |
| [docs/parity.md](docs/parity.md) | Area-by-area feature coverage vs official Steam |
| [docs/plan-linux.md](docs/plan-linux.md) | Linux work plan: what's done and what's next (in Spanish) |
| [docs/steam-boundary.md](docs/steam-boundary.md) | What the app never does with Steam's servers and payments |
| [docs/steam-compatibility.md](docs/steam-compatibility.md) | `steamclient` library and anti-cheat handling |
| [docs/benchmarks.md](docs/benchmarks.md) | Benchmark methodology, ranges, and history |
| [docs/plugin-api.md](docs/plugin-api.md) | Rhai plugin authoring guide |
| [docs/themes.md](docs/themes.md) | Custom theme format and tokens |
| [CHANGELOG.md](CHANGELOG.md) | Release history |

---

## Support

This is a fork of [madonchik123/SteamInRust](https://github.com/madonchik123/SteamInRust). You can support its author on [Boosty](https://boosty.to/32tq).

## License

`GPL-2.0-or-later AND MIT`:

- The work of this fork is under the [GPL, version 2 or later](LICENSE).
- The code from the original project and its contributors is still under the [MIT license](LICENSE-MIT).
- The game networking comes from Valve's open-source GameNetworkingSockets, under its [BSD license](crates/steamclient/LICENSE-GameNetworkingSockets).
- `crates/steamclient`, `crates/vdf` and `crates/sonypad` are only `MIT`, because games load them.

The built app includes Apache-2.0 libraries, so as a whole it's distributed under GPL version 3.

SteamInRust is an unofficial open-source project and is not affiliated with, endorsed, or sponsored by Valve Corporation.

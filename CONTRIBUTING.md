# Contributing to SteamInRust

Thanks for helping! A few things keep the project easy to work on.

## Pull requests

- **Title = changelog line.** Start it with a type, then say what changes for
  the user:
  - `feat: show player counts on game pages` (new feature, next minor version)
  - `fix: friends list no longer jumps when someone comes online`
  - `perf:`, `ui:`, `i18n:` (translations), `docs:`, `chore:`, `ci:`, `refactor:`, `test:`
  - Add `!` for breaking changes: `feat!: …`
- PRs are **squash-merged**, so the title is what ends up in the history.
- CI must pass: it builds on Linux and runs `cargo test --workspace`. Windows
  and macOS are off for now (repository variable `CI_WINDOWS_MAC`), so take
  extra care there: code for one system stays in `crates/plat`, and the shared
  code never assumes Linux.
- Work happens on `dev`; `master` is what gets released.
- With the Windows and macOS CI on, every merge to `master` produces a test
  build (setup + portable zip) on the
  workflow run's page, so you can try your change before it's released.

## Releases (maintainers)

Merging PRs doesn't publish anything by itself. A bot keeps an open
"chore(master): release X.Y.Z" PR with the version bump and changelog.
Merge it when you want to ship: the release is built and published, and
installed copies of the app update themselves from it.

## Code

- `make` lists shortcuts to build, try the demo and test. `make buttons
  PAGE=store:cart` presses everything on a page and lists what does nothing.
- Rust 2024, GNU toolchain (see `rust-toolchain.toml`). `cargo run -- --demo`
  runs the app with sample data, no sign-in needed.
- Every user-visible string goes through `t!("…")`, with a Russian line in
  `crates/i18n/locales/ru.toml`. `cargo test -p i18n` lists missing ones.
- Never add anything that touches games' anti-cheat. Games with VAC, EAC or
  BattlEye always run through the official Steam client.
- Payments stay on Steam's website.
- The look comes from the theme. Pages use theme tokens and the shared
  controls in `crates/ui`, never their own colors, sizes or fonts, so every
  theme (and Classic) keeps working. The rules and the screen-by-screen map
  are in [docs/redesign.md](docs/redesign.md); how themes work is in
  [docs/themes.md](docs/themes.md). Check a page in both built-in themes
  (`--theme=classic`).

## Translations

Copy `crates/i18n/locales/ru.toml`, translate the right-hand side, and add a
`Lang` variant in `crates/i18n/src/lib.rs`.

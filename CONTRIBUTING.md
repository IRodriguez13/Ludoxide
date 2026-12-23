# Contributing to SteamInRust

Thanks for helping! A few things keep the project easy to work on. This fork is
about native Linux support and performance: [docs/plan-linux.md](docs/plan-linux.md)
(in Spanish) says what's done and what's next.

## Getting started

[Build from source](README.md#build-from-source) lists what to install. Then:

| Command | What it does |
| --- | --- |
| `make demo` | Run the app with sample data, without signing in |
| `make test` | Run every test |
| `make check` | Look for compile errors, without building |
| `make buttons PAGE=store:cart` | Press everything on a page and list what does nothing |
| `make layout` | Look for overlapping text on every page |
| `make measure` | Memory and idle CPU, small and large library |

`make` lists the rest. Without it, use `cargo +stable …`: `rust-toolchain.toml`
names the Windows toolchain.

## Pull requests

- Branch from `dev` and open the PR against `dev`; `master` is what gets released.
- **Titles become the changelog**, those of commits and PRs. Start with a type,
  then say what changes for the user:
  - `feat: show player counts on game pages` (new feature, next minor version)
  - `fix: friends list no longer jumps when someone comes online`
  - `perf:`, `ui:`, `i18n:` (translations), `docs:`, `chore:`, `ci:`, `refactor:`, `test:`
  - Add `!` for breaking changes: `feat!: …`
- **One commit, one change.** Each one builds and passes the tests on its own,
  and is signed off (`git commit -s`).
- Try what you changed in the app, not only in the tests. For speed or memory,
  give the numbers before and after.
- CI must pass: it builds and runs every test on Linux.

## Code

- **Steam's logic is Steam's.** We improve what surrounds its servers and never
  replace what they decide. Payments stay on Steam's website, and a change
  worked only when Steam says so. The rules are in
  [docs/steam-boundary.md](docs/steam-boundary.md).
- Never add anything that touches games' anti-cheat. Games with VAC, EAC or
  BattlEye always run through the official Steam client.
- **What depends on the system goes in `crates/plat`**, behind the same
  functions for all of them (`linux.rs`, `win.rs`, `mac.rs`). The rest of the
  code doesn't ask where it runs. Windows and macOS aren't checked by CI for
  now, so say in the PR if you couldn't try them.
- **Every button answers.** If something can't be done, hide it or say why. A
  new `Command` also gets its answer in the demo
  (`apps/desktop/src/demo/account.rs`).
- Every user-visible string goes through `t!("…")`, with a line in each file of
  `crates/i18n/locales`. `cargo +stable test -p i18n` lists the missing ones.
- The look comes from the theme. Pages use theme tokens and the shared
  controls in `crates/ui`, never their own colors, sizes or fonts, so every
  theme (and Classic) keeps working. The rules and the screen-by-screen map
  are in [docs/redesign.md](docs/redesign.md); how themes work is in
  [docs/themes.md](docs/themes.md). Check a page in both built-in themes
  (`make demo` and `make demo-classic`).

## Translations

To add a language, copy `crates/i18n/locales/es.toml`, translate the right-hand
side, and add a `Lang` variant in `crates/i18n/src/lib.rs`.

## Releases (maintainers)

Merging PRs doesn't publish anything by itself. A bot keeps an open
"chore(master): release X.Y.Z" PR with the version bump and changelog, and
merging it publishes the release. There are no Linux packages in it yet.

Windows and macOS CI is off while the work is on Linux. The repository variable
`CI_WINDOWS_MAC` set to `true` turns it back on, along with the test builds of
`master`.

## License

What you contribute is under `GPL-2.0-or-later`. In `crates/steamclient`,
`crates/vdf` and `crates/sonypad` it's under `MIT`, because games load them.
Code from elsewhere keeps its license and its notice; say in the PR where it
comes from.

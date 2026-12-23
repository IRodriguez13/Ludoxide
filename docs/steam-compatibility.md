# How games run

Every game, native or Proton, starts through the official Steam client, which
has to be installed. Achievements, cloud saves, friends, the overlay, Workshop
and anti-cheat inside a game are Steam's own. Ludoxide loads nothing into
games and doesn't stand in for Steam.

## Starting a game

1. Ludoxide looks for Steam (`plat::steam_programs`). If it isn't installed,
   it says so.
2. It runs `steam -applaunch <appid> <arguments>`. Steam opens first if it
   was closed, and asks you to sign in if it has to.
3. The game counts as running while the `SteamLaunch AppId=…` process that
   Steam starts it under is alive (`plat::game_in_steam`).
4. **Stop** closes the programs running from the game's folder.

The code is in `crates/client/src/launch.rs`. Steam stays open afterwards.

Links from outside (`steam://run/…`) can't pass every argument to a game:
`safe_connect_args` only lets through the ones used to join a server or a
friend.

## What Steam does, so Ludoxide doesn't

- Hours played, including those played offline.
- Syncing cloud saves around a game. **Sync now**, in a game's Properties,
  is Ludoxide's: for a game run with Proton it uses the game's own Windows
  folders (`compatdata/<appid>/pfx`), which exist once it has been started.
- Choosing Proton for a game: in Steam, game → Properties → Compatibility.

## Not yet

- Installing a Windows-only game from Ludoxide. Install it in Steam.
- [plan-linux.md](plan-linux.md) has the rest.

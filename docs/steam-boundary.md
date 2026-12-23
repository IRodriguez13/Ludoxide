# What SteamInRust does itself and what it leaves to Steam

The rule is in [steam-boundary.mdc](../.cursor/rules/steam-boundary.mdc).
Steam's website endpoints aren't documented by Valve and can change without
notice.

## Left to Steam

| What | How |
|---|---|
| Paying for games, bundles and gifts; adding wallet funds | Opens Steam's website |
| Buying on the Market and placing buy orders | "Buy on Steam" opens the item's page. SteamInRust never sends your billing address. Steam includes it when asked for your store country; only the country is read |
| Games with VAC, Easy Anti-Cheat or BattlEye | Run through the official client |
| Every game on Linux | Runs through the official client: there's no `steamclient` of ours for Linux, and there won't be |
| Hours played | Only what a real game reports. SteamInRust never says a game is running when it isn't |
| Approving trades, listings and sign-ins | Steam Mobile app or email |

## In the app

"Undocumented" means the same request Steam's own page sends.

| What | Through | Tried on a real account |
|---|---|---|
| Sign-in, library, friends, chat, cloud saves | Steam's client connection | See [parity.md](parity.md) |
| Store pages, search, prices | Store web API | Yes, signed out |
| Points Shop items (points, not money) | Steam's client connection | See [parity.md](parity.md) |
| Selling on the Market, cancelling listings and orders | Undocumented | See [parity.md](parity.md) |
| Trade offers | Undocumented | See [parity.md](parity.md) |
| Gems, booster packs, badges, pending gifts | Undocumented | No |
| Comments, reviews, discussions, groups, profile, wishlist order | Undocumented | See [parity.md](parity.md) |

## Following a purchase

Paying happens on Steam's page, so SteamInRust can't charge you, twice or at
all. It opens the cart and then only listens (`model::checkout`):

| What happens | What the cart says |
|---|---|
| The browser didn't open | Nothing was bought |
| The page is open | Waiting for Steam to confirm |
| Steam puts every package on the account | Steam confirmed your purchase |
| Half an hour without that, or something that leaves no license (gifts, bundles) | It may or may not have gone through: look at your purchase history first |
| You say you didn't buy it | Nothing, unless Steam's license arrives after all |

It's saved at once, without prices or payment details, and picked up again
after closing the app. Steam's page doesn't tell us about a declined or
cancelled payment, so those end as "may or may not". The cases are tested in
`model::checkout`; no real purchase has been made to try them.

## When Steam doesn't answer as expected

Every change made through Steam's website is sent once:

| Steam's answer | What you're told |
|---|---|
| Couldn't connect | Nothing was sent |
| 401, or its sign-in page | The session ran out and nothing was changed; the next try uses a new session |
| 429 | Steam is busy, try again in a minute |
| Hangs up, times out, HTML, empty or cut-off JSON | It may or may not have gone through: check on Steam first |
| A refusal | Steam's own reason |

`market::write_tests` and the trade and gem tests cover these with simulated
answers. No test spends money, points or items on a real account.
A few simpler changes (blocking someone, favourites, "not interested",
deleting a review, joining a group) only have the status code or an error page
to go by, because Steam sends no confirmation with them.

# Shiba on turto: design

Date: 2026-12-18. Branch: `feat/shiba-migration`.

## Intent

One Discord bot for one friend server. It replaces the Python Shiba
(`F:\Coding\Shiba-the-house-keeper-DiscordBot`, left untouched), keeps Shiba's name, commands and
Vietnamese voice, and starts songs faster than the old bot did.

## Approaches considered

| Approach | Trade-off |
|---|---|
| **New Rust bot based on turto (chosen)** | Music engine already written and MIT licensed; Shiba's 32 other commands must be ported |
| Fix the Python Shiba | Least work, same lookup speed, but not the Rust bot that was asked for |
| Rust bot from scratch | Full ownership, but repeats what turto already does |
| Lavalink | 0 of 8 songs played with default settings on this PC; second server to run |

## Goals

- All 46 Shiba commands have a working equivalent.
- `>` commands keep working as typed today. Music uses slash commands.
- Upstream turto stays easy to merge: Shiba code lives in `src/shiba/`, edits to turto files are small.

## Non-goals

Multi-server settings, a database, a web dashboard, Spotify. Nothing is pushed or published: the only
remote is upstream turto, and Shiba has no license and several authors.

## Music

turto's engine is kept as is. Changes:

1. **Search.** Text that is not a URL is looked up with `ytsearch1:` through the existing sidecar, for
   `/play`, `/queue` and `/insert`.
2. **`/play` queues.** With a song playing, `/play <song>` adds to the end of the queue, as Shiba did.
   turto's version interrupts the current song. `/play` with nothing playing starts at once.
3. **Vote skip.** The requester skips at once. Anyone else votes; a skip needs a majority of the
   non-bot listeners in the channel, 3 votes at most. Votes reset when the song changes. A song with no
   known requester (saved before this change) can be skipped by anyone. The requester is stored with
   `#[serde(default)]`: a queue file that fails to load is treated as empty and then overwritten.
4. **Vietnamese by default.** turto picks text by each user's Discord language, so the Vietnamese text
   replaces the built-in defaults rather than going in a `[vi]` section. Error embeds are translated too.

Shiba to turto names: play/p `/play`, now `/playwhat`, loop `/repeat`, queue `/playlist`,
join and summon `/join`, the rest keep their names.

## Shiba commands (`>` prefix)

Plain poise prefix commands, not `#[turto_command]`: that registry feeds `/help`, which Discord caps at
25 choices, and turto already uses 20.

| File | Commands |
|---|---|
| `fun.rs` | mock, shout, uwuwu, etou, penis, simprate, at, shiba, corgi, gud, hasagiii, finee, tyat, trongtruonghop, dungbuon, thuoc |
| `images.rs` | pong/bonk, luvu, hugmeuwu, kkk |
| `reddit.rs` | meme, mademeuwu |
| `random.rs` | roll, rollroom, listroom, choose, remainTurn |
| `admin.rs` | help, remove_msg/delete, createvote, command log |
| `confession.rs` | confession/cfs |

Every alias is kept. Text is copied exactly. Images and the font are compiled into the program.

## Behaviour that changes on purpose

| Shiba today | New bot |
|---|---|
| Any message edit the bot sees can replace a confession's text | Only the author's own confession message counts |
| The command log names whoever ran `>confession` | Confession is never logged, in Discord or in the log file |
| A confession's image link can embed the wrong thing (Giphy crashes) | Links that cannot be resolved are posted as text |
| `>delete 5` clears up to 100 messages | Deletes 5; default 5, maximum 100 |
| `>remainTurn` always fails | Works, 1 to 20 |
| `>listroom` shows people who left | Reads the channel each time |
| `>mock` GIF link is dead | Text only until a new GIF is chosen |
| `>hasagi` needs Tenor | Uses the working fixed Yasuo GIF when no Tenor key is set or the call fails |

User text is echoed with mentions disabled, so `>mock @everyone` cannot ping the server.

## Configuration

- `.env` (never committed): `DISCORD_TOKEN`, optional `REDDIT_CLIENT_ID`, `REDDIT_CLIENT_SECRET`,
  `TENOR_API_KEY`. A command whose key is missing says so; the bot still starts.
- `config.toml`, `[shiba]`: prefix, log channel, confession channel per server, channels where
  `>delete` is allowed. Defaults are the IDs hardcoded in Shiba; the log channel has none, so logging
  is off until it is set.
- Discord Developer Portal: **Message Content Intent** must be on, or `>` commands see empty text.

## Testing

- Unit tests: vote threshold, search-or-link choice, loading an old queue file, each text transform,
  `>delete` and `>remainTurn` limits, confession edit matching, image rendering.
- turto's own suite and its live YouTube test stay green.
- `examples/playback_probe.rs` times search to first audio on real songs.
- Voice in Discord needs the user's bot token and is tested with them.

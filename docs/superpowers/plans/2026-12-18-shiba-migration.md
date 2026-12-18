# Shiba on turto Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Turn the turto checkout into the Shiba bot: all Shiba commands, song search, vote skip, Vietnamese text.

**Architecture:** turto's music engine stays. Shiba's commands are plain poise prefix commands in `src/shiba/`, appended to turto's command list in `bot.rs`. Pure logic (text, limits, votes, image drawing) is separated from Discord calls so it can be tested.

**Tech Stack:** Rust 2024, serenity 0.12, poise 0.6, songbird 0.6, `image` + `imageproc` + `ab_glyph` (new, Task 5 only).

**Spec:** `docs/superpowers/specs/2026-12-18-shiba-migration-design.md`

## Global Constraints

- Source of truth for text, aliases, URLs and emoji: `F:\Coding\Shiba-the-house-keeper-DiscordBot` (read only). Copy text exactly, including Vietnamese diacritics and `<:name:id>` emoji.
- Shiba commands never use `#[turto_command]`; they use `#[poise::command(prefix_command, ...)]`.
- Every reply that contains user text sets `CreateAllowedMentions::new()` (nobody pinged), except the winner mention in `roll` and `rollroom`.
- Any message built from user text is cut to 2000 characters with `clip` (Task 3).
- No new dependency outside Task 5. Never log tokens, keys or confession content.
- Every task ends with `cargo fmt --all --check`, `cargo clippy --all-targets -- -D warnings` and `cargo test --workspace` passing, then one commit. Never push.

## Review Focus

1. A song name containing a colon (`Queen: Bohemian Rhapsody`) parses as a URL; it must be searched (Task 1).
2. A `guilds.json` written before the requester field must still load, or every queue is lost (Task 2).
3. Vietnamese letters in `mock` and `shout` must change case correctly (`đ` to `Đ`) (Task 3).
4. A confession that is only an image must still be posted (Task 7).
5. `choose a,b,c` without spaces after the commas must work like `a, b, c` (Task 6).

---

### Task 1: Song search, and `/play` queues

**Files:** Create `src/ytdl/query.rs`. Modify `src/ytdl/mod.rs`, `src/utils/queue.rs`, `src/commands/play.rs`.

**Interfaces:** Produces `pub enum Query<'a> { Link(&'a str), Search(&'a str) }`, `pub fn classify(input: &str) -> Query<'_>`, `pub async fn resolve(input: &str) -> Result<Option<String>, SidecarError>` (a playable URL, `None` when nothing is found).

- [ ] Test `classify`: `https://youtu.be/x` and `http://a.b/c` are `Link`; `den vau`, `Queen: Bohemian Rhapsody`, `file:///etc/passwd` and `youtu.be/x` are `Search`. Input is trimmed.
- [ ] Run `cargo test query`; expect a compile failure.
- [ ] Implement. Only `http` and `https` are links. `resolve` calls `sidecar::extract("ytsearch1:<text>", true)` and reads `entries[0].url` from the raw JSON; do not use `YouTubeDlPlaylistOutput`, which requires `thumbnails`.
- [ ] `enqueue` and `/play` call `ctx.defer()` first, then `resolve`; `None` or empty input replies `InvalidUrl(Some(query))`.
- [ ] `/play <song>`: if the guild's `playing` entry exists and its `get_info()` state is `Play` or `Pause`, call `enqueue(.., QueueType::Back)`; otherwise play at once. `/play` without a song is unchanged.
- [ ] Run the checks; commit `feat: search songs by name and queue from /play`.

### Task 2: Vote skip

**Files:** Create `src/player/vote.rs`. Modify `src/ytdl/mod.rs`, `src/models/playing.rs`, `src/player/mod.rs`, `src/commands/skip.rs`, `src/commands/play.rs`, `src/utils/queue.rs`, `src/message/`. Test also in `tests/guilds_load.rs`.

**Interfaces:** Produces `YouTubeDl::requested_by(self, user: UserId) -> Self`, `YouTubeDl::requester(&self) -> Option<UserId>`, `Playing.skip_votes: HashSet<UserId>`, `pub fn votes_needed(listeners: usize) -> usize`, `pub enum SkipVote { Skip, Counted { votes: usize, needed: usize }, AlreadyVoted { votes: usize, needed: usize } }`, `pub fn cast(votes: &mut HashSet<UserId>, voter: UserId, requester: Option<UserId>, listeners: &HashSet<UserId>) -> SkipVote`.

- [ ] Test `votes_needed`: 1→1, 2→2, 3→2, 4→3, 5→3, 20→3.
- [ ] Test `cast`: requester skips at once; unknown requester skips at once; a second vote by one person is `AlreadyVoted`; votes from people no longer in `listeners` do not count.
- [ ] Test that a queue file without `requester` loads, and one with it keeps the value after save and load.
- [ ] Implement. `requester` lives in `YoutubeDlFileInner` with `#[serde(default)]`; set it on every track made by `/play`, `/queue`, `/insert` and playlists. `skip_votes` starts empty in `spawn_playback`, so it resets with each song.
- [ ] `/skip` counts non-bot members in the bot's channel from the cache. New templates: `SkipVote` = `Đã vote skip, số vote hiện tại: **{votes}/{needed}**`, `AlreadyVoted` = `Bạn đã vote skip bài hát này rồi.`
- [ ] Run the checks; commit `feat: vote to skip`.

### Task 3: Shiba command base and text commands

**Files:** Create `src/shiba/mod.rs`, `src/shiba/text.rs`, `src/shiba/fun.rs`. Modify `src/lib.rs`, `src/bot.rs`, `src/models/config.rs`, `config.example.toml`.

**Interfaces:** Produces `shiba::commands() -> Vec<Command>`; `ShibaConfig { prefix: String, log_channel: Option<ChannelId>, confession_channels: HashMap<GuildId, ChannelId>, purge_channels: Vec<ChannelId> }` at `TurtoConfig.shiba` (TOML table `[shiba]`); in `text.rs`: `clip(&str) -> String`, `mock(&str, &mut impl Rng) -> String`, `shout(&str) -> String`, `hashtag(&str) -> String`; in `mod.rs`: `async fn say(ctx, text) -> Result<(), CommandError>` (clips, no pings) and `async fn delete_invocation(ctx)` (failure is logged, not returned).

- [ ] Defaults: prefix `>`, no log channel, confession `447040511681757184 → 932706258102919238`, purge channels `899925135279132683, 789157458647711785, 791112384924090389`.
- [ ] Test: defaults above; a config file without `[shiba]` loads; `clip` keeps 2000 characters of multi-byte text intact; `shout("đi")` is `ĐIIIII!!!!!` (last letter repeated 4 more times, then 5 `!`); `shout("đi 1")` adds only `!!!!!`; `mock` keeps length and, ignoring case, the text; `hashtag("minh tâm")` is `MinhTâm`; no two commands in turto's list plus `shiba::commands()` share a prefix name or alias.
- [ ] `bot.rs`: append `shiba::commands()`; add `PrefixFrameworkOptions { prefix, case_insensitive_commands: true, .. }`; intents `non_privileged() | MESSAGE_CONTENT`.
- [ ] Port from `funny.py`: mock (no GIF), shout, uwuwu, etou, penis, simprate, at, shiba, corgi, gud, hasagiii, finee, tyat, trongtruonghop, dungbuon, thuoc, with every alias. Keep the two special user IDs. A mention argument shows that member's display name. `hasagiii` uses Tenor when `TENOR_API_KEY` is set and falls back to `https://c.tenor.com/WGSFhjmEBm4AAAAC/yasuo-lol.gif` on any failure.
- [ ] Run the checks; commit `feat: add Shiba text commands`.

### Task 4: Vietnamese text

**Files:** Create `assets/templates.vi.toml`, `assets/help.vi.toml`. Modify `src/message/template/mod.rs`, `src/models/help.rs`, `src/handlers/error.rs`.

- [ ] Both files hold a `[default]` section and are built in with `include_str!`; they are used when `templates.toml` or `help.toml` does not exist.
- [ ] Test: the built-in templates define every `TemplateName` and keep exactly the same `{arguments}` as the English default; the built-in help covers every command and parameter, each short description at most 100 characters.
- [ ] Use Shiba's own wording where it exists (`Hàng đợi rỗng.`, `Join vô voice channel đi rồi hãy kêu tao vào. <:hutthuoc:779543902617206804>`, `Không phát bài nào kêu skip má... <:voli:784077759001526272>`); the bot is called Shiba, not turto.
- [ ] Translate the text in `handlers/error.rs`. A user without permission sees `Tưởng rằng lệnh sẽ được thực thi sao??? Không! Đây là Dio <:jco:781338022078840832>`.
- [ ] Run the checks; commit `feat: Vietnamese by default`.

### Task 5: Image commands

**Files:** Create `src/shiba/images.rs`, `assets/meme/*` and `assets/Montserrat.ttf` (copied from Shiba). Modify `Cargo.toml`, `src/shiba/mod.rs`.

**Interfaces:** Produces `bonk(author: &str, target: &str) -> Result<Vec<u8>, image::ImageError>` and the same signature for `luv`, `hug1`, `hug2`; each returns PNG bytes.

- [ ] Test: each function returns a PNG of the source image's size that differs from the source; `bonk("Tâm Ngọc", "Đặng")` works; a 100-character name does not panic.
- [ ] Positions, sizes, colours and outlines come from `pong`, `luvu` and `hugmeuwu` in `funny.py`. Anchor `mm` means centred on the point. Draw an outline as the text at every offset within the stroke radius. Files are compiled in with `include_bytes!`.
- [ ] Commands `pong`, `luvu`, `hugmeuwu`, `kkk` with aliases. Draw inside `spawn_blocking` and send from memory, never through a file on disk.
- [ ] Run the checks; commit `feat: add Shiba image commands`.

### Task 6: Random, admin and Reddit commands

**Files:** Create `src/shiba/random.rs`, `src/shiba/admin.rs`, `src/shiba/reddit.rs`. Modify `src/shiba/mod.rs`, `src/bot.rs`.

**Interfaces:** Produces `parse_seconds(input: Option<&str>, default: u64, min: u64) -> Option<u64>` (maximum 90), `parse_choices(&str) -> Vec<&str>`, `turn_range(min: i64, max: i64) -> Option<RangeInclusive<i64>>` (1 to 20), `purge_count(Option<&str>) -> Option<u8>`, `vote_emojis(&str) -> Vec<ReactionType>`, `pick_image(&serde_json::Value, &mut impl Rng) -> Option<String>`.

- [ ] Test: `parse_seconds` gives 5 for none with default 5, raises 1 to the minimum, lowers 500 to 90, rejects `abc`; `parse_choices("a,b, c")` has 3 items and drops empty ones; `turn_range(5, 2)` and `(1, 21)` are `None`; `purge_count` gives 5 for none, 5 for `5`, `None` for `0`, `101`, `abc`; `vote_emojis` finds custom, animated and plain emoji, one line at a time, in order; `pick_image` ignores stickied posts and URLs not starting with `https://i.`.
- [ ] `roll`, `rollroom`, `listroom`, `choose`, `remainTurn` from `rand.py`. End time is UTC+7. Voice members come from the cache at the moment they are needed; bots are left out. `rollroom` never picks the caller. If the custom `amongus_VOTED` reaction is refused, use 🎲.
- [ ] `remove_msg` (alias `rmmsg`, `delete`): only in `purge_channels`; deletes the command message plus `purge_count` messages. `createvote`: last message, or a message ID. `help`: Shiba's embed, with the music entry pointing to `/help`.
- [ ] Command log: an `on_command` hook posts author, command text, channel and server to `log_channel`. **`confession` is skipped entirely**, also in errors; test the filter as `should_log(command_name: &str) -> bool`.
- [ ] `meme` and `mademeuwu` from `funny.py`: token from `https://www.reddit.com/api/v1/access_token` with `REDDIT_CLIENT_ID` and `REDDIT_CLIENT_SECRET`, posts from `https://oauth.reddit.com/r/<name>/top?t=week&limit=50`, User-Agent `discord:shiba-rs:v1`. Missing keys or a failed request give a short Vietnamese reply.
- [ ] Run the checks; commit `feat: add Shiba random, admin and Reddit commands`.

### Task 7: Confession

**Files:** Create `src/shiba/confession.rs`. Modify `src/shiba/mod.rs`.

**Interfaces:** Produces `struct Draft { text: String, attachment: Option<(String, String)> }` (file name, URL), `confession_embed(&Draft) -> CreateEmbed`, `is_same_message(original: MessageId, event: MessageId) -> bool`.

- [ ] Test `confession_embed` through its JSON: text only; image only (`.png?ex=...` counts as an image, the query string is ignored); other file gives an `Attachment` field; the embed never contains an author.
- [ ] Test that an edit or delete of any other message is ignored.
- [ ] `confession` (alias `cfs`), DM only, same prompts and time limits as `cfs.py`: 60 s to choose a server, 120 s to write, `cancel` stops. Offer only servers that have a confession channel and that the user belongs to.
- [ ] For 120 s after the last change, an edit of the author's own message updates the post and a delete removes it, using `serenity::collector::collect`. Failures are logged without the text or the author.
- [ ] Run the checks; commit `feat: add anonymous confessions`.

### Task 8: Name and instructions

**Files:** Modify `Cargo.toml`, `README.md`, `.env.example`, `src/commands/about.rs`, `.github/workflows/docker.yaml`.

- [ ] Program name `shiba`, library name stays `turto` so upstream merges stay small. `/about` names Shiba and still credits turto and its author. Keep `LICENSE`. Delete the workflow that publishes turto's Docker image.
- [ ] README in Vietnamese: create the bot, turn on Message Content Intent, invite it, fill in `.env` and `config.toml`, run it; the command list with old and new music names.
- [ ] Run the checks and `cargo build --release`; commit `docs: describe Shiba`.

### Task 9: Queue controls and play history

**Files:** Create `src/commands/{back,skipto,move_item,replay,grab}.rs` (slash names `back`, `skipto`, `move`, `replay`, `grab`). Modify `src/models/guild/data.rs` (or where `GuildData` lives), `src/player/mod.rs`, `src/commands/mod.rs`, Vietnamese templates and help.

**Interfaces:** Produces `GuildData.history: VecDeque<YouTubeDl>` (most recent last, max 50, `#[serde(skip)]`), `pub fn push_history(history: &mut VecDeque<YouTubeDl>, track: YouTubeDl)`, `pub fn move_item<T>(list: &mut VecDeque<T>, from: usize, to: usize) -> bool` (1-based, `false` when out of range).

- [ ] Test `push_history` keeps the newest 50; test `move_item` for first↔last, same position, and out of range.
- [ ] `advance` pushes the finished track into history before playing the next. `/back` puts the current song at the queue front and plays the last history entry. `/skipto n` removes the first n-1 queued songs then skips via the same vote as `/skip`. `/replay` seeks to 0. `/grab` DMs title + `webpage_url`; a closed DM gets a short Vietnamese reply.
- [ ] Check the 25-choice `/help` test still passes; if not, mark the least used new commands `hide_in_help`.
- [ ] Run the checks; commit `feat: back, skipto, move, replay, grab`.

### Task 10: Autoplay

**Files:** Create `src/player/autoplay.rs`, `src/commands/autoplay.rs`. Modify `GuildConfig`, `src/player/mod.rs`.

**Interfaces:** Consumes `GuildData.history` (Task 9). Produces `GuildConfig.autoplay: bool` (`#[serde(default)]`), `pub fn mix_url(video_id: &str) -> String`, `pub fn pick_next(entries: &[String], recent: &HashSet<String>) -> Option<String>` (first entry URL whose video id is not recent and not the seed).

- [ ] Test `mix_url("abc")` is `https://www.youtube.com/watch?v=abc&list=RDabc`; `pick_next` skips recent ids and returns `None` when all are recent; an old `guilds.json` without `autoplay` loads as `false`.
- [ ] In `advance`, order is: repeat → next queued → autoplay (flat-extract the mix via `sidecar::extract(url, true)`, `pick_next`, `play_track`) → auto-leave. A failed mix lookup falls through to auto-leave. Video id comes from the finished track's URL.
- [ ] `/autoplay` toggles and replies `Autoplay: {status}` in Vietnamese.
- [ ] Run the checks; commit `feat: autoplay from YouTube mix`.

### Task 11: Lyrics

**Files:** Create `src/commands/lyrics.rs`, `src/utils/lyrics.rs`.

**Interfaces:** Produces `pub fn clean_title(title: &str) -> String`, `pub fn split_lyrics(text: &str, max: usize) -> Vec<String>` (splits on line breaks, never inside a line unless one line exceeds `max`), `pub async fn search(query: &str) -> Result<Option<(String, String)>, reqwest::Error>` (track name, plain lyrics).

- [ ] Test `clean_title("Sơn Tùng M-TP | Chúng Ta Của Tương Lai (Official MV)")` drops `(Official MV)`; `"Song ft. X [Lyrics]"` gives `Song`; `split_lyrics` pieces are all ≤ `max` and rejoin to the input.
- [ ] `search` calls `https://lrclib.net/api/search?q=<query>` with `get_http_client()` and a `User-Agent` of `shiba-rs`; takes the first result with non-empty `plainLyrics`. `/lyrics [song]` defers, defaults to the current title, posts embeds of ≤ 4096 characters (max 3, then a link-free note that it was cut).
- [ ] Run the checks; commit `feat: lyrics from lrclib`.

### Task 12: Guess the song

**Files:** Create `src/game/mod.rs`, `src/game/matching.rs`, `src/commands/guess.rs`. Modify `Cargo.toml` (add `strsim`, `deunicode`), `ShibaConfig` (`guess_playlist: Option<String>`), `src/bot.rs` (message event forwards to the running game).

**Interfaces:** Produces `pub fn normalize(text: &str) -> String` (deunicode, lower-case, drop bracketed and `ft.`/`feat.` parts, keep `[a-z0-9 ]`, squash spaces), `pub fn is_correct(guess: &str, title: &str, artist: Option<&str>) -> bool`, `pub fn clip_start(duration_secs: f64, rng: &mut impl Rng) -> f64` (between 20% and 60%, 0 when duration unknown or under 40 s), `struct Game { channel: ChannelId, starter: UserId, scores: HashMap<UserId, u32>, answer: Option<(String, Option<String>)> }` stored in `Data` per guild.

- [ ] Test `is_correct`: `"chung ta cua tuong lai"` matches `Chúng Ta Của Tương Lai (Official MV)`; `"son tung"` matches artist `Sơn Tùng M-TP`; `"hello"` does not match `Bohemian Rhapsody`; one typo in a long title still matches. Test `clip_start` bounds.
- [ ] `/guess start [rounds] [playlist]`: refuse when something is playing or a game runs; join the caller's channel; per round take a random unplayed playlist entry, `play_track`, seek to `clip_start`, wait 30 s or the first right guess, stop, reveal title + scores. Guesses are read from that channel only, bots ignored, first right one scores. Rounds 1–30, default 10. `/guess stop` by starter or admin ends it with the final scores.
- [ ] Run the checks; commit `feat: guess the song game`.

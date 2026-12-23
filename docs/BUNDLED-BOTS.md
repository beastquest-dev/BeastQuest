# Bot files

BeastQuest ships no bot files. Neither the app nor the public copy of its source carries any. To get bots, open Farm, press **Search all**, then **Download the script library**: it lists public repositories with each one's link and licence, and downloads only the one you press. A downloaded bot starts as soon as you press Run; its preview shows its steps and risks if you open it first.

The rest of this page is for this project's own repository, which keeps 68 `.gbot` scripts and 8 Maid settings files under `bots/`. They are screened as below so that any one of them stays safe to hand to a stranger.

## The screen

A test reads every file under `bots/` and fails on any file with:

- content that is not a bot file: anything other than a `.gbot` script the engine reads or a Maid settings `.json` with only Maid settings in it, or web page, script, embedded object or long encoded text;
- a link or address (web address, `www.`, email address, IP address, or a host name) anywhere in the file, descriptions, comments and step labels included. The one host name allowed is the game server a `.gbot` records it was saved on, and only when it is one of the game's own (`aq.com` or `artix.com`);
- a step that makes the account talk or emote where other players see it;
- a fake message: a packet meant for the player's own game client, a message in the shape only the game server sends, or a step that shows text as if the game sent it;
- another player's name, or an id that belongs to one account: a follow, go-to or Maid target that is not a placeholder, following a player on start, a raw bank move by item id;
- a packet aimed at a player: a skill aimed at a player id, teleporting to a player, party, friend, duel or trade requests, whispers;
- a purchase that spends ACs, a purchase the price list does not cover, or a raw buy packet.

The same test runs every example plugin under `plugins/` against stand-ins for the plugin API: its window, every handler, and a stream of packets that includes the login message in both directions. It fails when an example sends chat or an emote to the server, or writes the login message to the log.

The test and its tables are in `bot/src/script_library/bundled_screen.rs` (`every_bundled_bot_file_passes_the_screen`, `example_plugins_never_speak_in_public_or_log_a_login`). Nothing in this screen changes how the app treats a file a person imports: its steps and risks are still worked out and shown in its preview.

## Repaired files

A file that failed was repaired by taking out only the offending steps, and only where the bot still does its job without them. A removed step was replaced by a comment step that reads "Removed step: it faked a message from the game server", so every other step keeps its number (two of these files jump ahead by a count of steps, over the removed ones). A test rebuilds each original from today's file and checks it against the original's SHA-256, so nothing else in a repaired file changed, and the engine reads each repaired file with the same number of steps as before.

The removed steps were packets marked for the player's own game client: quest progress (`updateQuest`) or a crafting check (`spellOnStart` with `bVerified`) that the game server never sent. Each one fakes a message from the game server. These files mark that with a `ForClient` field. The engine of the time read only `Client`, so the steps went to the game server as text in the server's own message format. It now reads `ForClient` too, so an unrepaired file would hand them to the player's own game client. Taking them out leaves every step the bot sends to the game server as it was.

| File | Steps removed | Why |
| --- | --- | --- |
| `Archmage/5 Book of Magus - Incantation.gbot` | 26 | Faked the crafting check (`spellOnStart`, `bVerified`) |
| `Archmage/6 Book of Fire - Immolation.gbot` | 26 | Faked the crafting check |
| `Archmage/7 Book of Ice - Glacial Impact.gbot` | 27 | Faked the crafting check |
| `Archmage/8 Book of Aether - Supernova.gbot` | 25 | Faked the crafting check |
| `Archmage/9 Book of Arcana - Arcane Sigil.gbot` | 22 | Faked the crafting check |
| `LOO/10 The Final Challenge.gbot` | 2 | Faked quest progress (`updateQuest`) |
| `LOO/4 Steadfast Will.gbot` | 3 | Faked quest progress |
| `LOO/9 Blessing of Order.gbot` | 8, 10 | Faked quest progress |
| `LR/LF1_Li.gbot` | 30 | Faked quest progress |
| `LR/LF2_Li.gbot` | 33, 39 | Faked quest progress |
| `Lae/A Dark Knight Falls.gbot` | 39, 41 | Faked quest progress |
| `Lae/A Dark Knight Returns.gbot` | 44, 46 | Faked quest progress |
| `VDK/9411 - Body, Soul and, Domination.gbot` | 1 | Faked quest progress |

The eight Maid settings files named another player as the one to follow. Only that value was emptied; the Maid tool treats an empty target as "pick one", and the person picks their own in the Maid window.

| File | Change | Why |
| --- | --- | --- |
| `Maid/AscendedEclipse/AP-Midnight-P2.json` | Follow target emptied | Named another player |
| `Maid/AscendedEclipse/LOO-Midnight-P1.json` | Follow target emptied | Named another player |
| `Maid/AscendedEclipse/LR-Solstice-P1.json` | Follow target emptied | Named another player |
| `Maid/AscendedEclipse/SC-Solstice-P2.json` | Follow target emptied | Named another player |
| `Maid/Gramiel/L1 Lightcaster.json` | Follow target emptied | Named another player |
| `Maid/Gramiel/L2 ArchPaladin.json` | Follow target emptied | Named another player |
| `Maid/Gramiel/R1 Lord of Order.json` | Follow target emptied | Named another player |
| `Maid/Gramiel/R2 StoneCrusher.json` | Follow target emptied | Named another player |

## Removed files

| File | Why |
| --- | --- |
| `Maid/Gramiel/my class ku.txt` | A short text note listing four classes. It is not a bot file and nothing in it can be repaired into one; the four Maid settings files beside it already carry those classes. |

## Kept as they are

- **Purchases with gold.** 31 steps across these bots buy 25 different items. Each one is on the price list in the test (shop, item, what it costs, and why), and the test fails on a purchase with ACs or one the list does not cover. The preview flags every purchase as High risk and lists it with its shop under the script's trades. Nothing asks before a script buys. The prices come from the game's item data (whether an item is AC-tagged) and the shops' known merge recipes, not from a shop opened in the live game: they are unconfirmed against the live game and are corrected in one place, the price list in the test.
- **Achievement flags.** Three files (`LOO/9 Blessing of Order.gbot` step 9, `Lae/A Dark Knight Falls.gbot` step 40, `Lae/A Dark Knight Returns.gbot` step 45) send `setAchievement`, which sets a flag on the player's own account. It names no other player and is no purchase, and the preview flags it as a raw game message (High). Whether the game treats it as suspicious is unconfirmed against the live game.
- **Other raw game messages to the server** (`dungeonQueue`, `getMapItem`, the crafting steps that follow the removed check). They act on the player's own account and are flagged High in the preview. The numbers in them are room and item numbers, not player ids.
- **The game server a file was saved on.** A `.gbot` records the server its author used (a game host such as `twilly.aqw.aq.com`). The engine does not connect to it; it is allowed only for the game's own hosts.
- **Author names.** The author field credits who wrote a script.
- **`Darkon/Unfinished Musical Score.gbot`** has no steps. The engine reads it and a run ends at once without doing anything. It passes the screen, so it stays.

## Example plugins

- `welcomer.lua` used to send a welcome to zone chat whenever a player arrived. It now drafts the welcome and shows it in its window and the Debug Logs, and never sends it. The arriving player's name is shown as plain text, at most 32 characters.
- `packet_watcher.lua` used to log every packet that matched its filter, the login message included, which carries the account name and sign-in token. It now skips the login message and the server's answer to it: they are never counted, shown or logged.

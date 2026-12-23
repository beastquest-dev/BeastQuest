# How skua-runner uses BeastQuest's control protocol

The wire protocol belongs to BeastQuest and is specified in
[docs/CONTROL-PROTOCOL.md](../docs/CONTROL-PROTOCOL.md) (version 1). This file is the script side only:
how the runner connects, which commands and events it uses, and which BeastQuest call stands behind each
part of Skua's `IScriptInterface`. Where the two disagree, CONTROL-PROTOCOL.md wins.

The runner reimplements Skua's script API on BeastQuest's typed commands. It does not tunnel Skua's
Flash bridge (`IFlashUtil` and Skua.AS3 callbacks): Skua's wait and retry rules are reproduced in C#, and
each game action is one typed command or one call from BeastQuest's `flash.call` allowlist.

## 1 Connecting

BeastQuest decides the role from how a client connected: the inherited descriptor is the script role, a
connection to the socket's path is always an agent, and a hello asking for `script` over the path gets
`bye bad_hello`.

| How | Option | Role | Auth |
|---|---|---|---|
| BeastQuest starts the runner | `--fd <n>` (or `BEASTQUEST_CONTROL_FD`; the app sets it to 3) | `script` | none: the inherited socketpair is the proof. The runner marks it close-on-exec once adopted. |
| Developer mode, by hand | `--socket <path>` | `agent` | `token` file next to the socket, or `--token <file>` |

There is no default: with neither, the run stops with a usage error. The runner refuses a token file that
group or others can read, before connecting. Its hello is
`{"t":"hello","protocol":1,"client":"skua-runner/<version>","role":"script"}` on the descriptor and
`{...,"role":"agent","token":...}` on the path, with a 5 s deadline. A `bye` instead of a server hello
ends the run with exit 3 and `BeastQuest refused the connection: <code>: <message>` on stderr. There is
no TCP option.

In developer mode BeastQuest refuses `flash.call`, `ui.message_box`, `ui.input` and notes from an agent, so the
runner sends no notes (log lines stay on its own output) and, at start, lists what will be refused,
including the capabilities missing from the agent grant.

BeastQuest assigns the capabilities. The runner reads `caps`, `tab` and `limits` from the server hello
and never asks for more. What happens without each capability:

| Capability | Without it |
|---|---|
| `read` | no state, no events: almost every script fails on its first read |
| `act` | travel, combat, quests and drops throw `BeastQuest did not allow <command> (...)` |
| `script` | the script-only commands (section 3) are missing; the members that use them fall back or warn once |
| `packets.read` | no `packet.in`/`packet.out` events: `Bot.Events.PacketReceived` and `ExtensionPacketReceived` never fire, and the runner uses BeastQuest's typed events instead |
| `packet.send` | `Bot.Send.Packet` throws for packets that have no typed command (section 4); client-only messages are skipped with a warning |
| `shop`, `bank`, `trade` | the matching members throw `BeastQuest did not allow <command> (...)` |

## 2 Errors

A failed request comes back as `{"ok":false,"error":{"code","message"}}`. The runner turns the codes into
what a Skua script expects:

| Code | In the script |
|---|---|
| `forbidden` | `NotAllowedException`: `BeastQuest did not allow <op> (<message>); the script was not approved for it, or this connection may not do it` |
| `blocked` | `NotAllowedException`: `BeastQuest blocks <op>: <message>` |
| `needs_approval` | `NotAllowedException`: `<op> needs the owner's approval in BeastQuest first: <message>` |
| `bad_request` | `HostRefusedException`: `BeastQuest refused <op>: <message>` (a name or text BeastQuest does not pass on, see below) |
| `unsupported` | `HostUnsupportedException`: `BeastQuest does not offer "<fn>" to scripts: ...` |
| `stopped`, `cancelled` | the script thread unwinds (the run is stopping) |
| `timeout` | `TimeoutException` |
| `unknown_command`, `bad_frame` | `InvalidOperationException`: `BeastQuest rejected <op>: ...` (a runner bug) |
| `game_error`, `not_found`, `no_game`, `not_logged_in`, `busy`, `no_tab`, `app_unavailable`, `internal` | for actions Skua treats as best effort (jump, join, attack, pickup, quest accept and the like): the call returns false or does nothing, with a debug line, as in Skua |

The refusals (`forbidden`, `blocked`, `needs_approval`, `bad_request`) are also logged once each as a
warning, so a refusal the script catches and ignores still shows in BeastQuest. A `Flash.Call` or
`GetGameObject` the host refuses reads as null, as a failed game call does in Skua.

BeastQuest checks text before it reaches the game: map, cell and pad names may hold letters, digits, `-`
and `_` (cell and pad up to 32 characters); monster, item and quest-item names letters, digits, spaces
and `' - _ . , : ( ) ! ? & + * / # [ ] ~` (up to 100); `flash.call` text arguments no `%`, `<`, `>` or
control characters; `packet.send` no NUL or control characters. The runner does not pre-check these; it
reports BeastQuest's answer.

These exceptions, and `not supported yet: <Interface>.<Member>` for a member the runner does not
implement, are never swallowed by the runner's own loops. If the script does not catch one, the run ends
with exit 1, the line goes to BeastQuest as an `error` log note, and the final `script.status` is
`failed` with the same message.

## 3 Commands the runner sends

Reads (`read`):

| Command | Used for |
|---|---|
| `state {sections}` | fills the runner's state copy (see "The state copy" below); script reads never ask BeastQuest directly |
| `player.cooldowns` (script) | `Skills.SkillCooldownRemaining`, `CanUseSkill`, `GlobalCooldownRemaining`, `Wait.IsActionAvailable`: read once, then counted down locally; read again after a skill or other action, or when the copy is 2 s old |
| `quest.values {ids}` (script) | `Quests.IsAvailable`, `IsUnlocked`, `IsDailyComplete` and the turn-in count of `EnsureComplete` |
| `flash.call {fn, args}` | the allowlisted reads in section 5 |
| `events.subscribe` | once at start: `*` for the run's tab, plus `packet.in` and `packet.out` when `packets.read` was granted |

Actions (`act` unless noted):

| Command | Skua members |
|---|---|
| `map.join` | `Map.Join`, `Map.Reload`, the join packet |
| `map.jump` | `Map.Jump` (with `auto_correct`, true unless the script says otherwise), the `moveToCell` packet |
| `map.walk` | `Player.WalkTo` |
| `combat.attack` | `Combat.Attack(name)` when `attackMonster` is not offered |
| `combat.rest` | `Player.Rest`, the rest packet |
| `combat.cancel_target` | `Combat.CancelTarget` |
| `quest.load`, `quest.accept`, `quest.complete` | `Quests.Load`, `Accept`, `EnsureAccept`, `Complete`, `EnsureComplete` (with `special` when the script sets it) and their many-quest forms |
| `drops.pickup`, `drops.reject` | `Drops.Pickup*`, the drop grabber, `RejectElse` |
| `options.set` | `Options.AggroMonsters`, `AggroAllMonsters`, `DisableFX`, `HidePlayers`, `InfiniteRange`, `LagKiller`, `Magnetise`, `SetFPS`, `SkipCutscenes`, `WalkSpeed` |
| `shop.load` (shop) | `Shops.Load` |
| `shop.buy` (trade) | `BuyItem` sends `item` for a name or `item_id` and the selected `shop_item_id` for a listing. It includes `qty` for positive quantities. |
| `shop.sell` (trade) | `SellItem` sends `item` and a positive `qty` for an exact count. Only -1 omits `qty` for the whole stack. The host must reject any count it cannot sell exactly. The runner blocks partial sales on legacy rows missing `favorite`, ambiguous names and, with protection on, any flag other than `false`. |
| `bank.deposit`, `bank.withdraw` (bank) | `Bank.ToBank`, `EnsureToBank`, `ToInventory`, `EnsureToInventory`, `Swap`, `Inventory.ToBank` |
| `packet.send` (packet.send) | `Send.Packet` for packets with no typed command; `Send.ClientPacket` for client messages with no typed command |
| `options.lite {flags}` (script) | `Lite.*` boolean options; flags set within 50 ms of each other go as one request, and a value already sent is not sent again |
| `player.afk_clear` (script) | the `afk false` packet CoreBots sends |
| `player.pref {key, value}` (script) | the `uopref` packet (goto, party, friend, duel, guild, whisper) |
| `mail.list`, `mail.claim` (script) | the `mailList` and `mailClaim` packets of CoreBots' mail claim |
| `map.house` (script) | the `house` packet for the player's own house |
| `chat.local {channel, text, from}` (script) | `Send.ClientServer`, `ClientEvent`, `ClientWarning`, `ClientGuild`; `ClientModerator` shows on the server channel |
| `quest.update_client {slot, value}` (script) | `Quests.UpdateQuest`, the `updateQuest` client message |
| `ui.message_box` (script) | `ShowMessageBox` sends the caption and message as `text`, with `timeout_ms` 300000. It sends either `buttons` (a standard set) or `labels` (up to four names). For custom buttons the reply's zero-based `index` selects the original name. A null index means Cancel. |
| `ui.input {text, default, numeric, timeout_ms}` (script) | `ShowDialog` sends the question and initial value. The reply's `text` supplies the confirmed value, or null on cancellation. No dialog logs include the initial value or reply. |

### The state copy

Skua scripts poll. CoreBots checks the player, the target and the drop list many times a second, and a
round trip per check would put a farm at 30 or more requests a second. The runner keeps a copy of
BeastQuest's state instead and answers every read from it:

- Two groups. The live group (`player`, `map`, `monsters`, `drops`, `skills`, `auras`) and the item
  group (`inventory`, `temp_inventory`, `bank`, `quests`, read with `raw: true` so items carry the game's
  own records). Each group is one `state` request.
- A group is read again only when a script reads it and one of these holds: an action the runner sent
  may have changed it (re-read on the next read); an event or packet marked it changed and the copy is
  at least 200 ms (items 300 ms) old; or the copy is older than 1 s (items 5 s). Without `packets.read`
  the live group's limit is 500 ms.
- What marks it changed: `packet.in` and `packet.out` mark the live group, and the item group too when
  the packet's command moves items (`addItems`, `dropItem`, `getDrop`, `sellItem`, `buyItem`,
  `loadBank`, `bankFromInv`, `bankToInv`, `acceptQuest`, `ccqr`, `turnIn` and similar); `drop`,
  `map.changed`, `cell.changed`, `monster.killed` and `player.died` mark the live group; `login` and
  `logout` mark both. Actions that touch items (`drops.*`, `quest.*`, `shop.*`, `bank.*`, `mail.*`,
  `map.join`, item-moving `flash.call` functions) drop both; other actions drop the live group. Reads,
  `chat.local`, `options.*`, `player.pref`, `player.afk_clear` and `mail.list` drop nothing.
- A failed `state` read keeps the old copy and tries again on the next read.
- What it serves: every player field Skua reads (`HasTarget` and `Target` from `player.target` and
  `target_is_player`, `Loaded` from `player.loaded`, `Map.Loading` from `player.map_loading`, uid, xp,
  coins, class rank, membership, position, server address), the map, cells and pads, `Monsters.*` (with
  `mon_id`, `state` and `race`), drops, skills, both aura lists (`Self.*`, `Target.*`; BeastQuest merges
  entries of one name, so each comes back as one record per stack), and every inventory, temp, bank and
  quest list.
- getGameObject reads the runner still needs (section 5) are cached 5 s and dropped when items move.

The end of every run logs the request count and rate measured from `running` to the end, split by kind,
for example `requests to BeastQuest while the script ran: 75 in 10.6 s (7.1 a second): 25 state (22 live,
3 items), 35 typed commands, 15 flash.call`. README "Request rate" has the measured numbers.

### Packets

`Send.Packet` reads the packet first: `tfer`, `moveToCell`, `getDrop`, `acceptQuest`, `tryQuestComplete`,
`restRequest` and the script-command packets above become their typed command, so CoreBots works without
`packet.send`.

Notes (script role only): `log {level, text}` for every script log line (`info`), warning (`warn`), error
(`error`) and, with `SKUA_RUNNER_DEBUG=1`, debug line; `script.status {state, name, message}` at
`starting`, `running`, and the end (`stopped` with `finished`, `the script called Stop` or BeastQuest's
stop reason; `failed` with the error). BeastQuest takes 20 notes at once and then 10 a second, drops the
rest, turns control characters into spaces and cuts each field at 2000 characters. The runner keeps log
notes to 16 at once and 8 a second; lines held back still print on its own output, and the next note it
sends says `<n> log lines not sent: ...`. Status notes are always sent. The runner's own startup lines
include `macOS sandbox: on` or `on (BeastQuest)` (info).

## 4 Events the runner reads

| Event | What it drives |
|---|---|
| any event | marks the state copy changed (section 3, "The state copy") |
| `map.changed` | `Map.LastMap`, `Events.MapChanged` |
| `cell.changed` | `Events.CellChanged` |
| `monster.killed` | `Events.MonsterKilled`, `BotStats.Kills` |
| `player.died` | `Events.PlayerDeath`, `BotStats.Deaths` |
| `drop` | `Events.ItemDropped` |
| `login` | clears the cached username and Skua's custom name and guild |
| `logout` | `Events.Logout`; the bank reads as not loaded and registered quests are dropped |
| `packet.in`, `packet.out` | `Events.PacketReceived`, `ExtensionPacketReceived`, `PacketSent`, the counters and the map's monster definitions; when they arrive, the typed events above are taken from the packets instead, so nothing fires twice |
| `dropped` field on any event | a warning: BeastQuest dropped events because the runner fell behind |

## 5 flash.call functions and game paths

Reads: `isTemporarilyKicked`, `hasTarget` and `isMapLoading` (the last two only on a BeastQuest whose state lacks `target` and `map_loading`), `isShopLoaded`, `isQuestLoaded`,
`isQuestInProgress`, `isQuestCompletedOnce`, `isQuestAvailable`, `canCompleteQuest` (the last four only on
a BeastQuest without `quest.values`), `skillAvailable` and `getAurasValue` (only on a BeastQuest without `player.cooldowns` or the `auras`
section), `getCombatState` (health, mana, auras and, for a party rule, the players in the cell: one read for each skill step that has rules, and for
`GetAuraRuleStacks`), and `getGameObject` on these paths (a field the state also carries, such as uid, xp or coins, only on a BeastQuest whose state lacks it):

```
world.myAvatar.objData.{intCoins, intExp, intExpToLevel, iRank, iUpgDays, intAccessLevel,
                        iBagSlots, iBankSlots, iHouseSlots, guild.Name, the boost fields}
world.myAvatar.{uid, items, tempitems, houseitems, factions, iBankCount, pMC.x, pMC.y, dataLeaf.sta}
world.myAvatar.dataLeaf.auras  world.myAvatar.target.{objData, dataLeaf, dataLeaf.auras}
world.monTree.<id>.auras  world.uoTree  world.uoTree.<name>  world.areaUsers
world.questTree  world.shopinfo.{items, ShopID, sName}  world.bankinfo.items  world.lock.<action>
world.SCALE  world.WALKSPEED  world.maximumQuestTurnIns  world.actions.active
ui.monsterIcon.redX.visible  ui.mcPopup.currentLabel  uoPref.<pref>
```

Actions: `attackMonster`, `attackMonsterByMonMapId`, `useSkill`, `cancelAutoAttack`, `rest` (the
`RestPackets` option), `setSpawnPoint`, `goTo`, `getMapItem`, `equipItem`, `equipPotion`, `openBank`
(bank), `logout`.

Scripts that call `Bot.Flash.Call` or `GetGameObject` themselves go through the same allowlist: a function
BeastQuest does not offer throws `BeastQuest does not offer "<fn>" to scripts`, a path outside `world.`
(and the extras above) reads as null. Three values are answered inside the runner and never reach
BeastQuest: `sfc.myUserName` (from the state), any path containing `email` (always `""`), and the login
password (Skua's `loginInfo.strPassword` and `Bot.Servers.Login`, which are "not supported").

## 6 Stopping

The runner handles `stop` and `ping` on the connection's reader thread, so neither waits behind a script
event handler; a `stop` that arrives before the runner is ready is kept and applied. From the frame:
every runner wait and sleep returns at once, in-flight requests end with `stopped`, and the script
unwinds; at 1 s a script thread still running is interrupted; at 1.5 s it is abandoned and the run ends
as forced (exit 6, `stopped` with `forced: the script did not end within 1.5 s of the stop, even after
its thread was interrupted`); Skua's `ScriptStopping` handlers run until 2.5 s at most, each for at most
1.5 s; at 3 s a watchdog ends the process. A normal stop ends with exit 5 and `script.status stopped`
(1.53 s measured for a CoreBots farm, whose clean-up handlers use their time). If the connection drops,
the run ends with exit 3. BeastQuest also sends `stop` when the tab closes.

A request whose id timed out may have its id reused by BeastQuest's bookkeeping; the runner never reuses
an id (they only count up), so a late answer to a timed-out request is dropped.

## 7 What the runner never does

- Open any network connection. The control connection is the inherited descriptor. Web requests from
  the script fail against a proxy address that does not exist, with one warning line per destination
  (this is where CoreBots' Google Form telemetry post ends); raw sockets and DNS lookups end the run with
  exit 7. The macOS sandbox denies all network, loopback included (developer mode: its one socket).
- Run outside a sandbox, or inside one that lets a fork, a loopback connection or a read of other people's
  folders through (exit 8 before it connects). No switch turns the sandbox off.
- Read `logs.tail`: its lines are marked untrusted and the runner has no use for them.
- Log in, hold a password, or read the account email.
- Write game memory: setters Skua implements by writing Flash variables (`Player.AccessLevel`,
  `Player.Scale`) throw `not allowed by BeastQuest: <member> writes game memory directly`.

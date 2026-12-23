# Host gaps: the work order for BeastQuest

What skua-runner still cannot serve from BeastQuest's control protocol (docs/CONTROL-PROTOCOL.md, version 1)
without faking it, most used first. Each entry names the host command, state field, event or allow-list
entry wanted, the Skua members that need it, how many files in the auqw Scripts corpus (commit 462e1e0)
name those members, what the runner does today, and the exact shape it would use.

Counts come from the runner's own sweep (`skua-runner --sweep`, see COVERAGE.md "Members scripts use"):
**files** is how many corpus files name the member in their own source. CoreBots.cs counts as one file, but
nearly every script includes it, so a gap CoreBots hits shows up in almost every run whatever its count.

Checked against `bot/src/control/` (state_view.rs, script_cmds.rs, flash_allow.rs, catalogue.rs) on 20261221.
Entries marked "host ready" need only the runner's side now.

## Not gaps

These are covered, listed so nobody builds them twice.

- Player fields uid, xp, coins, class_rank, member, loaded, map_loading, x, y, server_ip, target,
  target_is_player: served from the `player` section (no round trip per read).
- Monster mon_id, state and race; item raw records (`state {raw:true}`); auras; `player.cooldowns` with
  `locks_ms`; `quest.values`; `chat.local`; `quest.update_client`; `options.lite`; `mail.list`;
  `player.afk_clear`; `player.pref`; `map.house`: all in use.
- Every `flash.call` name and getGameObject path the runner sends is on the version 1 allow-list.
- Logging in, re-login, server lists and account passwords stay the host's job by design (the runner never
  handles a password). `IScriptServers.Login`, `Connect`, `Relogin` and the rest stay missing on purpose.
- `SetSpawnPoint(cell, pad)`: no corpus file passes a cell, so the argument-less `setSpawnPoint` is enough.
- Skill rules (`Skills.LoadAdvanced`, `StartAdvanced`, `GetAuraRuleStacks`): the runner reads Skua's rule text and
  AdvancedSkills.json and evaluates them itself from one `getCombatState` read a step. The rotation has to run
  beside the script's own `Skills` calls (custom providers, Pause, both use modes), so it stays in the runner.
- `IScriptSend.ClientModerator` (1 file): shown on the server channel; not worth a host change.
- `IScriptAuto` (the auto-attack and auto-hunt helpers): no corpus file uses it (0 files), so the runner
  does not implement it.

## 1. Input dialogs and custom buttons (covered)

Only a script helper can ask a question in the Scripts run panel. Each tab holds one at a time.
`IDialogService.ShowDialog` sends the input model's title, content and hint as the question.
It updates `DialogTextInput` only on confirmation and returns false on cancellation, timeout,
Stop or tab closure. The host logs the redacted question. The dialog code never logs the default
or reply. Unsupported view models and all file picker calls cancel with a Script log line.

Both message-box APIs accept the four standard sets or up to four custom labels. The host cleans
each name and shortens it to 32 characters. The zero-based index identifies the original button
even when two names look identical after cleaning.

```json
{"op":"ui.input","params":{"text":"How many?","default":"5","numeric":true,"timeout_ms":300000}}
-> {"text":"23","timed_out":false}      // text null when cancelled
{"op":"ui.message_box","params":{"text":"string","labels":["Farm","Skip","Quit"],"timeout_ms":300000}}
-> {"button":"Farm","index":0,"timed_out":false}      // button and index null when cancelled
```

## 2. map.jump flags (covered)

`IScriptMap.Jump(cell, pad, autoCorrect, clientOnly)` (28 files, 126 uses) sends `auto_correct` as the script
gives it, true when omitted, as in Skua. The replacement pad is BeastQuest's: the first the cell has of Spawn,
Center, Left, Right, Top, Bottom, Up, Down (Skua tries Left first). `clientOnly` is ignored with one log line a
run, on purpose: moving the client without telling the server leaves the two disagreeing about where the
player is, and no corpus file asks for it.

## 3. Players in the map

- Members: `IScriptMap.PlayerNames` (8 files, 40 uses), `PlayerExists` (3), `PlayerCount` (3),
  `TryGetPlayer` (2), `CellPlayers` (1), `Players`, `GetPlayer`.
- Today: getGameObject `world.areaUsers` and `world.uoTree.<name>`: one round trip each (areaUsers cached
  5 s), and a raw game object the runner has to pick apart.
- Wanted: a `players` list in the `map` section, kept current from the join and leave packets the host
  already reads.

```json
"map": {"name":"...","cell":"...","pad":"...","cells":[],"pads":[],
        "players":[{"name":"string","cell":"string","pad":"string","x":0,"y":0,"level":0,
                    "hp":0,"max_hp":0,"state":1,"afk":false}]}
```

## 4. shop.buy by shop item id (covered)

The ID overloads of `BuyItem` and `EnsureLoadAndBuyItem` match both IDs when a listing is specified.
They send `item_id` and `shop_item_id` to `shop.buy`. A missing listing or a host refusal never triggers
a second purchase by name.

## 5. Inventory, bank and house sizes (host ready)

- Members: `ILimitedInventory.FreeSlots` (6 files, 17 uses), `Slots` (1 file, 14 uses), `UsedSlots`
  (1 file, 10 uses), on the inventory, bank and house.
- Today: getGameObject, one round trip each; the values are right.
- The `player` section carries `bag_slots`, `bank_slots`, `house_slots` and `bank_count`; reading them there only
  saves requests.

## 6. Factions

- Members: `IScriptFaction.FactionList` (6 files, 16 uses), `GetRank` (4), `HasRank` (2).
- Today: getGameObject `world.myAvatar.factions`.
- Wanted: a `factions` state section.

```json
"factions": [{"id":0,"name":"string","rep":0,"rank":0,"total_rep":0,"required_rep":0}]
```

## 7. House inventory

- Members: house `Items`, `Contains`, `GetQuantity` (counted with the shared item interfaces; CoreBots reads
  the house list at start, which puts it in nearly every run: 3 to 5 reads a run in the fake host trace).
- Today: getGameObject `world.myAvatar.houseitems` (cached 5 s, dropped on any item change).
- Wanted: a `house` state section in the same item shape as `inventory`, with `raw` on `state {raw:true}`.

## 8. quest.complete special flag (covered)

`IScriptQuest.Complete(id, itemId, special)` and `EnsureComplete` (5 files; none passes a literal `true` today)
send `special`.

## 9. Temporary flag on drops (covered)

`IScriptDrop.CurrentDropInfos` (3 files, 9 uses) takes `Temp` from the `drops` section's `temp` field.

## 10. Map title

- Members: `IScriptMap.FullName` (3 files, 7 uses).
- Today: the map name (Skua reads the title from the area list).
- Wanted: `"map": {"title":"string"}`.

## 11. Player odds and ends

- Members: `IScriptPlayer.Stats` (3 files, 18 uses), `RequiredXP`, `Guild`, `Skills`.
- Today: getGameObject `world.myAvatar.dataLeaf.sta`, `objData.intExpToLevel`, `objData.guild.Name` and
  `world.actions.active`.
- Wanted in the `player` section: `"xp_to_level":0, "guild":"string"`, and `"stats":{...}` with the
  dataLeaf.sta keys as the game names them.

## 12. Favourites and partial sales (covered by the updated host contract)

The runner reads a fresh `state.inventory` before each sale. Each row must include `favorite`
as a boolean or null, even without `raw`. With protection on, only an explicit false permits
the sale. The script log explains refusals for protected items, unknown flags and ambiguous names.

`SellItem` sends `shop.sell` with `item` and an integer `qty` for a positive count up to the
observed stack size. The host must sell exactly that count or refuse if the stack changed.
Only the default -1 omits `qty` to request a whole stack. The runner never retries without a count.

The two host changes must ship together. A missing `favorite` key identifies an older inventory
format, so partial sales are refused even with protection off. An explicit null belongs to the
updated format and still protects the item when protection is on.

## 13. Name tags

- Members: `IScriptOption.CustomName`, `CustomGuild` (2 files each).
- Today: stored by the runner only.
- Wanted: client-only `options.set {"custom_name":"string","custom_guild":"string"}` (empty string clears).

## 14. Monster file name (covered)

`IScriptMonster.MapMonsters` `FileName` comes from the `monsters` section's `file` field.

## 15. Separate misc and class slots

- Members: `Flash.CallGameFunction("loaderInfo.applicationDomain.hasDefinition", "InvCat")` and
  `getDefinition` (CoreBots only, so every script that hunts, unbanks or buys).
- Today: `hasDefinition` answers false, with one log line a run, so CoreBots counts every item against the bag.
  On a client with separate misc and class slots a script can call the bag full while there is room. It never
  overfills. Before 20261221 the call stopped the script.
- Wanted, on the `player` section: `"misc_slots":int, "misc_types":["Item",...]` from the game's `InvCat` class
  (`MISC_SLOTS`, `MISC_TYPES`), both absent when the client has no such class.

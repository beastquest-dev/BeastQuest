# Coverage

The tables below record the original sweep. For the current shop behaviour, see
[the trade commands](PROTOCOL.md) and [the host requirements](HOST-GAPS.md).
The rewritten runner also warns when a boost needs consumption because the supplied
host contract has no documented command to consume it.

Two questions: which parts of Skua's script API the runner implements, and how much of the real script
repo compiles against it.

## Compile sweep

`skua-runner --sweep ~/Projects/aqw-mac-ref/Scripts`, auqw/Scripts at commit
`462e1e090f879aaad9b9c8d6e2c55b986814f8eb`, run 20261222 on this Mac with the packaged
self-contained helper (16 cores, 373 s). Each file is
compiled on its own, with its includes, exactly as a run would compile it. Nothing is executed.

| | Compile | Total | Share |
|---|---|---|---|
| Runnable scripts (have a `ScriptMain`) | 1932 | 1940 | 99.6% |
| Helper files compiled on their own | 29 | 34 | |

The run of 20261221, against the old interface library, compiled 1928; the dialog shim added after it
accounts for the four more. The eight failures are the same scripts in both:

| Reason | Scripts | Would it compile in Skua? |
|---|---|---|
| Template placeholder never filled in (`quant`) | `Templates/Examples/Quests/QuestReward[Choose]Template.cs`, `QuestReward[Random]Template.cs` | no (inferred: the error is in the script's own code) |
| Names a class from an include it does not include, or one that was renamed | `Templates/Examples/Quests/MultiQuestAggromonTemplate.cs` (`CoreArmyLite`), `Templates/Examples/Other/MergeExample.cs` (`ArmorOfAwe`), `Seasonal/MayThe4th/MawaQuestRewards.cs` (its `CoreFarms` include is commented out) | no (inferred, same reason) |
| Type errors in the script | `Templates/CustomAggromonTemplate.cs` (`string[]` for `List<string>`), `Other/FivePercentDrops.cs/FlamesofLove.cs` (`ItemBase[]` for `string[]`) | no (inferred) |
| Syntax error | `Army/OneClient/GenerateQueuedOneClientScript.cs` (a stray `/`) | no (inferred) |

"Inferred" means the error is in the script's own source and does not depend on what the runner
references; it was not checked on a Windows Skua install.

The 5 helper files that fail are all under `SkuaScriptsGenerator/`, a separate console project in the
repo that is not a script. Every other helper (CoreBots, CoreFarms, CoreAdvanced, CoreStory, ...) compiles.

### Older and other collections

Run 20261222 with the same helper. Before the older names were added, none of the first 150 scripts of the 2023
and 2024 libraries compiled, and 1 of the 1,787 of the 2025 run.

| Library | Compile | Total | Share |
|---|---|---|---|
| auqw/Scripts as of 20230820 | 1381 | 1392 | 99.2% |
| auqw/Scripts as of 20240820 | 1574 | 1582 | 99.5% |
| auqw/Scripts as of August 2025, with 18 scripts by nhatv in `Army/Ultra` | 1772 | 1787 | 99.2% |

The 34 that still fail are mistakes in the scripts: an include that is missing or names a file the library
does not have (18), a call the library file of that date does not offer (6), and an unfilled template
placeholder, an undefined name or a misspelled one (10).

Markers for namespaces that scripts import but do not use are in `ImportedNamespaces.cs`.

## Dialog services

`Ioc.Default` provides `IDialogService`. `ShowDialog` accepts an input model.
The run panel displays its title, content and optional hint. The field starts at `DialogTextInput`.
Only confirmation updates it and calls an optional callback. Other view models return false with
a Script log line. Message boxes support standard sets or up to four custom labels.

`IFileDialogService` answers `OpenFile` and `OpenFolder` as cancelled. Each call logs the script name and
method once, returns null, and never reads or writes a file.

Compiling is not running. A script that compiles can still stop at run time on a member marked missing
below; the runner then names the member (`not supported yet: IScriptAuto.StartAutoAttack(...)`). The two
farms the tests run end to end (CoreBots with `Other/Weapons/BurningBlade.cs` and the
`SimpleItemFarming[with]instructions.cs` template) use none of the missing members.

## Members scripts use

The same sweep counts every bot interface member the scripts name, from each file's own source only, so
CoreBots.cs and the other Core helpers count once each rather than once per script that includes them.
**Files** is how many files name the member, **Uses** how many times in all. 311 members
are used; the status column is the runner's (next section). Members the runner does not list (the
`IOption` description record, `IFileDialogService`, `IQuestDataLoaderService`, `IThemeService`) are
Skua services outside `IScriptInterface`, reached through `Ioc.Default` in a few scripts.

This is the order the members were mapped to BeastQuest in: the top of the table is what most scripts
need to run at all.

| Member | Files | Uses | Runner status | Note |
|---|---|---|---|---|
| `IScriptInterface.Instance` | 1859 | 1860 | not in table |  |
| `IScriptInterface.ShouldExit` | 742 | 1868 | implemented |  |
| `IScriptInterface.Wait` | 681 | 2195 | implemented |  |
| `IScriptWait.ForPickup` | 554 | 1354 | implemented |  |
| `IScriptInterface.Inventory` | 542 | 1137 | implemented |  |
| `IScriptInterface.TempInv` | 521 | 657 | implemented |  |
| `IItemStore.GetQuantity` | 494 | 1104 | default | interface default body, built on implemented members |
| `IScriptInterface.Config` | 192 | 1000 | implemented |  |
| `IScriptOptionContainer.Get` | 192 | 923 | implemented |  |
| `IScriptInterface.Player` | 184 | 2417 | implemented |  |
| `IScriptInterface.Quests` | 171 | 528 | implemented |  |
| `IScriptInterface.Sleep` | 137 | 980 | implemented |  |
| `IScriptInterface.Combat` | 124 | 453 | implemented |  |
| `IScriptCombat.Attack` | 119 | 326 | default, implemented | interface default body, built on implemented members |
| `IScriptWait.ForTrue` | 117 | 346 | implemented |  |
| `IScriptPlayer.Alive` | 116 | 616 | implemented |  |
| `IScriptInterface.Map` | 110 | 599 | implemented |  |
| `IItemStore.Contains` | 109 | 327 | default | interface default body, built on implemented members |
| `IScriptQuest.UpdateQuest` | 91 | 132 | implemented, partial | shown in this game window only, through BeastQuest's quest.update_client; skipped with a warning on a BeastQuest without it and without packet.send |
| `IScriptPlayer.SetSpawnPoint` | 87 | 136 | default, partial | BeastQuest sets the spawn point to the current cell; a different cell and pad are logged and ignored |
| `IScriptMap.Name` | 84 | 259 | implemented |  |
| `IScriptPlayer.Cell` | 79 | 302 | implemented |  |
| `IScriptPlayer.CurrentClass` | 79 | 234 | implemented |  |
| `IScriptInterface.Drops` | 74 | 178 | implemented |  |
| `IScriptPlayer.HasTarget` | 72 | 211 | partial | from BeastQuest's state: a living monster target, or a player target |
| `IScriptInterface.Events` | 65 | 263 | implemented |  |
| `IScriptPlayer.Target` | 61 | 195 | partial | from BeastQuest's state (player.target), or the game's target objects on an older BeastQuest; a player target reads as an empty monster |
| `IScriptDrop.Add` | 59 | 93 | implemented |  |
| `IScriptInterface.Options` | 57 | 248 | implemented |  |
| `IScriptInterface.Monsters` | 54 | 147 | implemented |  |
| `IItemStore.Items` | 51 | 314 | partial, implemented | from BeastQuest's state (the game's own item records with raw:true); an older BeastQuest without raw fills the other fields from the game's item objects |
| `IScriptPlayer.Username` | 51 | 107 | implemented |  |
| `IScriptInterface.Skills` | 47 | 311 | implemented |  |
| `IScriptWait.ForCellChange` | 43 | 165 | implemented |  |
| `IScriptEvent.ExtensionPacketReceived` | 43 | 140 | implemented |  |
| `IScriptInterface.Flash` | 42 | 157 | implemented |  |
| `IScriptInterface.Log` | 41 | 217 | implemented |  |
| `IScriptQuest.IsUnlocked` | 40 | 84 | implemented |  |
| `IScriptSkill.UseSkill` | 38 | 107 | partial | true when the skill was ready and the call went out; the game may still refuse it (no target) |
| `IScriptInterface.Bank` | 36 | 176 | implemented |  |
| `IScriptAuras.Auras` | 36 | 105 | implemented |  |
| `IScriptQuest.IsDailyComplete` | 36 | 51 | implemented |  |
| `IScriptCombat.CancelTarget` | 35 | 81 | implemented |  |
| `IScriptWait.ForMapLoad` | 34 | 119 | implemented |  |
| `IScriptInterface.Target` | 32 | 85 | implemented |  |
| `IScriptInterface.Send` | 31 | 115 | implemented |  |
| `IScriptSend.Packet` | 31 | 98 | partial | travel, drop, quest, rest, AFK, social setting, mail and house packets become typed commands; others need BeastQuest's packet.send |
| `IScriptSkill.CanUseSkill` | 31 | 81 | partial | cooldown from BeastQuest's player.cooldowns counted down locally, mana from its state; Skua's client check also knows skill locks |
| `IScriptMonster.MapMonsters` | 29 | 72 | partial | on a BeastQuest without monster state, State is 1 for every living monster |
| `IScriptWait.ForQuestComplete` | 29 | 64 | implemented |  |
| `IScriptMap.Jump` | 28 | 126 | partial | clientOnly is ignored (logged once a run): the jump always goes to the server, so the game and the server agree on where you are |
| `IScriptInterface.Self` | 27 | 99 | implemented |  |
| `IScriptOptionContainer.Configure` | 27 | 27 | implemented |  |
| `IScriptMonster.CurrentAvailableMonsters` | 26 | 64 | partial | living monsters in the player's cell, from BeastQuest's state |
| `IScriptQuest.EnsureLoad` | 26 | 50 | implemented |  |
| `IScriptPlayer.WalkTo` | 26 | 40 | partial | walks at the game's speed; the speed argument is ignored |
| `IOwnedItems.IsEquipped` | 24 | 112 | default | interface default body, built on implemented members |
| `IScriptOption.AggroMonsters` | 24 | 78 | partial | BeastQuest's provoke_monsters option |
| `IScriptPlayer.Level` | 22 | 125 | implemented |  |
| `IScriptWait.ForDrop` | 22 | 34 | implemented |  |
| `IFlashUtil.GetGameObject` | 20 | 70 | implemented, default | interface default body, built on implemented members |
| `IScriptOptionContainer.Options` | 20 | 21 | implemented |  |
| `IScriptEvent.ScriptStopping` | 19 | 78 | implemented |  |
| `IScriptCombat.CancelAutoAttack` | 19 | 35 | implemented |  |
| `IScriptInterface.Shops` | 18 | 119 | implemented |  |
| `IScriptMap.RoomID` | 18 | 55 | implemented |  |
| `IScriptPlayer.IsMember` | 18 | 45 | implemented |  |
| `IScriptInterface.ShowMessageBox` | 17 | 67 | implemented |  |
| `IScriptPlayer.Gold` | 17 | 54 | implemented |  |
| `IScriptOption.AttackWithoutTarget` | 17 | 48 | implemented |  |
| `IScriptQuest.IsInProgress` | 17 | 47 | implemented |  |
| `IScriptInterface.House` | 16 | 67 | implemented |  |
| `IFlashUtil.CallGameFunction` | 15 | 36 | implemented |  |
| `IScriptPlayer.Loaded` | 15 | 26 | partial | BeastQuest's state: items loaded, no map load, avatar art drawn |
| `IScriptShop.Load` | 15 | 20 | implemented |  |
| `IScriptAuras.HasActiveAura` | 14 | 61 | implemented |  |
| `IScriptInterface.Random` | 14 | 55 | implemented |  |
| `IScriptInterface.Kill` | 14 | 23 | implemented |  |
| `IScriptKill.Monster` | 14 | 23 | implemented |  |
| `IScriptWait.ForActionCooldown` | 13 | 39 | implemented |  |
| `IScriptPlayer.Health` | 13 | 29 | implemented |  |
| `IScriptSkill.StartAdvanced` | 12 | 41 | default | interface default body, built on implemented members |
| `IScriptInventory.EquipUsableItem` | 12 | 20 | implemented, default | interface default body, built on implemented members |
| `IScriptWait.ForItemBuy` | 12 | 18 | implemented |  |
| `IScriptShop.ID` | 11 | 39 | implemented |  |
| `IScriptPlayer.InCombat` | 11 | 34 | implemented |  |
| `IScriptQuest.IsAvailable` | 11 | 33 | partial | asks the game's quest validation through BeastQuest instead of re-checking each rule in C# |
| `IScriptInterface.Reputation` | 11 | 27 | implemented |  |
| `IScriptShop.IsLoaded` | 11 | 19 | implemented |  |
| `IScriptSkill.Resume` | 10 | 28 | implemented |  |
| `IFlashUtil.FlashCall` | 10 | 27 | implemented |  |
| `IScriptQuest.HasBeenCompleted` | 10 | 24 | implemented |  |
| `IScriptSkill.Stop` | 10 | 18 | implemented |  |
| `IScriptQuest.CanComplete` | 10 | 17 | implemented |  |
| `IScriptInterface.UltraBossHelper` | 10 | 15 | implemented |  |
| `IScriptPlayer.Pad` | 9 | 38 | implemented |  |
| `IScriptPlayer.MaxHealth` | 9 | 35 | implemented |  |
| `IScriptDrop.Pickup` | 9 | 23 | implemented |  |
| `IScriptOption.ReloginServer` | 9 | 15 | partial | stored only: the runner never re-logs in |
| `IScriptWait.ForItemEquip` | 9 | 14 | implemented |  |
| `IScriptPlayer.X` | 9 | 13 | implemented |  |
| `IScriptBank.Open` | 9 | 11 | partial | skipped with a warning when BeastQuest did not grant the bank capability |
| `IScriptQuest.Load` | 9 | 11 | implemented |  |
| `IUltraBossHelper.DisableCounterAttack` | 9 | 10 | implemented |  |
| `IScriptMap.PlayerNames` | 8 | 40 | implemented |  |
| `IScriptOption.AggroAllMonsters` | 8 | 25 | partial | BeastQuest's provoke_monsters option (it provokes the monsters in the cell) |
| `IScriptSkill.Pause` | 8 | 18 | implemented |  |
| `IScriptShop.Items` | 8 | 16 | implemented |  |
| `IOwnedItems.IsMaxStack` | 8 | 13 | default | interface default body, built on implemented members |
| `IFlashUtil.Call` | 8 | 12 | implemented |  |
| `IScriptShop.BuyItem` | 8 | 9 | partial, implemented | bought by the item's name: BeastQuest's shop.buy takes a name, so the shop item ID only picks which one |
| `IScriptInterface.Lite` | 7 | 41 | implemented |  |
| `IScriptQuest.EnsureComplete` | 7 | 19 | implemented |  |
| `IScriptDrop.Remove` | 7 | 9 | implemented |  |
| `IScriptQuest.CanCompleteFullCheck` | 7 | 9 | implemented |  |
| `IScriptMap.Cells` | 6 | 35 | implemented |  |
| `IScriptPlayer.CurrentClassRank` | 6 | 21 | implemented |  |
| `IScriptPlayer.Mana` | 6 | 21 | implemented |  |
| `IOwnedItems.FreeSlots` | 6 | 17 | default | interface default body, built on implemented members |
| `IScriptFaction.FactionList` | 6 | 16 | implemented |  |
| `IScriptDrop.Exists` | 6 | 13 | default | interface default body, built on implemented members |
| `IScriptBank.ToInventory` | 6 | 10 | implemented, default | interface default body, built on implemented members |
| `IScriptBank.Load` | 6 | 8 | partial | loads through BeastQuest's openBank; skipped with a warning without the bank capability |
| `IScriptDrop.CurrentDrops` | 6 | 7 | implemented |  |
| `IScriptOption.InfiniteRange` | 6 | 7 | implemented |  |
| `IScriptDrop.Start` | 6 | 6 | implemented |  |
| `IScriptPlayer.Y` | 6 | 6 | implemented |  |
| `IScriptWait.ForCombatExit` | 6 | 6 | implemented |  |
| `IScriptMap.Join` | 5 | 28 | implemented |  |
| `IScriptInventory.EquipItem` | 5 | 23 | implemented, default | interface default body, built on implemented members |
| `IItemStore.TryGetItem` | 5 | 18 | default | interface default body, built on implemented members |
| `IScriptEvent.RunToArea` | 5 | 12 | implemented |  |
| `IScriptPlayer.MaxMana` | 5 | 12 | implemented |  |
| `IScriptWait.ForQuestAccept` | 5 | 12 | implemented |  |
| `IScriptAuras.GetAura` | 5 | 11 | implemented |  |
| `IScriptMap.GetMapItem` | 5 | 10 | implemented |  |
| `IScriptQuest.UnregisterQuests` | 5 | 10 | implemented |  |
| `IScriptCombat.StopAttacking` | 5 | 8 | implemented |  |
| `IScriptOption.SkipCutscenes` | 5 | 8 | implemented |  |
| `IScriptInterface.Hunt` | 5 | 5 | implemented |  |
| `IScriptQuest.Complete` | 5 | 5 | implemented |  |
| `IUltraBossHelper.EnableCounterAttack` | 5 | 5 | implemented |  |
| `IScriptInterface.Boosts` | 4 | 29 | implemented |  |
| `IScriptPlayer.Position` | 4 | 26 | implemented |  |
| `IScriptQuest.EnsureAccept` | 4 | 12 | implemented |  |
| `IScriptMonster.CurrentMonsters` | 4 | 9 | implemented |  |
| `IScriptEvent.ItemDropped` | 4 | 8 | implemented |  |
| `IScriptFaction.GetRank` | 4 | 8 | default | interface default body, built on implemented members |
| `IScriptOption.SafeTimings` | 4 | 7 | implemented |  |
| `IScriptOption.LagKiller` | 4 | 6 | implemented |  |
| `IScriptWait.ForMonsterDeath` | 4 | 6 | implemented |  |
| `IScriptSkill.TimerRunning` | 4 | 5 | implemented |  |
| `IDialogService.ShowDialog` | 4 | 4 | not in table |  |
| `IFileDialogService.OpenFile` | 4 | 4 | not in table |  |
| `IScriptHunt.Monster` | 4 | 4 | implemented |  |
| `IScriptQuest.TryGetQuest` | 4 | 4 | implemented |  |
| `IScriptPlayer.Stats` | 3 | 18 | implemented |  |
| `IScriptInterface.Servers` | 3 | 15 | implemented |  |
| `IScriptQuest.Tree` | 3 | 13 | implemented |  |
| `IScriptInterface.Accounts` | 3 | 12 | implemented |  |
| `IScriptPlayer.State` | 3 | 10 | implemented |  |
| `IScriptSend.ClientPacket` | 3 | 10 | partial | chat lines and quest values go through chat.local and quest.update_client; anything else needs packet.send and is skipped with a warning without it |
| `IScriptBank.EnsureToInventory` | 3 | 9 | implemented |  |
| `IScriptDrop.CurrentDropInfos` | 3 | 9 | implemented |  |
| `IScriptMap.PlayerExists` | 3 | 9 | default | interface default body, built on implemented members |
| `IScriptInterface.Handlers` | 3 | 8 | implemented |  |
| `IScriptEvent.PlayerAFK` | 3 | 7 | implemented |  |
| `IScriptLite.HidePlayers` | 3 | 7 | implemented |  |
| `IScriptMap.FullName` | 3 | 7 | partial | the map name; Skua reads the title from the area list, which BeastQuest does not offer |
| `IScriptInventory.ToBank` | 3 | 6 | implemented, default | interface default body, built on implemented members |
| `IScriptPlayer.Goto` | 3 | 6 | implemented |  |
| `IScriptSend.ClientServer` | 3 | 6 | implemented |  |
| `IScriptShop.LoadedCache` | 3 | 6 | implemented |  |
| `IScriptWait.ForBankToInventory` | 3 | 6 | implemented |  |
| `IScriptWait.ForInventoryToBank` | 3 | 6 | implemented |  |
| `IScriptMap.PlayerCount` | 3 | 5 | implemented |  |
| `IScriptShop.Name` | 3 | 5 | implemented |  |
| `IScriptInventory.EnsureToBank` | 3 | 4 | implemented, default | interface default body, built on implemented members |
| `IScriptLite.DisableMonsterAnimation` | 3 | 4 | implemented |  |
| `IScriptAccounts.GetAllAccounts` | 3 | 3 | missing | the runner never holds account passwords, so it has no managed-account list to return |
| `IScriptMap.Loaded` | 3 | 3 | partial | no map load in progress; Skua also checks the connection screen, which BeastQuest covers |
| `IScriptOption.DisableCollisions` | 3 | 3 | partial | stored only: Skua's client modules are not part of BeastQuest |
| `IScriptOption.RestPackets` | 3 | 3 | partial | rests through BeastQuest's rest call every 1.2 s out of combat, as Skua's rest packets do |
| `IScriptServers.GetServers` | 3 | 3 | partial | always empty: see ServerList |
| `IScriptPlayer.LoggedIn` | 2 | 14 | implemented |  |
| `IScriptEvent.MapChanged` | 2 | 9 | implemented |  |
| `IScriptMap.TryGetPlayer` | 2 | 9 | default | interface default body, built on implemented members |
| `IScriptOption.AutoRelogin` | 2 | 9 | partial | stored only: the runner never re-logs in |
| `IFlashUtil.SetGameObject` | 2 | 8 | implemented |  |
| `IScriptBoost.UseGoldBoost` | 2 | 6 | implemented |  |
| `IScriptInterface.Manager` | 2 | 6 | implemented |  |
| `IScriptInterface.Version` | 2 | 6 | implemented |  |
| `ILogService.GetLogs` | 2 | 4 | implemented |  |
| `IScriptLite.ReacceptQuest` | 2 | 4 | implemented |  |
| `IScriptOption.AutoReloginAny` | 2 | 4 | partial | stored only: the runner never re-logs in |
| `IScriptSkill.OverrideProvider` | 2 | 4 | implemented |  |
| `IScriptStatus.LoadedScript` | 2 | 4 | implemented |  |
| `IScriptFaction.HasRank` | 2 | 3 | default | interface default body, built on implemented members |
| `IScriptHandlers.RegisterOnce` | 2 | 3 | default | interface default body, built on implemented members |
| `IScriptHouseInv.EnsureToBank` | 2 | 3 | implemented |  |
| `IScriptInterface.StopAsync` | 2 | 3 | implemented |  |
| `IScriptQuest.Accept` | 2 | 3 | implemented |  |
| `IScriptWait.ForItemSell` | 2 | 3 | implemented |  |
| `IItemStore.GetItem` | 2 | 2 | default | interface default body, built on implemented members |
| `IScriptEvent.CellChanged` | 2 | 2 | implemented |  |
| `IScriptInventory.IsFavorited` | 2 | 2 | partial | treats an unknown favorite flag as protected |
| `IScriptLite.CustomDropsUI` | 2 | 2 | implemented |  |
| `IScriptLite.DisableDamageStrobe` | 2 | 2 | implemented |  |
| `IScriptLite.DisableRedWarning` | 2 | 2 | implemented |  |
| `IScriptLite.DisableSelfAnimation` | 2 | 2 | implemented |  |
| `IScriptLite.DisableSkillAnimation` | 2 | 2 | implemented |  |
| `IScriptLite.DisableWeaponAnimation` | 2 | 2 | implemented |  |
| `IScriptLite.FreezeMonsterPosition` | 2 | 2 | implemented |  |
| `IScriptMap.FileName` | 2 | 2 | implemented |  |
| `IScriptMap.Reload` | 2 | 2 | partial | joins the same map and room again |
| `IScriptOption.CustomGuild` | 2 | 2 | partial | stored only: BeastQuest does not let scripts write the name tags |
| `IScriptOption.CustomName` | 2 | 2 | partial | stored only: BeastQuest does not let scripts write the name tags |
| `IScriptOption.SetFPS` | 2 | 2 | implemented |  |
| `IScriptServers.Relogin` | 2 | 2 | missing | logging in is the host's job; the runner never handles a password |
| `IScriptServers.SetLoginInfo` | 2 | 2 | missing | logging in is the host's job; the runner never handles a password |
| `IScriptShop.SellItem` | 2 | 2 | implemented |  |
| `IScriptSkill.LoadAdvanced` | 2 | 2 | implemented |  |
| `IScriptSkill.SetProvider` | 2 | 2 | implemented |  |
| `IScriptSkill.Start` | 2 | 2 | implemented |  |
| `IOwnedItems.Slots` | 1 | 14 | implemented |  |
| `IScriptOption.HidePlayers` | 1 | 13 | implemented |  |
| `IOwnedItems.UsedSlots` | 1 | 10 | implemented, partial | counts every inventory item; Skua's count skips items in the separate category pools |
| `IScriptDrop.ToPickupIDs` | 1 | 6 | implemented |  |
| `IScriptDrop.ToPickup` | 1 | 5 | implemented |  |
| `IScriptBoost.GetBoostID` | 1 | 4 | implemented |  |
| `IScriptBoost.UseClassBoost` | 1 | 4 | implemented |  |
| `IScriptBoost.UseExperienceBoost` | 1 | 4 | implemented |  |
| `IScriptBoost.UseReputationBoost` | 1 | 4 | implemented |  |
| `IScriptEvent.MonsterKilled` | 1 | 4 | implemented |  |
| `IScriptOption.JoinMapTries` | 1 | 3 | implemented |  |
| `IScriptOption.RetryRelogin` | 1 | 3 | partial | stored only: the runner never re-logs in |
| `IScriptOption.SafeRelogin` | 1 | 3 | partial | stored only: the runner never re-logs in |
| `IScriptPlayer.ID` | 1 | 3 | implemented |  |
| `IScriptServers.Logout` | 1 | 3 | partial | BeastQuest's logout; logging back in is the owner's job in BeastQuest |
| `IScriptAccounts.AddTag` | 1 | 2 | partial | creates the username's tag entry when it has none; Skua refuses accounts not on its managed list |
| `IScriptAccounts.RemoveTags` | 1 | 2 | implemented |  |
| `IScriptCombat.Exit` | 1 | 2 | implemented |  |
| `IScriptDrop.Clear` | 1 | 2 | implemented |  |
| `IScriptDrop.RejectExcept` | 1 | 2 | implemented |  |
| `IScriptEvent.QuestTurnedIn` | 1 | 2 | implemented |  |
| `IScriptHandlers.Clear` | 1 | 2 | implemented |  |
| `IScriptHandlers.RegisterHandler` | 1 | 2 | default, implemented | interface default body, built on implemented members |
| `IScriptMonster.GetMonstersByCell` | 1 | 2 | default | interface default body, built on implemented members |
| `IScriptOptionContainer.Set` | 1 | 2 | implemented |  |
| `IScriptPlayer.AFK` | 1 | 2 | implemented |  |
| `IScriptPlayer.Password` | 1 | 2 | partial | always empty: BeastQuest never sends the account password to the runner |
| `IScriptPlayer.ServerIP` | 1 | 2 | partial | from BeastQuest's state (the game's objServerInfo.sIP); Skua keeps the address it connected to |
| `IScriptQuest.Active` | 1 | 2 | implemented |  |
| `IScriptServers.EnsureRelogin` | 1 | 2 | missing | logging in is the host's job; the runner never handles a password |
| `IFileDialogService.OpenFolder` | 1 | 1 | not in table |  |
| `IFlashUtil.GetArrayObject` | 1 | 1 | default, implemented | interface default body, built on implemented members |
| `IQuestDataLoaderService.GetFromFileAsync` | 1 | 1 | not in table |  |
| `IQuestDataLoaderService.UpdateAsync` | 1 | 1 | not in table |  |
| `IQuestDataLoaderService.UpdateRangeAsync` | 1 | 1 | not in table |  |
| `IScriptAccounts.AddTags` | 1 | 1 | partial | creates the username's tag entry when it has none; Skua refuses accounts not on its managed list |
| `IScriptAccounts.ClearTags` | 1 | 1 | implemented |  |
| `IScriptAccounts.GetTags` | 1 | 1 | implemented |  |
| `IScriptAccounts.HasTag` | 1 | 1 | implemented |  |
| `IScriptAccounts.RemoveTag` | 1 | 1 | implemented |  |
| `IScriptAuras.GetAuraValue` | 1 | 1 | implemented |  |
| `IScriptBank.Loaded` | 1 | 1 | implemented |  |
| `IScriptBoost.Enabled` | 1 | 1 | implemented |  |
| `IScriptBoost.SetClassBoostID` | 1 | 1 | default | interface default body, built on implemented members |
| `IScriptBoost.SetExperienceBoostID` | 1 | 1 | default | interface default body, built on implemented members |
| `IScriptBoost.SetGoldBoostID` | 1 | 1 | default | interface default body, built on implemented members |
| `IScriptBoost.SetReputationBoostID` | 1 | 1 | default | interface default body, built on implemented members |
| `IScriptBoost.Start` | 1 | 1 | implemented |  |
| `IScriptBoost.Stop` | 1 | 1 | implemented |  |
| `IScriptCombat.AttackPlayer` | 1 | 1 | implemented |  |
| `IScriptDrop.RejectElse` | 1 | 1 | implemented |  |
| `IScriptDrop.Stop` | 1 | 1 | implemented |  |
| `IScriptDrop.StopAsync` | 1 | 1 | implemented |  |
| `IScriptHandlers.Remove` | 1 | 1 | implemented |  |
| `IScriptHunt.ForItem` | 1 | 1 | implemented |  |
| `IScriptLite.AurasUI` | 1 | 1 | implemented |  |
| `IScriptLite.CharacterSelectScreen` | 1 | 1 | implemented |  |
| `IScriptLite.ChatUI` | 1 | 1 | implemented |  |
| `IScriptLite.DisableAuraAnimations` | 1 | 1 | implemented |  |
| `IScriptLite.DisableSoundFx` | 1 | 1 | implemented |  |
| `IScriptLite.QuantityWarnings` | 1 | 1 | implemented |  |
| `IScriptLite.QuestLogTurnIns` | 1 | 1 | implemented |  |
| `IScriptLite.ShowMonsterType` | 1 | 1 | implemented |  |
| `IScriptLite.SmoothBackground` | 1 | 1 | implemented |  |
| `IScriptLite.UntargetDead` | 1 | 1 | implemented |  |
| `IScriptLite.UntargetSelf` | 1 | 1 | implemented |  |
| `IScriptLite.VisualSkillCooldowns` | 1 | 1 | implemented |  |
| `IScriptMap.CellPlayers` | 1 | 1 | implemented |  |
| `IScriptMap.FilePath` | 1 | 1 | implemented |  |
| `IScriptOption.AcceptACDrops` | 1 | 1 | implemented |  |
| `IScriptOption.HuntDelay` | 1 | 1 | implemented |  |
| `IScriptOption.PrivateRooms` | 1 | 1 | implemented |  |
| `IScriptOption.QuestAcceptAndCompleteTries` | 1 | 1 | implemented |  |
| `IScriptOption.RejectAllDrops` | 1 | 1 | implemented |  |
| `IScriptOptionContainer.MultipleOptions` | 1 | 1 | implemented |  |
| `IScriptPlayer.Rest` | 1 | 1 | implemented |  |
| `IScriptQuest.Registered` | 1 | 1 | implemented |  |
| `IScriptSend.ClientModerator` | 1 | 1 | partial | shown on the server channel: BeastQuest's chat.local leaves out the moderator channel |
| `IScriptServers.CachedServers` | 1 | 1 | partial | always empty: see ServerList |
| `IScriptServers.IsConnected` | 1 | 1 | partial | logged in, from BeastQuest's state |
| `IScriptServers.LastName` | 1 | 1 | implemented |  |
| `IScriptStatus.CompiledScript` | 1 | 1 | implemented |  |
| `IScriptStatus.RestartScriptAsync` | 1 | 1 | missing | the runner runs one script once; restart it from the host |
| `IScriptTargetAuras.GetMonsterAura` | 1 | 1 | implemented |  |
| `IScriptWait.ForMonsterSpawn` | 1 | 1 | implemented |  |
| `IScriptWait.WAIT_SLEEP` | 1 | 1 | implemented |  |
| `IThemeService.ApplyBaseTheme` | 1 | 1 | not in table |  |

## IScriptInterface members

Generated by `skua-runner --coverage --markdown` from BeastQuest.ScriptApi and the runner's own
`[Implemented]`, `[Partial]` and `[MissingNote]` marks, so it cannot drift from the code: a member the
runner does not mark is missing by default and throws.

- **implemented**: the runner does what Skua does, through BeastQuest.
- **partial**: works, with the difference in the note.
- **default**: the interface's own default body runs, built on other members.
- **missing**: throws `not supported yet: <Interface>.<Member>` and sends that line to BeastQuest's Script log as an error.

Interfaces that several parts inherit (`ICanBank`, `ICheckInventory`, `IOptionContainer`, ...) are listed
under each part, so the same member name can appear more than once.

What is missing, by theme:

- **Login and relogin** (`IScriptServers.Login`, `Connect`, `Relogin`, `EnsureRelogin`, `SetLoginInfo`;
  `IScriptAccounts.GetAllAccounts`): logging in is the host's job and the runner never holds a password.
  Relogin options are stored but do nothing.
- **Script restart** (`IScriptStatus.RestartScriptAsync`): the runner runs one script once; the host starts
  the next.

Members that neither [docs/skua-api](../docs/skua-api/SPEC.md) nor
[docs/skua-behavior](../docs/skua-behavior/BEHAVIOR.md) describes are not in the library, so a script that uses
one does not compile. None of the scripts in the sweep does.

| Status | Count |
|---|---|
| Implemented | 313 |
| Partial | 48 |
| Default | 77 |
| Missing | 8 |
| Total | 446 |

### IScriptInterface

| Member | Kind | Status | Note |
|---|---|---|---|
| `Accounts` | property | implemented |  |
| `Bank` | property | implemented |  |
| `Boosts` | property | implemented |  |
| `Combat` | property | implemented |  |
| `Config` | property | implemented |  |
| `Drops` | property | implemented |  |
| `Events` | property | implemented |  |
| `Flash` | property | implemented |  |
| `Handlers` | property | implemented |  |
| `House` | property | implemented |  |
| `Hunt` | property | implemented |  |
| `InvHelper` | property | implemented |  |
| `Inventory` | property | implemented |  |
| `Kill` | property | implemented |  |
| `Lite` | property | implemented |  |
| `Log(string)` | method | implemented |  |
| `Manager` | property | implemented |  |
| `Map` | property | implemented |  |
| `Monsters` | property | implemented |  |
| `Options` | property | implemented |  |
| `Player` | property | implemented |  |
| `Quests` | property | implemented |  |
| `Random` | property | implemented |  |
| `Reputation` | property | implemented |  |
| `Schedule(int, Action<IScriptInterface>)` | method | implemented |  |
| `Self` | property | implemented |  |
| `Send` | property | implemented |  |
| `Servers` | property | implemented |  |
| `Shops` | property | implemented |  |
| `ShouldExit` | property | implemented |  |
| `ShowMessageBox(string, string, bool)` | method | implemented |  |
| `ShowMessageBox(string, string, string[])` | method | implemented |  |
| `Skills` | property | implemented |  |
| `Sleep(int)` | method | implemented |  |
| `Stop(bool)` | method | implemented |  |
| `StopAsync(bool)` | method | implemented |  |
| `Target` | property | implemented |  |
| `TempInv` | property | implemented |  |
| `UltraBossHelper` | property | implemented |  |
| `Version` | property | implemented |  |
| `Wait` | property | implemented |  |

### IFlashUtil

| Member | Kind | Status | Note |
|---|---|---|---|
| `Call(string, object[])` | method | implemented |  |
| `CallGameFunction(string, object[])` | method | implemented |  |
| `CallGameFunction<T>(string, object[])` | method | implemented |  |
| `FlashCall` | event | implemented |  |
| `GetArrayObject<T>(string, int)` | method | default | interface default body, built on implemented members |
| `GetArrayObject<T>(string, int, T?)` | method | implemented |  |
| `GetGameObject(string)` | method | implemented |  |
| `GetGameObject<T>(string)` | method | default | interface default body, built on implemented members |
| `GetGameObject<T>(string, T?)` | method | implemented |  |
| `SetGameObject(string, object)` | method | implemented |  |

### ILogService

| Member | Kind | Status | Note |
|---|---|---|---|
| `GetLogs(LogType)` | method | implemented |  |

### IScriptAccounts

| Member | Kind | Status | Note |
|---|---|---|---|
| `AddTag(string)` | method | partial | creates the username's tag entry when it has none |
| `AddTags(string, string[])` | method | partial | creates the username's tag entry when it has none |
| `ClearTags()` | method | implemented |  |
| `GetAllAccounts()` | method | missing | the runner never holds account passwords, so it has no managed-account list to return |
| `GetTags(string)` | method | implemented |  |
| `HasTag(string)` | method | implemented |  |
| `RemoveTag(string)` | method | implemented |  |
| `RemoveTags(string, string[])` | method | implemented |  |
| `RemoveTags(string[])` | method | implemented |  |

### IScriptBank

| Member | Kind | Status | Note |
|---|---|---|---|
| `EnsureToInventory(int, bool)` | method | implemented |  |
| `EnsureToInventory(string, bool)` | method | implemented |  |
| `Load(bool)` | method | partial | loads through BeastQuest's openBank; skipped with a warning without the bank capability |
| `Loaded` | property | implemented |  |
| `Open()` | method | partial | skipped with a warning when BeastQuest did not grant the bank capability |
| `ToInventory(InventoryItem)` | method | implemented |  |
| `ToInventory(int)` | method | default | interface default body, built on implemented members |
| `ToInventory(string)` | method | default | interface default body, built on implemented members |
| `IItemStore.Contains(int, int)` | method | default | interface default body, built on implemented members |
| `IItemStore.Contains(string, int)` | method | default | interface default body, built on implemented members |
| `IItemStore.GetItem(int)` | method | default | interface default body, built on implemented members |
| `IItemStore.GetItem(string)` | method | default | interface default body, built on implemented members |
| `IItemStore.GetQuantity(int)` | method | default | interface default body, built on implemented members |
| `IItemStore.GetQuantity(string)` | method | default | interface default body, built on implemented members |
| `IItemStore.Items` | property | partial | from BeastQuest's state (the game's own item records with raw:true); an older BeastQuest without raw fills the other fields from the game's item objects |
| `IItemStore.TryGetItem(int, InventoryItem?)` | method | default | interface default body, built on implemented members |
| `IItemStore.TryGetItem(string, InventoryItem?)` | method | default | interface default body, built on implemented members |
| `IOwnedItems.FreeSlots` | property | default | interface default body, built on implemented members |
| `IOwnedItems.IsEquipped(int)` | method | default | interface default body, built on implemented members |
| `IOwnedItems.IsEquipped(string)` | method | default | interface default body, built on implemented members |
| `IOwnedItems.IsMaxStack(int)` | method | default | interface default body, built on implemented members |
| `IOwnedItems.IsMaxStack(string)` | method | default | interface default body, built on implemented members |
| `IOwnedItems.Slots` | property | implemented |  |
| `IOwnedItems.UsedSlots` | property | implemented |  |

### IScriptBoost

| Member | Kind | Status | Note |
|---|---|---|---|
| `ClassBoostID` | property | implemented |  |
| `Enabled` | property | implemented |  |
| `ExperienceBoostID` | property | implemented |  |
| `GetBoostID(BoostType, bool)` | method | implemented |  |
| `GoldBoostID` | property | implemented |  |
| `ReputationBoostID` | property | implemented |  |
| `SetClassBoostID()` | method | default | interface default body, built on implemented members |
| `SetExperienceBoostID()` | method | default | interface default body, built on implemented members |
| `SetGoldBoostID()` | method | default | interface default body, built on implemented members |
| `SetReputationBoostID()` | method | default | interface default body, built on implemented members |
| `Start()` | method | partial | checks the chosen boosts and warns when one is needed. BeastQuest does not offer boost consumption |
| `Stop()` | method | implemented |  |
| `UseClassBoost` | property | implemented |  |
| `UseExperienceBoost` | property | implemented |  |
| `UseGoldBoost` | property | implemented |  |
| `UseReputationBoost` | property | implemented |  |

### IScriptCombat

| Member | Kind | Status | Note |
|---|---|---|---|
| `Attack(Monster)` | method | implemented |  |
| `Attack(int)` | method | implemented |  |
| `Attack(string)` | method | implemented |  |
| `AttackPlayer(string)` | method | implemented |  |
| `CancelAutoAttack()` | method | implemented |  |
| `CancelTarget()` | method | implemented |  |
| `Exit()` | method | implemented |  |
| `StopAttacking` | property | implemented |  |

### IScriptDrop

| Member | Kind | Status | Note |
|---|---|---|---|
| `Add(int[])` | method | implemented |  |
| `Add(string[])` | method | implemented |  |
| `Clear()` | method | implemented |  |
| `CurrentDropInfos` | property | implemented |  |
| `CurrentDrops` | property | implemented |  |
| `Enabled` | property | implemented |  |
| `Exists(int)` | method | default | interface default body, built on implemented members |
| `Exists(string)` | method | default | interface default body, built on implemented members |
| `Interval` | property | implemented |  |
| `Pickup(int)` | method | implemented |  |
| `Pickup(int[])` | method | implemented |  |
| `Pickup(string)` | method | implemented |  |
| `Pickup(string[])` | method | implemented |  |
| `RejectElse` | property | implemented |  |
| `RejectExcept(int[])` | method | implemented |  |
| `RejectExcept(string[])` | method | implemented |  |
| `Remove(int[])` | method | implemented |  |
| `Remove(string[])` | method | implemented |  |
| `Start()` | method | implemented |  |
| `Stop()` | method | implemented |  |
| `StopAsync()` | method | implemented |  |
| `ToPickup` | property | implemented |  |
| `ToPickupIDs` | property | implemented |  |

### IScriptEvent

| Member | Kind | Status | Note |
|---|---|---|---|
| `CellChanged` | event | implemented |  |
| `CounterAttack` | event | implemented |  |
| `ExtensionPacketReceived` | event | implemented |  |
| `ItemAddedToBank` | event | implemented |  |
| `ItemBought` | event | implemented |  |
| `ItemDropped` | event | implemented |  |
| `ItemSold` | event | implemented |  |
| `Logout` | event | implemented |  |
| `MapChanged` | event | implemented |  |
| `MonsterKilled` | event | implemented |  |
| `PlayerAFK` | event | implemented |  |
| `QuestAccepted` | event | implemented |  |
| `QuestTurnedIn` | event | implemented |  |
| `RunToArea` | event | implemented |  |
| `ScriptStopping` | event | implemented |  |
| `TryBuyItem` | event | implemented |  |

### IScriptFaction

| Member | Kind | Status | Note |
|---|---|---|---|
| `FactionList` | property | implemented |  |
| `GetRank(string)` | method | default | interface default body, built on implemented members |
| `HasRank(string, int)` | method | default | interface default body, built on implemented members |

### IScriptHandlers

| Member | Kind | Status | Note |
|---|---|---|---|
| `Clear()` | method | implemented |  |
| `RegisterHandler(int, Action<IScriptInterface>, string?)` | method | default | interface default body, built on implemented members |
| `RegisterHandler(int, Func<IScriptInterface, bool>, string?)` | method | implemented |  |
| `RegisterOnce(int, Action<IScriptInterface>, string?)` | method | default | interface default body, built on implemented members |
| `Remove(string)` | method | implemented |  |

### IScriptHouseInv

| Member | Kind | Status | Note |
|---|---|---|---|
| `EnsureToBank(int)` | method | implemented |  |
| `EnsureToBank(string)` | method | implemented |  |
| `IItemStore.Contains(int, int)` | method | default | interface default body, built on implemented members |
| `IItemStore.Contains(string, int)` | method | default | interface default body, built on implemented members |
| `IItemStore.GetItem(int)` | method | default | interface default body, built on implemented members |
| `IItemStore.GetItem(string)` | method | default | interface default body, built on implemented members |
| `IItemStore.GetQuantity(int)` | method | default | interface default body, built on implemented members |
| `IItemStore.GetQuantity(string)` | method | default | interface default body, built on implemented members |
| `IItemStore.Items` | property | implemented |  |
| `IItemStore.TryGetItem(int, InventoryItem?)` | method | default | interface default body, built on implemented members |
| `IItemStore.TryGetItem(string, InventoryItem?)` | method | default | interface default body, built on implemented members |
| `IOwnedItems.FreeSlots` | property | default | interface default body, built on implemented members |
| `IOwnedItems.IsEquipped(int)` | method | default | interface default body, built on implemented members |
| `IOwnedItems.IsEquipped(string)` | method | default | interface default body, built on implemented members |
| `IOwnedItems.IsMaxStack(int)` | method | default | interface default body, built on implemented members |
| `IOwnedItems.IsMaxStack(string)` | method | default | interface default body, built on implemented members |
| `IOwnedItems.Slots` | property | implemented |  |
| `IOwnedItems.UsedSlots` | property | implemented |  |

### IScriptHunt

| Member | Kind | Status | Note |
|---|---|---|---|
| `ForItem(string, string, int, bool)` | method | implemented |  |
| `Monster(int)` | method | implemented |  |
| `Monster(string)` | method | implemented |  |

### IScriptInventory

| Member | Kind | Status | Note |
|---|---|---|---|
| `EnsureToBank(int)` | method | implemented |  |
| `EnsureToBank(int[])` | method | default | interface default body, built on implemented members |
| `EnsureToBank(string)` | method | implemented |  |
| `EquipItem(int)` | method | implemented |  |
| `EquipItem(string)` | method | default | interface default body, built on implemented members |
| `EquipUsableItem(InventoryItem?)` | method | implemented |  |
| `EquipUsableItem(string)` | method | default | interface default body, built on implemented members |
| `HasSpaceFor(ItemBase, int)` | method | partial | stack room or a free bag slot; the category pools are not checked |
| `IsFavorited(int)` | method | partial | treats an unknown favorite flag as protected |
| `ToBank(InventoryItem)` | method | implemented |  |
| `ToBank(int)` | method | default | interface default body, built on implemented members |
| `ToBank(string)` | method | default | interface default body, built on implemented members |
| `IItemStore.Contains(int, int)` | method | default | interface default body, built on implemented members |
| `IItemStore.Contains(string, int)` | method | default | interface default body, built on implemented members |
| `IItemStore.GetItem(int)` | method | default | interface default body, built on implemented members |
| `IItemStore.GetItem(string)` | method | default | interface default body, built on implemented members |
| `IItemStore.GetQuantity(int)` | method | default | interface default body, built on implemented members |
| `IItemStore.GetQuantity(string)` | method | default | interface default body, built on implemented members |
| `IItemStore.Items` | property | partial | from BeastQuest's state (the game's own item records with raw:true); an older BeastQuest without raw fills the other fields from the game's item objects |
| `IItemStore.TryGetItem(int, InventoryItem?)` | method | default | interface default body, built on implemented members |
| `IItemStore.TryGetItem(string, InventoryItem?)` | method | default | interface default body, built on implemented members |
| `IOwnedItems.FreeSlots` | property | default | interface default body, built on implemented members |
| `IOwnedItems.IsEquipped(int)` | method | default | interface default body, built on implemented members |
| `IOwnedItems.IsEquipped(string)` | method | default | interface default body, built on implemented members |
| `IOwnedItems.IsMaxStack(int)` | method | default | interface default body, built on implemented members |
| `IOwnedItems.IsMaxStack(string)` | method | default | interface default body, built on implemented members |
| `IOwnedItems.Slots` | property | implemented |  |
| `IOwnedItems.UsedSlots` | property | partial | counts every inventory item, items in the separate category pools too |

### IScriptInventoryHelper

| Member | Kind | Status | Note |
|---|---|---|---|
| `Check(int, int, bool)` | method | implemented |  |
| `Check(string, int, bool)` | method | implemented |  |

### IScriptKill

| Member | Kind | Status | Note |
|---|---|---|---|
| `Monster(Monster)` | method | implemented |  |
| `Monster(int)` | method | implemented |  |
| `Monster(string)` | method | implemented |  |

### IScriptLite

| Member | Kind | Status | Note |
|---|---|---|---|
| `AurasUI` | property | implemented |  |
| `CharacterSelectScreen` | property | implemented |  |
| `ChatUI` | property | implemented |  |
| `CustomDropsUI` | property | implemented |  |
| `DisableAuraAnimations` | property | implemented |  |
| `DisableDamageStrobe` | property | implemented |  |
| `DisableMonsterAnimation` | property | implemented |  |
| `DisableRedWarning` | property | implemented |  |
| `DisableSelfAnimation` | property | implemented |  |
| `DisableSkillAnimation` | property | implemented |  |
| `DisableSkillAnimations` | property | default | interface default body, built on implemented members |
| `DisableSoundFx` | property | implemented |  |
| `DisableWeaponAnimation` | property | implemented |  |
| `FreezeMonsterPosition` | property | implemented |  |
| `HidePlayers` | property | implemented |  |
| `QuantityWarnings` | property | implemented |  |
| `QuestLogTurnIns` | property | implemented |  |
| `ReacceptQuest` | property | implemented |  |
| `ShowMonsterType` | property | implemented |  |
| `SmoothBackground` | property | implemented |  |
| `UntargetDead` | property | implemented |  |
| `UntargetSelf` | property | implemented |  |
| `VisualSkillCooldowns` | property | implemented |  |

### IScriptMap

| Member | Kind | Status | Note |
|---|---|---|---|
| `CellPlayers` | property | implemented |  |
| `Cells` | property | implemented |  |
| `FileName` | property | implemented |  |
| `FilePath` | property | implemented |  |
| `FullName` | property | partial | the map name; BeastQuest does not offer the area list's title |
| `GetMapItem(int)` | method | implemented |  |
| `GetPlayer(string)` | method | implemented |  |
| `Join(string, string, string, bool, bool)` | method | implemented |  |
| `Jump(string, string, bool, bool)` | method | partial | clientOnly is ignored (logged once a run): the jump always goes to the server, so the game and the server agree on where you are |
| `LastMap` | property | implemented |  |
| `Loaded` | property | partial | no map load in progress; BeastQuest covers the connection screen |
| `Name` | property | implemented |  |
| `PlayerCount` | property | implemented |  |
| `PlayerExists(string)` | method | default | interface default body, built on implemented members |
| `PlayerNames` | property | implemented |  |
| `Reload()` | method | partial | joins the same map and room again |
| `RoomID` | property | implemented |  |
| `TryGetPlayer(string, PlayerInfo?)` | method | default | interface default body, built on implemented members |

### IScriptMonster

| Member | Kind | Status | Note |
|---|---|---|---|
| `CurrentAvailableMonsters` | property | partial | living monsters in the player's cell, from BeastQuest's state |
| `CurrentMonsters` | property | implemented |  |
| `Exists(int)` | method | default | interface default body, built on implemented members |
| `Exists(string)` | method | default | interface default body, built on implemented members |
| `GetMonsterCells(string)` | method | default | interface default body, built on implemented members |
| `GetMonstersByCell(string)` | method | default | interface default body, built on implemented members |
| `MapMonsters` | property | partial | on a BeastQuest without monster state, State is 1 for every living monster |
| `TryGetMonster(int, Monster?)` | method | default | interface default body, built on implemented members |

### IScriptOption

| Member | Kind | Status | Note |
|---|---|---|---|
| `AcceptACDrops` | property | implemented |  |
| `AcceptAllDrops` | property | implemented |  |
| `ActionDelay` | property | implemented |  |
| `AggroAllMonsters` | property | partial | BeastQuest's provoke_monsters option (it provokes the monsters in the cell) |
| `AggroMonsters` | property | partial | BeastQuest's provoke_monsters option |
| `AttackWithoutTarget` | property | implemented |  |
| `AutoRelogin` | property | partial | stored only: the runner never re-logs in |
| `AutoReloginAny` | property | partial | stored only: the runner never re-logs in |
| `CustomGuild` | property | partial | stored only: BeastQuest does not let scripts write the name tags |
| `CustomName` | property | partial | stored only: BeastQuest does not let scripts write the name tags |
| `DisableCollisions` | property | partial | stored only: BeastQuest has no such client module |
| `HidePlayers` | property | implemented |  |
| `HuntDelay` | property | implemented |  |
| `InfiniteRange` | property | implemented |  |
| `JoinMapTries` | property | implemented |  |
| `LagKiller` | property | implemented |  |
| `LoadTimeout` | property | implemented |  |
| `Magnetise` | property | implemented |  |
| `MaximumTries` | property | implemented |  |
| `PrivateNumber` | property | implemented |  |
| `PrivateRooms` | property | implemented |  |
| `QuestAcceptAndCompleteTries` | property | implemented |  |
| `RejectAllDrops` | property | implemented |  |
| `ReloginServer` | property | partial | stored only: the runner never re-logs in |
| `ReloginTries` | property | partial | stored only: the runner never re-logs in |
| `RestPackets` | property | partial | rests through BeastQuest's rest call every 1.2 s out of combat |
| `RetryRelogin` | property | partial | stored only: the runner never re-logs in |
| `SafeRelogin` | property | partial | stored only: the runner never re-logs in |
| `SafeTimings` | property | implemented |  |
| `SetFPS` | property | implemented |  |
| `SkipCutscenes` | property | implemented |  |

### IScriptOptionContainer

| Member | Kind | Status | Note |
|---|---|---|---|
| `Configure()` | method | implemented |  |
| `Get<T>(IOption)` | method | implemented |  |
| `Get<T>(string)` | method | implemented |  |
| `Get<T>(string, string)` | method | implemented |  |
| `MultipleOptions` | property | implemented |  |
| `Options` | property | implemented |  |
| `Set(string, object)` | method | implemented |  |

### IScriptPlayer

| Member | Kind | Status | Note |
|---|---|---|---|
| `AFK` | property | implemented |  |
| `Alive` | property | implemented |  |
| `Cell` | property | implemented |  |
| `CurrentClass` | property | implemented |  |
| `CurrentClassRank` | property | implemented |  |
| `Gold` | property | implemented |  |
| `Goto(string)` | method | implemented |  |
| `HasTarget` | property | partial | from BeastQuest's state: a living monster target, or a player target |
| `Health` | property | implemented |  |
| `ID` | property | implemented |  |
| `InCombat` | property | implemented |  |
| `IsMember` | property | implemented |  |
| `Level` | property | implemented |  |
| `Loaded` | property | partial | BeastQuest's state: items loaded, no map load, avatar art drawn |
| `LoggedIn` | property | implemented |  |
| `Mana` | property | implemented |  |
| `MaxHealth` | property | implemented |  |
| `MaxMana` | property | implemented |  |
| `Pad` | property | implemented |  |
| `Password` | property | partial | always empty: BeastQuest never sends the account password to the runner |
| `Playing` | property | implemented |  |
| `Position` | property | implemented |  |
| `Rest(bool)` | method | implemented |  |
| `ServerIP` | property | partial | from BeastQuest's state (the game's objServerInfo.sIP) |
| `SetSpawnPoint()` | method | default | interface default body, built on implemented members |
| `SetSpawnPoint(string, string)` | method | partial | BeastQuest sets the spawn point to the current cell; a different cell and pad are logged and ignored |
| `State` | property | implemented |  |
| `Stats` | property | implemented |  |
| `Target` | property | partial | from BeastQuest's state (player.target), or the game's target objects on an older BeastQuest; a player target reads as an empty monster |
| `Username` | property | implemented |  |
| `WalkTo(int, int, int)` | method | partial | walks at the game's speed; the speed argument is ignored |
| `X` | property | implemented |  |
| `Y` | property | implemented |  |

### IScriptQuest

| Member | Kind | Status | Note |
|---|---|---|---|
| `Accept(int)` | method | implemented |  |
| `Active` | property | implemented |  |
| `CanComplete(int)` | method | implemented |  |
| `CanCompleteFullCheck(int)` | method | implemented |  |
| `Complete(int, int, bool)` | method | implemented |  |
| `EnsureAccept(int)` | method | implemented |  |
| `EnsureComplete(int, int, bool)` | method | implemented |  |
| `EnsureComplete(int[])` | method | implemented |  |
| `EnsureLoad(int)` | method | implemented |  |
| `HasBeenCompleted(int)` | method | implemented |  |
| `IsAvailable(int)` | method | partial | asks the game's quest validation through BeastQuest instead of re-checking each rule in C# |
| `IsDailyComplete(Quest)` | method | implemented |  |
| `IsDailyComplete(int)` | method | implemented |  |
| `IsInProgress(int)` | method | implemented |  |
| `IsUnlocked(Quest)` | method | implemented |  |
| `IsUnlocked(int)` | method | implemented |  |
| `Load(int[])` | method | implemented |  |
| `Registered` | property | implemented |  |
| `Tree` | property | implemented |  |
| `TryGetQuest(int, Quest?)` | method | implemented |  |
| `UnregisterQuests(int[])` | method | implemented |  |
| `UpdateQuest(int)` | method | implemented |  |
| `UpdateQuest(int, int)` | method | partial | shown in this game window only, through BeastQuest's quest.update_client; skipped with a warning on a BeastQuest without it and without packet.send |

### IScriptSelfAuras

| Member | Kind | Status | Note |
|---|---|---|---|
| `IScriptAuras.Auras` | property | implemented |  |
| `IScriptAuras.GetAura(string)` | method | implemented |  |
| `IScriptAuras.GetAuraValue(string)` | method | implemented |  |
| `IScriptAuras.HasActiveAura(string)` | method | implemented |  |

### IScriptSend

| Member | Kind | Status | Note |
|---|---|---|---|
| `ClientModerator(string, string)` | method | partial | shown on the server channel: BeastQuest's chat.local leaves out the moderator channel |
| `ClientPacket(string, string)` | method | partial | chat lines and quest values go through chat.local and quest.update_client; anything else needs packet.send and is skipped with a warning without it |
| `ClientServer(string, string)` | method | implemented |  |
| `Packet(string, string)` | method | partial | travel, drop, quest, rest, AFK, social setting, mail and house packets become typed commands; others need BeastQuest's packet.send |

### IScriptServers

| Member | Kind | Status | Note |
|---|---|---|---|
| `CachedServers` | property | partial | always empty: see ServerList |
| `Connect(Server)` | method | missing |  |
| `EnsureRelogin(CancellationToken)` | method | missing | logging in is the host's job; the runner never handles a password |
| `EnsureRelogin(string)` | method | missing | logging in is the host's job; the runner never handles a password |
| `GetServers(bool)` | method | partial | always empty: see ServerList |
| `IsConnected` | property | partial | logged in, from BeastQuest's state |
| `LastName` | property | implemented |  |
| `Login(string, string)` | method | missing | logging in is the host's job; the runner never handles a password |
| `Logout()` | method | partial | BeastQuest's logout; logging back in is the owner's job in BeastQuest |
| `Relogin(string?)` | method | missing | logging in is the host's job; the runner never handles a password |
| `ServerList` | property | partial | always empty: server choice and login stay in BeastQuest; the runner makes no web request |
| `SetLoginInfo(string, string)` | method | missing | logging in is the host's job; the runner never handles a password |

### IScriptShop

| Member | Kind | Status | Note |
|---|---|---|---|
| `BuyItem(int, int, int)` | method | implemented |  |
| `BuyItem(string, int)` | method | implemented |  |
| `ID` | property | implemented |  |
| `IsLoaded` | property | implemented |  |
| `Items` | property | implemented |  |
| `Load(int)` | method | implemented |  |
| `LoadedCache` | property | implemented |  |
| `Name` | property | implemented |  |
| `SellItem(int, int)` | method | implemented |  |
| `SellItem(string, int)` | method | implemented |  |

### IScriptSkill

| Member | Kind | Status | Note |
|---|---|---|---|
| `CanUseSkill(int)` | method | partial | cooldown from BeastQuest's player.cooldowns counted down locally, mana from its state; skill locks are not checked |
| `LoadAdvanced(string, bool, ClassUseMode)` | method | implemented |  |
| `LoadAdvanced(string, int, SkillUseMode)` | method | implemented |  |
| `OverrideProvider` | property | implemented |  |
| `Pause()` | method | implemented |  |
| `Resume()` | method | implemented |  |
| `SetProvider(ISkillProvider)` | method | implemented |  |
| `Start()` | method | implemented |  |
| `StartAdvanced(string, bool, ClassUseMode)` | method | default | interface default body, built on implemented members |
| `StartAdvanced(string, int, SkillUseMode)` | method | default | interface default body, built on implemented members |
| `Stop()` | method | implemented |  |
| `TimerRunning` | property | implemented |  |
| `UseSkill(int)` | method | partial | true when the skill was ready and the call went out; the game may still refuse it (no target) |

### IScriptStatus

| Member | Kind | Status | Note |
|---|---|---|---|
| `CompiledScript` | property | implemented |  |
| `LoadedScript` | property | implemented |  |
| `RestartScriptAsync()` | method | missing | the runner runs one script once; restart it from the host |

### IScriptTargetAuras

| Member | Kind | Status | Note |
|---|---|---|---|
| `GetMonsterAura(int)` | method | implemented |  |
| `IScriptAuras.Auras` | property | implemented |  |
| `IScriptAuras.GetAura(string)` | method | implemented |  |
| `IScriptAuras.GetAuraValue(string)` | method | implemented |  |
| `IScriptAuras.HasActiveAura(string)` | method | implemented |  |

### IScriptTempInv

| Member | Kind | Status | Note |
|---|---|---|---|
| `IItemStore.Contains(int, int)` | method | default | interface default body, built on implemented members |
| `IItemStore.Contains(string, int)` | method | default | interface default body, built on implemented members |
| `IItemStore.GetItem(int)` | method | default | interface default body, built on implemented members |
| `IItemStore.GetItem(string)` | method | default | interface default body, built on implemented members |
| `IItemStore.GetQuantity(int)` | method | default | interface default body, built on implemented members |
| `IItemStore.GetQuantity(string)` | method | default | interface default body, built on implemented members |
| `IItemStore.Items` | property | partial | from BeastQuest's state (the game's own item records with raw:true); an older BeastQuest without raw fills the other fields from the game's item objects |
| `IItemStore.TryGetItem(int, ItemBase?)` | method | default | interface default body, built on implemented members |
| `IItemStore.TryGetItem(string, ItemBase?)` | method | default | interface default body, built on implemented members |

### IScriptWait

| Member | Kind | Status | Note |
|---|---|---|---|
| `ForActionCooldown(GameActions, int)` | method | implemented |  |
| `ForBankLoad(int)` | method | implemented |  |
| `ForBankToInventory(int, int)` | method | implemented |  |
| `ForBankToInventory(string, int)` | method | implemented |  |
| `ForCellChange(string)` | method | implemented |  |
| `ForCombatExit(int)` | method | implemented |  |
| `ForDrop(int, int)` | method | implemented |  |
| `ForDrop(string, int)` | method | implemented |  |
| `ForFullyRested(int)` | method | implemented |  |
| `ForInventoryToBank(int, int)` | method | implemented |  |
| `ForInventoryToBank(string, int)` | method | implemented |  |
| `ForItemBuy(int)` | method | implemented |  |
| `ForItemEquip(int, int)` | method | implemented |  |
| `ForItemEquip(string, int)` | method | implemented |  |
| `ForItemSell(int)` | method | implemented |  |
| `ForMapLoad(string, int)` | method | implemented |  |
| `ForMonsterDeath(int)` | method | implemented |  |
| `ForMonsterSpawn(int, int)` | method | implemented |  |
| `ForMonsterSpawn(string, int)` | method | implemented |  |
| `ForPickup(int, int)` | method | implemented |  |
| `ForPickup(string, int)` | method | implemented |  |
| `ForPlayerPosition(int, int, int)` | method | implemented |  |
| `ForQuestAccept(int, int)` | method | implemented |  |
| `ForQuestComplete(int, int)` | method | implemented |  |
| `ForQuestLoad(int, int)` | method | implemented |  |
| `ForSkillCooldown(int, int)` | method | implemented |  |
| `ForTrue(Func<bool>, Action?, int, int)` | method | implemented |  |
| `ForTrue(Func<bool>, int, int)` | method | implemented |  |
| `ForTrueAsync(Func<bool>, int, int, CancellationToken)` | method | implemented |  |
| `OverrideTimeout` | property | implemented |  |
| `WAIT_SLEEP` | property | implemented |  |

### IUltraBossHelper

| Member | Kind | Status | Note |
|---|---|---|---|
| `DisableCounterAttack()` | method | implemented |  |
| `EnableCounterAttack()` | method | implemented |  |

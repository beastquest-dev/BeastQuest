// The C# API that community scripts use, inferred from their call sites. Clean room: written without opening
// any Skua source, binary or documentation. Sources: the scripts, compiler errors, and our own runner and tests.
// SPEC.md is generated from this file by scripts/skua-api-usage.ts. One member per line; the text after "//"
// is its behavior, and "?" starts what the call sites leave open.
#nullable enable annotations
using System;
using System.Collections.Generic;
using System.Drawing;
using System.Threading;
using System.Threading.Tasks;
using Skua.Core.Models;
using Skua.Core.Models.Auras;
using Skua.Core.Models.Factions;
using Skua.Core.Models.Items;
using Skua.Core.Models.Monsters;
using Skua.Core.Models.Players;
using Skua.Core.Models.Quests;
using Skua.Core.Models.Servers;
using Skua.Core.Models.Shops;
using Skua.Core.Models.Skills;
using Skua.Core.Options;

namespace Skua.Core.Interfaces
{
    public interface IScriptInterface // The bot object. A script's ScriptMain(IScriptInterface bot) receives it and reaches everything else through it.
    {
        static IScriptInterface Instance { get; set; } // The one bot of the process, set before the script starts. ? Only the getter is used by scripts; the setter is how our runner fills it.
        bool ShouldExit { get; } // True once a stop was asked for. Every loop in a script tests it.
        Version Version { get; } // Client version. Scripts compare it with System.Version and with ToString().
        Random Random { get; } // A shared random number source. ? Scripts only read it; a setter is not shown.
        IScriptAccounts Accounts { get; } // Saved accounts and their tags.
        IScriptBank Bank { get; } // The bank.
        IScriptBoost Boosts { get; } // Automatic use of boost items.
        IScriptCombat Combat { get; } // Targeting and attacking.
        IScriptOptionContainer? Config { get; } // The running script's own options. Scripts test it for null.
        IScriptDrop Drops { get; } // The drop list and automatic pickup.
        IScriptEvent Events { get; } // Game and script events.
        IFlashUtil Flash { get; } // Direct reads and calls into the Flash game.
        IScriptHandlers Handlers { get; } // Functions run on a timer.
        IScriptHouseInv House { get; } // The house inventory.
        IScriptHunt Hunt { get; } // Finds a monster in the map, jumps to its cell and kills it.
        IScriptInventory Inventory { get; } // The backpack.
        IScriptKill Kill { get; } // Kills a monster in the current cell.
        IScriptLite Lite { get; } // The game's own "Advanced Options" (AQLite) switches.
        IScriptStatus Manager { get; } // The script run itself.
        IScriptMap Map { get; } // The current map, room and players.
        IScriptMonster Monsters { get; } // The monsters of the current map.
        IScriptOption Options { get; } // Client options.
        IScriptPlayer Player { get; } // The logged-in player.
        IScriptQuest Quests { get; } // Quests.
        IScriptFaction Reputation { get; } // Faction ranks.
        IScriptSelfAuras Self { get; } // Auras on the player.
        IScriptSend Send { get; } // Raw packets.
        IScriptServers Servers { get; } // Server list, login and relogin.
        IScriptShop Shops { get; } // Shops.
        IScriptSkill Skills { get; } // Skills and rotations.
        IScriptTargetAuras Target { get; } // Auras on the current target.
        IScriptTempInv TempInv { get; } // Temporary (quest) items.
        IUltraBossHelper UltraBossHelper { get; } // Pauses attacks while a boss reflects damage.
        IScriptWait Wait { get; } // Waits with a timeout.
        void Log(string message); // Writes one line to the script log.
        void Sleep(int ms); // Blocks the script thread. Our runner wakes it early when the script is stopped.
        Task StopAsync(bool runScriptStoppingEvent = true); // Asks the run to stop. ? Task or ValueTask: one script calls GetAwaiter().GetResult() on it, which fits both. Parameter name and default come from our runner.
        bool? ShowMessageBox(string message, string caption, bool yesAndNo = false); // Modal box. With yesAndNo true: Yes is true, No is false, closed is null. Otherwise OK is true.
        DialogResult ShowMessageBox(string message, string caption, params string[] buttons); // Modal box with custom buttons; returns the one pressed.
    }

    public interface IScriptAccounts // ? The interface name comes from our runner; no script writes it.
    {
        List<ManagedAccount> GetAllAccounts(); // Every saved account with its password and tags. Our runner refuses it on purpose (it holds no passwords).
        bool AddTag(string tag); // Adds a tag to the current account. ? Return value unused by scripts.
        bool AddTags(string username, params string[] tags); // Adds tags to the named account. ? Return value unused.
        bool RemoveTag(string tag); // Removes a tag from the current account. ? Return value unused.
        void RemoveTags(params string[] tags); // Removes tags from the current account. ? Return value unused.
        bool RemoveTags(string username, params string[] tags); // Removes tags from the named account. ? Return value unused.
        void ClearTags(); // Removes every tag of the current account.
        bool HasTag(string tag); // True when the current account has the tag, ignoring case.
        List<string> GetTags(string username); // The tags of the named account. ? Only enumerated, so any IEnumerable<string> fits.
    }

    public interface IScriptBank // ? The interface name comes from our runner; no script writes it.
    {
        List<InventoryItem> Items { get; } // Items in the bank. Empty until the bank was loaded.
        bool Loaded { get; set; } // True after the bank list arrived. Scripts also set it.
        int FreeSlots { get; } // Bank slots left.
        bool Contains(string name, int quantity = 1); // True when at least that many are banked. Names compare ignoring case.
        bool Contains(int id, int quantity = 1); // Same, by item id.
        bool TryGetItem(string name, out InventoryItem? item); // Finds one item; null and false when missing.
        bool TryGetItem(int id, out InventoryItem? item); // Same, by item id.
        void Open(); // Opens the bank window.
        void Load(bool waitForLoad = true); // Loads the bank list from the server. ? Always called without an argument; the parameter comes from our runner.
        bool ToInventory(string name); // Moves one item to the backpack, without waiting. ? Return value unused.
        bool ToInventory(int id); // Same, by item id. ? Return value unused.
        bool EnsureToInventory(string name, bool loadBank = true); // Moves the item and retries until it arrived. True on success. ? The second parameter comes from our runner.
        bool EnsureToInventory(int id, bool loadBank = true); // Same, by item id.
    }

    public interface IScriptBoost // Uses each wanted boost item again when it runs out. ? The interface name comes from our runner.
    {
        bool Enabled { get; } // True while the boost loop runs.
        bool UseClassBoost { get; set; } // Keep a class points boost running.
        bool UseExperienceBoost { get; set; } // Keep an experience boost running.
        bool UseGoldBoost { get; set; } // Keep a gold boost running.
        bool UseReputationBoost { get; set; } // Keep a reputation boost running.
        void SetClassBoostID(); // Finds an owned class boost and remembers its item id.
        void SetExperienceBoostID(); // Same for experience.
        void SetGoldBoostID(); // Same for gold.
        void SetReputationBoostID(); // Same for reputation.
        int GetBoostID(BoostType boostType, bool searchBank = true); // Item id of an owned boost of that kind, 0 when there is none.
        void Start(); // Starts the loop. Our runner checks every 30 s.
        void Stop(); // Stops the loop.
    }

    public interface IScriptCombat // ? The interface name comes from our runner; no script writes it.
    {
        bool StopAttacking { get; set; } // While true, kill loops hold their attacks. Scripts set it when a boss reflects damage.
        bool Attack(string name); // Targets a living monster of that name in the cell and starts attacking. "*" means any. ? Return value unused by scripts.
        bool Attack(int id); // Same, by monster map id (Monster.MapID), not by Monster.ID.
        bool Attack(Monster monster); // Same, for that monster. ? Our runner uses its MapID.
        bool AttackPlayer(string name); // Targets a player in a PvP map. Our runner refuses it.
        void CancelAutoAttack(); // Stops the auto attack and keeps the target.
        void CancelTarget(); // Drops the target.
        void Exit(); // Leaves combat: drops the target and gets out of reach. ? How it leaves (which cell) is not visible from scripts.
    }

    public interface IScriptOptionContainer // Values of the options a script declares. ? The interface name comes from our runner.
    {
        List<IOption> Options { get; } // The options of the script's "Options" field.
        Dictionary<string, List<IOption>> MultipleOptions { get; } // Options of the fields named in the script's "MultiOptions" string array, by field name.
        T? Get<T>(string name); // Value of a plain option. T is bool, int, string or an enum. An unknown name gives the default of T.
        T? Get<T>(string category, string name); // Value of an option in a MultiOptions category.
        T? Get<T>(IOption option); // Value of that option object.
        void Set(string name, object value); // Stores a value for a plain option. ? One script calls it, with an int. Generic or object cannot be told apart.
        void Configure(); // Shows the options window and waits until the user closes it.
    }

    public interface IScriptDrop // Wanted drops are kept as a set of names and ids. ? The interface name comes from our runner.
    {
        IEnumerable<string> CurrentDrops { get; } // Names waiting in the drop list. ? Scripts use LINQ and ToArray on it, so any sequence fits.
        IEnumerable<ItemBase> CurrentDropInfos { get; } // The same drops as items.
        IEnumerable<string> ToPickup { get; } // Wanted names.
        IEnumerable<int> ToPickupIDs { get; } // Wanted ids.
        bool RejectElse { get; set; } // While the loop runs, decline every drop that is not wanted.
        void Add(params string[] names); // Adds names to the wanted set.
        void Add(params int[] ids); // Adds ids to the wanted set.
        void Remove(params string[] names); // Takes names out of the wanted set.
        void Remove(params int[] ids); // Takes ids out of the wanted set.
        void Clear(); // Empties the wanted set.
        bool Exists(string name); // True when a drop of that name waits in the list.
        bool Exists(int id); // Same, by item id.
        void Pickup(string name); // Takes one waiting drop now.
        void Pickup(int id); // Same, by item id.
        void Pickup(params string[] names); // Takes all the named drops.
        void Pickup(params int[] ids); // Takes all drops with these ids.
        void RejectExcept(params string[] names); // Declines every waiting drop except these.
        void RejectExcept(params int[] ids); // Same, by item id.
        void Start(); // Starts the pickup loop: about once a second, take what is wanted.
        void Stop(); // Stops the loop and waits for it.
        ValueTask StopAsync(); // Same without blocking. ? The result is never awaited, so Task, ValueTask or void fit.
    }

    public interface IScriptEvent // Scripts add and remove handlers. A handler that throws must not stop the others. ? Delegate types are shown as Action; scripts only pass methods and lambdas, so named delegates fit too.
    {
        event Action<object> ExtensionPacketReceived; // Every packet from the server. Handlers take a dynamic: packet["params"].type is "json" or "str", packet["params"].dataObj is the payload.
        event Func<Exception?, bool> ScriptStopping; // Raised before the script ends, with the exception that ended it, or null. Every handler returns a bool. ? What the bool does is not shown; our runner ignores it.
        event Action<string> RunToArea; // A boss announces an attack on a zone; the argument is the zone name ("A", "B" or "").
        event Action<ItemBase, bool, int> ItemDropped; // (item, addedToInv, quantityNow): a drop appeared, or an item went straight to the inventory.
        event Action PlayerAFK; // The server marked the player as away.
        event Action<string> MapChanged; // The map changed; the argument is the map name.
        event Action<string, string, string> CellChanged; // (map, cell, pad) after the player changed cell.
        event Action<int> MonsterKilled; // A monster died; the argument is its map id.
        event Action<int> QuestTurnedIn; // A quest was turned in; the argument is its id.
    }

    public interface IFlashUtil // Paths are dotted ActionScript paths from the game root, for example "world.myAvatar.objData.intGold".
    {
        event Action<string, object[]> FlashCall; // (name, args) for every call the game makes to the client. "pext" carries server packets. ? The delegate may have its own name.
        string? GetGameObject(string path); // The value as JSON text: a string keeps its quotes, a missing path gives null or "null".
        T? GetGameObject<T>(string path); // The value converted to T. ? Behavior for a missing path: scripts guard with ?? and try, so default or an exception both occur in practice.
        T? GetArrayObject<T>(string path, int index); // Element of an ActionScript array.
        void SetGameObject(string path, object value); // Writes a value.
        string? CallGameFunction(string path, params object[] args); // Calls a game function; the result as JSON text. ? Return value unused by scripts.
        T? CallGameFunction<T>(string path, params object[] args); // Calls a game function; the result as T.
        string? Call(string function, params object[] args); // Calls a function of the client's own SWF bridge, for example "availableMonsters" or "walkTo".
    }

    public interface IScriptHandlers // ? The interface name comes from our runner; no script writes it.
    {
        void RegisterHandler(int ticks, Action<IScriptInterface> function, string? name = null); // Runs the function again and again, every ticks x 20 ms. The name can be passed to Remove. ? Two lambdas return nothing, so an Action overload is needed. Our runner's own method takes a Func returning bool (false ends it) and returns a handler object; no script shows that form.
        void RegisterOnce(int ticks, Action<IScriptInterface> function, string? name = null); // Runs the function one time after ticks x 20 ms. ? Return value unused. Two scripts pass a lambda whose body returns a value, which Action and Func both accept.
        bool Remove(string name); // Removes a handler by name. ? Return value unused.
        void Clear(); // Removes all handlers.
    }

    public interface IScriptHouseInv // ? The interface name comes from our runner; no script writes it.
    {
        List<InventoryItem> Items { get; } // House items.
        int Slots { get; } // House slots owned.
        int UsedSlots { get; } // House slots in use.
        int FreeSlots { get; } // House slots left.
        bool Contains(string name, int quantity = 1); // True when at least that many are held.
        bool Contains(int id, int quantity = 1); // Same, by item id.
        bool TryGetItem(string name, out InventoryItem? item); // Finds one item; null and false when missing.
        bool IsEquipped(string name); // True when the item is placed or worn.
        bool IsEquipped(int id); // Same, by item id.
        bool EnsureToBank(string name); // Moves the item to the bank and retries. True on success.
        bool EnsureToBank(int id); // Same, by item id.
    }

    public interface IScriptHunt // ? The interface name comes from our runner; no script writes it.
    {
        void Monster(string name); // Finds the monster in any cell, jumps there and kills it once.
        void Monster(int id); // Same, by id. ? Scripts pass Monster.MapID; our runner reads the number as Monster.ID.
        void ForItem(string name, string item, int quantity, bool tempItem = false); // Hunts until that many of the item are held.
    }

    public interface IScriptInventory // ? The interface name comes from our runner; no script writes it.
    {
        List<InventoryItem> Items { get; } // Backpack items.
        int Slots { get; } // Backpack slots owned.
        int UsedSlots { get; } // Backpack slots in use.
        int FreeSlots { get; } // Backpack slots left.
        bool Contains(string name, int quantity = 1); // True when at least that many are held. Names compare ignoring case.
        bool Contains(int id, int quantity = 1); // Same, by item id.
        InventoryItem? GetItem(string name); // The item or null.
        InventoryItem? GetItem(int id); // Same, by item id.
        bool TryGetItem(string name, out InventoryItem? item); // Finds one item; null and false when missing.
        bool TryGetItem(int id, out InventoryItem? item); // Same, by item id.
        int GetQuantity(string name); // How many are held, 0 when none.
        int GetQuantity(int id); // Same, by item id.
        bool IsEquipped(string name); // True when the item is worn.
        bool IsEquipped(int id); // Same, by item id.
        bool IsFavorited(int itemId); // True for a favorite or when its status is unknown.
        bool IsMaxStack(string name); // True when the held quantity reached the item's MaxStack.
        bool IsMaxStack(int id); // Same, by item id.
        void EquipItem(string name); // Asks the server to equip the item.
        void EquipItem(int id); // Same, by item id.
        void EquipUsableItem(string name); // Puts a potion or scroll in skill slot 5.
        bool ToBank(string name); // Moves one item to the bank, without waiting. ? Return value unused.
        bool ToBank(int id); // Same, by item id. ? Return value unused.
        bool EnsureToBank(string name); // Moves the item and retries until it left the backpack. True on success.
        bool EnsureToBank(int id); // Same, by item id.
        void EnsureToBank(params int[] ids); // Same, for several items. ? One script (Tools/BankAllClasses.cs) passes an int array; whether it ever compiled is not known.
    }

    public interface IScriptKill // ? The interface name comes from our runner; no script writes it.
    {
        void Monster(string name); // Attacks the monster of that name in this cell until it dies. "*" means any.
        void Monster(int id); // Same, by monster map id.
        void Monster(Monster monster); // Same, for that monster.
    }

    public interface IScriptLite // Each property is one switch of the game's Advanced Options. ? The interface name comes from our runner. Scripts only write these, so the getters are inferred.
    {
        bool AurasUI { get; set; } // Show auras (litePreference key bAuras).
        bool CharacterSelectScreen { get; set; } // Character select screen at login (bCharSelect).
        bool ChatUI { get; set; } // New chat window (bChatUI).
        bool CustomDropsUI { get; set; } // New drops window (bCustomDrops).
        bool DisableAuraAnimations { get; set; } // bDisAuraAnim.
        bool DisableDamageStrobe { get; set; } // bDisDmgStrobe.
        bool DisableMonsterAnimation { get; set; } // bDisMonAnim.
        bool DisableRedWarning { get; set; } // Red warning circle (disRed, inside a nested preference object).
        bool DisableSelfAnimation { get; set; } // bDisSelfMAnim.
        bool DisableSkillAnimation { get; set; } // bDisSkillAnim.
        bool DisableSoundFx { get; set; } // bDisSoundFX.
        bool DisableWeaponAnimation { get; set; } // bDisWepAnim.
        bool FreezeMonsterPosition { get; set; } // bFreezeMons.
        bool HidePlayers { get; set; } // bHidePlayers.
        bool QuantityWarnings { get; set; } // Ask before taking many drops (termsAgree, inside a nested preference object).
        bool QuestLogTurnIns { get; set; } // Turn quests in from the quest log (bQuestLog).
        bool ReacceptQuest { get; set; } // Accept a quest again after turning it in (bReaccept).
        bool ShowMonsterType { get; set; } // bMonsType.
        bool SmoothBackground { get; set; } // bSmoothBG.
        bool UntargetDead { get; set; } // bUntargetDead.
        bool UntargetSelf { get; set; } // bUntargetSelf.
        bool VisualSkillCooldowns { get; set; } // bSkillCD.
    }

    public interface IScriptStatus // ? The interface name comes from our runner; no script writes it.
    {
        string LoadedScript { get; } // Full path of the running script file.
        string CompiledScript { get; } // The source text that was compiled. One script splits it into lines.
        Task RestartScriptAsync(); // Stops the script and starts it again. Awaited once. ? Task or ValueTask.
    }

    public interface IScriptMap // The one part interface scripts do name.
    {
        string Name { get; } // Map name in lower case without the room number, for example "battleon".
        string FullName { get; } // Map name with the room number, for example "battleon-1234". ? Inferred from log lines only.
        string FileName { get; } // File name of the map's SWF.
        string FilePath { get; } // Path of the map's SWF on the game server.
        bool Loaded { get; } // True when the player is in a map and it finished loading.
        int RoomID { get; } // The room's number inside packets (the 5th field of %xt%zm%cmd%room%), not the number after the dash.
        int PlayerCount { get; } // Players in the room, this one included.
        List<string>? PlayerNames { get; } // Their names. Scripts test it for null.
        List<PlayerInfo>? CellPlayers { get; } // Players in the same cell. Scripts test it for null.
        List<string> Cells { get; } // Cell names of the map.
        bool PlayerExists(string username); // True when that player is in the room.
        bool TryGetPlayer(string username, out PlayerInfo? player); // Finds a player of the room; null and false when missing.
        void Jump(string cell, string pad, bool autoCorrect = true, bool clientOnly = false); // Moves to a cell and pad of this map and waits for the change. autoCorrect swaps a pad the cell lacks for one it has.
        void Join(string map, string cell = "Enter", string pad = "Spawn", bool ignoreCheck = false, bool autoCorrect = true); // Travels to a map ("name" or "name-room") and waits for it. ? ignoreCheck is seldom passed; our runner joins again even when already there.
        void GetMapItem(int id); // Collects a quest item from the map ("getMapItem" packet).
        void Reload(); // Loads the current map again.
    }

    public interface IScriptMonster // ? The interface name comes from our runner; no script writes it.
    {
        List<Monster> MapMonsters { get; } // Every monster of the map, dead ones included.
        List<Monster> CurrentMonsters { get; } // The monsters of the player's cell, dead ones included.
        List<Monster> CurrentAvailableMonsters { get; } // The living monsters of the player's cell.
        List<Monster> GetMonstersByCell(string cell); // The monsters of a cell.
    }

    public interface IScriptOption // Client options. ? The interface name comes from our runner. Where scripts only write an option, its getter is inferred.
    {
        bool AcceptACDrops { get; set; } // Take every drop that is tagged AC.
        bool AggroAllMonsters { get; set; } // Provoke every monster of the map. BeastQuest does not let agents turn it on.
        bool AggroMonsters { get; set; } // Provoke every monster of the cell. BeastQuest does not let agents turn it on.
        bool AttackWithoutTarget { get; set; } // Let skills fire without a target.
        bool AutoRelogin { get; set; } // Log in again after a disconnect.
        bool AutoReloginAny { get; set; } // Relogin may pick any server.
        string CustomGuild { get; set; } // Guild text shown on this screen only.
        string CustomName { get; set; } // Player name shown on this screen only.
        bool DisableCollisions { get; set; } // Walk through walls.
        bool HidePlayers { get; set; } // Do not draw other players.
        int HuntDelay { get; set; } // Milliseconds between hunt attempts.
        bool InfiniteRange { get; set; } // Skills reach any target in the cell.
        int JoinMapTries { get; set; } // How many times Map.Join tries. CoreBots treats 0 and 1 as mistakes and sets 3.
        bool LagKiller { get; set; } // Stop drawing the game world.
        bool PrivateRooms { get; set; } // Map.Join adds a private room number.
        int QuestAcceptAndCompleteTries { get; set; } // How many times the Ensure methods of Quests try.
        bool RejectAllDrops { get; set; } // Decline every drop.
        string? ReloginServer { get; set; } // Server name used by relogin. Scripts test it for null.
        bool RestPackets { get; set; } // Send a rest packet on a timer while out of combat.
        bool RetryRelogin { get; set; } // Keep trying to relogin.
        bool SafeRelogin { get; set; } // Wait longer before a relogin.
        bool SafeTimings { get; set; } // Wait for the server's cooldown before an action.
        int SetFPS { get; set; } // Frame rate of the game.
        bool SkipCutscenes { get; set; } // Skip cutscenes.
    }

    public interface IScriptPlayer // ? The interface name comes from our runner; no script writes it.
    {
        int ID { get; } // Character id.
        string Username { get; } // Character name.
        string Password { get; } // The login password. Our runner always answers an empty string.
        string ServerIP { get; } // Address of the connected server.
        bool LoggedIn { get; } // Connected to a server.
        bool Loaded { get; } // Logged in and the map and character finished loading.
        bool Alive { get; } // State is above 0.
        bool InCombat { get; } // State is 2.
        bool AFK { get; } // Marked as away.
        int State { get; } // 0 dead, 1 idle, 2 in combat.
        bool IsMember { get; } // Has an active membership.
        int Level { get; } // Character level, 1 to 100.
        int Gold { get; } // Gold held.
        int Health { get; } // Current hit points.
        int MaxHealth { get; } // Full hit points.
        int Mana { get; } // Current mana.
        int MaxMana { get; } // Full mana.
        string Cell { get; } // Current cell.
        string Pad { get; } // Current pad.
        int X { get; } // Position in the cell.
        int Y { get; } // Position in the cell.
        Point Position { get; } // X and Y together (System.Drawing.Point). ? Only .X and .Y are read.
        InventoryItem? CurrentClass { get; } // The equipped class item, null while loading.
        int CurrentClassRank { get; } // Rank of the equipped class, 1 to 10.
        bool HasTarget { get; } // A living target is selected.
        Monster? Target { get; } // The selected monster, or null.
        PlayerStats? Stats { get; } // Combat stats. Scripts test it for null.
        void Goto(string name); // Sends /goto for a player.
        void Rest(bool full = false); // Rests; with full, waits until health and mana are full.
        void SetSpawnPoint(); // Makes the current cell and pad the respawn point.
        void WalkTo(int x, int y, int speed = 8); // Walks to a position in the cell.
    }

    public interface IScriptQuest // ? The interface name comes from our runner; no script writes it.
    {
        List<Quest> Tree { get; } // Every quest loaded so far.
        List<Quest> Active { get; } // Accepted quests.
        IEnumerable<int> Registered { get; } // Ids being repeated automatically. ? Only Any() is called, so the element type is open.
        void Load(params int[] ids); // Loads quests from the server into Tree.
        Quest? EnsureLoad(int id); // Loads one quest, waits for it, and returns it or null.
        bool TryGetQuest(int id, out Quest? quest); // Looks in Tree only; does not load.
        bool Accept(int id); // Accepts a quest once. ? Return value unused.
        bool EnsureAccept(int id); // Accepts and retries until the quest is in progress.
        bool Complete(int id, int itemId = -1, bool special = false); // Turns a quest in once. itemId picks a choice reward. ? Return value unused.
        bool EnsureComplete(int id, int itemId = -1, bool special = false); // Turns in and retries. True on success. ? special is never passed; it comes from our runner.
        void EnsureComplete(params int[] ids); // Same, for several quests. ? One script; return type not shown.
        void UnregisterQuests(params int[] ids); // Stops repeating these quests.
        bool UpdateQuest(int id); // Makes this client treat the quest's story line as reached, so its map opens. Client side only. ? Return value unused.
        void UpdateQuest(int value, int slot); // Same, by story slot and value.
        bool IsInProgress(int id); // Accepted and not turned in.
        bool CanComplete(int id); // Accepted and all turn-in items are held.
        bool CanCompleteFullCheck(int id); // Same as CanComplete, counting the items itself instead of asking the game.
        bool IsAvailable(int id); // The player may accept it now (daily limit, story, member, level, class and faction).
        bool IsUnlocked(int id); // The story reached this quest.
        bool IsUnlocked(Quest quest); // Same, for a loaded quest.
        bool HasBeenCompleted(int id); // The story passed this quest.
        bool IsDailyComplete(int id); // A daily, weekly or monthly quest was already done in its period.
        bool IsDailyComplete(Quest quest); // Same, for a loaded quest.
    }

    public interface IScriptFaction // ? The interface name comes from our runner; no script writes it.
    {
        List<Faction> FactionList { get; } // Factions the player has reputation with.
        int GetRank(string name); // Rank 1 to 10, 0 when the faction is unknown.
        bool HasRank(string name, int rank); // GetRank is at least rank.
    }

    public interface IScriptSelfAuras // Auras on the player. ? The interface name comes from our runner. Self and Target may share one base interface.
    {
        List<Aura> Auras { get; } // Active auras. Each stack may be its own entry of the same name.
        Aura? GetAura(string auraName); // First aura of that name (ignoring case) or null.
        bool HasActiveAura(string auraName); // GetAura is not null.
        float GetAuraValue(string auraName); // Its value, 0 when missing. ? One script, compared with an int: int, float and double all fit.
    }

    public interface IScriptTargetAuras // Auras on the current target. ? The interface name comes from our runner.
    {
        List<Aura> Auras { get; } // Active auras of the target. Scripts also guard it with ?.
        Aura? GetAura(string auraName); // First aura of that name (ignoring case) or null.
        bool HasActiveAura(string auraName); // GetAura is not null.
        string GetMonsterAura(int monID); // Auras of a monster by map id, as JSON text the script deserializes to List<Aura>.
    }

    public interface IScriptSend // ? The interface name comes from our runner; no script writes it.
    {
        void Packet(string packet, string type = "String"); // Sends a raw packet to the server, for example "%xt%zm%cmd%room%...%".
        void ClientPacket(string packet, string type = "str"); // Feeds a packet to the game as if the server sent it. type is "str" or "json".
        void ClientServer(string message, string sentBy = "Skua"); // Shows a server-channel chat line on this screen only.
        void ClientModerator(string message, string sentBy = "Skua"); // Same, on the moderator channel.
    }

    public interface IScriptServers // ? The interface name comes from our runner; no script writes it.
    {
        List<Server> CachedServers { get; } // The last server list. Scripts guard it with ?.
        string LastName { get; } // Name of the last server used. Scripts test it for null. ? A setter is not shown.
        bool IsConnected { get; } // A socket to the server is open.
        ValueTask<List<Server>> GetServers(bool forceUpdate = false); // Downloads the server list. ValueTask: a script calls AsTask() on it.
        void SetLoginInfo(string username, string password); // Credentials for the next login.
        bool Relogin(string? serverName = null); // Logs out and in again. True when it worked. ? Default value and whether null is allowed are not shown.
        bool EnsureRelogin(string serverName); // Relogin with retries.
        Task<bool> EnsureRelogin(CancellationToken token); // Same, asynchronous. A script reads .Result. ? Task or ValueTask.
        void Logout(); // Logs out to the login screen.
    }

    public interface IScriptShop // ? The interface name comes from our runner; no script writes it.
    {
        int ID { get; } // Id of the open shop.
        string Name { get; } // Its name. Scripts test it for null.
        bool IsLoaded { get; } // A shop is open and loaded.
        List<ShopItem> Items { get; } // Its items.
        List<ShopInfo> LoadedCache { get; } // Shops loaded in this session. ? Only Count is read, so the element type comes from our runner.
        void Load(int id); // Opens a shop and waits for it.
        void BuyItem(string name, int quantity = -1); // Buys from the open shop. -1 means one purchase. ? quantity is never passed by name.
        void BuyItem(int id, int shopItemId = -1, int quantity = -1); // Same, by item id. shopItemId picks one of several entries of the same item.
        void SellItem(int id, int quantity = -1); // Sells the requested count, or the whole stack for -1.
    }

    public interface IScriptSkill // Skills are numbered 0 (auto attack) to 5 (potion). ? The interface name comes from our runner.
    {
        ISkillProvider? OverrideProvider { get; } // The rotation set by the script, or null. ? A setter is not shown.
        bool TimerRunning { get; } // The rotation loop is running.
        bool CanUseSkill(int index); // Off cooldown and enough mana.
        bool UseSkill(int index); // Uses a skill once. ? True when it was ready.
        void SetProvider(ISkillProvider provider); // Uses that rotation from now on.
        void LoadAdvanced(string skills, int skillTimeout = -1, SkillUseMode skillMode = SkillUseMode.UseIfAvailable); // Reads a rotation text into the current rotation without starting it. See "Rotation text".
        void StartAdvanced(string skills, int skillTimeout = -1, SkillUseMode skillMode = SkillUseMode.UseIfAvailable); // Reads a rotation text and starts the loop. skillTimeout is how long to wait for one skill. ? Its unit is not shown; our runner reads it as skill intervals of 100 ms.
        void StartAdvanced(string className, bool autoEquip, ClassUseMode useMode = ClassUseMode.Base); // Starts the saved rotation of a class, and equips the class when autoEquip is true.
        void Start(); // Starts the loop with the current rotation.
        void Stop(); // Stops the loop.
        void Pause(); // Holds the loop.
        void Resume(); // Continues after Pause.
    }

    public interface ISkillProvider // ? Never named by a script; it only passes from OverrideProvider to SetProvider.
    {
    }

    public interface IScriptTempInv // ? The interface name comes from our runner; no script writes it.
    {
        List<ItemBase> Items { get; } // Temporary items.
        bool Contains(string name, int quantity = 1); // True when at least that many are held.
        bool Contains(int id, int quantity = 1); // Same, by item id.
        int GetQuantity(string name); // How many are held, 0 when none.
        int GetQuantity(int id); // Same, by item id.
        bool TryGetItem(string name, out ItemBase? item); // Finds one item; null and false when missing.
    }

    public interface IUltraBossHelper // ? The interface name comes from our runner; no script writes it.
    {
        void EnableCounterAttack(); // From now on, stop attacking while the boss has its counter attack up and go on when it fades.
        void DisableCounterAttack(); // Turns that off.
    }

    public interface IScriptWait // A timeout counts turns of WAIT_SLEEP, so 20 is about 2 seconds. Waits return true when the condition came, false on timeout, and end early when the script stops. ? The interface name comes from our runner; default timeouts come from our runner too.
    {
        int WAIT_SLEEP { get; } // Milliseconds of one turn, 100. ? Property, field or constant: a script reads it through the instance.
        bool ForTrue(Func<bool> predicate, int timeout, int sleepOverride = -1); // Waits until the function returns true. ? A timeout of 0 or less waits without limit in our runner.
        bool ForTrue(Func<bool> predicate, Action? loopFunction, int timeout, int sleepOverride = -1); // Same, and runs loopFunction on every turn.
        bool ForPickup(string name, int timeout = 10); // Until the drop left the drop list. Returns at once when it is not there.
        bool ForPickup(int id, int timeout = 10); // Same, by item id.
        bool ForDrop(string name, int timeout = 10); // Until the drop appears.
        bool ForDrop(int id, int timeout = 10); // Same, by item id.
        bool ForCellChange(string name); // Until the player is in that cell.
        bool ForMapLoad(string name, int timeout = 20); // Until that map is loaded. A room number after a dash is ignored.
        bool ForQuestAccept(int id, int timeout = 14); // Until the quest is in progress.
        bool ForQuestComplete(int id, int timeout = 10); // Until the quest is no longer in progress.
        bool ForActionCooldown(GameActions action, int timeout = 40); // Until the server allows that action again.
        bool ForItemBuy(int timeout = 10); // Until a purchase is confirmed. Some scripts pass an item id here, which then counts as the timeout.
        bool ForItemSell(int timeout = 10); // Until a sale is confirmed.
        bool ForItemEquip(string name, int timeout = 10); // Until the item is worn.
        bool ForItemEquip(int id, int timeout = 10); // Same, by item id.
        bool ForBankToInventory(string name, int timeout = 14); // Until the item is in the backpack.
        bool ForBankToInventory(int id, int timeout = 14); // Same, by item id.
        bool ForInventoryToBank(string name, int timeout = 14); // Until the item left the backpack.
        bool ForInventoryToBank(int id, int timeout = 14); // Same, by item id.
        bool ForCombatExit(int timeout = 10); // Until the player is out of combat.
        bool ForMonsterDeath(int timeout = -1); // Until the target died.
        bool ForMonsterSpawn(string name, int timeout = 10); // Until a living monster of that name is in the cell.
    }

    public interface IDialogService // Resolved with Ioc.Default.GetRequiredService.
    {
        bool? ShowDialog<T>(T viewModel) where T : class; // Shows the dialog for that view model. True when confirmed.
    }

    public interface IFileDialogService // Resolved with Ioc.Default.GetRequiredService.
    {
        string? OpenFile(string initialDirectory, string filters); // File picker; the chosen path or null. Filters look like "Skua Script (*.cs)|*.cs".
        string? OpenFolder(string initialDirectory); // Folder picker; the chosen path or null.
    }

    public interface ILogService // Resolved with Ioc.Default.GetRequiredService.
    {
        List<string> GetLogs(LogType logType); // The lines logged so far.
    }

    public interface IThemeService // Resolved with Ioc.Default.GetRequiredService. ? Namespace not shown: any that CoreBots.cs sees without a new using fits.
    {
        void ApplyBaseTheme(bool dark); // Client window theme. CoreBots passes false in an April Fools joke, so doing nothing is fine. ? Parameter name guessed.
    }

    public interface IQuestDataLoaderService // Resolved with Ioc.Default.GetRequiredService. Reads and refreshes the quest cache file.
    {
        Task<List<QuestData>> GetFromFileAsync(string fileName); // Reads a quest file.
        Task<List<QuestData>> UpdateAsync(string fileName, bool all, IProgress<string>? progress, CancellationToken token); // Refreshes the quest file. ? Parameter names, the meaning of the bool and the type of progress (scripts pass null) are not shown.
        Task<List<QuestData>> UpdateRangeAsync(string fileName, int start, int end, IProgress<string>? progress, CancellationToken token); // Refreshes the quests from start to end. ? As above.
    }
}

namespace Skua.Core.Models
{
    public class DialogResult // The button pressed in a message box.
    {
        public string Text { get; } // Its label.
    }

    public enum GameActions // Actions the server rate-limits.
    {
        AcceptQuest, // Accept a quest.
        BuyItem, // Buy.
        DoIA, // Interact with a map object. ? Meaning guessed from the name.
        EquipItem, // Equip.
        LoadShop, // Open a shop.
        SellItem, // Sell.
        Transfer, // Join a map.
        TryQuestComplete, // Turn a quest in.
    }

    public static class ClientFileSources // Folders and files of the client. ? Property, field or constant.
    {
        public static string SkuaDIR { get; } // Base folder.
        public static string SkuaScriptsDIR { get; } // Folder of the community scripts.
        public static string SkuaOptionsDIR { get; } // Folder of saved script options.
        public static string SkuaQuestsFile { get; } // The quest cache file, JSON of List<QuestData>.
    }

    public enum LogType // Log channels.
    {
        Script, // Lines written by Bot.Log.
    }

    public class ManagedAccount // A saved login.
    {
        public string Username { get; } // Login name.
        public string Password { get; } // Login password.
        public List<string> Tags { get; } // Tags. ? Only enumerated.
    }
}

namespace Skua.Core.Models.Items
{
    public class ItemBase // Any item. Items deserialize from the game's JSON.
    {
        public ItemBase() { } // An empty item, used in place of null.
        public ItemCategory Category { get; } // CategoryString as an enum, Unknown when it does not match.
        public string CategoryString { get; set; } // Category as text. JSON sType.
        public bool Coins { get; set; } // Tagged AC. JSON bCoins.
        public string Description { get; set; } // JSON sDesc.
        public int ID { get; set; } // Item id. JSON ItemID.
        public string ItemGroup { get; } // Equipment slot code, for example "Weapon", "he", "ba", "ar", "co". JSON sES.
        public int MaxStack { get; set; } // JSON iStk.
        public string Meta { get; } // Damage and gain bonuses, for example "dmgAll:1.3,gold:1.25". JSON sMeta.
        public string Name { get; set; } // JSON sName.
        public int Quantity { get; set; } // JSON iQty.
        public bool Temp { get; set; } // Temporary quest item. JSON bTemp.
        public bool Upgrade { get; set; } // Members only. JSON bUpg, "1" or 1 for true.
    }

    public class InventoryItem : ItemBase // An owned item.
    {
        public int CharItemID { get; } // Id of this copy, needed in bank and sell packets. JSON CharItemID.
        public bool Equipped { get; } // Worn. JSON bEquip.
        public bool Wearing { get; } // Worn as a cosmetic, which can differ from Equipped. ? Meaning taken from log lines; JSON name not shown.
        public int EnhancementLevel { get; } // Level of its enhancement, 0 when not enhanced. JSON EnhLvl.
        public int EnhancementPatternID { get; } // Enhancement type (Fighter, Lucky and so on). ? JSON name not shown.
        public int ProcID { get; } // Special weapon enhancement (Forge and Awe kinds). ? JSON name not shown, ProcID is a guess. Scripts pass it to a method that takes any object, so int or int? both fit.
    }

    public enum ItemCategory // Names match the game's sType without spaces.
    {
        Unknown, // No match.
        Amulet, // Amulet.
        Armor, // Armor.
        Axe, // Weapon.
        Bow, // Weapon.
        Cape, // Cape.
        Class, // Class.
        Dagger, // Weapon.
        Enhancement, // Enhancement sold by a shop.
        FloorItem, // House item.
        Gauntlet, // Weapon.
        Gun, // Weapon.
        HandGun, // Weapon.
        Helm, // Helm.
        House, // House.
        Item, // Misc item.
        Mace, // Weapon.
        Misc, // ? Used in one switch only.
        Necklace, // Necklace.
        Note, // Misc item.
        Pet, // Pet.
        Polearm, // Weapon.
        QuestItem, // Misc item.
        Resource, // Misc item.
        Rifle, // Weapon.
        ServerUse, // Boosts and other items used on the server.
        Staff, // Weapon.
        Sword, // Weapon.
        WallItem, // House item.
        Wand, // Weapon.
        Whip, // Weapon.
    }

    public enum BoostType // Kinds of boost item.
    {
        Gold, // Gold.
        Class, // Class points.
        Reputation, // Reputation.
        Experience, // Experience.
    }
}

namespace Skua.Core.Models.Shops
{
    public class ShopItem : ItemBase // An item for sale.
    {
        public int ShopItemID { get; } // Id of this entry in the shop. JSON ShopItemID.
        public int Cost { get; } // Price in gold, or in AC when Coins is true. JSON iCost.
        public int Level { get; } // Level needed. JSON iLvl.
        public string Faction { get; } // Faction needed, "None" for none. ? JSON name not shown, sFaction is a guess.
        public int RequiredReputation { get; } // Reputation points needed. JSON iReqRep.
        public List<ItemBase> Requirements { get; } // Items a merge shop takes. JSON turnin.
    }

    public class ShopInfo // ? Never named by a script. Only the element type of IScriptShop.LoadedCache. It must exist and nothing more is known.
    {
    }
}

namespace Skua.Core.Models.Quests
{
    public class Quest // A quest from the server. Scripts also build one with JToken.ToObject<Quest>() from the names below. A generator script sets a private field "_reqCache" (List<ItemBase>, behind Requirements) by reflection.
    {
        public Quest() { } // Scripts build quests with an object initializer.
        public List<ItemBase> AcceptRequirements { get; set; } // Items needed to accept. JSON oReqd, an object keyed by item id.
        public bool Active { get; } // Accepted. ? Our runner reads it from the JSON field status.
        public string Description { get; set; } // JSON sDesc.
        public string EndText { get; set; } // Text after turning in. JSON sEndText.
        public string Field { get; set; } // Achievement field of a daily quest, for example "id0". JSON sField.
        public int Gold { get; set; } // Gold reward. JSON iGold.
        public int ID { get; set; } // JSON QuestID.
        public int Index { get; set; } // Bit in that field. JSON iIndex.
        public int Level { get; set; } // Level needed. JSON iLvl.
        public string Name { get; set; } // JSON sName.
        public bool Once { get; set; } // Can be done one time. JSON bOnce, "1" or "0".
        public int RequiredClassID { get; set; } // Class needed. JSON iClass.
        public int RequiredClassPoints { get; set; } // JSON iReqCP.
        public int RequiredFactionId { get; set; } // 1 or less for none. JSON FactionID.
        public int RequiredFactionRep { get; set; } // JSON iReqRep.
        public List<ItemBase> Requirements { get; } // Items to turn in, with quantities. JSON oItems keyed by item id, quantities from turnin [{ItemID, iQty}].
        public List<ItemBase> Rewards { get; set; } // Reward items. JSON oRewards, whose "itemsC" part holds the choice rewards.
        public List<SimpleReward> SimpleRewards { get; set; } // Reward ids with type and rate.
        public int Slot { get; set; } // Story slot, below 0 for none. JSON iSlot.
        public string Status { get; set; } // JSON status. Scripts only set it to null. ? In our runner "c" means it can be completed and any value means accepted.
        public bool Upgrade { get; set; } // Members only. JSON bUpg, "1" or "0".
        public int Value { get; set; } // Story value this quest sets. JSON iValue.
        public int XP { get; set; } // Experience reward. JSON iExp.
    }

    public class QuestData // One quest of the quest cache file. Same meaning as in Quest; the JSON uses these property names.
    {
        public List<ItemBase> AcceptRequirements { get; set; } // Items needed to accept.
        public string Field { get; set; } // Achievement field.
        public int Gold { get; set; } // Gold reward.
        public int ID { get; set; } // Quest id.
        public int Index { get; set; } // Bit in that field.
        public int Level { get; set; } // Level needed.
        public string Name { get; set; } // Name.
        public bool Once { get; set; } // Can be done one time.
        public int RequiredClassID { get; set; } // Class needed.
        public int RequiredClassPoints { get; set; } // Class points needed.
        public int RequiredFactionId { get; set; } // Faction needed.
        public int RequiredFactionRep { get; set; } // Reputation needed.
        public List<ItemBase> Requirements { get; set; } // Items to turn in.
        public List<ItemBase> Rewards { get; set; } // Reward items.
        public List<SimpleReward> SimpleRewards { get; set; } // Reward ids with type and rate.
        public int Slot { get; set; } // Story slot.
        public bool Upgrade { get; set; } // Members only.
        public int Value { get; set; } // Story value.
        public int XP { get; set; } // Experience reward.
    }

    public class SimpleReward // A reward without item details.
    {
        public int ID { get; set; } // Item id. JSON ItemID.
        public string Name { get; set; } // Item name.
        public int Type { get; set; } // 2 is a choice reward. JSON iType.
        public int MaxStack { get; set; } // Most that can be held. ? JSON name not shown.
    }
}

namespace Skua.Core.Models.Monsters
{
    public class Monster // A monster of the map.
    {
        public int ID { get; } // Kind of monster. JSON MonID.
        public int MapID { get; } // This one monster in this map. JSON MonMapID.
        public string Name { get; } // JSON strMonName.
        public string Race { get; } // JSON sRace.
        public string Cell { get; } // Cell it stands in. JSON strFrame.
        public int HP { get; } // JSON intHP.
        public int MaxHP { get; } // JSON intHPMax.
        public int State { get; } // 0 dead, 1 idle, 2 in combat. JSON intState.
        public bool Alive { get; } // HP and State say it lives.
    }
}

namespace Skua.Core.Models.Players
{
    public class PlayerInfo // Another player of the room.
    {
        public PlayerInfo() { } // An empty player.
        public string Cell { get; } // JSON strFrame.
        public string Pad { get; } // JSON strPad.
        public int HP { get; } // JSON intHP.
    }

    public class PlayerStats // Combat stats of the player, from the game's stat object. ? JSON names are not shown by scripts.
    {
        public PlayerStats() { } // Stats that are all 0.
        public float CriticalChance { get; } // Used as "?? 0f". ? float is the natural fit; whether it is a fraction or a percent is not shown.
        public float CriticalMultiplier { get; } // Used as "?? 0f". ? float is the natural fit; whether it is a fraction or a percent is not shown.
        public float EvasionChance { get; } // Used as "?? 0f". ? float is the natural fit; whether it is a fraction or a percent is not shown.
        public float Haste { get; } // Used as "?? 0f". ? float is the natural fit; whether it is a fraction or a percent is not shown.
        public int Strength { get; } // Strength. ? Number type not shown: scripts put all of these in one switch that yields a number.
        public int Intellect { get; } // Intellect. ? Number type not shown: scripts put all of these in one switch that yields a number.
        public int Endurance { get; } // Endurance. ? Number type not shown: scripts put all of these in one switch that yields a number.
        public int Dexterity { get; } // Dexterity. ? Number type not shown: scripts put all of these in one switch that yields a number.
        public int Wisdom { get; } // Wisdom. ? Number type not shown: scripts put all of these in one switch that yields a number.
        public int Luck { get; } // Luck. ? Number type not shown: scripts put all of these in one switch that yields a number.
        public int AttackPower { get; } // Attack Power. ? Number type not shown: scripts put all of these in one switch that yields a number.
        public int SpellPower { get; } // Spell Power. ? Number type not shown: scripts put all of these in one switch that yields a number.
    }
}

namespace Skua.Core.Models.Auras
{
    public class Aura // A buff or debuff.
    {
        public string Name { get; } // JSON nam.
        public float Value { get; } // Stack count or strength. JSON val. Scripts write "?.Value ?? 0f" and cast to int.
        public int Duration { get; } // Seconds. JSON dur.
        public int RemainingTime { get; } // Seconds left.
        public long UnixTimeStamp { get; } // When it was applied, in milliseconds. JSON ts.
    }
}

namespace Skua.Core.Models.Factions
{
    public class Faction // Reputation with one faction.
    {
        public string Name { get; } // JSON sName.
        public int Rank { get; } // 1 to 10. JSON iRank.
        public int Rep { get; } // Points earned inside the current rank. JSON iSpillRep. ? JSON name matched through our test data.
        public int RemainingRep { get; } // Points still missing to the next rank. JSON iRepToRank. ? As above; the script's own name for it is "remaining", 302500 when unknown.
    }
}

namespace Skua.Core.Models.Servers
{
    public class Server // A game server. ? JSON names are not shown by scripts.
    {
        public string IP { get; } // Host name.
        public int MaxPlayers { get; } // Capacity.
        public string Name { get; } // For example "Twilly".
        public bool Online { get; } // Accepts logins.
        public int PlayerCount { get; } // Players online.
        public int Port { get; } // TCP port.
    }
}

namespace Skua.Core.Models.Skills
{
    public enum SkillUseMode // How a rotation treats a skill on cooldown.
    {
        UseIfAvailable, // Skip it.
        WaitForCooldown, // Wait for it.
    }

    public enum ClassUseMode // Saved rotations keyed by name in AdvancedSkills.json.
    {
        Base, // Normal.
        Def, // Defensive.
        Solo, // Single target.
    }
}

namespace Skua.Core.Options
{
    public interface IOption // One option of any type.
    {
        string Name { get; } // Key.
        Type Type { get; } // typeof(T) of the option.
        string Category { get; } // MultiOptions field it came from, "Options" for plain ones. ? Set by the client.
    }

    public class Option<T> : IOption // One option of type T (bool, int, string or an enum).
    {
        public Option(string name, string displayName, string description, T? defaultValue = default, bool transient = false) { } // Key, label, help text, default value, and whether to skip saving it. transient is passed by name. An option with the name " " is only a line of text.
        public string Name { get; } // Key.
        public Type Type { get; } // Implements IOption: typeof(T).
        public string Category { get; } // Implements IOption.
    }
}

namespace Skua.Core.ViewModels
{
    public class InputDialogViewModel // A dialog that asks for one line of text.
    {
        public InputDialogViewModel(string title, string message, bool numeric) { } // numeric allows digits only. ? Parameter names are not shown.
        public InputDialogViewModel(string title, string message, string hint, bool numeric) { } // Same, with a hint line below the message. ? Parameter names are not shown.
        public string DialogTextInput { get; } // What the user typed.
    }
}

namespace Skua.Core.Utils
{
    public static class Extensions // ? The class name is not shown; only the methods are used.
    {
        public static string Join(this IEnumerable<string> values, string separator) => ""; // string.Join as an extension. ? One script passes a char, see the overload.
        public static string Join(this IEnumerable<string> values, char separator) => ""; // Same, with a char.
        public static void ForEach<T>(this IEnumerable<T> values, Action<T> action) { } // Runs the action for each element, for sequences that are not a List.
    }
}

namespace Skua.Core.Scripts
{
    public static class ScriptsNamespace // ? Placeholder: scripts import this namespace and use nothing from it, but it has to exist.
    {
    }
}

namespace Skua.Core.Threading
{
    public static class ThreadingNamespace // ? Placeholder: scripts import this namespace and use nothing from it, but it has to exist.
    {
    }
}

namespace System.Windows.Forms
{
    // Windows Forms. Not part of the script API, but CoreBots.cs and so nearly every script needs these to compile
    // outside Windows. Only a joke and a developer tool run them, so members may do nothing.
    public class Control : IDisposable // ? Base class of the two below. Never named by a script.
    {
        public event EventHandler Paint; // ? Delegate type not shown; the handler takes (sender, e).
        public ControlCollection Controls { get; } // Child controls.
        public DockStyle Dock { get; set; } // Side it sticks to.
        public Color ForeColor { get; set; } // System.Drawing.Color.
        public Color BackColor { get; set; } // System.Drawing.Color.
        public string Text { get; set; } // Title.
        public Size Size { get; set; } // System.Drawing.Size.
        public object Invoke(Delegate method) => null; // Runs the delegate on the window's thread.
        public void Dispose() { } // Called directly.
    }

    public class ControlCollection // ? Never named by a script. Type of Control.Controls.
    {
        public void Add(Control control) { } // Adds a child.
    }

    public class Form : Control // A window.
    {
        public Form() { } // Made with an object initializer.
        public event EventHandler Shown; // Raised when the window appears.
        public FormStartPosition StartPosition { get; set; } // First position.
        public FormBorderStyle FormBorderStyle { get; set; } // Border.
        public bool MaximizeBox { get; set; } // Show the maximize button.
        public bool MinimizeBox { get; set; } // Show the minimize button.
        public void Close() { } // Closes it.
    }

    public class ProgressBar : Control // A progress bar.
    {
        public ProgressBar() { } // Made with an object initializer.
        public int Minimum { get; set; } // Lowest value.
        public int Maximum { get; set; } // Highest value.
        public int Value { get; set; } // Current value.
        public ProgressBarStyle Style { get; set; } // Look.
    }

    public delegate void MethodInvoker(); // A method without arguments.

    public static class Application // The window loop.
    {
        public static void Run(Form form) { } // Shows the window until it closes.
    }

    public static class MessageBox // A plain message box.
    {
        public static DialogResult Show(string text, string caption, MessageBoxButtons buttons, MessageBoxIcon icon) => default; // Shows it and returns the answer.
    }

    public enum DialogResult // Answers. Shares its name with Skua.Core.Models.DialogResult, so scripts write the full name.
    {
        Yes, // Yes.
    }

    public enum MessageBoxButtons // Button sets.
    {
        OK, // OK.
        YesNo, // Yes and No.
    }

    public enum MessageBoxIcon // Icons.
    {
        Question, // Question mark.
        Information, // Information sign.
    }

    public enum FormStartPosition // Window position.
    {
        CenterScreen, // Middle of the screen.
    }

    public enum FormBorderStyle // Window border.
    {
        FixedDialog, // Not resizable.
    }

    public enum DockStyle // Sides.
    {
        Top, // Top.
    }

    public enum ProgressBarStyle // Looks.
    {
        Continuous, // One solid bar.
    }
}

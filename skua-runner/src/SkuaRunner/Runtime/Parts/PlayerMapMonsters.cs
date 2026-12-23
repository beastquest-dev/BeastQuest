using System.Drawing;
using System.Text.Json.Nodes;
using Newtonsoft.Json.Linq;
using Skua.Core.Interfaces;
using Skua.Core.Models;
using Skua.Core.Models.Items;
using Skua.Core.Models.Monsters;
using Skua.Core.Models.Players;

namespace SkuaRunner.Runtime.Parts;

/// <summary>Shared plumbing for every IScript* implementation: access to the bot, BeastQuest and sleeps.</summary>
internal abstract class BotPart
{
    protected BotPart(SkuaBot bot)
    {
        Bot = bot;
    }

    protected SkuaBot Bot { get; }
    protected GameHost Host => Bot.Host;
    protected ScriptRuntime Runtime => Bot.Runtime;

    /// <summary>A <c>world.*</c> game object as T, cached until the next action or event.</summary>
    protected T Obj<T>(string path, T def) => Host.Object(path, def);

    /// <summary>Same as <see cref="Obj{T}"/> but always read fresh (values that move on their own).</summary>
    protected T Fresh<T>(string path, T def) => Host.Object(path, def, cache: false);

    /// <summary>Sleeps, and wakes on stop.</summary>
    protected void Pause(int ms) => Runtime.Sleep(ms);

    protected bool Retry(Func<bool> operation, int? attempts = null)
    {
        int limit = attempts ?? Bot.Options.MaximumTries;
        for (int attempt = 0; attempt < limit && !Bot.ShouldExit; attempt++)
        {
            if (attempt > 0) Pause(Bot.Options.ActionDelay);
            if (operation()) return true;
        }
        return false;
    }

    /// <summary>A setter BeastQuest has no route for: fail loudly with the member name.</summary>
    protected static NotAllowedException Refused(string member)
        => new($"not allowed by BeastQuest: {member} writes game memory directly");
}

[CoverMembersOf(typeof(IScriptPlayer))]
internal sealed partial class PlayerPart : BotPart, IScriptPlayer
{
    public PlayerPart(SkuaBot bot) : base(bot) { }

    private JsonObject P => Host.Player;

    public int ID => GameHost.Has(P, "uid") ? GameHost.Int(P, "uid") : Obj("world.myAvatar.uid", 0);
    public int XP => GameHost.Has(P, "xp") ? GameHost.Int(P, "xp") : Obj("world.myAvatar.objData.intExp", 0);
    public int RequiredXP => Obj("world.myAvatar.objData.intExpToLevel", 0);
    public string Cell => GameHost.Str(Host.MapState, "cell");
    public string Pad => GameHost.Str(Host.MapState, "pad");

    [Partial("from BeastQuest's state (the game's objServerInfo.sIP)")]
    public string ServerIP => GameHost.Str(P, "server_ip");

    public bool Playing => LoggedIn && Alive;
    public bool Alive => GameHost.Bool(P, "alive");
    public bool InCombat => State == 2;
    public bool LoggedIn => GameHost.Bool(P, "logged_in");
    public string Username => GameHost.Str(P, "username");

    [Partial("always empty: BeastQuest never sends the account password to the runner")]
    public string Password => string.Empty;

    public string Guild => Obj("world.myAvatar.objData.guild.Name", string.Empty);
    public bool Kicked => Host.FlashBool("isTemporarilyKicked");

    /// <summary>The game's intState: 0 dead or not loaded, 1 idle, 2 in combat. Read from BeastQuest's state.</summary>
    public int State
    {
        get
        {
            JsonObject p = P;
            if (!GameHost.Bool(p, "logged_in") || !GameHost.Bool(p, "alive"))
                return 0;
            return GameHost.Bool(p, "in_combat") ? 2 : 1;
        }
    }

    public bool IsMember => GameHost.Has(P, "member") ? GameHost.Bool(P, "member") || GameHost.Int(P, "member") > 0 : Obj("world.myAvatar.objData.iUpgDays", -1) >= 0;
    public int Health => GameHost.Int(P, "hp");
    public int MaxHealth => GameHost.Int(P, "max_hp");
    public int Mana => GameHost.Int(P, "mp");
    public int MaxMana => GameHost.Int(P, "max_mp");
    public int Level => GameHost.Int(P, "level");
    public int Gold => GameHost.Int(P, "gold");
    public int Coins => GameHost.Has(P, "coins") ? GameHost.Int(P, "coins") : Obj("world.myAvatar.objData.intCoins", 0);
    public int CurrentClassRank => GameHost.Has(P, "class_rank") ? GameHost.Int(P, "class_rank") : Obj("world.myAvatar.objData.iRank", 0);

    public InventoryItem? CurrentClass => Playing ? Bot.Inventory.Items.Find(i => i.Category == ItemCategory.Class && i.Equipped) : null;

    /// <summary>
    /// The targeted monster: its definition (objData) with the live values (dataLeaf) on top.
    /// A dead target is dropped as it is read.
    /// </summary>
    [Partial("from BeastQuest's state (player.target), or the game's target objects on an older BeastQuest; a player target reads as an empty monster")]
    public Monster? Target
    {
        get
        {
            // BeastQuest's state carries the target (player.target, null for none or a player); an older
            // BeastQuest without that field gets the game's own target objects read.
            if (P["target"] is JsonObject t && GameHost.Int(t, "mon_map_id") > 0)
            {
                Monster fromState = new()
                {
                    MapID = GameHost.Int(t, "mon_map_id"),
                    ID = GameHost.Int(t, "mon_id"),
                    Name = GameHost.Str(t, "name"),
                    Cell = GameHost.Str(t, "cell"),
                    HP = GameHost.Int(t, "hp"),
                    MaxHP = GameHost.Int(t, "max_hp"),
                    State = t["state"] is null ? (GameHost.Int(t, "hp") > 0 ? 1 : 0) : GameHost.Int(t, "state"),
                };
                if (MapDefaults(fromState) is { } def)
                {
                    fromState.Race = def.Race;
                    fromState.FileName = def.FileName;
                }
                if (!fromState.Alive)
                    Bot.CombatImpl.CancelTarget();
                return fromState;
            }
            // The state says there is no monster target (none, or a player): no game read needed.
            if (P.ContainsKey("target"))
                return new Monster();
            JObject merged = new();
            if (GameHost.Parse<JObject?>(Host.Object("world.myAvatar.target.objData", cache: false), null) is JObject data)
                merged.Merge(data);
            if (GameHost.Parse<JObject?>(Host.Object("world.myAvatar.target.dataLeaf", cache: false), null) is JObject leaf)
                merged.Merge(leaf);
            if (!merged.HasValues || merged["MonMapID"] is null)
                return new Monster();
            Monster target = merged.ToObject<Monster>() ?? new Monster();
            if (!target.Alive)
                Bot.CombatImpl.CancelTarget();
            return target;
        }
    }

    private Monster? MapDefaults(Monster m) => Bot.Monsters.MapMonsters.Find(x => x.MapID == m.MapID);

    /// <summary>Whether there is a living target; a player target counts, as BeastQuest's hasTarget does.</summary>
    [Partial("from BeastQuest's state: a living monster target, or a player target")]
    public bool HasTarget
    {
        get
        {
            if (!P.ContainsKey("target"))
                return Host.FlashBool("hasTarget");
            if (GameHost.Bool(P, "target_is_player"))
                return true;
            return Target is { } t && t.Alive;
        }
    }

    [Partial("BeastQuest's state: items loaded, no map load, avatar art drawn")]
    public bool Loaded => GameHost.Has(P, "loaded") ? LoggedIn && GameHost.Bool(P, "loaded") : LoggedIn && !Host.FlashBool("isMapLoading");

    public int AccessLevel
    {
        get => Obj("world.myAvatar.objData.intAccessLevel", 0);
        set => throw Refused("Player.AccessLevel set");
    }

    public PlayerStats? Stats => Obj<PlayerStats?>("world.myAvatar.dataLeaf.sta", null);
    public bool AFK => GameHost.Bool(P, "afk");
    public int X => GameHost.Has(P, "x") ? GameHost.Int(P, "x") : Fresh("world.myAvatar.pMC.x", 0);
    public int Y => GameHost.Has(P, "y") ? GameHost.Int(P, "y") : Fresh("world.myAvatar.pMC.y", 0);
    public Point Position => new(X, Y);

    public int Scale
    {
        get => Obj("world.SCALE", 0);
        set => throw Refused("Player.Scale set");
    }

    public int WalkSpeed
    {
        get => Obj("world.WALKSPEED", 8);
        set => Host.Soft("options.set", new JsonObject { ["walk_speed_enabled"] = value != 8, ["walk_speed"] = value });
    }

    public void Goto(string name) => Host.Flash("goTo", name);

    /// <summary>Sets the spawn point (BeastQuest's setSpawnPoint takes the cell the player stands in).</summary>
    [Partial("BeastQuest sets the spawn point to the current cell; a different cell and pad are logged and ignored")]
    public void SetSpawnPoint(string cell, string pad)
    {
        if (!string.Equals(cell, Cell, StringComparison.OrdinalIgnoreCase))
            Runtime.LogDebug($"SetSpawnPoint({cell}, {pad}) sets the current cell {Cell} instead");
        Host.Flash("setSpawnPoint");
    }

    internal void SetSpawnPoint() => Host.Flash("setSpawnPoint");

    [Partial("walks at the game's speed; the speed argument is ignored")]
    public void WalkTo(int x, int y, int speed = 8)
    {
        Host.Soft("map.walk", new JsonObject { ["x"] = x, ["y"] = y }, TimeSpan.FromSeconds(10));
        Bot.WaitImpl.ForPlayerPosition(x, y);
    }

    public void Rest(bool full = false)
    {
        Host.Soft("combat.rest", new JsonObject { ["full"] = full }, full ? TimeSpan.FromSeconds(30) : (TimeSpan?)null);
    }
}

[CoverMembersOf(typeof(IScriptMap))]
[MissingNote("FindMapItems", "needs the map SWF decompiled; no macOS route yet")]
[MissingNote("ClearMapItemsCache", "belongs to FindMapItems, which is missing")]
internal sealed partial class MapPart : BotPart, IScriptMap
{
    private bool _warnedJump;
    private readonly object _defsLock = new();
    private Dictionary<int, (int MonId, string Race, string File)> _monsterDefs = new();

    public MapPart(SkuaBot bot) : base(bot) { }

    public string LastMap { get; set; } = string.Empty;
    public string FilePath { get; set; } = string.Empty;

    public string FileName => Path.GetFileName(FilePath);

    [Partial("the map name; BeastQuest does not offer the area list's title")]
    public string FullName => Loaded ? Name : string.Empty;

    public string Name => GameHost.Str(Host.MapState, "name");
    public bool Loading => GameHost.Has(Host.Player, "map_loading") ? GameHost.Bool(Host.Player, "map_loading") : Host.FlashBool("isMapLoading");
    public int RoomID => GameHost.Int(Host.MapState, "room_id");
    public int PlayerCount => Obj("world.areaUsers.length", 0);
    public List<string>? PlayerNames => Obj("world.areaUsers", new List<string>());

    public List<PlayerInfo>? Players => Obj("world.uoTree", new Dictionary<string, PlayerInfo>()).Values.ToList();

    public List<PlayerInfo>? CellPlayers
    {
        get
        {
            string cell = Bot.Player.Cell;
            return Players?.FindAll(p => p.Cell == cell);
        }
    }

    [Partial("no map load in progress; BeastQuest covers the connection screen")]
    public bool Loaded => Bot.Player.LoggedIn && !Loading;

    public List<string> Cells => (Host.MapState["cells"] as JsonArray)?.Select(c => c?.ToString() ?? string.Empty).Where(c => c.Length > 0).ToList()
                                 ?? new List<string>();

    [Partial("clientOnly is ignored (logged once a run): the jump always goes to the server, so the game and the server agree on where you are")]
    public void Jump(string cell, string pad, bool autoCorrect = true, bool clientOnly = false)
    {
        if (clientOnly && !_warnedJump)
        {
            Runtime.LogInfo("Map.Jump clientOnly is ignored because BeastQuest always informs the server.");
            _warnedJump = true;
        }
        Host.Soft("map.jump", new JsonObject { ["cell"] = cell, ["pad"] = pad, ["auto_correct"] = autoCorrect }, TimeSpan.FromSeconds(10));
        Pause(Bot.Options.ActionDelay);
        Bot.Wait.ForCellChange(cell);
    }

    public void Join(string map, string cell = "Enter", string pad = "Spawn", bool ignoreCheck = false, bool autoCorrect = true)
    {
        if (Bot.Player is not { Playing: true, Loaded: true }) return;
        string zone = map.Split('-', 2)[0];
        bool Arrived() => zone.Equals(Name, StringComparison.OrdinalIgnoreCase);
        if (Arrived()) return; // Also with ignoreCheck: a map is never joined twice.

        string destination = RoomFor(map, zone);
        int tries = Math.Max(1, Bot.Options.JoinMapTries);
        string? why = null;
        for (int attempt = 0; attempt < tries && !Bot.ShouldExit; attempt++)
        {
            Bot.Wait.ForActionCooldown(GameActions.Transfer);
            why = Transfer(destination, cell, pad) ?? why;
            if (Bot.Wait.ForMapLoad(zone) && Arrived())
            {
                Jump(cell, pad, autoCorrect);
                return;
            }
            Jump(Bot.Player.Cell, Bot.Player.Pad);
        }
        if (!Bot.ShouldExit && !Arrived())
            Bot.Log($"Could not join {destination} after {tries} {(tries == 1 ? "try" : "tries")}{(why is null ? "" : $" ({why.TrimEnd('.')})")}. You are still in {Name}.");
    }

    private string RoomFor(string requested, string zone)
    {
        if (!Bot.Options.PrivateRooms) return requested;
        if (requested != zone && !requested.EndsWith("-1e9", StringComparison.Ordinal)) return requested;
        int room = Bot.Options.PrivateNumber;
        return $"{zone}-{(room > 0 ? room : 100000)}";
    }

    /// <summary>The transfer itself: BeastQuest's map.join with the room as given (no private room added).</summary>
    [Partial("waits for the map to load (BeastQuest's map.join is blocking)")]
    public void JoinPacket(string map, string cell = "Enter", string pad = "Spawn")
        => Transfer(map, cell, pad);

    /// <summary>One transfer; the game's own reason when it was refused, otherwise null.</summary>
    private string? Transfer(string map, string cell, string pad)
    {
        Host.Soft("map.join", new JsonObject { ["map"] = map, ["cell"] = cell, ["pad"] = pad, ["private"] = false }, TimeSpan.FromSeconds(25), out string? why);
        return why;
    }

    public PlayerInfo? GetPlayer(string username)
    {
        for (int i = 0; i < 3; i++)
        {
            var users = Fresh("world.uoTree", new Dictionary<string, PlayerInfo>());
            if (users.FirstOrDefault(p => p.Key.Equals(username, StringComparison.OrdinalIgnoreCase)).Value is { } player)
                return player;
            if (i < 2) Pause(Bot.Wait.WAIT_SLEEP);
        }
        return null;
    }

    [Partial("joins the same map and room again")]
    public void Reload()
    {
        int room = GameHost.Int(Host.MapState, "room");
        JoinPacket(room > 0 ? $"{Name}-{room}" : Name, Bot.Player.Cell, Bot.Player.Pad);
    }

    public void GetMapItem(int id)
    {
        Bot.Wait.ForActionCooldown(GameActions.GetMapItem);
        Pause(Bot.Options.ActionDelay);
        Host.Flash("getMapItem", id);
    }

    /// <summary>Packet router: the moveToArea reply lists each monster's MonID, race and file by MonMapID.</summary>
    internal void OnMonsterDefinitions(JArray? monmap, JArray? mondef)
    {
        Dictionary<int, (string Race, string File)> defs = new();
        foreach (JToken d in mondef ?? new JArray())
            if (int.TryParse(d["MonID"]?.ToString(), out int monId))
                defs[monId] = (d["sRace"]?.ToString() ?? string.Empty, d["strMonFileName"]?.ToString() ?? string.Empty);
        Dictionary<int, (int, string, string)> byMapId = new();
        foreach (JToken m in monmap ?? new JArray())
        {
            if (!int.TryParse(m["MonMapID"]?.ToString(), out int mapId) || !int.TryParse(m["MonID"]?.ToString(), out int monId))
                continue;
            (string race, string file) = defs.TryGetValue(monId, out (string, string) def) ? def : (string.Empty, string.Empty);
            byMapId[mapId] = (monId, race, file);
        }
        lock (_defsLock)
            _monsterDefs = byMapId;
    }

    internal (int MonId, string Race, string File) MonsterDef(int mapId)
    {
        lock (_defsLock)
            return _monsterDefs.TryGetValue(mapId, out (int, string, string) def) ? def : (0, string.Empty, string.Empty);
    }
}

[CoverMembersOf(typeof(IScriptMonster))]
internal sealed partial class MonsterPart : BotPart, IScriptMonster
{
    public MonsterPart(SkuaBot bot) : base(bot) { }

    public List<Monster> CurrentMonsters
    {
        get
        {
            string cell = Bot.Player.Cell;
            return MapMonsters.FindAll(m => string.Equals(m.Cell, cell, StringComparison.OrdinalIgnoreCase));
        }
    }

    /// <summary>
    /// Every monster in the map from BeastQuest's state (no game calls). MonID, race and state (0 dead,
    /// 1 idle, 2 in combat) and the file name come from the state; an older BeastQuest without them falls back
    /// to the map's moveToArea reply (needs packets.read) and to 1 for every living monster.
    /// </summary>
    [Partial("on a BeastQuest without monster state, State is 1 for every living monster")]
    public List<Monster> MapMonsters
    {
        get
        {
            List<Monster> list = new();
            foreach (JsonNode? m in Host.Monsters)
            {
                if (m is null)
                    continue;
                int mapId = GameHost.Int(m, "mon_map_id");
                (int defId, string defRace, string file) = Bot.MapImpl.MonsterDef(mapId);
                int hp = GameHost.Int(m, "hp");
                int monId = GameHost.Int(m, "mon_id");
                string race = GameHost.Str(m, "race");
                list.Add(new Monster
                {
                    Name = GameHost.Str(m, "name"),
                    MapID = mapId,
                    ID = monId > 0 ? monId : defId,
                    Race = race.Length > 0 ? race : defRace,
                    FileName = GameHost.Str(m, "file") is { Length: > 0 } fromState ? fromState : file,
                    Cell = GameHost.Str(m, "cell"),
                    HP = hp,
                    MaxHP = GameHost.Int(m, "max_hp"),
                    // A monster with hp left reads at least 1, so a stale intState in BeastQuest's state cannot make a
                    // living monster look dead.
                    State = m["state"] is null ? (GameHost.Bool(m, "alive") ? 1 : 0) : (hp > 0 ? Math.Max(1, GameHost.Int(m, "state")) : 0),
                });
            }
            return list;
        }
    }

    /// <summary>Cells holding a living monster of one of the names; "*" stands for any monster.</summary>
    internal List<string> LivingCells(string[] names)
    {
        var choices = names.Select(name => name.Trim()).ToHashSet(StringComparer.OrdinalIgnoreCase);
        return OccupiedCells(choices.Contains("*") ? null : monster => choices.Contains(monster.Name.Trim()));
    }

    /// <summary>Accept either a monster type or the instance on this map.</summary>
    internal List<string> LivingCells(int id) => OccupiedCells(monster => id == monster.MapID || id == monster.ID);

    private List<string> OccupiedCells(Predicate<Monster>? matches)
    {
        HashSet<string> seen = new(StringComparer.Ordinal);
        List<string> result = new();
        foreach (var monster in MapMonsters)
        {
            if (!monster.Alive || matches?.Invoke(monster) == false) continue;
            if (seen.Add(monster.Cell)) result.Add(monster.Cell);
        }
        return result;
    }

    [Partial("living monsters in the player's cell, from BeastQuest's state")]
    public List<Monster> CurrentAvailableMonsters => CurrentMonsters.FindAll(m => m.Alive);

    public Dictionary<string, List<Monster>> GetCellMonsters() => MapMonsters.GroupBy(m => m.Cell).ToDictionary(g => g.Key, g => g.ToList());
}

using System.Globalization;
using System.Text.Json.Nodes;

namespace SkuaRunner.FakeHost;

/// <summary>
/// The control protocol side of the fake world: the command catalogue with each command's capability and
/// parameter names (unknown parameters are refused with bad_request, as BeastQuest does), the flash.call
/// allowlist, the <c>state</c> sections, and the typed commands the runner uses. Shapes follow
/// docs/CONTROL-PROTOCOL.md and BeastQuest's bot/src/control (state_view.rs, exec.rs, script_cmds.rs).
/// </summary>
public sealed partial class FakeWorld
{
    /// <summary>The player's auras as BeastQuest's state shows them: {name, value, stacks, duration_s, started_ms, remaining_s}.</summary>
    public List<JsonObject> SelfAuras { get; } = new();

    /// <summary>What getCombatState gives for auras: lowercase name to rule value, on the player and on the target.</summary>
    public Dictionary<string, double> RuleAuras { get; } = new();
    public Dictionary<string, double> TargetRuleAuras { get; } = new();

    /// <summary>Skills used, in order.</summary>
    public System.Collections.Concurrent.ConcurrentQueue<int> SkillsUsed { get; } = new();

    /// <summary>Command id to (capability, parameter names). Only what this fake implements.</summary>
    public static readonly IReadOnlyDictionary<string, (string Cap, string[] Params)> Catalogue = new Dictionary<string, (string, string[])>
    {
        ["commands"] = ("read", Array.Empty<string>()),
        ["state"] = ("read", new[] { "sections", "raw" }),
        ["player.cooldowns"] = ("read", Array.Empty<string>()),
        ["quest.values"] = ("read", new[] { "ids" }),
        ["events.subscribe"] = ("read", new[] { "events", "tabs" }),
        ["map.join"] = ("act", new[] { "map", "cell", "pad", "private" }),
        ["map.jump"] = ("act", new[] { "cell", "pad", "auto_correct" }),
        ["map.walk"] = ("act", new[] { "x", "y" }),
        ["combat.attack"] = ("act", new[] { "monster" }),
        ["combat.skill"] = ("act", new[] { "index", "force", "wait" }),
        ["combat.rest"] = ("act", new[] { "full" }),
        ["combat.cancel_target"] = ("act", Array.Empty<string>()),
        ["quest.load"] = ("act", new[] { "ids" }),
        ["quest.accept"] = ("act", new[] { "id" }),
        ["quest.complete"] = ("act", new[] { "id", "item_id", "qty", "special" }),
        ["drops.pickup"] = ("act", new[] { "name", "id" }),
        ["drops.reject"] = ("act", new[] { "name", "id" }),
        ["options.set"] = ("act", new[] { "infinite_range", "provoke_monsters", "enemy_magnet", "lag_killer", "hide_players", "disable_animations", "skip_cutscenes", "walk_speed_enabled", "walk_speed", "anti_counter", "fps" }),
        ["shop.load"] = ("shop", new[] { "id" }),
        ["shop.buy"] = ("trade", new[] { "item", "qty", "shop_id", "item_id", "shop_item_id" }),
        ["shop.sell"] = ("trade", new[] { "item" }),
        ["bank.deposit"] = ("bank", new[] { "items" }),
        ["bank.withdraw"] = ("bank", new[] { "items" }),
        ["packet.send"] = ("packet.send", new[] { "packet", "to" }),
        ["flash.call"] = ("script", new[] { "fn", "args" }),
        ["player.afk_clear"] = ("script", Array.Empty<string>()),
        ["player.pref"] = ("script", new[] { "key", "value" }),
        ["mail.list"] = ("script", new[] { "cursor" }),
        ["chat.local"] = ("script", new[] { "channel", "text", "from" }),
        ["quest.update_client"] = ("script", new[] { "slot", "value" }),
        ["options.lite"] = ("script", new[] { "flags", "hide_monsters" }),
    };

    private static readonly string[] FlashReads =
    {
        "isLoggedIn", "IsAfk", "username", "isMapLoading", "getCells", "playersInMap", "getCellPlayers", "getPlayerCellPad",
        "getPosition", "getCombatState", "isMonsterAvailable", "isMonsterAvailableByMonMapId", "findHuntCell", "hasTarget",
        "getTargetHealth", "getAurasValue", "getMonstersInCell", "getVisibleMonstersInCell", "skillAvailable", "hasItem",
        "hasTempItem", "hasBankItem", "isEquipped", "isShopLoaded", "isQuestLoaded", "isQuestCompletedOnce", "isQuestAvailable",
        "isQuestInProgress", "canCompleteQuest", "areServersLoaded", "isTemporarilyKicked", "getGameObject",
    };

    private static readonly string[] FlashActions =
    {
        "joinMap", "moveToCell", "walkTo", "setSpawnPoint", "goTo", "attackMonster", "attackMonsterByMonMapId", "useSkill",
        "forceUseSkill", "cancelTarget", "cancelAutoAttack", "rest", "equipItem", "equipPotion", "loadQuest", "acceptQuest",
        "completeQuest", "rejectDrop", "getMapItem", "logout", "aggroMonsters", "setInfiniteRange", "setEnemyMagnet",
        "setLagKiller", "setHidePlayers", "setDisableAnimations", "setSkipCutscenes", "setWalkSpeed",
    };

    /// <summary>The getGameObject paths outside world. a script may read (script_cmds.rs EXTRA_OBJECT_PATHS).</summary>
    private static readonly string[] ExtraObjectPaths =
    {
        "ui.mcPopup.currentLabel", "ui.monsterIcon.redX.visible",
        "uoPref.bGoto", "uoPref.bParty", "uoPref.bFriend", "uoPref.bDuel", "uoPref.bGuild", "uoPref.bWhisper",
    };

    private static readonly string[] LiteFlags =
    {
        "bDebugger", "bHideUI", "bMonsType", "bSmoothBG", "bUntargetSelf", "bUntargetDead", "bCustomDrops", "bQuestLog",
        "bBattlepet", "bCachePlayers", "bChatFilter", "bChatUI", "bAuras", "bColorSets", "bDraggable", "bDisChatScroll",
        "bDisDmgDisplay", "bDisSoundFX", "bDisQPopup", "bDisQTracker", "bQuestPin", "bQuestNotif", "bSkillCD", "bDisGround",
        "bDisHealBubble", "bDisAuraAnim", "bHideNames", "bDisDmgStrobe", "bDisMonAnim", "bDisSelfMAnim", "bDisSkillAnim",
        "bDisWepAnim", "bFreezeMons", "bHideMons", "bHidePlayers", "bReaccept", "bCharSelect",
        "debugPacket", "disRed", "vanishMsg", "timeStamps", "disBlue", "chatMinimal", "chatScroll", "disAuraTips",
        "disAuraText", "invertMenu", "warnDecline", "hideDrop", "hideTemp", "openMenu", "dragMode", "lockMode", "animSelf",
        "wepSelf", "showNames", "showShadows", "hideGuild", "hideSelf", "groundSelf", "auraAnimSelf",
    };

    private static readonly string[] StateSections =
        { "player", "map", "monsters", "inventory", "temp_inventory", "bank", "quests", "drops", "skills", "auras", "bot" };

    private readonly Dictionary<int, (bool Accepted, bool CompletedOnce)> _quests = new();
    private bool _shopLoaded;

    /// <summary>Options and Lite flags the runner set, for assertions.</summary>
    public JsonObject Options { get; } = new();
    public JsonObject Lite { get; } = new();

    /// <summary>The flash.call capability a function needs, or null when it is not on the allowlist.</summary>
    public static string? FlashCap(string fn)
    {
        if (FlashReads.Contains(fn))
            return "read";
        if (FlashActions.Contains(fn))
            return "act";
        return fn switch
        {
            "loadShop" => "shop",
            "buyItem" or "buyItemQty" or "buyItemQtyById" or "sellItem" => "trade",
            "transferToBank" or "transferToInv" or "openBank" => "bank",
            _ => null,
        };
    }

    /// <summary>Unknown parameter names are bad_request (section 3.2).</summary>
    public static void CheckParams(string op, JsonObject p)
    {
        string[] known = Catalogue[op].Params;
        foreach ((string name, _) in p)
        {
            if (!known.Contains(name))
                throw new FakeHostError("bad_request", $"{op} has no parameter `{name}`");
        }
    }

    private static string RequireString(JsonObject p, string name)
        => p[name] is JsonValue v && v.TryGetValue(out string? s) ? s : throw new FakeHostError("bad_request", $"missing `{name}`");

    private static int RequireInt(JsonObject p, string name)
        => p[name] is JsonValue v && v.TryGetValue(out int n) ? n : throw new FakeHostError("bad_request", $"missing `{name}`");

    private static int? OptInt(JsonObject p, string name) => p[name] is JsonValue v && v.TryGetValue(out int n) ? n : null;

    // ---------------------------------------------------------------- flash.call

    /// <summary>Answers one allowlisted game call with the string the game call returns.</summary>
    public JsonNode? Flash(string fn, JsonArray args)
    {
        lock (_lock)
        {
            string a0 = Str(args, 0);
            switch (fn)
            {
                case "getGameObject":
                    return GameObject(a0.Trim());
                case "isLoggedIn":
                    return "true";
                case "IsAfk":
                case "isMapLoading":
                case "isTemporarilyKicked":
                    return "false";
                case "areServersLoaded":
                    return "true";
                case "username":
                    return Username;
                case "hasTarget":
                    return Bool(_target is { Alive: true });
                case "getTargetHealth":
                    return (_target?.Hp ?? 0).ToString(CultureInfo.InvariantCulture);
                case "skillAvailable":
                case "getAurasValue":
                    return "0";
                case "isMonsterAvailable":
                    return Bool(Best(m => m.Alive && Matches(m, a0)) is not null);
                case "isMonsterAvailableByMonMapId":
                    return Bool(Best(m => m.Alive && m.MonMapId == Int(args, 0)) is not null);
                case "attackMonster":
                    return Bool(Attack(m => Matches(m, a0)));
                case "attackMonsterByMonMapId":
                    Attack(m => m.MonMapId == Int(args, 0));
                    return "true";
                case "getCombatState":
                    return CombatState(a0 == "true");
                case "useSkill":
                case "forceUseSkill":
                    SkillsUsed.Enqueue(Int(args, 0));
                    return "true";
                case "cancelTarget":
                case "cancelAutoAttack":
                    _target = null;
                    SetPlayerState(1);
                    return "true";
                case "rest":
                    Rests++;
                    OnRest?.Invoke();
                    return "true";
                case "setSpawnPoint":
                case "aggroMonsters":
                case "equipPotion":
                case "setInfiniteRange":
                case "setEnemyMagnet":
                case "setLagKiller":
                case "setHidePlayers":
                case "setDisableAnimations":
                case "setSkipCutscenes":
                case "setWalkSpeed":
                    return "true";
                case "equipItem":
                    Equip(a0);
                    return "true";
                case "getMapItem":
                    Later(() =>
                    {
                        List<JsonObject> found = new();
                        lock (_lock)
                            ServeQuests(found);
                        found.ForEach(SendIn);
                    });
                    return "true";
                case "hasItem":
                    return Bool(Quantity(a0) >= Math.Max(1, Int(args, 1)));
                case "hasTempItem":
                    return Bool(Quantity(a0, temp: true) >= Math.Max(1, Int(args, 1)));
                case "isShopLoaded":
                    return Bool(_shopLoaded);
                case "isQuestLoaded":
                case "isQuestAvailable":
                    return "true";
                case "isQuestInProgress":
                    return Bool(_quests.TryGetValue(Int(args, 0), out var q) && q.Accepted);
                case "isQuestCompletedOnce":
                    return Bool(_quests.TryGetValue(Int(args, 0), out var d) && d.CompletedOnce);
                case "canCompleteQuest":
                    return Bool(CanTurnIn(Int(args, 0)));
                case "openBank":
                    Later(LoadBank);
                    return "true";
                default:
                    Unhandled.Enqueue($"flash.call {fn}{args.ToJsonString()}");
                    return string.Empty;
            }
        }
    }

    private string CombatState(bool withParty)
    {
        JsonObject avatar = (JsonObject)Game["world"]!["myAvatar"]!;
        JsonNode leaf = avatar["dataLeaf"]!;
        LiveMonster? t = _target is { Alive: true } ? _target : null;
        static JsonObject Auras(Dictionary<string, double> from) => new(from.Select(a => KeyValuePair.Create(a.Key,
            (JsonNode?)new JsonObject { ["rule"] = a.Value, ["legacy"] = (int)Math.Ceiling(a.Value), ["secsLeft"] = -1 })));
        JsonObject state = new()
        {
            ["v"] = 2, ["className"] = "Fake Class",
            ["hp"] = leaf["intHP"]!.GetValue<int>(), ["maxHp"] = leaf["intHPMax"]!.GetValue<int>(),
            ["mp"] = avatar["objData"]!["intMP"]!.GetValue<int>(), ["maxMp"] = leaf["intMPMax"]!.GetValue<int>(),
            ["hasTarget"] = t is not null, ["counterAttack"] = false,
            ["selfAuras"] = Auras(RuleAuras),
            ["targetAuras"] = t is null ? new JsonObject() : Auras(TargetRuleAuras),
        };
        if (withParty)
            state["party"] = new JsonArray(new JsonObject { ["hp"] = state["hp"]!.GetValue<int>(), ["maxHp"] = state["maxHp"]!.GetValue<int>() });
        return state.ToJsonString();
    }

    private static bool Matches(LiveMonster m, string name)
        => name == "*" || m.Def.Name.Equals(name.Trim(), StringComparison.OrdinalIgnoreCase);

    private JsonNode? GameObject(string path)
    {
        if (!ExtraObjectPaths.Contains(path))
        {
            if (!path.StartsWith("world.", StringComparison.Ordinal))
                throw new FakeHostError("forbidden", $"getGameObject reads only paths under world. (asked for `{path}`)");
            string[] bad = { "pass", "pword", "token", "login", "mclogin" };
            if (path.Split('.', '[', ']').Any(seg => bad.Any(b => seg.Contains(b, StringComparison.OrdinalIgnoreCase))))
                throw new FakeHostError("forbidden", $"getGameObject may not read `{path}`");
        }
        if (path.Contains("email", StringComparison.OrdinalIgnoreCase))
            return string.Empty;
        try
        {
            if (path.StartsWith("world.questTree", StringComparison.Ordinal))
                RefreshQuestTree();
            return Stringify(GetPath(Game, path)) ?? "null";
        }
        catch (FakeHostError)
        {
            // The game's own walker answers null when a step is missing.
            return "null";
        }
    }

    // ---------------------------------------------------------------- typed commands

    /// <summary>Runs one typed command. Blocking ones wait like BeastQuest's engine and end on a stop.</summary>
    public JsonNode? Command(string op, JsonObject p, CancellationToken stop)
    {
        switch (op)
        {
            case "state":
                return State(p);
            case "player.cooldowns":
                return new JsonObject
                {
                    ["gcd_ms"] = 0,
                    ["skills_ms"] = new JsonArray(0, 0, 0, 0, 0, 0),
                    ["locks_ms"] = new JsonObject(ActionCooldowns.Keys.Select(k => KeyValuePair.Create(k, (JsonNode?)0))),
                };
            case "quest.values":
                JsonObject values = new();
                lock (_lock)
                {
                    foreach (JsonNode? id in p["ids"] as JsonArray ?? throw new FakeHostError("bad_request", "missing `ids`"))
                    {
                        int qid = id!.GetValue<int>();
                        values[qid.ToString(CultureInfo.InvariantCulture)] = QuestValuesOf(qid);
                    }
                }
                return new JsonObject { ["quests"] = values };
            case "map.join":
                return JoinCommand(p, stop);
            case "map.jump":
                string cell = RequireString(p, "cell");
                SentCommands.Enqueue($"{op} {p.ToJsonString()}");
                lock (_lock)
                    JumpCorrectRoom(cell, p["pad"]?.GetValue<string>() ?? "Spawn");
                Thread.Sleep(ServerLatencyMs);
                stop.ThrowIfCancellationRequested();
                return new JsonObject { ["cell"] = cell };
            case "map.walk":
                lock (_lock)
                {
                    Game["world"]!["myAvatar"]!["pMC"]!["x"] = RequireInt(p, "x");
                    Game["world"]!["myAvatar"]!["pMC"]!["y"] = RequireInt(p, "y");
                }
                return new JsonObject { ["x"] = RequireInt(p, "x"), ["y"] = RequireInt(p, "y") };
            case "combat.attack":
                string monster = RequireString(p, "monster");
                lock (_lock)
                {
                    if (!Attack(m => Matches(m, monster)))
                        throw new FakeHostError("not_found", $"no monster `{monster}` in this cell");
                }
                return new JsonObject { ["targeted"] = monster };
            case "combat.skill":
                RequireInt(p, "index");
                return new JsonObject { ["used"] = true };
            case "combat.rest":
            case "combat.cancel_target":
                lock (_lock)
                {
                    _target = null;
                    SetPlayerState(1);
                }
                return new JsonObject();
            case "quest.load":
                lock (_lock)
                {
                    foreach (JsonNode? id in p["ids"] as JsonArray ?? new JsonArray())
                        LoadQuest(id!.GetValue<int>());
                }
                return new JsonObject();
            case "quest.accept":
                int accept = RequireInt(p, "id");
                lock (_lock)
                    _quests[accept] = (true, _quests.TryGetValue(accept, out var qa) && qa.CompletedOnce);
                return new JsonObject { ["id"] = accept };
            case "quest.complete":
                int complete = RequireInt(p, "id");
                SentCommands.Enqueue($"{op} {p.ToJsonString()}");
                TurnIn(complete, OptInt(p, "item_id") ?? -1);
                return new JsonObject { ["id"] = complete };
            case "drops.pickup":
            case "drops.reject":
                int dropId = DropId(p);
                if (op == "drops.pickup")
                {
                    Later(() => PickUp(dropId));
                }
                else
                {
                    lock (_lock)
                        _pendingDrops.Remove(dropId);
                }
                return new JsonObject { ["id"] = dropId };
            case "options.set":
                lock (_lock)
                {
                    foreach ((string key, JsonNode? value) in p)
                        Options[key] = value?.DeepClone();
                    return Options.DeepClone();
                }
            case "options.lite":
                if (p["flags"] is not JsonObject flags && p["hide_monsters"] is null)
                    throw new FakeHostError("bad_request", "give `flags`, `hide_monsters` or both");
                lock (_lock)
                {
                    foreach ((string name, JsonNode? value) in p["flags"] as JsonObject ?? new JsonObject())
                    {
                        if (!LiteFlags.Contains(name))
                            throw new FakeHostError("bad_request", $"`{name}` is not a Lite setting BeastQuest offers");
                        Lite[name] = value?.DeepClone();
                    }
                }
                return new JsonObject { ["set"] = (p["flags"] as JsonObject)?.Count ?? 0 };
            case "mail.list":
                // BeastQuest sends mailList and the answer comes back as a packet.in event.
                SentCommands.Enqueue($"{op} {p.ToJsonString()}");
                int cursor = OptInt(p, "cursor") ?? 0;
                Later(() => SendIn(new JsonObject { ["cmd"] = "mailList", ["before"] = cursor, ["mails"] = new JsonArray(), ["next"] = 0 }));
                return new JsonObject { ["sent"] = true };
            case "chat.local":
                string text = RequireString(p, "text");
                if (p["channel"]?.GetValue<string>() is not ("server" or "event" or "warning" or "guild"))
                    throw new FakeHostError("bad_request", "`channel` must be one of server, event, warning, guild");
                if (text.Length == 0 || text.Length > 500 || text.Any(c => c is '%' or '~' || char.IsControl(c)))
                    throw new FakeHostError("bad_request", "`text` is empty, too long, or holds %, ~ or control characters");
                SentCommands.Enqueue($"{op} {p.ToJsonString()}");
                return new JsonObject { ["sent"] = true };
            case "player.afk_clear":
            case "player.pref":
            case "quest.update_client":
                SentCommands.Enqueue($"{op} {p.ToJsonString()}");
                return new JsonObject { ["sent"] = true };
            case "shop.load":
                int shop = RequireInt(p, "id");
                lock (_lock)
                {
                    _shopLoaded = true;
                    ServeShop(shop);
                }
                return new JsonObject { ["id"] = shop };
            case "shop.buy":
                BuyFromShop(p);
                SentCommands.Enqueue($"{op} {p.ToJsonString()}");
                return new JsonObject();
            case "shop.sell":
                SentCommands.Enqueue($"{op} {p.ToJsonString()}");
                return new JsonObject();
            case "bank.deposit":
            case "bank.withdraw":
                SentCommands.Enqueue($"{op} {p.ToJsonString()}");
                return new JsonObject { ["moved"] = (p["items"] as JsonArray)?.Count ?? 0 };
            case "packet.send":
                string packet = RequireString(p, "packet");
                string cmd = packet.Split('%', StringSplitOptions.RemoveEmptyEntries).ElementAtOrDefault(2) ?? string.Empty;
                if (cmd is "message" or "whisper" or "chatm")
                    throw new FakeHostError("forbidden", "packet.send does not send chat");
                if (p["to"]?.GetValue<string>() == "client")
                    Later(() => Packet("in", packet));
                else
                    HandlePacket(packet);
                return new JsonObject { ["sent"] = true };
            default:
                throw new FakeHostError("unknown_command", $"the fake has no {op}");
        }
    }

    /// <summary>Typed commands that went to the game server or the client (shop, bank, mail, chat), in order.</summary>
    public System.Collections.Concurrent.ConcurrentQueue<string> SentCommands { get; } = new();

    private int DropId(JsonObject p)
    {
        if (OptInt(p, "id") is int id)
            return id;
        string name = RequireString(p, "name");
        lock (_lock)
        {
            return _pendingDrops.Values.FirstOrDefault(d => d.Name.Equals(name, StringComparison.OrdinalIgnoreCase))?.ItemId
                   ?? throw new FakeHostError("not_found", $"no drop `{name}` is waiting");
        }
    }

    private int _joinRequests;

    /// <summary>How many times map.join was asked for, refused ones included.</summary>
    public int JoinRequests => _joinRequests;

    private JsonNode JoinCommand(JsonObject p, CancellationToken stop)
    {
        Interlocked.Increment(ref _joinRequests);
        // The server takes a map name in any case and answers with its own, in lower case.
        string requested = RequireString(p, "map").ToLowerInvariant();
        string name = requested.Split('-')[0];
        lock (_lock)
        {
            if (!_maps.ContainsKey(name))
                throw new FakeHostError("game_error", $"\"{name}\" is not a recognized map name.");
        }
        Thread.Sleep(ServerLatencyMs);
        stop.ThrowIfCancellationRequested();
        Join(requested, p["cell"]?.GetValue<string>() ?? "Enter", p["pad"]?.GetValue<string>() ?? "Spawn");
        lock (_lock)
            return new JsonObject { ["map"] = name, ["room"] = _room };
    }

    // ---------------------------------------------------------------- state

    private JsonObject State(JsonObject p)
    {
        List<string> wanted = (p["sections"] as JsonArray)?.Select(s => s!.GetValue<string>()).ToList() ?? StateSections.ToList();
        bool raw = p["raw"] is JsonValue r && r.GetValue<bool>();
        JsonObject result = new() { ["tab"] = 1 };
        lock (_lock)
        {
            foreach (string section in wanted)
            {
                if (!StateSections.Contains(section))
                    throw new FakeHostError("bad_request", $"unknown section `{section}`");
                result[section] = Section(section, raw);
            }
        }
        result["untrusted_paths"] = new JsonArray();
        return result;
    }

    private JsonNode Section(string section, bool raw)
    {
        JsonObject world = (JsonObject)Game["world"]!;
        JsonObject avatar = (JsonObject)world["myAvatar"]!;
        JsonObject leaf = (JsonObject)avatar["dataLeaf"]!;
        JsonObject data = (JsonObject)avatar["objData"]!;
        switch (section)
        {
            case "player":
                int hp = leaf["intHP"]!.GetValue<int>();
                int state = leaf["intState"]!.GetValue<int>();
                LiveMonster? t = _target is { Alive: true } ? _target : null;
                return new JsonObject
                {
                    ["logged_in"] = true,
                    ["username"] = Username,
                    ["uid"] = 1,
                    ["level"] = leaf["intLevel"]!.GetValue<int>(),
                    ["xp"] = data["intExp"]!.GetValue<int>(),
                    ["hp"] = hp,
                    ["max_hp"] = leaf["intHPMax"]!.GetValue<int>(),
                    ["mp"] = data["intMP"]!.GetValue<int>(),
                    ["max_mp"] = leaf["intMPMax"]!.GetValue<int>(),
                    ["gold"] = data["intGold"]!.GetValue<int>(),
                    ["coins"] = data["intCoins"]!.GetValue<int>(),
                    ["class_name"] = "Fake Class",
                    ["class_rank"] = 10,
                    ["member"] = false,
                    ["alive"] = hp > 0,
                    ["state"] = state,
                    ["in_combat"] = state == 2,
                    ["afk"] = false,
                    ["loaded"] = true,
                    ["map_loading"] = false,
                    ["x"] = avatar["pMC"]!["x"]!.GetValue<int>(),
                    ["y"] = avatar["pMC"]!["y"]!.GetValue<int>(),
                    ["server"] = "Fake",
                    ["server_ip"] = "127.0.0.1",
                    ["target"] = t is null ? null : new JsonObject
                    {
                        ["mon_map_id"] = t.MonMapId, ["mon_id"] = t.Def.MonId, ["name"] = t.Def.Name, ["cell"] = t.Def.Cell,
                        ["hp"] = t.Hp, ["max_hp"] = t.Def.MaxHp, ["state"] = t.Alive ? 1 : 0,
                    },
                    ["target_is_player"] = false,
                    ["target_name"] = t?.Def.Name ?? string.Empty,
                    ["target_hp"] = t?.Hp ?? 0,
                    ["target_max_hp"] = t?.Def.MaxHp ?? 0,
                };
            case "map":
                string name = world["strMapName"]!.GetValue<string>();
                return new JsonObject
                {
                    ["name"] = name,
                    ["room"] = _room,
                    ["room_id"] = _room,
                    ["cell"] = world["strFrame"]!.GetValue<string>(),
                    ["pad"] = world["strPad"]!.GetValue<string>(),
                    ["cells"] = new JsonArray(_maps[name].Cells.Select(c => (JsonNode)c).ToArray()),
                    ["pads"] = new JsonArray("Spawn", "Left", "Right"),
                };
            case "monsters":
                return new JsonArray(_monsters.Select(m => (JsonNode)new JsonObject
                {
                    ["mon_map_id"] = m.MonMapId, ["name"] = m.Def.Name, ["cell"] = m.Def.Cell, ["hp"] = m.Hp, ["max_hp"] = m.Def.MaxHp,
                    ["mon_id"] = m.Def.MonId, ["state"] = m.Alive ? 1 : 0, ["race"] = "None", ["level"] = 1, ["alive"] = m.Alive,
                }).ToArray());
            case "inventory":
                return Items((JsonArray)avatar["items"]!, temp: false, raw);
            case "temp_inventory":
                return Items((JsonArray)avatar["tempitems"]!, temp: true, raw);
            case "bank":
                return Items((JsonArray)world["bankinfo"]!["items"]!, temp: false, raw);
            case "quests":
                return new JsonArray(_quests.Where(q => q.Value.Accepted).Select(q => (JsonNode)new JsonObject
                {
                    ["id"] = q.Key, ["name"] = $"Quest {q.Key}", ["accepted"] = true, ["requirements"] = new JsonArray(),
                }).ToArray());
            case "drops":
                return new JsonArray(_pendingDrops.Values.OrderBy(d => d.ItemId).Select(d => (JsonNode)new JsonObject
                {
                    ["id"] = d.ItemId, ["name"] = d.Name, ["qty"] = d.Quantity, ["ac"] = false, ["category"] = "Item",
                }).ToArray());
            case "skills":
                return new JsonArray(Enumerable.Range(0, 6).Select(i => (JsonNode)new JsonObject
                {
                    ["ref"] = i == 0 ? "aa" : $"a{i}", ["cooldown_ms"] = 0, ["mana"] = 0, ["target"] = "h",
                }).ToArray());
            case "auras":
                return new JsonObject
                {
                    ["self"] = new JsonArray(SelfAuras.Select(a => (JsonNode?)a.DeepClone()).ToArray()),
                    ["target"] = new JsonArray(),
                };
            case "bot":
                return new JsonObject
                {
                    ["running"] = false, ["paused"] = false, ["loaded"] = null, ["steps"] = 0, ["step"] = 0,
                    ["auto_attack"] = false, ["follower"] = false, ["game_loaded"] = true, ["progress"] = null, ["drop_filter"] = null,
                };
            default:
                throw new FakeHostError("bad_request", $"unknown section `{section}`");
        }
    }

    private static JsonArray Items(JsonArray list, bool temp, bool raw) => new(list.OfType<JsonObject>().Select(i =>
    {
        JsonObject item = new()
        {
            ["id"] = i["ItemID"]!.GetValue<int>(),
            ["char_item_id"] = i["CharItemID"]!.GetValue<int>(),
            ["name"] = i["sName"]!.GetValue<string>(),
            ["qty"] = i["iQty"]!.GetValue<int>(),
            ["max_stack"] = i["iStk"]!.GetValue<int>(),
            ["category"] = i["sType"]!.GetValue<string>(),
            ["ac"] = i["bCoins"]!.GetValue<int>() == 1,
            ["equipped"] = i["bEquip"]!.GetValue<int>() == 1,
            ["temp"] = temp,
            ["level"] = i["iLvl"]!.GetValue<int>(),
            ["enh_level"] = i["EnhLvl"]!.GetValue<int>(),
            ["member"] = false,
            ["meta"] = i["sMeta"]!.GetValue<string>(),
        };
        if (raw)
            item["raw"] = i.DeepClone();
        return (JsonNode)item;
    }).ToArray());
}

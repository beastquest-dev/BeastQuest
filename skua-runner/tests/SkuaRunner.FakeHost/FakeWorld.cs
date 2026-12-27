using System.Collections.Concurrent;
using System.Globalization;
using System.Text.Json.Nodes;

namespace SkuaRunner.FakeHost;

/// <summary>An item a monster gives when it dies.</summary>
/// <param name="AddDirectly">True: goes straight into the bag (an addItems packet, like a quest reward).
/// False: a normal drop the bot has to accept (dropItem, then the bot sends getDrop).</param>
public sealed record FakeDrop(int ItemId, string Name, int Quantity, bool Temp, bool AddDirectly = false, int MaxStack = 99999);

public sealed record FakeMonster(int MonId, string Name, string Cell, int MaxHp = 1000, IReadOnlyList<FakeDrop>? Drops = null);

public sealed record FakeMap(string Name, IReadOnlyList<string> Cells, IReadOnlyList<FakeMonster> Monsters);

public sealed record FakeItem(int ItemId, string Name, int Quantity, string Type = "Item", int MaxStack = 99999, bool Equipped = false, int Level = 1);

/// <summary>
/// A small scripted AQW world: one player, maps with monsters that die after a few hits and drop items,
/// an inventory, a temp inventory and a bank. The game object tree (<see cref="Game"/>) answers getGameObject
/// the way the game does (JSON text); FakeWorld.Control.cs answers BeastQuest's typed commands, state and
/// allowlisted game calls from it. Game events go out through <see cref="Emit"/> as BeastQuest's typed
/// events and as packet.in and packet.out text.
///
/// Anything it does not know is recorded in <see cref="Unhandled"/>.
/// </summary>
public sealed partial class FakeWorld
{
    private readonly object _lock = new();
    private readonly Dictionary<string, FakeMap> _maps = new(StringComparer.OrdinalIgnoreCase);
    private readonly List<LiveMonster> _monsters = new();
    private readonly Dictionary<int, FakeDrop> _pendingDrops = new();
    private readonly List<(DateTime Due, Action Action)> _scheduled = new();
    /// <summary>world.lock entries (action to cooldown in ms), as the client keeps them; ts is set when the action's packet goes out.</summary>
    private static readonly Dictionary<string, int> ActionCooldowns = new()
    {
        ["loadShop"] = 200, ["loadEnhShop"] = 200, ["loadHairShop"] = 200, ["equipItem"] = 200, ["unequipItem"] = 200,
        ["buyItem"] = 200, ["sellItem"] = 200, ["getMapItem"] = 200, ["tryQuestComplete"] = 200, ["acceptQuest"] = 200,
        ["doIA"] = 200, ["rest"] = 200, ["who"] = 200, ["tfer"] = 500,
    };

    private Thread? _tick;
    private volatile bool _running;
    private LiveMonster? _target;
    private int _room = 1000;
    private int _charItemId = 5000;

    public FakeWorld(string username = "FakeHero")
    {
        Username = username;
        Game = BuildGame();
        AddMap(new FakeMap("battleon", new[] { "Enter" }, Array.Empty<FakeMonster>()));
        AddMap(new FakeMap("whitemap", new[] { "Enter" }, Array.Empty<FakeMonster>()));
        EnterMap("battleon", "Enter", "Spawn");
    }

    public string Username { get; }

    /// <summary>instance.game in the real client: the root that getGameObject paths start from.</summary>
    public JsonObject Game { get; }

    /// <summary>Damage dealt to the target every 50 ms tick while the player attacks it.</summary>
    public int DamagePerTick { get; set; } = 400;

    /// <summary>How often the runner asked the character to rest.</summary>
    public int Rests { get; private set; }

    /// <summary>Runs on every rest, for example to heal the player with <see cref="SetHp"/>.</summary>
    public Action? OnRest { get; set; }

    /// <summary>Sets the player's health (of 2500).</summary>
    public void SetHp(int hp)
    {
        lock (_lock)
        {
            Game["world"]!["myAvatar"]!["dataLeaf"]!["intHP"] = hp;
            Game["world"]!["uoTree"]![Username.ToLowerInvariant()]!["intHP"] = hp;
        }
    }

    /// <summary>Puts the player in or out of combat, as a monster that attacks on its own does.</summary>
    public void SetCombat(bool fighting)
    {
        lock (_lock) SetPlayerState(fighting ? 2 : 1);
    }

    public int RespawnMs { get; set; } = 300;

    /// <summary>Delay before the "server" answers a packet.</summary>
    public int ServerLatencyMs { get; set; } = 20;

    /// <summary>Set by FakeHost: sends an event (name, data) to the runner if it subscribed to it.</summary>
    internal Action<string, JsonObject>? Emit { get; set; }

    private void Packet(string dir, string text) => Emit?.Invoke(dir == "in" ? "packet.in" : "packet.out", new JsonObject { ["text"] = text });

    public int Kills { get; private set; }

    /// <summary>Game functions, packets and paths the world did not know, for test diagnostics.</summary>
    public ConcurrentQueue<string> Unhandled { get; } = new();

    /// <summary>Every packet the client sent (sfc.send*), in order.</summary>
    public ConcurrentQueue<string> SentPackets { get; } = new();

    public void AddMap(FakeMap map)
    {
        lock (_lock)
            _maps[map.Name] = map;
    }

    public void AddItem(FakeItem item) => AddToList("world.myAvatar.items", item, temp: false);

    public void AddTempItem(FakeItem item) => AddToList("world.myAvatar.tempitems", item, temp: true);

    public void AddBankItem(FakeItem item) => AddToList("world.bankinfo.items", item, temp: false);

    public int Quantity(string name, bool temp = false)
    {
        lock (_lock)
        {
            JsonArray list = (JsonArray)Path(temp ? "world.myAvatar.tempitems" : "world.myAvatar.items")!;
            return list.OfType<JsonObject>().Where(i => string.Equals(i["sName"]?.GetValue<string>(), name, StringComparison.OrdinalIgnoreCase))
                .Sum(i => i["iQty"]?.GetValue<int>() ?? 0);
        }
    }

    public string MapName
    {
        get
        {
            lock (_lock)
                return Game["world"]!["strMapName"]!.GetValue<string>();
        }
    }

    internal void Start()
    {
        _running = true;
        _tick = new Thread(TickLoop) { Name = "fake-world", IsBackground = true };
        _tick.Start();
    }

    internal void Stop() => _running = false;

    private static JsonNode Bool(bool b) => JsonValue.Create(b ? "true" : "false");

    private static string Str(JsonArray args, int i) => i < args.Count ? args[i] switch
    {
        null => string.Empty,
        JsonValue v when v.TryGetValue(out string? s) => s,
        JsonNode n => n.ToJsonString(),
    } : string.Empty;

    private static int Int(JsonArray args, int i) => int.TryParse(Str(args, i), NumberStyles.Integer, CultureInfo.InvariantCulture, out int n) ? n : 0;

    // ---------------------------------------------------------------- object paths (Main.as)

    private sealed class Undefined
    {
        public static readonly Undefined Value = new();
    }

    /// <summary>Main._getObjectS: walks a dotted path; dereferencing null throws like AS3 does.</summary>
    private object? GetPath(JsonNode root, string path)
    {
        object? node = root;
        foreach (string part in path.Split('.'))
        {
            if (node is null || node is Undefined)
                throw new FakeHostError("internal", $"TypeError: Error #1009: cannot read \"{part}\" of null (path {path})");
            node = Child(node, part);
        }
        return node;
    }

    private static object? Child(object? node, string key) => node switch
    {
        JsonObject o => o.TryGetPropertyValue(key, out JsonNode? v) ? v : Undefined.Value,
        JsonArray a when key == "length" => JsonValue.Create(a.Count),
        JsonArray a when int.TryParse(key, out int i) => i >= 0 && i < a.Count ? a[i] : Undefined.Value,
        JsonValue v when key == "length" && v.TryGetValue(out string? s) => JsonValue.Create(s.Length),
        null => throw new FakeHostError("internal", $"TypeError: Error #1009: cannot read \"{key}\" of null"),
        _ => Undefined.Value,
    };

    private JsonNode? Path(string path) => GetPath(Game, path) as JsonNode;

    private static JsonNode? Stringify(object? value) => value switch
    {
        Undefined => null,
        null => "null",
        JsonNode n => n.ToJsonString(),
        _ => null,
    };

    // ---------------------------------------------------------------- packets

    private void HandlePacket(string raw)
    {
        SentPackets.Enqueue(raw);
        Packet("out", raw);
        string[] p = raw.Trim('%').Split('%');
        // %xt%zm%<cmd>%<room>%args...%  ->  ["xt","zm",cmd,room,args...]
        if (p.Length < 4 || p[0] != "xt")
        {
            Unhandled.Enqueue($"packet {raw}");
            return;
        }
        string cmd = p[2];
        string[] a = p.Skip(4).ToArray();
        string lockName = cmd == "cmd" && a.Length > 0 ? a[0] : cmd;
        if (Game["world"]!["lock"]![lockName] is JsonObject actionLock)
            actionLock["ts"] = DateTimeOffset.Now.ToUnixTimeMilliseconds();
        switch (cmd)
        {
            case "cmd" when a.Length >= 3 && a[0] == "tfer":
                string map = a[2];
                string cell = a.Length > 3 && a[3].Length > 0 ? a[3] : "Enter";
                string pad = a.Length > 4 && a[4].Length > 0 ? a[4] : "Spawn";
                Later(() => Join(map, cell, pad));
                break;
            case "moveToCell" when a.Length >= 1:
                MoveToCell(a[0], a.Length > 1 ? a[1] : "Spawn", sendPacket: false);
                break;
            case "getDrop" when a.Length >= 1 && int.TryParse(a[0], out int dropId):
                Later(() => PickUp(dropId));
                break;
            case "updateQuest" when a.Length >= 2 && int.TryParse(a[0], out int slot) && int.TryParse(a[1], out int step) && slot is >= 0 and < 1000 && step is >= 0 and < 36:
                lock (_lock)
                    SetChainStep(slot, step);
                break;
            case "loadBank":
                Later(LoadBank);
                break;
            case "mailList":
                int cursor = a.Length > 1 && int.TryParse(a[1], out int c) ? c : 0;
                Later(() => SendIn(new JsonObject { ["cmd"] = "mailList", ["before"] = cursor, ["mails"] = new JsonArray(), ["next"] = 0 }));
                break;
            case "afk":
            case "restRequest":
            case "aggroMon":
            case "isCheckingAuras":
                break;
            default:
                Unhandled.Enqueue($"packet {raw}");
                break;
        }
    }

    private void Later(Action action, int delayMs = -1)
    {
        lock (_lock)
            _scheduled.Add((DateTime.UtcNow.AddMilliseconds(delayMs < 0 ? ServerLatencyMs : delayMs), action));
    }

    private void SendIn(JsonObject dataObj)
    {
        JsonObject packet = new() { ["t"] = "xt", ["b"] = new JsonObject { ["r"] = -1, ["o"] = dataObj } };
        Packet("in", packet.ToJsonString());
    }

    private void Join(string requested, string cell, string pad)
    {
        string name = requested.Split('-')[0];
        lock (_lock)
        {
            if (!_maps.ContainsKey(name))
            {
                Packet("in", $"%xt%warning%-1%\"{name}\" is not a recognized map name.%");
                return;
            }
            EnterMap(name, cell, pad);
        }
        JsonObject area;
        int room;
        string cellNow, padNow;
        lock (_lock)
        {
            room = _room;
            cellNow = PlayerCell;
            padNow = Game["world"]!["strPad"]!.GetValue<string>();
            area = new JsonObject
            {
                ["cmd"] = "moveToArea",
                ["strMapName"] = name,
                ["strMapFileName"] = $"{name}/town-{name}.swf",
                ["areaName"] = $"{name}-{room}",
                ["areaId"] = room,
                ["monmap"] = new JsonArray(_monsters.Select(m => (JsonNode)new JsonObject
                {
                    ["MonMapID"] = m.MonMapId, ["MonID"] = m.Def.MonId, ["strFrame"] = m.Def.Cell, ["intRSS"] = -1,
                }).ToArray()),
                ["mondef"] = new JsonArray(_monsters.GroupBy(m => m.Def.MonId).Select(g => (JsonNode)new JsonObject
                {
                    ["MonID"] = g.Key, ["strMonName"] = g.First().Def.Name, ["sRace"] = "None",
                    ["strMonFileName"] = $"{g.First().Def.Name}.swf", ["intLevel"] = 1,
                }).ToArray()),
            };
        }
        SendIn(area);
        Emit?.Invoke("map.changed", new JsonObject { ["map"] = name, ["room"] = room, ["cell"] = cellNow, ["pad"] = padNow });
    }

    private void EnterMap(string name, string cell, string pad)
    {
        FakeMap map = _maps[name];
        _room++;
        _target = null;
        JsonObject world = (JsonObject)Game["world"]!;
        world["strMapName"] = name;
        world["curRoom"] = _room;
        world["map"] = new JsonObject
        {
            ["currentScene"] = new JsonObject { ["labels"] = new JsonArray(map.Cells.Select(c => (JsonNode)new JsonObject { ["name"] = c }).ToArray()) },
        };
        _monsters.Clear();
        int mapId = 1;
        foreach (FakeMonster m in map.Monsters)
            _monsters.Add(new LiveMonster(m, mapId++));
        MoveToCell(map.Cells.FirstOrDefault(c => c.Equals(cell, StringComparison.OrdinalIgnoreCase)) ?? map.Cells[0], pad, sendPacket: false);
    }

    private JsonNode? JumpCorrectRoom(string cell, string pad)
    {
        MoveToCell(cell, pad, sendPacket: true);
        return null;
    }

    private void MoveToCell(string cell, string pad, bool sendPacket)
    {
        JsonObject world = (JsonObject)Game["world"]!;
        world["strFrame"] = cell;
        world["strPad"] = pad;
        JsonObject me = (JsonObject)world["uoTree"]![Username.ToLowerInvariant()]!;
        me["strFrame"] = cell;
        me["strPad"] = pad;
        _target = null;
        SetPlayerState(1);
        if (sendPacket)
        {
            string raw = $"%xt%zm%moveToCell%{_room}%{cell}%{pad}%";
            SentPackets.Enqueue(raw);
            Packet("out", raw);
            Emit?.Invoke("cell.changed", new JsonObject { ["map"] = MapName, ["cell"] = cell, ["pad"] = pad });
        }
    }

    private void LoadBank()
    {
        JsonArray items;
        lock (_lock)
            items = (JsonArray)Path("world.bankinfo.items")!.DeepClone();
        SendIn(new JsonObject { ["cmd"] = "loadBank", ["items"] = items });
    }

    // ---------------------------------------------------------------- combat

    private sealed class LiveMonster
    {
        public LiveMonster(FakeMonster def, int monMapId)
        {
            Def = def;
            MonMapId = monMapId;
            Hp = def.MaxHp;
        }

        public FakeMonster Def { get; }
        public int MonMapId { get; }
        public int Hp { get; set; }
        public bool Alive => Hp > 0;
    }

    private string PlayerCell => Game["world"]!["strFrame"]!.GetValue<string>();

    private JsonObject MonsterData(LiveMonster m) => new()
    {
        ["MonID"] = m.Def.MonId,
        ["MonMapID"] = m.MonMapId,
        ["strMonName"] = m.Def.Name,
        ["strFrame"] = m.Def.Cell,
        ["sRace"] = "None",
        ["strMonFileName"] = $"{m.Def.Name}.swf",
        ["intHP"] = m.Hp,
        ["intHPMax"] = m.Def.MaxHp,
        ["intState"] = m.Alive ? 1 : 0,
    };

    private JsonNode MonstersJson(bool inCellOnly)
    {
        string cell = PlayerCell;
        return new JsonArray(_monsters.Where(m => !inCellOnly || (m.Def.Cell.Equals(cell, StringComparison.OrdinalIgnoreCase) && m.Alive))
            .Select(m => (JsonNode)MonsterData(m)).ToArray()).ToJsonString();
    }

    private JsonNode TargetJson()
    {
        if (_target is null || !_target.Alive)
        {
            _target = null;
            return "{}";
        }
        return MonsterData(_target).ToJsonString();
    }

    private LiveMonster? Best(Func<LiveMonster, bool> match)
    {
        string cell = PlayerCell;
        return _monsters.Where(m => m.Def.Cell.Equals(cell, StringComparison.OrdinalIgnoreCase) && match(m))
            .OrderBy(m => m.Alive ? 0 : 1).ThenBy(m => m.Hp).ThenBy(m => m.MonMapId).FirstOrDefault();
    }

    private bool Attack(Func<LiveMonster, bool> match)
    {
        LiveMonster? m = Best(match);
        if (m is null)
            return false;
        _target = m;
        if (m.Alive)
            SetPlayerState(2);
        return true;
    }

    private bool Select(Func<LiveMonster, bool> match)
    {
        LiveMonster? m = Best(match);
        _target = m ?? _target;
        return m is not null;
    }

    private void SetPlayerState(int state)
    {
        JsonObject world = (JsonObject)Game["world"]!;
        world["myAvatar"]!["dataLeaf"]!["intState"] = state;
        world["uoTree"]![Username.ToLowerInvariant()]!["intState"] = state;
    }

    private long _combatTicks;

    private void TickLoop()
    {
        while (_running)
        {
            Thread.Sleep(50);
            List<Action> due = new();
            lock (_lock)
            {
                DateTime now = DateTime.UtcNow;
                for (int i = _scheduled.Count - 1; i >= 0; i--)
                {
                    if (_scheduled[i].Due > now)
                        continue;
                    due.Insert(0, _scheduled[i].Action);
                    _scheduled.RemoveAt(i);
                }
                if (_target is { Alive: true } t && t.Def.Cell.Equals(PlayerCell, StringComparison.OrdinalIgnoreCase))
                {
                    t.Hp = Math.Max(0, t.Hp - DamagePerTick);
                    if (!t.Alive)
                    {
                        due.Add(() => Killed(t));
                    }
                    else if (++_combatTicks % 4 == 0)
                    {
                        // The game's combat message, five a second while fighting: what a real fight sends the
                        // runner as packet.in, and what drives the state mirror's re-reads.
                        int hp = t.Hp, id = t.MonMapId;
                        due.Add(() => SendIn(new JsonObject
                        {
                            ["cmd"] = "ct",
                            ["m"] = new JsonObject { [id.ToString(CultureInfo.InvariantCulture)] = new JsonObject { ["intHP"] = hp } },
                        }));
                    }
                }
            }
            foreach (Action a in due)
            {
                try
                {
                    a();
                }
                catch (Exception e)
                {
                    Unhandled.Enqueue($"fake world error: {e.GetType().Name}: {e.Message}");
                }
            }
        }
    }

    private void Killed(LiveMonster m)
    {
        List<JsonObject> packets = new();
        lock (_lock)
        {
            Kills++;
            if (_target == m)
            {
                _target = null;
                SetPlayerState(1);
            }
            KillLog.Enqueue((Level, MapName, m.Def.Cell));
            packets.Add(new JsonObject { ["cmd"] = "addGoldExp", ["id"] = m.MonMapId, ["typ"] = "m", ["intGold"] = 10, ["intExp"] = XpPerKill });
            GainXp(XpPerKill, packets);
            ServeQuests(packets);
            foreach (FakeDrop d in m.Def.Drops ?? Array.Empty<FakeDrop>())
            {
                if (d.Temp || d.AddDirectly)
                {
                    int now = Add(new FakeItem(d.ItemId, d.Name, d.Quantity, MaxStack: d.MaxStack), d.Temp);
                    packets.Add(new JsonObject
                    {
                        ["cmd"] = "addItems",
                        ["items"] = new JsonObject { [d.ItemId.ToString(CultureInfo.InvariantCulture)] = new JsonObject { ["ItemID"] = d.ItemId, ["iQty"] = d.Quantity, ["iQtyNow"] = now } },
                    });
                }
                else
                {
                    _pendingDrops[d.ItemId] = d;
                    packets.Add(new JsonObject
                    {
                        ["cmd"] = "dropItem",
                        ["items"] = new JsonObject { [d.ItemId.ToString(CultureInfo.InvariantCulture)] = ItemJson(new FakeItem(d.ItemId, d.Name, d.Quantity, MaxStack: d.MaxStack), temp: false, charItemId: 0) },
                    });
                }
            }
        }
        foreach (JsonObject p in packets)
            SendIn(p);
        Emit?.Invoke("monster.killed", new JsonObject { ["mon_map_id"] = m.MonMapId, ["name"] = m.Def.Name, ["cell"] = m.Def.Cell });
        FakeDrop[] offered = (m.Def.Drops ?? Array.Empty<FakeDrop>()).Where(d => !d.Temp && !d.AddDirectly).ToArray();
        if (offered.Length > 0)
        {
            Emit?.Invoke("drop", new JsonObject
            {
                ["items"] = new JsonArray(offered.Select(d => (JsonNode)new JsonObject { ["id"] = d.ItemId, ["name"] = d.Name, ["qty"] = d.Quantity, ["ac"] = false }).ToArray()),
            });
        }
        Later(() =>
        {
            lock (_lock)
                m.Hp = m.Def.MaxHp;
        }, RespawnMs);
    }

    private void PickUp(int itemId)
    {
        int now;
        FakeDrop? drop;
        lock (_lock)
        {
            if (!_pendingDrops.Remove(itemId, out drop))
            {
                Packet("in", "%xt%warning%-1%Item not found in drop list.%");
                return;
            }
            now = Add(new FakeItem(drop.ItemId, drop.Name, drop.Quantity, MaxStack: drop.MaxStack), temp: false);
        }
        SendIn(new JsonObject { ["cmd"] = "getDrop", ["ItemID"] = itemId, ["bSuccess"] = 1, ["iQty"] = drop.Quantity, ["iQtyNow"] = now, ["bBank"] = 0 });
    }

    // ---------------------------------------------------------------- items

    private JsonObject ItemJson(FakeItem item, bool temp, int charItemId) => new()
    {
        ["ItemID"] = item.ItemId,
        ["CharItemID"] = charItemId,
        ["sName"] = item.Name,
        ["sDesc"] = "fake item",
        ["iQty"] = item.Quantity,
        ["iStk"] = item.MaxStack,
        ["sType"] = item.Type,
        ["bTemp"] = temp ? 1 : 0,
        ["bEquip"] = item.Equipped ? 1 : 0,
        ["bUpg"] = 0,
        ["bCoins"] = 0,
        ["bHouse"] = 0,
        ["iLvl"] = item.Level,
        ["EnhLvl"] = 0,
        ["sES"] = item.Type == "Class" ? "ar" : "None",
        ["sLink"] = string.Empty,
        ["sFile"] = string.Empty,
        ["sMeta"] = string.Empty,
    };

    private void AddToList(string path, FakeItem item, bool temp)
    {
        lock (_lock)
        {
            JsonArray list = (JsonArray)Path(path)!;
            list.Add(ItemJson(item, temp, ++_charItemId));
        }
    }

    /// <summary>Adds to the bag or temp bag, stacking by item ID. Returns the new quantity.</summary>
    private int Add(FakeItem item, bool temp)
    {
        JsonArray list = (JsonArray)Path(temp ? "world.myAvatar.tempitems" : "world.myAvatar.items")!;
        JsonObject? existing = list.OfType<JsonObject>().FirstOrDefault(i => i["ItemID"]?.GetValue<int>() == item.ItemId);
        if (existing is null)
        {
            list.Add(ItemJson(item, temp, ++_charItemId));
            return item.Quantity;
        }
        int now = Math.Min(item.MaxStack, existing["iQty"]!.GetValue<int>() + item.Quantity);
        existing["iQty"] = now;
        return now;
    }

    private JsonObject BuildGame()
    {
        string lower = Username.ToLowerInvariant();
        return new JsonObject
        {
            ["sfc"] = new JsonObject { ["isConnected"] = true },
            ["stage"] = new JsonObject { ["frameRate"] = 24 },
            ["serialCmd"] = new JsonObject { ["servers"] = new JsonArray() },
            ["litePreference"] = new JsonObject { ["data"] = new JsonObject { ["dOptions"] = new JsonObject() } },
            ["ui"] = new JsonObject
            {
                ["mcFPS"] = new JsonObject { ["visible"] = false },
                ["mcPopup"] = new JsonObject { ["currentLabel"] = "Init" },
                ["mcInterface"] = new JsonObject { ["areaList"] = new JsonObject { ["title"] = new JsonObject { ["t1"] = new JsonObject { ["text"] = "Players: battleon-1000" } } } },
            },
            ["world"] = new JsonObject
            {
                ["strMapName"] = "battleon",
                ["curRoom"] = _room,
                ["strFrame"] = "Enter",
                ["strPad"] = "Spawn",
                ["mapLoadInProgress"] = false,
                ["WALKSPEED"] = 8,
                ["SCALE"] = 1,
                ["lock"] = new JsonObject(ActionCooldowns.Select(kv => KeyValuePair.Create(kv.Key, (JsonNode?)new JsonObject { ["cd"] = kv.Value, ["ts"] = 0 }))),
                ["questTree"] = new JsonObject(),
                ["bankinfo"] = new JsonObject { ["items"] = new JsonArray() },
                ["shopinfo"] = null,
                ["areaUsers"] = new JsonArray(lower),
                ["actions"] = new JsonObject
                {
                    ["active"] = new JsonArray(Enumerable.Range(0, 6).Select(i => (JsonNode)new JsonObject
                    {
                        ["nam"] = i == 0 ? "Auto attack" : $"Skill {i}",
                        ["ref"] = i == 0 ? "aa" : $"a{i}",
                        ["mp"] = 0,
                        ["cd"] = 0,
                        ["isOK"] = true,
                        ["auto"] = i == 0,
                    }).ToArray()),
                },
                ["uoTree"] = new JsonObject
                {
                    [lower] = new JsonObject
                    {
                        ["uoName"] = lower,
                        ["strUsername"] = Username,
                        ["intHP"] = 2500,
                        ["intHPMax"] = 2500,
                        ["intMP"] = 100,
                        ["intState"] = 1,
                        ["afk"] = false,
                        ["entID"] = 1,
                        ["intLevel"] = 100,
                        ["strFrame"] = "Enter",
                        ["strPad"] = "Spawn",
                        ["tx"] = 480,
                        ["ty"] = 320,
                    },
                },
                ["myAvatar"] = new JsonObject
                {
                    ["uid"] = 1,
                    ["iBankCount"] = 0,
                    ["items"] = new JsonArray(ItemJson(new FakeItem(1, "Fake Class", 1, "Class", 1, Equipped: true), temp: false, charItemId: 1)),
                    ["tempitems"] = new JsonArray(),
                    ["houseitems"] = new JsonArray(),
                    ["factions"] = new JsonArray(),
                    // Achievement fields (ia0, ip6, ...) are all there on a real character, with no bit set here.
                    ["objData"] = new JsonObject(Enumerable.Range(0, 32).Select(n => $"ip{n}").Concat(new[] { "ia0", "ia1", "id0", "im0" })
                        .Select(key => KeyValuePair.Create(key, (JsonNode?)0)))
                    {
                        ["strUsername"] = Username,
                        ["intGold"] = 100000,
                        ["intCoins"] = 0,
                        ["intExp"] = 0,
                        ["intExpToLevel"] = 100,
                        ["intMP"] = 100,
                        ["iBagSlots"] = 200,
                        ["iBankSlots"] = 100,
                        ["iHouseSlots"] = 25,
                        ["intAccessLevel"] = 1,
                        ["iUpgDays"] = 30,
                        ["iRank"] = 1,
                        ["guild"] = null,
                    },
                    ["dataLeaf"] = new JsonObject
                    {
                        ["intHP"] = 2500,
                        ["intHPMax"] = 2500,
                        ["intMPMax"] = 100,
                        ["intLevel"] = 100,
                        ["intState"] = 1,
                        ["afk"] = false,
                        ["sta"] = new JsonObject { ["$cai"] = 0 },
                    },
                    ["pMC"] = new JsonObject
                    {
                        ["x"] = 480,
                        ["y"] = 320,
                        ["pname"] = new JsonObject
                        {
                            ["ti"] = new JsonObject { ["text"] = Username, ["textColor"] = 16777215 },
                            ["tg"] = new JsonObject { ["text"] = string.Empty, ["textColor"] = 16777215 },
                        },
                    },
                },
            },
        };
    }
}

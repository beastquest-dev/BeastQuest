using System.Globalization;
using System.Text.Json.Nodes;
using System.Text.RegularExpressions;

namespace SkuaRunner.FakeHost;

/// <summary>An item a quest asks for or gives.</summary>
public sealed record FakeQuestItem(int ItemId, string Name, int Quantity, bool Temp);

/// <summary>One quest as the server knows it.</summary>
/// <param name="Slot">Quest chain slot (-1: no chain); <paramref name="Value"/> is this quest's step in it.</param>
public sealed record FakeQuest(int Id, string Name, int Slot, int Value, int Xp, int Gold, bool Once, string? Field,
    IReadOnlyList<FakeQuestItem> AcceptRequirements, IReadOnlyList<FakeQuestItem> Requirements, IReadOnlyList<FakeQuestItem> Rewards, int RewardType)
{
    /// <summary>Reads the scripts repo's QuestData.json, by quest id.</summary>
    public static IReadOnlyDictionary<int, FakeQuest> FromQuestData(string file)
    {
        static int N(JsonNode? n) => n is null ? 0 : int.TryParse(n.ToString(), NumberStyles.Integer, CultureInfo.InvariantCulture, out int i) ? i : 0;
        static bool B(JsonNode? n) => n?.ToString() is "1" or "true" or "True";
        static List<FakeQuestItem> Items(JsonNode? list) => (list as JsonArray ?? new JsonArray()).OfType<JsonObject>()
            .Select(i => new FakeQuestItem(N(i["ItemID"]), i["sName"]?.ToString() ?? string.Empty, Math.Max(1, N(i["iQty"])), B(i["bTemp"])))
            .Where(i => i.ItemId > 0).GroupBy(i => i.ItemId).Select(g => g.First()).ToList();

        Dictionary<int, FakeQuest> quests = new();
        foreach (JsonObject q in ((JsonArray)JsonNode.Parse(File.ReadAllText(file))!).OfType<JsonObject>())
        {
            int type = (q["SimpleRewards"] as JsonArray)?.OfType<JsonObject>().Select(r => N(r["iType"])).DefaultIfEmpty(0).Max() ?? 0;
            quests[N(q["ID"])] = new FakeQuest(N(q["ID"]), q["Name"]?.ToString() ?? string.Empty, N(q["Slot"]), N(q["Value"]), N(q["XP"]), N(q["Gold"]),
                B(q["Once"]), q["Field"]?.ToString(), Items(q["AcceptRequirements"]), Items(q["Requirements"]), Items(q["Rewards"]), type);
        }
        return quests;
    }
}

/// <summary>
/// Levels, quests that can be finished, and maps taken from the scripts themselves. All of it is off until a
/// test sets <see cref="Quests"/>, <see cref="Level"/> or calls <see cref="AddMapsFrom"/>.
/// </summary>
public sealed partial class FakeWorld
{
    private const int XpPerLevel = 100;

    /// <summary>The quests the server knows. With this set, a quest needs its items before it can be turned in.</summary>
    public IReadOnlyDictionary<int, FakeQuest>? Quests { get; set; }

    /// <summary>Every kill (and map item) also gives a third of what each accepted quest still needs.</summary>
    public bool KillsServeQuests { get; set; }

    /// <summary>A real server sends quests newer than QuestData.json: a quest with no requirements stands in for one.</summary>
    public bool ServeUnknownQuests { get; set; }

    /// <summary>XP for one kill; a level takes 100.</summary>
    public int XpPerKill { get; set; } = 10;

    /// <summary>Total reputation a faction needs for each rank from 1 to 10.</summary>
    private static readonly int[] RankRep = { 0, 900, 3600, 10000, 22500, 44100, 78400, 129600, 202500, 302500 };

    /// <summary>Adds a faction the player is in; every quest turn-in then gives it <see cref="RepPerTurnIn"/>.</summary>
    public void AddFaction(string name)
    {
        lock (_lock)
        {
            JsonArray factions = (JsonArray)Path("world.myAvatar.factions")!;
            factions.Add(new JsonObject { ["FactionID"] = factions.Count + 2, ["sName"] = name, ["iRank"] = 1, ["iRep"] = 0, ["iSpillRep"] = 0, ["iRepToRank"] = RankRep[1] });
        }
    }

    public int RepPerTurnIn { get; set; } = 60_000;

    public int FactionRank(string name)
    {
        lock (_lock)
            return ((JsonArray)Path("world.myAvatar.factions")!).OfType<JsonObject>().First(f => f["sName"]!.GetValue<string>() == name)["iRank"]!.GetValue<int>();
    }

    public int Gold
    {
        get
        {
            lock (_lock)
                return Path("world.myAvatar.objData.intGold")!.GetValue<int>();
        }
        set
        {
            lock (_lock)
                Game["world"]!["myAvatar"]!["objData"]!["intGold"] = value;
        }
    }

    private void GainRep()
    {
        foreach (JsonObject f in ((JsonArray)Path("world.myAvatar.factions")!).OfType<JsonObject>())
        {
            int total = Math.Min(RankRep[9], f["iRep"]!.GetValue<int>() + RepPerTurnIn);
            int rank = RankRep.Count(r => r <= total);
            f["iRep"] = total;
            f["iRank"] = rank;
            f["iSpillRep"] = total - RankRep[rank - 1];
            f["iRepToRank"] = rank == 10 ? 0 : RankRep[rank] - RankRep[rank - 1];
        }
    }

    /// <summary>Quest turn-ins that went through, in order.</summary>
    public System.Collections.Concurrent.ConcurrentQueue<int> TurnedIn { get; } = new();

    /// <summary>The cells the player killed something in, with the level at that moment.</summary>
    public System.Collections.Concurrent.ConcurrentQueue<(int Level, string Map, string Cell)> KillLog { get; } = new();

    public int Level
    {
        get
        {
            lock (_lock)
                return Game["world"]!["myAvatar"]!["dataLeaf"]!["intLevel"]!.GetValue<int>();
        }
        set
        {
            lock (_lock)
            {
                Game["world"]!["myAvatar"]!["dataLeaf"]!["intLevel"] = value;
                Game["world"]!["myAvatar"]!["objData"]!["intLevel"] = value;
                Game["world"]!["uoTree"]![Username.ToLowerInvariant()]!["intLevel"] = value;
            }
        }
    }

    /// <summary>Adds XP and levels up. Call under the lock; the packets go out after it.</summary>
    private void GainXp(int xp, List<JsonObject> packets)
    {
        JsonObject data = (JsonObject)Game["world"]!["myAvatar"]!["objData"]!;
        int now = data["intExp"]!.GetValue<int>() + xp, level = Level;
        if (level >= 100)
            return;
        int gained = Math.Min(now / XpPerLevel, 100 - level);
        data["intExp"] = now % XpPerLevel;
        if (gained == 0)
            return;
        Level = level + gained;
        packets.Add(new JsonObject { ["cmd"] = "levelUp", ["intLevel"] = level + gained, ["intExpToLevel"] = XpPerLevel });
    }

    // ---------------------------------------------------------------- quests

    private int ChainStep(int slot)
    {
        string digits = Game["world"]!["myAvatar"]!["objData"]![QuestField(slot)]?.GetValue<string>() ?? string.Empty;
        char c = slot % 100 < digits.Length ? digits[slot % 100] : '0';
        return char.IsAsciiDigit(c) ? c - '0' : char.ToUpperInvariant(c) - 'A' + 10;
    }

    private static string QuestField(int slot) => slot < 100 ? "strQuests" : $"strQuests{slot / 100 + 1}";

    private void SetChainStep(int slot, int value)
    {
        JsonObject data = (JsonObject)Game["world"]!["myAvatar"]!["objData"]!;
        char[] digits = (data[QuestField(slot)]?.GetValue<string>() ?? string.Empty).PadRight(100, '0').ToCharArray();
        digits[slot % 100] = (char)(value < 10 ? '0' + value : 'A' + value - 10);
        data[QuestField(slot)] = new string(digits);
    }

    /// <summary>Gives the player empty quest progress in every chain (a character that has done nothing).</summary>
    public void StartQuestProgress()
    {
        lock (_lock)
        {
            for (int slot = 0; slot < 1000; slot += 100)
                SetChainStep(slot, 0);
        }
    }

    private int Held(FakeQuestItem item)
    {
        JsonArray list = (JsonArray)Path(item.Temp ? "world.myAvatar.tempitems" : "world.myAvatar.items")!;
        return list.OfType<JsonObject>().Where(i => i["ItemID"]!.GetValue<int>() == item.ItemId).Sum(i => i["iQty"]!.GetValue<int>());
    }

    private bool Accepted(int id) => _quests.TryGetValue(id, out var q) && q.Accepted;

    private bool CanTurnIn(int id)
        => Accepted(id) && Quests is not null && Quests.TryGetValue(id, out FakeQuest? q) && q.Requirements.All(r => Held(r) >= r.Quantity);

    private JsonObject QuestValuesOf(int id)
    {
        _quests.TryGetValue(id, out var state);
        FakeQuest? quest = Quests?.GetValueOrDefault(id);
        bool chained = quest is { Slot: >= 0 };
        int step = chained ? ChainStep(quest!.Slot) : 0;
        bool unlocked = !chained || step >= quest!.Value - 1;
        bool available = unlocked && !(quest is { Once: true } && chained && step >= quest.Value);
        return new JsonObject
        {
            ["loaded"] = true, ["in_progress"] = state.Accepted, ["can_complete"] = CanTurnIn(id),
            ["completed_once"] = chained ? step >= quest!.Value : state.CompletedOnce,
            ["unlocked"] = unlocked, ["daily_done"] = false, ["available"] = available, ["max_turnins"] = 1,
        };
    }

    private void LoadQuest(int id)
    {
        if (ServeUnknownQuests && id > 0 && Quests is not null && !Quests.ContainsKey(id))
            Quests = new Dictionary<int, FakeQuest>(Quests)
            {
                [id] = new FakeQuest(id, $"Quest {id}", 0, 0, 0, 0, false, null, Array.Empty<FakeQuestItem>(), Array.Empty<FakeQuestItem>(), Array.Empty<FakeQuestItem>(), 0),
            };
        if (Quests?.GetValueOrDefault(id) is not FakeQuest q)
            return;
        static JsonObject Item(FakeQuestItem i) => new()
        {
            ["ItemID"] = i.ItemId, ["sName"] = i.Name, ["sDesc"] = string.Empty, ["iQty"] = i.Quantity, ["iStk"] = Math.Max(i.Quantity, 999),
            ["bTemp"] = i.Temp ? 1 : 0, ["bUpg"] = 0, ["bCoins"] = 0, ["bHouse"] = 0, ["sType"] = "Item", ["sES"] = "None",
        };
        static JsonObject ById(IEnumerable<FakeQuestItem> items)
            => new(items.Select(i => KeyValuePair.Create(i.ItemId.ToString(CultureInfo.InvariantCulture), (JsonNode?)Item(i))));
        ((JsonObject)Path("world.questTree")!)[id.ToString(CultureInfo.InvariantCulture)] = new JsonObject
        {
            ["QuestID"] = id, ["iSlot"] = q.Slot, ["iValue"] = q.Value, ["sName"] = q.Name, ["sDesc"] = string.Empty, ["sEndText"] = string.Empty,
            ["bOnce"] = q.Once ? 1 : 0, ["sField"] = q.Field, ["iIndex"] = 0, ["bUpg"] = 0, ["iLvl"] = 1, ["iClass"] = 0, ["iReqCP"] = 0,
            ["FactionID"] = 1, ["iReqRep"] = 0, ["iGold"] = q.Gold, ["iExp"] = q.Xp, ["status"] = null,
            ["oReqd"] = ById(q.AcceptRequirements), ["oItems"] = ById(q.Requirements),
            ["turnin"] = new JsonArray(q.Requirements.Select(r => (JsonNode)new JsonObject { ["ItemID"] = r.ItemId, ["iQty"] = r.Quantity }).ToArray()),
            ["oRewards"] = new JsonObject { ["itemsS"] = ById(q.Rewards) },
            ["reward"] = new JsonArray(q.Rewards.Select(r => (JsonNode)new JsonObject { ["ItemID"] = r.ItemId, ["iQty"] = r.Quantity, ["iRate"] = 100, ["iType"] = q.RewardType }).ToArray()),
        };
    }

    /// <summary>The client's quest log states: "p" in progress, "c" ready to turn in, null when not accepted.</summary>
    private void RefreshQuestTree()
    {
        if (Quests is null)
            return;
        foreach ((string id, JsonNode? quest) in (JsonObject)Path("world.questTree")!)
        {
            int n = int.Parse(id, CultureInfo.InvariantCulture);
            quest!["status"] = !Accepted(n) ? null : CanTurnIn(n) ? "c" : "p";
        }
    }

    private void TurnIn(int id, int rewardId)
    {
        List<JsonObject> packets = new();
        lock (_lock)
        {
            if (Quests is null)
            {
                _quests[id] = (false, true);
                return;
            }
            if (!CanTurnIn(id))
                throw new FakeHostError("game_error", $"quest {id} is not ready to turn in");
            FakeQuest q = Quests[id];
            foreach (FakeQuestItem r in q.Requirements)
                Remove(r);
            _quests[id] = (false, true);
            if (q.Slot >= 0 && ChainStep(q.Slot) < q.Value)
                SetChainStep(q.Slot, q.Value);
            TurnedIn.Enqueue(id);
            packets.Add(new JsonObject { ["cmd"] = "ccqr", ["bSuccess"] = 1, ["QuestID"] = id, ["sName"] = q.Name });
            foreach (FakeQuestItem r in q.Rewards.Where(r => q.RewardType != 2 || r.ItemId == rewardId))
                Give(r with { Temp = false }, packets);
            GainXp(q.Xp, packets);
            GainRep();
            Gold = Math.Min(100_000_000, Gold + q.Gold);
        }
        foreach (JsonObject p in packets)
            SendIn(p);
    }

    private void Remove(FakeQuestItem item)
    {
        JsonArray list = (JsonArray)Path(item.Temp ? "world.myAvatar.tempitems" : "world.myAvatar.items")!;
        JsonObject held = list.OfType<JsonObject>().First(i => i["ItemID"]!.GetValue<int>() == item.ItemId);
        int left = held["iQty"]!.GetValue<int>() - item.Quantity;
        if (left > 0)
            held["iQty"] = left;
        else
            list.Remove(held);
    }

    private void Give(FakeQuestItem item, List<JsonObject> packets)
    {
        int now = Add(new FakeItem(item.ItemId, item.Name, item.Quantity), item.Temp);
        packets.Add(new JsonObject
        {
            ["cmd"] = "addItems",
            ["items"] = new JsonObject { [item.ItemId.ToString(CultureInfo.InvariantCulture)] = new JsonObject { ["ItemID"] = item.ItemId, ["iQty"] = item.Quantity, ["iQtyNow"] = now } },
        });
    }

    /// <summary>What a kill or a map item gives the accepted quests. Call under the lock.</summary>
    private void ServeQuests(List<JsonObject> packets)
    {
        if (!KillsServeQuests || Quests is null)
            return;
        foreach (int id in _quests.Where(q => q.Value.Accepted).Select(q => q.Key).ToArray())
        {
            foreach (FakeQuestItem r in Quests.GetValueOrDefault(id)?.Requirements ?? Array.Empty<FakeQuestItem>())
            {
                int missing = r.Quantity - Held(r);
                if (missing > 0)
                    Give(r with { Quantity = Math.Min(missing, (r.Quantity + 2) / 3) }, packets);
            }
        }
    }

    private void Equip(string nameOrId)
    {
        JsonArray items = (JsonArray)Path("world.myAvatar.items")!;
        JsonObject? item = items.OfType<JsonObject>().FirstOrDefault(i => i["sName"]!.GetValue<string>().Equals(nameOrId, StringComparison.OrdinalIgnoreCase)
            || i["ItemID"]!.GetValue<int>().ToString(CultureInfo.InvariantCulture) == nameOrId);
        if (item is null)
            return;
        foreach (JsonObject other in items.OfType<JsonObject>().Where(i => i["sES"]!.GetValue<string>() == item["sES"]!.GetValue<string>()))
            other["bEquip"] = 0;
        item["bEquip"] = 1;
    }

    // ---------------------------------------------------------------- maps from the scripts

    /// <summary>
    /// Adds every map the scripts under <paramref name="scriptsRoot"/> hunt in, with the monsters and drops
    /// their HuntMonster, KillMonster and KillQuest calls name. Maps a test added itself are kept.
    /// </summary>
    public void AddMapsFrom(string scriptsRoot)
    {
        foreach (FakeMap map in ScriptMaps.Of(scriptsRoot))
        {
            lock (_lock)
                _maps.TryAdd(map.Name, map);
        }
    }
}

/// <summary>Reads maps, monsters and drops out of the literal arguments of the scripts' hunting calls.</summary>
internal static partial class ScriptMaps
{
    private static readonly Dictionary<string, IReadOnlyList<FakeMap>> Cache = new();

    [GeneratedRegex("""\b(?:HuntMonster|DailyRoutine)\(\s*(?:\d+,\s*)?"(?<map>[^"]+)",\s*"(?<mon>[^"]+)"(?:,\s*"(?<item>[^"]+)"(?:,\s*(?<qty>\d+)(?:,\s*(?:isTemp:\s*)?(?<temp>true|false))?)?)?(?:,\s*cell:\s*"(?<cell>[^"]+)")?""")]
    private static partial Regex Hunt();

    [GeneratedRegex("""\bKillMonster\(\s*"(?<map>[^"]+)",\s*"(?<cell>[^"]+)",\s*"[^"]*",\s*"(?<mon>[^"]+)"(?:,\s*"(?<item>[^"]+)"(?:,\s*(?<qty>\d+)(?:,\s*(?:isTemp:\s*)?(?<temp>true|false))?)?)?""")]
    private static partial Regex Kill();

    [GeneratedRegex("""\bKillQuest\(\s*\d+,\s*"(?<map>[^"]+)",\s*(?:new\s*(?:string)?\[\]\s*\{|\[)?\s*(?:"(?<mon>[^"]+)"\s*,?\s*)+""")]
    private static partial Regex Quest();

    [GeneratedRegex("""\\u([0-9A-Fa-f]{4})""")]
    private static partial Regex Escape();

    [GeneratedRegex("""\b(?:Join|MapItemQuest|BuyItem|GetMapItem|HuntMonsterMapID)\(\s*(?:\d+,\s*)*"(?<map>[^"]+)"(?:,\s*"(?<cell>[^"]+)")?""")]
    private static partial Regex Join();

    private static readonly (string Routine, string Map, string Cell, string[] Targets)[] Bosses =
    [
        ("Escherion", "escherion", "Boss", ["Fake Monster", "Staff of Inversion", "Escherion"]),
        ("Vath", "stalagbite", "r2", ["Vath", "Stalagbite"]),
        ("Kitsune", "kitsune", "Boss", ["Kitsune"]),
        ("Trigoras", "trigoras", "Enter", ["Trigoras"]),
        ("DoomKitten", "doomkitten", "Enter", ["Doomkitten"]),
    ];

    [GeneratedRegex("""\bKill(?<boss>Escherion|Vath|Kitsune|Trigoras|DoomKitten)\(\s*"(?<item>[^"]+)(?=")""")]
    private static partial Regex Boss();

    private sealed class Building
    {
        public HashSet<string> Cells { get; } = new(StringComparer.OrdinalIgnoreCase) { "Enter" };
        public Dictionary<(string Mon, string? Cell), Dictionary<string, FakeDrop>> Monsters { get; } = new();
    }

    public static IReadOnlyList<FakeMap> Of(string root)
    {
        lock (Cache)
            return Cache.TryGetValue(root, out IReadOnlyList<FakeMap>? maps) ? maps : Cache[root] = Read(root);
    }

    private static List<FakeMap> Read(string root)
    {
        Dictionary<string, Building> maps = new(StringComparer.OrdinalIgnoreCase);
        Dictionary<string, int> ids = new(StringComparer.OrdinalIgnoreCase);
        foreach (FakeQuestItem i in FakeQuest.FromQuestData(Path.Combine(root, "QuestData.json")).Values.SelectMany(q => q.Requirements.Concat(q.Rewards)))
            ids.TryAdd(i.Name, i.ItemId);

        Building Map(Match m)
        {
            string name = m.Groups["map"].Value.Split('-')[0].ToLowerInvariant();
            return maps.TryGetValue(name, out Building? b) ? b : maps[name] = new Building();
        }

        foreach (string file in Directory.EnumerateFiles(root, "*.cs", SearchOption.AllDirectories).Order(StringComparer.Ordinal))
        {
            // A script may write a name with an escape ("Noble\u2019s Servant"): the map needs the real character.
            string text = Escape().Replace(File.ReadAllText(file), m => ((char)Convert.ToInt32(m.Groups[1].Value, 16)).ToString());
            foreach (Match m in Hunt().Matches(text).Concat(Kill().Matches(text)).Concat(Quest().Matches(text)))
            {
                Building map = Map(m);
                string? cell = m.Groups["cell"].Success ? m.Groups["cell"].Value : null;
                if (cell is not null)
                    map.Cells.Add(cell);
                foreach (Capture mon in m.Groups["mon"].Captures)
                {
                    string monster = mon.Value == "*" ? "Fake Monster" : mon.Value;
                    if (!map.Monsters.TryGetValue((monster, cell), out Dictionary<string, FakeDrop>? drops))
                        map.Monsters[(monster, cell)] = drops = new(StringComparer.OrdinalIgnoreCase);
                    if (!m.Groups["item"].Success)
                        continue;
                    string item = m.Groups["item"].Value;
                    if (!ids.TryGetValue(item, out int id))
                        ids[item] = id = 9_000_000 + ids.Count;
                    int qty = m.Groups["qty"].Success ? int.Parse(m.Groups["qty"].Value, CultureInfo.InvariantCulture) : 1;
                    if (!drops.TryGetValue(item, out FakeDrop? known) || known.Quantity < qty)
                        drops[item] = new FakeDrop(id, item, qty, Temp: m.Groups["temp"].Value != "false");
                }
            }
            foreach (Match m in Join().Matches(text))
            {
                Building map = Map(m);
                if (m.Groups["cell"].Success)
                    map.Cells.Add(m.Groups["cell"].Value);
            }
        }

        // CoreBots has its own routines for a few bosses: they name the item only, and attack by MonMapID.
        Dictionary<string, Dictionary<string, FakeDrop>> wanted = new(StringComparer.Ordinal);
        foreach (string file in Directory.EnumerateFiles(root, "*.cs", SearchOption.AllDirectories))
        {
            foreach (Match m in Boss().Matches(File.ReadAllText(file)))
            {
                string routine = m.Groups["boss"].Value, item = m.Groups["item"].Value;
                if (!wanted.TryGetValue(routine, out Dictionary<string, FakeDrop>? drops))
                    wanted[routine] = drops = new(StringComparer.OrdinalIgnoreCase);
                if (!ids.TryGetValue(item, out int id))
                    ids[item] = id = 9_000_000 + ids.Count;
                drops.TryAdd(item, new FakeDrop(id, item, 1, Temp: false));
            }
        }

        List<FakeMap> result = new();
        foreach (var (routine, name, cell, targets) in Bosses)
        {
            FakeDrop[] drops = wanted.TryGetValue(routine, out Dictionary<string, FakeDrop>? d) ? d.Values.ToArray() : [];
            FakeMonster[] fixedMonsters = targets.Select((mon, i) => new FakeMonster(i + 1, mon, cell, Drops: drops)).ToArray();
            maps.Remove(name);
            result.Add(new FakeMap(name, new[] { "Enter", cell }.Distinct().ToArray(), fixedMonsters));
        }
        foreach ((string name, Building b) in maps)
        {
            int n = 0;
            List<FakeMonster> monsters = new();
            foreach (((string mon, string? cell), Dictionary<string, FakeDrop> drops) in b.Monsters)
            {
                n++;
                string at = cell ?? $"hunt{n}";
                b.Cells.Add(at);
                monsters.Add(new FakeMonster(n, mon, at, Drops: drops.Values.ToArray()));
            }
            result.Add(new FakeMap(name, b.Cells.ToArray(), monsters));
        }
        return result;
    }
}

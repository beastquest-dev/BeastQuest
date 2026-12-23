using System.Text.Json.Nodes;
using Newtonsoft.Json;
using Newtonsoft.Json.Linq;
using Skua.Core.Models.Items;

namespace SkuaRunner.Runtime;

/// <summary>
/// Turns BeastQuest's events into the script API's events. With the packets.read capability the runner
/// subscribes to packet.in and packet.out. Without it, BeastQuest's typed events (map.changed, cell.changed,
/// monster.killed, player.died, drop, logout) are used; ExtensionPacketReceived and FlashCall stay silent.
/// Every event also drops the runner's cached state, so the next read sees what changed.
/// </summary>
internal sealed class PacketRouter
{
    private readonly SkuaBot _bot;
    private string? _username;

    public PacketRouter(SkuaBot bot)
    {
        _bot = bot;
    }

    public long PacketsIn { get; private set; }
    public long PacketsOut { get; private set; }

    /// <summary>True once the runner subscribed to packet events: typed events then only refresh the cache.</summary>
    public bool FromPackets { get; set; }

    /// <summary>Entry point for every {"t":"event"} frame.</summary>
    public void OnHostEvent(JsonObject frame)
    {
        string? kind = frame["event"]?.GetValue<string>();
        JsonObject data = frame["data"] as JsonObject ?? new JsonObject();
        MarkMirror(kind, data);
        if (frame["dropped"] is JsonValue dropped && dropped.TryGetValue(out long lost) && lost > 0)
            _bot.Runtime.LogWarning($"BeastQuest dropped {lost} events (the runner read too slowly); game events may have been missed");
        switch (kind)
        {
            case "packet.in":
                OnInbound(GameHost.Str(data, "text"));
                return;
            case "packet.out":
                OnOutbound(GameHost.Str(data, "text"));
                return;
        }
        if (FromPackets && kind is not ("logout" or "login" or "player.died"))
            return;
        switch (kind)
        {
            case "map.changed":
                string map = GameHost.Str(data, "map");
                _bot.MapImpl.LastMap = map;
                _bot.EventsImpl.RaiseMapChanged(map);
                break;
            case "cell.changed":
                _bot.EventsImpl.RaiseCellChanged(GameHost.Str(data, "map"), GameHost.Str(data, "cell"), GameHost.Str(data, "pad"));
                break;
            case "monster.killed":
                _bot.EventsImpl.RaiseMonsterKilled(GameHost.Int(data, "mon_map_id"));
                break;
            case "player.died":
                _bot.CombatImpl.ResetStopAttacking();
                break;
            case "drop":
                foreach (JsonNode? item in data["items"] as JsonArray ?? new JsonArray())
                {
                    if (item is null)
                        continue;
                    ItemBase drop = new()
                    {
                        ID = GameHost.Int(item, "id"),
                        Name = GameHost.Str(item, "name"),
                        Quantity = GameHost.Int(item, "qty"),
                        Coins = GameHost.Bool(item, "ac"),
                    };
                    _bot.EventsImpl.RaiseItemDropped(drop, false, 0);
                }
                break;
            case "login":
                _username = null;
                _bot.OptionsImpl.ClearCustomNameAndGuild();
                break;
            case "logout":
                Logout();
                break;
            case "script.stop_requested":
            case "bot.started":
            case "bot.stopped":
                break;
            default:
                _bot.Runtime.LogDebug($"BeastQuest event \"{kind}\" ignored");
                break;
        }
    }

    /// <summary>Game messages after which the item lists (inventory, temp, bank, quests) may differ.</summary>
    private static readonly HashSet<string> ItemCommands = new(StringComparer.Ordinal)
    {
        "addItems", "dropItem", "getDrop", "removeItem", "removeItems", "sellItem", "buyItem", "loadBank",
        "bankFromInv", "bankToInv", "bankSwapInv", "loadInventoryBig", "loadInventory", "enhanceItemShop",
        "enhanceItemLocal", "equipItem", "unequipItem", "acceptQuest", "ccqr", "getQuests", "updateQuest",
        "turnIn", "mailClaim", "serverUseItem", "addTempItem", "tempInventory",
    };

    /// <summary>Tells the state mirror which part an event may have changed (it re-reads lazily, rate-limited).</summary>
    private void MarkMirror(string? kind, JsonObject data)
    {
        switch (kind)
        {
            case "packet.in":
            case "packet.out":
                string? cmd = PacketCommand(GameHost.Str(data, "text"));
                _bot.Host.MarkChanged(live: true, items: cmd is not null && ItemCommands.Contains(cmd));
                break;
            case "drop":
            case "map.changed":
            case "cell.changed":
            case "monster.killed":
            case "player.died":
                _bot.Host.MarkChanged(live: true, items: false);
                break;
            case "login":
            case "logout":
                _bot.Host.MarkChanged(live: true, items: true);
                break;
        }
    }

    /// <summary>The command name of a game message: <c>%xt%&lt;cmd&gt;%...</c> or the JSON <c>b.o.cmd</c>.</summary>
    internal static string? PacketCommand(string raw)
    {
        string text = raw.Trim('\0', ' ', '\r', '\n');
        if (text.StartsWith("%xt%", StringComparison.Ordinal))
        {
            ReadOnlySpan<char> fields = text.AsSpan(4);
            if (fields.StartsWith("zm%")) fields = fields[3..];
            int end = fields.IndexOf('%');
            return (end < 0 ? fields : fields[..end]).ToString();
        }
        if (!text.StartsWith('{'))
            return null;
        try
        {
            return JsonConvert.DeserializeObject<JObject>(text)?["b"]?["o"]?["cmd"]?.ToString();
        }
        catch (JsonException)
        {
            return null;
        }
    }

    /// <summary>
    /// Builds the "pext" object from a SmartFox extension message: params.type is "json" or "str",
    /// params.dataObj the payload. Returns null for anything that is not an extension message (XML system messages).
    /// </summary>
    internal static JObject? ToPext(string raw)
    {
        string trimmed = raw.Trim('\0', ' ', '\r', '\n');
        if (trimmed.StartsWith('{'))
        {
            JObject? msg;
            try
            {
                msg = JsonConvert.DeserializeObject<JObject>(trimmed);
            }
            catch (JsonException)
            {
                return null;
            }
            if (msg?["t"]?.ToString() != "xt" || msg["b"]?["o"] is not JObject o)
                return null;
            return new JObject
            {
                ["type"] = "onExtensionResponse",
                ["params"] = new JObject { ["type"] = "json", ["dataObj"] = o },
            };
        }
        if (trimmed.StartsWith("%xt%", StringComparison.Ordinal))
        {
            if (trimmed.Length > 1024 * 1024 || trimmed.AsSpan().Count('%') > 4098) return null;
            // Same split as SmartFox's string protocol: drop the outer '%', split, drop "xt".
            string inner = trimmed.Substring(1, trimmed.EndsWith('%') ? trimmed.Length - 2 : trimmed.Length - 1);
            JArray data = new(inner.Split('%').Skip(1).Cast<object>().ToArray());
            return new JObject
            {
                ["type"] = "onExtensionResponse",
                ["params"] = new JObject { ["type"] = "str", ["dataObj"] = data },
            };
        }
        return null;
    }

    private string Username()
    {
        if (string.IsNullOrEmpty(_username))
            _username = _bot.Player.Username;
        return _username ?? string.Empty;
    }

    private void OnInbound(string raw)
    {
        PacketsIn++;
        _bot.RemoteFlash.RaiseFlashCall("packetFromServer", raw);
        JObject? pext = ToPext(raw);
        if (pext is null)
            return;
        _bot.RemoteFlash.RaiseFlashCall("pext", pext.ToString(Formatting.None));
        string? cmd = null;
        try
        {
            string? type = pext["params"]?["type"]?.ToString();
            JToken? data = pext["params"]?["dataObj"];
            if (type == "json" && data is JObject obj)
            {
                cmd = obj["cmd"]?.ToString();
                HandleJson(cmd, obj);
            }
            else if (type == "str" && data is JArray arr && arr.Count > 0)
            {
                cmd = arr[0]?.ToString();
                HandleStr(cmd, arr);
            }
        }
        catch (Exception e) when (!RemoteFlash.IsLoud(e))
        {
            _bot.Runtime.LogDebug($"error handling packet \"{cmd}\": {e.Message}");
        }
        _bot.EventsImpl.RaiseExtensionPacket(pext);
    }

    private static int Int(JToken? t) => t is null || t.Type == JTokenType.Null ? 0 : Convert.ToInt32(t.ToString() is "true" or "True" ? 1 : t.ToString() is "false" or "False" ? 0 : (object)t.ToString(), System.Globalization.CultureInfo.InvariantCulture);

    private void Logout()
    {
        _username = null;
        _bot.BankImpl.Loaded = false;
        _bot.QuestsImpl.UnregisterAllQuests();
        _bot.EventsImpl.RaiseLogout();
    }

    private void HandleJson(string? cmd, JObject data)
    {
        var events = _bot.EventsImpl;
        switch (cmd)
        {
            case "moveToArea":
                string map = data.Value<string>("strMapName") ?? "";
                _bot.MapImpl.LastMap = map;
                _bot.MapImpl.FilePath = data.Value<string>("strMapFileName") ?? "";
                _bot.MapImpl.OnMonsterDefinitions(data["monmap"] as JArray, data["mondef"] as JArray);
                events.RaiseMapChanged(map);
                break;
            case "loadBank":
                _bot.BankImpl.Loaded = true;
                break;
            case "loadShop":
                _bot.ShopsImpl.OnShopLoaded();
                break;
            case "addGoldExp" when data.Value<string>("typ") == "m":
                events.RaiseMonsterKilled(Int(data["id"]));
                break;
            case "ccqr" when Int(data["bSuccess"]) == 1:
                events.RaiseQuestTurnedIn(Int(data["QuestID"]));
                break;
            case "buyItem" when Int(data["bSuccess"]) == 1:
                _bot.WaitImpl.ItemBought.Set();
                events.RaiseItemBought(Int(data["CharItemID"]));
                break;
            case "sellItem" when Int(data["bSuccess"]) == 1:
                _bot.WaitImpl.ItemSold.Set();
                events.RaiseItemSold(Int(data["CharItemID"]), Int(data["iQty"]), Int(data["iQtyNow"]),
                    Int(data["iCost"]), Int(data["bCoins"]) == 1);
                break;
            case "dropItem":
            case "addItems":
                if (data["items"] is not JContainer items) break;
                bool added = cmd == "addItems", refreshed = false;
                foreach (var row in items.Values().OfType<JObject>())
                {
                    if (row.ToObject<ItemBase>() is not { } item) continue;
                    if (added && string.IsNullOrEmpty(item.Name))
                    {
                        ItemBase? held = _bot.TempInv.GetItem(item.ID) ?? _bot.Inventory.GetItem(item.ID);
                        if (held is null && !refreshed)
                        {
                            refreshed = true;
                            // A direct reward can arrive during the mirror's minimum refresh interval.
                            _bot.Host.Invalidate();
                            held = _bot.TempInv.GetItem(item.ID) ?? _bot.Inventory.GetItem(item.ID);
                        }
                        if (held is not null)
                        {
                            item.Name = held.Name;
                            item.Temp = held.Temp;
                        }
                    }
                    int now = Int(row["iQtyNow"]);
                    if (Int(row["bBank"]) == 1) events.RaiseItemAddedToBank(item, now);
                    else events.RaiseItemDropped(item, added, now);
                }
                break;
            case "getDrop" when Int(data["bBank"]) == 1 && Int(data["bSuccess"]) == 1:
                int id = Int(data["ItemID"]);
                events.RaiseItemAddedToBank(_bot.Bank.GetItem(id) ?? new ItemBase { ID = id }, Int(data["iQtyNow"]));
                break;
            case "ct":
                _bot.CounterAttacks.OnCombatPacket(data);
                if (data["p"] is JObject players && players.GetValue(Username(), StringComparison.OrdinalIgnoreCase) is JObject me &&
                    me["intHP"] is not null && Int(me["intHP"]) <= 0)
                    _bot.CombatImpl.ResetStopAttacking();
                break;
            case "runToArea":
                events.RaiseRunToArea(data.Value<string>("zone") ?? "");
                break;
            case "logout":
                Logout();
                break;
        }
    }

    private void HandleStr(string? cmd, JArray data)
    {
        string? text = data.ElementAtOrDefault(2)?.ToString();
        switch (cmd)
        {
            case "warning":
            case "server":
                WriteNoticeIfEnabled(cmd, text);
                break;
            case "afk" when text is null || text.Equals(Username(), StringComparison.OrdinalIgnoreCase):
                _bot.EventsImpl.RaisePlayerAFK();
                break;
            case "logout":
                Logout();
                break;
            case "runToArea":
                _bot.EventsImpl.RaiseRunToArea(text ?? "");
                break;
        }
    }

    private void WriteNoticeIfEnabled(string type, string? message)
    {
        if (string.IsNullOrEmpty(message)) return;
        if (message.Length > ScriptRuntime.MaxMessage) message = message[..(ScriptRuntime.MaxMessage - 1)] + "…";
        if (type == "warning" && _bot.OptionsImpl.LogServerWarnings)
            _bot.Runtime.LogWarning("Server warning: " + Terminal.Line(message));
        else if (type == "server" && _bot.OptionsImpl.LogServerMessages)
            _bot.Runtime.LogInfo("Server message: " + Terminal.Line(message));
    }

    private void OnOutbound(string raw)
    {
        PacketsOut++;
        _bot.RemoteFlash.RaiseFlashCall("packetToServer", raw);
        string[] parts = raw.Trim('\0', '%').Split('%');
        if (parts.Length < 5 || parts[0] != "xt" || parts[1] != "zm") return;
        switch (parts[2])
        {
            case "moveToCell" when parts.Length >= 6:
                _bot.EventsImpl.RaiseCellChanged(_bot.Map.Name, parts[4], parts[5]);
                break;
            case "acceptQuest" when int.TryParse(parts[4], out int quest):
                _bot.EventsImpl.RaiseQuestAccepted(quest);
                break;
            case "buyItem" when parts.Length >= 7 && int.TryParse(parts[4], out int shop)
                && int.TryParse(parts[5], out int item) && int.TryParse(parts[6], out int listing):
                _bot.EventsImpl.RaiseTryBuyItem(shop, item, listing);
                break;
        }
    }
}

/// <summary>Whether a monster's counter-attack is up.</summary>
internal sealed class CounterAttackTracker
{
    private readonly object _gate = new();
    private readonly Dictionary<string, Counter> _pending = new(StringComparer.Ordinal);
    private readonly record struct Counter(long Deadline, bool Provisional);
    private bool _attacksAllowed = true;

    public bool IsActive
    {
        get { lock (_gate) return _pending.Count != 0; }
    }

    public void OnCombatPacket(JObject data)
    {
        lock (_gate) ReadChanges(data, "");
    }

    private static bool IsCounter(string? text) =>
        text?.Contains("counter", StringComparison.OrdinalIgnoreCase) == true;

    private void ReadChanges(JToken node, string target)
    {
        if (node is JArray array)
        {
            foreach (var entry in array) ReadChanges(entry, target);
            return;
        }
        if (node is not JObject change) return;

        target = change["tInf"]?.ToString() ?? target;
        if (target.Length == 0) target = change["id"]?.ToString() ?? "";
        var payload = change["aura"];
        var name = payload is JObject aura ? aura["nam"] ?? aura["name"] : payload;

        // The command owns its payload. Descending into a removal would add the aura again.
        if (IsRemoval(change["cmd"]) || IsRemoval(change["action"]))
        {
            if (IsCounter((name ?? change["nam"])?.ToString()))
                _pending.Remove(target);
            return;
        }

        bool named = IsCounter(change["nam"]?.ToString()) ||
            (payload is JValue && IsCounter(payload.ToString()));
        if (named || IsCounter((change["warning"] ?? change["msg"])?.ToString()))
        {
            // Once the aura arrives, its lifetime supersedes the provisional warning.
            int seconds = named ? change.Value<int?>("dur") ?? 11 : 11;
            if (target.Length > 128) return;
            if (named && _pending.TryGetValue("", out var warning) && warning.Provisional) _pending.Remove("");
            if (seconds <= 0) _pending.Remove(target);
            else if (_pending.Count < 256 || _pending.ContainsKey(target))
                _pending[target] = new Counter(Environment.TickCount64 + 1000L * Math.Min(seconds, 300), !named);
        }

        foreach (var property in change.Properties())
            if (property.Value is JContainer child) ReadChanges(child, target);
    }

    private static bool IsRemoval(JToken? command) =>
        command?.ToString() is "aura-" or "aura--" or "remove";

    public bool? Update()
    {
        lock (_gate)
        {
            long tick = Environment.TickCount64;
            foreach (var (target, counter) in _pending)
                if (counter.Deadline <= tick) _pending.Remove(target);
            bool resume = _pending.Count == 0;
            if (resume == _attacksAllowed) return null;
            return _attacksAllowed = resume;
        }
    }
}

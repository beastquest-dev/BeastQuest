using System.ComponentModel;
using System.Globalization;
using System.Text.Json.Nodes;
using Newtonsoft.Json;
using Skua.Core.Interfaces;
using Skua.Core.Models;
using Skua.Core.Models.Items;
using Skua.Core.Models.Quests;
using Skua.Core.Models.Shops;

namespace SkuaRunner.Runtime.Parts;

[CoverMembersOf(typeof(IScriptQuest))]
internal sealed partial class QuestsPart : BotPart, IScriptQuest
{
    private readonly object _registeredLock = new();
    private readonly List<int> _registered = new();
    private readonly Dictionary<int, int> _registeredRewards = new();

    private CancellationTokenSource? _worker;
    private readonly Dictionary<int, long> _readyAt = new();
    private readonly object _treeLock = new();
    private long _refreshAt;
    private List<Quest> _tree = new();

    private List<Quest> ReadTree()
    {
        lock (_treeLock)
        {
            if (Environment.TickCount64 >= _refreshAt)
            {
                _tree = Fresh("world.questTree", new Dictionary<string, Quest>()).Values.OfType<Quest>().ToList();
                _refreshAt = Environment.TickCount64 + 100;
            }
            return new(_tree);
        }
    }

    public QuestsPart(SkuaBot bot) : base(bot) { }

    public event PropertyChangedEventHandler? PropertyChanged;

    private void RegisteredChanged() => PropertyChanged?.Invoke(this, new PropertyChangedEventArgs(nameof(Registered)));

    public int RegisterCompleteInterval { get; set; } = 2000;

    public List<Quest> Tree => ReadTree();

    public List<Quest> Active => Tree.FindAll(q => q.Active);
    public List<Quest> Completed => Tree.FindAll(q => q.Status == "c");

    public Dictionary<int, QuestData> CachedDictionary { get; set; } = new();

    public List<QuestData> Cached
    {
        get => CachedDictionary.Values.ToList();
        set => CachedDictionary = value.ToDictionary(q => q.ID);
    }

    public IEnumerable<int> Registered
    {
        get { lock (_registeredLock) return _registered.ToList(); }
    }

    public IReadOnlyDictionary<int, int> RegisteredRewards
    {
        get { lock (_registeredLock) return new Dictionary<int, int>(_registeredRewards); }
    }

    public void Load(params int[] ids)
    {
        bool first = true;
        foreach (int[] chunk in ids.Chunk(30))
        {
            if (!first)
                Pause(Bot.Options.ActionDelay);
            first = false;
            JsonArray list = new();
            foreach (int id in chunk)
                list.Add(id);
            // The helper supplies an explicit timeout, overriding the command catalogue.
            TimeSpan timeout = Runtime.Settings.RequestTimeout;
            if (chunk.Length > 1 && timeout < TimeSpan.FromSeconds(90))
                timeout = TimeSpan.FromSeconds(90);
            Host.Soft("quest.load", new JsonObject { ["ids"] = list }, timeout);
        }
    }

    public Quest? EnsureLoad(int id)
    {
        if (TryGetQuest(id, out var quest)) return quest;
        for (int attempt = 0; attempt < 20 && !Bot.ShouldExit; attempt++)
        {
            Load(id);
            if (Bot.Wait.ForTrue(() => TryGetQuest(id, out quest), 10, 100)) return quest;
        }
        return null;
    }

    public bool TryGetQuest(int id, out Quest? quest) => (quest = Tree.Find(q => q.ID == id)) is not null;

    public bool Accept(int id)
    {
        Bot.Wait.ForActionCooldown(GameActions.AcceptQuest);
        Host.Soft("quest.accept", new JsonObject { ["id"] = id });
        Bot.Wait.ForQuestAccept(id);
        return IsInProgress(id);
    }

    public void Accept(params int[] ids)
    {
        foreach (int id in ids) Accept(id);
    }

    public bool EnsureAccept(int id) => IsInProgress(id) || Retry(() => Accept(id), Bot.Options.QuestAcceptAndCompleteTries);

    public void EnsureAccept(params int[] ids)
    {
        foreach (int id in ids) EnsureAccept(id);
    }

    public bool Complete(int id, int itemId = -1, bool special = false)
    {
        Bot.Wait.ForActionCooldown(GameActions.TryQuestComplete);
        CompleteCore(id, itemId, 1, special);
        Bot.Wait.ForQuestComplete(id);
        return !IsInProgress(id);
    }

    /// <summary>One turn-in through BeastQuest's quest.complete; qty -1 lets BeastQuest pick the most allowed.</summary>
    private void CompleteCore(int id, int itemId, int qty, bool special = false)
    {
        JsonObject p = new() { ["id"] = id };
        if (itemId > 0)
            p["item_id"] = itemId;
        if (qty > 0)
            p["qty"] = qty;
        if (special)
            p["special"] = true;
        Host.Soft("quest.complete", p);
    }

    public void Complete(params int[] ids)
    {
        foreach (int id in ids) Complete(id);
    }

    public bool EnsureComplete(int id, int itemId = -1, bool special = false) => id > 0 && Retry(() => Complete(id, itemId, special), Bot.Options.QuestAcceptAndCompleteTries);

    public void EnsureComplete(params int[] ids)
    {
        foreach (int id in ids) EnsureComplete(id);
    }

    public bool IsInProgress(int id) => Host.FlashBool("isQuestInProgress", id);

    /// <summary>What the game says about one quest (BeastQuest's getQuestValues, or single calls where it lacks it).</summary>
    internal sealed record QuestValues(bool Loaded, bool InProgress, bool CanComplete, bool CompletedOnce, bool Unlocked, bool DailyDone, bool Available, int MaxTurnIns);

    private bool _noQuestValues;

    internal QuestValues Values(int id)
    {
        if (!_noQuestValues && Host.Offers("quest.values"))
        {
            JsonNode? answer = Host.Soft("quest.values", new JsonObject { ["ids"] = new JsonArray(id) });
            if (answer?["quests"]?[id.ToString(CultureInfo.InvariantCulture)] is JsonObject v)
            {
                return new QuestValues(
                    GameHost.Bool(v, "loaded"), GameHost.Bool(v, "in_progress"), GameHost.Bool(v, "can_complete"),
                    GameHost.Bool(v, "completed_once"), GameHost.Bool(v, "unlocked"), GameHost.Bool(v, "daily_done"),
                    GameHost.Bool(v, "available"), Math.Max(1, GameHost.Int(v, "max_turnins")));
            }
        }
        else if (!_noQuestValues)
        {
            _noQuestValues = true;
            Runtime.LogDebug("this BeastQuest has no quest.values; quest checks use single calls");
        }
        bool loaded = Host.FlashBool("isQuestLoaded", id);
        bool once = Host.FlashBool("isQuestCompletedOnce", id);
        bool available = Host.FlashBool("isQuestAvailable", id);
        return new QuestValues(loaded, IsInProgress(id), Host.FlashBool("canCompleteQuest", id), once,
            Unlocked: available || once, DailyDone: loaded && !available && !once, available, MaxTurnIns: 1);
    }

    internal int MaxTurnIns(int id) => Values(id).MaxTurnIns;

    public bool UpdateQuest(int id)
    {
        if (EnsureLoad(id) is not { } q) return false;
        if (q.Slot >= 0) UpdateQuest(q.Value, q.Slot);
        return true;
    }

    [Partial("shown in this game window only, through BeastQuest's quest.update_client; skipped with a warning on a BeastQuest without it and without packet.send")]
    public void UpdateQuest(int value, int slot) => Bot.Send.ClientPacket(JsonConvert.SerializeObject(new
    {
        t = "xt", b = new { o = new { cmd = "updateQuest", iIndex = slot, iValue = value } }
    }), "json");

    public bool CanComplete(int id) => Host.FlashBool("canCompleteQuest", id);

    public bool CanCompleteFullCheck(int id) => IsInProgress(id) && EnsureLoad(id) is { } q &&
            q.Requirements.All(i => i.Temp ? Bot.TempInv.Contains(i.ID, i.Quantity) : Bot.Inventory.Contains(i.ID, i.Quantity));

    public bool IsDailyComplete(int id) => EnsureLoad(id) is { } q && IsDailyComplete(q);

    public bool IsDailyComplete(Quest quest) => Values(quest.ID).DailyDone;

    public bool IsUnlocked(int id) => EnsureLoad(id) is { } q && IsUnlocked(q);

    public bool IsUnlocked(Quest quest) => quest.Slot < 0 || Values(quest.ID).Unlocked;

    public bool HasBeenCompleted(int id) => EnsureLoad(id) is { } q && HasBeenCompleted(q);

    public bool HasBeenCompleted(Quest quest) => quest.Slot < 0 || Values(quest.ID).CompletedOnce;

    [Partial("asks the game's quest validation through BeastQuest instead of re-checking each rule in C#")]
    public bool IsAvailable(int id) => EnsureLoad(id) is not null && Values(id).Available;

    public void RegisterQuests(params int[] ids) => RegisterQuests(ids.Select(id => (id, -1)).ToArray());

    public void RegisterQuests(params (int questId, int rewardId)[] quests)
    {
        if (quests.Length == 0) return;
        Bot.Drops.Add(quests.Select(q => q.rewardId).Where(id => id > 0).ToArray());
        Bot.Drops.Start();
        lock (_registeredLock)
        {
            foreach (var (id, reward) in quests)
            {
                if (!_registered.Contains(id)) _registered.Add(id);
                _registeredRewards[id] = reward;
            }
            if (_worker is null)
            {
                _worker = CancellationTokenSource.CreateLinkedTokenSource(Runtime.StopToken, Runtime.ShutdownToken);
                var token = _worker.Token;
                _ = Task.Run(() => Poll(token), token);
            }
            var current = _worker.Token;
            _ = Task.Run(() => AddRequirementsToDrops(quests, current), current);
        }
        RegisteredChanged();
    }

    private void AddRequirementsToDrops((int questId, int rewardId)[] quests, CancellationToken token)
    {
        foreach ((int questId, _) in quests)
        {
            if (token.IsCancellationRequested || Bot.ShouldExit)
                return;
            try
            {
                Quest? quest = EnsureLoad(questId);
                if (quest is null)
                    continue;
                int[] ids = (quest.Requirements ?? new()).Concat(quest.AcceptRequirements ?? new())
                    .Where(r => r is { Temp: false }).Select(r => r.ID).ToArray();
                if (ids.Length > 0)
                    Bot.Drops.Add(ids);
            }
            catch (Exception e) when (e is not NotSupportedYetException and not HostUnsupportedException)
            {
                Runtime.LogDebug($"quest {questId} did not load: {e.Message}");
            }
        }
    }

    public void UnregisterQuests(params int[] ids)
    {
        lock (_registeredLock)
        {
            foreach (int id in ids)
            {
                _registered.Remove(id);
                _registeredRewards.Remove(id);
                _readyAt.Remove(id);
            }
            if (_registered.Count == 0)
            {
                _worker?.Cancel();
                _worker = null;
            }
        }
        RegisteredChanged();
    }

    public void UnregisterAllQuests() => UnregisterQuests(Registered.ToArray());

    private void Poll(CancellationToken token)
    {
        while (!token.WaitHandle.WaitOne(Math.Max(1, RegisterCompleteInterval)))
        {
            try
            {
                if (Bot.Player.Playing) CompleteOne(token);
            }
            catch (OperationCanceledException) when (token.IsCancellationRequested) { return; }
            catch (Exception e) { Runtime.LogWarning($"Registered quests: {e.Message}"); }
        }
    }

    private void Delay(int ms, CancellationToken token)
    {
        if (token.WaitHandle.WaitOne(ms))
            throw new OperationCanceledException(token);
    }

    private void WaitFor(Func<bool> condition, CancellationToken token)
    {
        for (int i = 0; i < 20 && !condition(); i++)
            Delay(Bot.Wait.WAIT_SLEEP, token);
    }

    private void CompleteOne(CancellationToken token)
    {
        bool turnedIn = false;
        foreach (int id in Registered)
        {
            token.ThrowIfCancellationRequested();
            lock (_registeredLock)
                if (Environment.TickCount64 < _readyAt.GetValueOrDefault(id)) continue;
            QuestValues state = Values(id);
            if (!state.InProgress)
            {
                if (state.Available) AcceptFromLoop(id, token);
            }
            else if (!turnedIn && state.CanComplete)
            {
                WaitFor(() => Bot.WaitImpl.IsActionAvailable(GameActions.TryQuestComplete), token);
                int reward;
                lock (_registeredLock)
                {
                    if (!_registeredRewards.TryGetValue(id, out reward)) continue;
                    _readyAt[id] = Environment.TickCount64 + 3000;
                }
                token.ThrowIfCancellationRequested();
                CompleteCore(id, reward, state.MaxTurnIns);
                turnedIn = true;
            }
        }
    }

    private void AcceptFromLoop(int quest, CancellationToken token)
    {
        WaitFor(() => Bot.WaitImpl.IsActionAvailable(GameActions.AcceptQuest), token);
        lock (_registeredLock)
        {
            if (!_registered.Contains(quest)) return;
            _readyAt[quest] = Environment.TickCount64 + 2000;
        }
        token.ThrowIfCancellationRequested();
        Host.Soft("quest.accept", new JsonObject { ["id"] = quest });
    }

    public void LoadCachedQuests()
    {
        string file = ClientFileSources.SkuaQuestsFile;
        if (File.Exists(file))
            Cached = GameHost.Parse(PrivateDirectory.ReadText(file, 16 * 1024 * 1024), new List<QuestData>());
    }

    public List<QuestData> GetCachedQuests(int start, int count) => Cached.Skip(start).Take(count).ToList();

    public List<QuestData> GetCachedQuests(params int[] ids) => ids.Where(CachedDictionary.ContainsKey).Select(id => CachedDictionary[id]).ToList();
}

[CoverMembersOf(typeof(IScriptShop))]
internal sealed partial class ShopsPart : BotPart, IScriptShop
{
    public ShopsPart(SkuaBot bot) : base(bot) { }

    public bool IsLoaded => Host.FlashBool("isShopLoaded");
    public int ID => Fresh("world.shopinfo.ShopID", 0);
    public List<ShopItem> Items => Fresh("world.shopinfo.items", new List<ShopItem>());
    public string Name => Fresh("world.shopinfo.sName", string.Empty);
    public List<ShopInfo> LoadedCache { get; } = new();
    private readonly Dictionary<int, int> _shopSizes = new();
    private int _cachedChars;
    public bool ProtectFavorites { get; set; } = true;

    /// <summary>Packet router: a loadShop reply arrived.</summary>
    internal void OnShopLoaded()
    {
        int id = ID;
        string name = Name;
        string? json = Host.Object("world.shopinfo.items", cache: false);
        if (json is null || name.Length + json.Length > 1024 * 1024) return;
        Remember(new ShopInfo(id, name, GameHost.Parse(json, new List<ShopItem>())), name.Length + json.Length);
    }

    internal void Remember(ShopInfo info, int characters)
    {
        lock (LoadedCache)
        {
            if (LoadedCache.Count != _shopSizes.Count)
            {
                _shopSizes.Clear();
                _cachedChars = 0;
                foreach (var entry in LoadedCache)
                {
                    int size = JsonConvert.SerializeObject(entry).Length;
                    _shopSizes[entry.ID] = size;
                    _cachedChars += size;
                }
            }
            if (_shopSizes.ContainsKey(info.ID)) return;
            while (LoadedCache.Count > 0 && (LoadedCache.Count >= 128 || _cachedChars + characters > 4 * 1024 * 1024))
            {
                if (_shopSizes.Remove(LoadedCache[0].ID, out int size)) _cachedChars -= size;
                LoadedCache.RemoveAt(0);
            }
            LoadedCache.Add(info);
            _shopSizes[info.ID] = characters;
            _cachedChars += characters;
        }
    }

    public void Load(int id)
    {
        Bot.Wait.ForActionCooldown(GameActions.LoadShop);
        Host.Command("shop.load", new JsonObject { ["id"] = id }, TimeSpan.FromSeconds(20));
        if (Bot.Wait.ForTrue(() => IsLoaded && ID == id, 20)) OnShopLoaded();
    }

    /// <summary>BeastQuest does not offer the client's purchase check; the server still refuses what it must.</summary>
    [Partial("always empty: the game's purchase requirement check is not offered by BeastQuest")]
    public List<string> GetUnmetPurchaseRequirements(ShopItem item, int quantity = -1) => new();

    /// <summary>The listing to buy, or null with the reason in the script log.</summary>
    private ShopItem? SelectPurchase(string wanted, int quantity, Predicate<ShopItem> matches)
    {
        int count = quantity == -1 ? 1 : quantity;
        if (count < 1) return NotBought(wanted, $"{quantity} is not a quantity");

        var stock = Items;
        if (stock.Count == 0) return NotBought(wanted, "no shop is open");
        if (stock.Find(matches) is not { } listing) return NotBought(wanted, $"{Name} (shop {ID}) does not sell it");
        if (!Bot.Inventory.HasSpaceFor(listing, count)) return NotBought(listing.Name, "there is no room in the backpack");
        var unmet = GetUnmetPurchaseRequirements(listing, quantity);
        return unmet.Count == 0 ? listing : NotBought(listing.Name, string.Join(", ", unmet));
    }

    private ShopItem? NotBought(string wanted, string reason)
    {
        Bot.Log($"Did not buy {wanted}: {reason}.");
        return null;
    }

    /// <summary>One purchase through BeastQuest's shop.buy (needs the trade capability).</summary>
    private void Buy(ShopItem item, int quantity, bool byId = false)
    {
        Bot.Wait.ForActionCooldown(GameActions.BuyItem);
        JsonObject p = new();
        if (byId)
        {
            p["item_id"] = item.ID;
            if (item.ShopItemID > 0) p["shop_item_id"] = item.ShopItemID;
            if (!string.IsNullOrWhiteSpace(item.Name)) p["item"] = item.Name;
        }
        else
            p["item"] = item.Name;
        if (quantity > 0)
            p["qty"] = quantity;
        Host.Command("shop.buy", p, TimeSpan.FromSeconds(20));
        Bot.Wait.ForItemBuy();
    }

    public void BuyItem(string name, int quantity = -1)
    {
        var listing = SelectPurchase(name, quantity, i => i.Name.Equals(name, StringComparison.OrdinalIgnoreCase));
        if (listing is not null) Buy(listing, quantity);
    }

    public void BuyItem(int id, int shopItemId = -1, int quantity = -1)
    {
        string wanted = shopItemId == -1 ? $"item {id}" : $"item {id} (listing {shopItemId})";
        if (id <= 0 || (shopItemId != -1 && shopItemId <= 0))
        {
            NotBought(wanted, "that is not an item number");
            return;
        }
        var listing = SelectPurchase(wanted, quantity, i => i.ID == id && (shopItemId == -1 || i.ShopItemID == shopItemId));
        if (listing is not null) Buy(listing, quantity, byId: true);
    }

    private bool EnsureShop(int shopId) => Retry(() =>
    {
        if (!IsLoaded || ID != shopId) Load(shopId);
        return IsLoaded && ID == shopId;
    });

    public void EnsureLoadAndBuyItem(int shopId, string itemName, int quantity = -1)
    {
        if (EnsureShop(shopId)) BuyItem(itemName, quantity);
    }

    public void EnsureLoadAndBuyItem(int shopId, int itemId, int shopItemId = -1, int quantity = -1)
    {
        if (EnsureShop(shopId)) BuyItem(itemId, shopItemId, quantity);
    }

    public void SellItem(string name, int quantity = -1) => Sell(i => GameHost.Str(i, "name").Trim().Equals(name.Trim(), StringComparison.OrdinalIgnoreCase), quantity);

    public void SellItem(int id, int quantity = -1) => Sell(i => GameHost.Int(i, "id") == id, quantity);

    // Read the wire snapshot directly. The normal mirror can retain stale data after a failed read.
    private void Sell(Func<JsonObject, bool> matches, int quantity)
    {
        Bot.Wait.ForActionCooldown(GameActions.SellItem);
        var inventory = Host.ReadState(false, "inventory")["inventory"] as JsonArray;
        var rows = inventory?.OfType<JsonObject>().ToList() ?? new();
        var item = rows.Find(i => matches(i));
        string name = GameHost.Str(item, "name").Trim();
        if (item is null || name.Length == 0 ||
            rows.Count(i => GameHost.Str(i, "name").Trim().Equals(name, StringComparison.OrdinalIgnoreCase)) != 1)
        {
            Bot.Log("Sale refused because the backpack item is missing or its name is ambiguous.");
            return;
        }
        int stack = item["qty"] is JsonValue qty && qty.TryGetValue(out int n) ? n : 0;
        bool? favorite = InventoryPart.Favorite(item);
        if (ProtectFavorites && favorite != false)
        {
            string reason = favorite == true ? "it is a favorite" : "its favorite status is unknown";
            Bot.Log($"Cannot sell {name} because {reason} and favorite protection is on.");
            return;
        }
        JsonObject sale = new() { ["item"] = name };
        if (quantity != -1)
        {
            if (quantity <= 0 || quantity > stack)
            {
                Bot.Log($"Cannot sell {quantity} of {name}. Choose a quantity from 1 to {stack}.");
                return;
            }
            // Older apps omit favorite and may silently ignore qty. A present null is a new-format row.
            if (!item.ContainsKey("favorite") && quantity < stack)
            {
                Bot.Log($"Cannot sell {quantity} of {name}. This host may sell the whole stack ({stack}).");
                return;
            }
            sale["qty"] = quantity;
        }
        Host.Command("shop.sell", sale, TimeSpan.FromSeconds(20));
        Bot.Wait.ForItemSell();
    }

    public void LoadHairShop(int id) => throw new NotAllowedException("not allowed by BeastQuest: Shops.LoadHairShop (only shop.load is offered)");

    public void LoadArmourCustomizer() => throw new NotAllowedException("not allowed by BeastQuest: Shops.LoadArmourCustomizer (not offered to scripts)");
}

[CoverMembersOf(typeof(IScriptSend))]
internal sealed partial class SendPart : BotPart, IScriptSend
{
    public SendPart(SkuaBot bot) : base(bot) { }

    /// <summary>
    /// The packets scripts send for travel, drops, quests and rest become BeastQuest's typed commands (no
    /// extra capability); anything else goes through packet.send, which BeastQuest grants every script it
    /// launches (chat and blocked shops stay refused there).
    /// </summary>
    [Partial("travel, drop, quest, rest, AFK, social setting, mail and house packets become typed commands; others need BeastQuest's packet.send")]
    public void Packet(string packet, string type = "String")
    {
        Runtime.CheckScriptTermination();
        if (PacketTranslator.TryTranslate(Bot, packet))
            return;
        if (!Host.HasCap("packet.send") && PacketTranslator.IsHarmless(packet))
        {
            WarnOnce("packet", $"skipped a game packet BeastQuest does not let this script send ({PacketTranslator.Command(packet)})");
            return;
        }
        Host.Command("packet.send", new JsonObject { ["packet"] = packet });
    }

    private readonly HashSet<string> _warned = new();

    private void WarnOnce(string key, string text)
    {
        lock (_warned)
        {
            if (!_warned.Add(key + text))
                return;
        }
        Runtime.LogWarning(text);
    }

    private async Task Repeat(Action send, int delay, CancellationToken token)
    {
        while (!token.IsCancellationRequested && !Bot.ShouldExit)
        {
            send();
            await Task.Delay(Math.Max(1, delay), token);
        }
    }

    public Task PacketSpam(string packet, string type, int delay, CancellationToken token) => Repeat(() => Packet(packet, type), delay, token);

    /// <summary>A fake server message shown by the game only. Skipped with one warning without packet.send.</summary>
    [Partial("chat lines and quest values go through chat.local and quest.update_client; anything else needs packet.send and is skipped with a warning without it")]
    public void ClientPacket(string packet, string type = "str")
    {
        Runtime.CheckScriptTermination();
        if (PacketTranslator.TryTranslateClient(Bot, packet))
            return;
        if (!Host.HasCap("packet.send"))
        {
            WarnOnce("client", "skipped a client-only game message: BeastQuest did not grant packet.send");
            return;
        }
        Host.Command("packet.send", new JsonObject { ["packet"] = packet, ["to"] = "client" });
    }

    public Task ClientPacketSpam(string packet, string type, int delay, CancellationToken token) => Repeat(() => ClientPacket(packet, type), delay, token);

    public void Whisper(string name, string message) => Packet($"%xt%zm%whisper%1%{message}%{name}%");

    private void ClientMessage(string type, string message, string sentBy) => ClientPacket($"%xt%chatm%0%{type}~{message}%{sentBy}%");

    public void ClientServer(string message, string sentBy = "Skua") => ClientMessage("server", message, sentBy);
    [Partial("shown on the server channel: BeastQuest's chat.local leaves out the moderator channel")]
    public void ClientModerator(string message, string sentBy = "Skua") => ClientMessage("moderator", message, sentBy);
    public void ClientWarning(string message, string sentBy = "Skua") => ClientMessage("warning", message, sentBy);
    public void ClientEvent(string message, string sentBy = "Skua") => ClientMessage("event", message, sentBy);
    public void ClientWhisper(string message, string sentBy = "Skua") => ClientMessage("whisper", message, sentBy);
    public void ClientZone(string message, string sentBy = "Skua") => ClientMessage("zone", message, sentBy);
    public void ClientGuild(string message, string sentBy = "Skua") => ClientMessage("guild", message, sentBy);
}

/// <summary>Turns the raw game packets scripts send for everyday actions into BeastQuest's typed commands.</summary>
internal static class PacketTranslator
{
    /// <summary>The packet's command (the third field of %xt%zm%cmd%...).</summary>
    public static string Command(string packet)
    {
        string[] f = Fields(packet);
        return f.Length > 2 ? f[2] : packet;
    }

    /// <summary>Client preference and presence packets a script can do without: skipped with a warning.</summary>
    public static bool IsHarmless(string packet) => Command(packet) is "afk" or "uopref" or "mailList";

    private static string[] Fields(string packet) => packet.Split('%', StringSplitOptions.RemoveEmptyEntries);

    private static int Int(string s) => int.TryParse(s, NumberStyles.Integer, CultureInfo.InvariantCulture, out int n) ? n : -1;

    public static bool TryTranslate(SkuaBot bot, string packet)
    {
        string[] f = Fields(packet);
        if (f.Length < 3 || f[0] != "xt" || f[1] != "zm")
            return false;
        GameHost host = bot.Host;
        switch (f[2])
        {
            case "cmd" when f.Length >= 7 && f[4] == "tfer":
                // %xt%zm%cmd%room%tfer%user%map[%cell%pad]%
                JsonObject join = new() { ["map"] = f[6], ["private"] = false };
                if (f.Length > 7)
                    join["cell"] = f[7];
                if (f.Length > 8)
                    join["pad"] = f[8];
                host.Soft("map.join", join, TimeSpan.FromSeconds(25));
                return true;
            case "moveToCell" when f.Length >= 5:
                JsonObject jump = new() { ["cell"] = f[4] };
                if (f.Length > 5)
                    jump["pad"] = f[5];
                host.Soft("map.jump", jump, TimeSpan.FromSeconds(10));
                return true;
            case "getDrop" when f.Length >= 5 && Int(f[4]) > 0:
                host.Soft("drops.pickup", new JsonObject { ["id"] = Int(f[4]) });
                return true;
            case "acceptQuest" when f.Length >= 5 && Int(f[4]) > 0:
                host.Soft("quest.accept", new JsonObject { ["id"] = Int(f[4]) });
                return true;
            case "tryQuestComplete" when f.Length >= 5 && Int(f[4]) > 0:
                JsonObject done = new() { ["id"] = Int(f[4]) };
                if (f.Length > 5 && Int(f[5]) > 0)
                    done["item_id"] = Int(f[5]);
                if (f.Length > 7 && Int(f[7]) > 0)
                    done["qty"] = Int(f[7]);
                host.Soft("quest.complete", done);
                return true;
            case "restRequest":
                host.Flash("rest");
                return true;
            case "aggroMon":
                host.Flash("aggroMonsters");
                return true;
            case "afk" when f.Length >= 5 && f[4] == "false" && host.Offers("player.afk_clear"):
                host.Soft("player.afk_clear", null);
                return true;
            case "cmd" when f.Length >= 7 && f[4] == "uopref" && host.Offers("player.pref"):
                // %xt%zm%cmd%room%uopref%key%value%
                host.Soft("player.pref", new JsonObject { ["key"] = f[5], ["value"] = f[6].Equals("true", StringComparison.OrdinalIgnoreCase) });
                return true;
            case "mailList" when host.Offers("mail.list"):
                // %xt%zm%mailList%uid%cursor%: BeastQuest fills in the player id itself.
                host.Soft("mail.list", new JsonObject { ["cursor"] = f.Length > 5 ? Math.Max(0, Int(f[5])) : 0 });
                return true;
            case "mailClaim" when f.Length >= 6 && Int(f[5]) > 0 && host.Offers("mail.claim"):
                host.Soft("mail.claim", new JsonObject { ["id"] = Int(f[5]) });
                return true;
            case "house" when f.Length >= 5 && f[4].Equals(bot.Player.Username, StringComparison.OrdinalIgnoreCase) && host.Offers("map.house"):
                host.Soft("map.house", null);
                return true;
            default:
                return false;
        }
    }

    /// <summary>chat.local refuses %, ~ and control characters and caps the length: drop the first, cut to the cap.</summary>
    private static string ChatText(string text, int max)
    {
        string clean = new(text.Where(c => c is not '%' and not '~' && !char.IsControl(c)).ToArray());
        return clean.Length > max ? clean[..max] : clean;
    }

    /// <summary>Client-only messages BeastQuest has a fixed command for: chat lines and quest slot values.</summary>
    public static bool TryTranslateClient(SkuaBot bot, string packet)
    {
        GameHost host = bot.Host;
        string[] f = packet.Split('%');
        // %xt%chatm%0%channel~text%from%  ->  ["", "xt", "chatm", "0", "channel~text", "from", ""]
        if (f.Length >= 6 && f[1] == "xt" && f[2] == "chatm" && f[4].IndexOf('~') is int tilde and > 0)
        {
            // BeastQuest leaves out the moderator channel so a helper's line cannot pass for AQW staff;
            // those lines (CoreBots' log-in-chat) show on the server channel instead.
            string channel = f[4][..tilde] == "moderator" ? "server" : f[4][..tilde];
            if (channel is not ("server" or "event" or "warning" or "guild") || !host.Offers("chat.local"))
                return false;
            string text = ChatText(f[4][(tilde + 1)..], 500);
            if (text.Length == 0)
                text = " ";
            JsonObject p = new() { ["channel"] = channel, ["text"] = text };
            if (ChatText(f[5], 32) is { Length: > 0 } from && from.Trim().Length > 0)
                p["from"] = from;
            host.Soft("chat.local", p);
            return true;
        }
        if (packet.StartsWith('{') && packet.Contains("\"updateQuest\"", StringComparison.Ordinal) && host.Offers("quest.update_client"))
        {
            JsonNode? o = JsonNode.Parse(packet)?["b"]?["o"];
            if (o is null)
                return false;
            host.Soft("quest.update_client", new JsonObject { ["slot"] = GameHost.Int(o, "iIndex"), ["value"] = GameHost.Int(o, "iValue") });
            return true;
        }
        return false;
    }
}

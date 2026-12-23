using System.Text.Json.Nodes;
using Newtonsoft.Json.Linq;
using Skua.Core.Interfaces;
using Skua.Core.Models;
using Skua.Core.Models.Factions;
using Skua.Core.Models.Items;

namespace SkuaRunner.Runtime.Parts;

/// <summary>
/// One item list (inventory, temp inventory or bank) from the state mirror.
/// BeastQuest's state carries each item's own game object (<c>raw</c>, with quantity and CharItemID made
/// current); the typed fields (id, name, qty, category, AC, equipped, CharItemID, stack, level, meta) are laid
/// over it, so an item whose game object BeastQuest has not seen (a fresh drop pickup) still reads right.
/// An older BeastQuest without <c>raw</c> gets the other fields from the game's item objects (getGameObject),
/// re-read only when an item appears that they lack, or after a minute.
/// </summary>
internal sealed class ItemList<T> where T : ItemBase, new()
{
    private const int RefreshMs = 60_000;
    private const int RetryMs = 2_000;

    private readonly GameHost _host;
    private readonly string _section;
    private readonly string _objectPath;
    private readonly bool _temp;
    private readonly object _lock = new();
    private Dictionary<int, JObject> _rich = new();
    private long _richAt = long.MinValue / 2;
    private JsonArray? _lastState;
    private List<T>? _last;

    public ItemList(GameHost host, string section, string objectPath, bool temp)
    {
        _host = host;
        _section = section;
        _objectPath = objectPath;
        _temp = temp;
    }

    public List<T> Items
    {
        get
        {
            JsonArray state = _host.Items[_section] as JsonArray ?? new JsonArray();
            lock (_lock)
            {
                if (ReferenceEquals(state, _lastState) && _last is not null)
                    return new List<T>(_last);
            }
            // The raw key is there (null or not) on every item when BeastQuest serves raw objects.
            bool hasRaw = state.Count == 0 || state.All(i => i is JsonObject o && o.ContainsKey("raw"));
            if (!hasRaw)
                RefreshRichIfStale(state);

            List<T> built = new();
            lock (_lock)
            {
                foreach (JsonNode? s in state)
                {
                    if (s is not JsonObject o)
                        continue;
                    int id = GameHost.Int(o, "id");
                    T? item;
                    try
                    {
                        JObject merged = hasRaw
                            ? (o["raw"] is JsonObject raw ? JObject.Parse(raw.ToJsonString()) : new JObject())
                            : _rich.TryGetValue(id, out JObject? rich) ? (JObject)rich.DeepClone() : new JObject();
                        Overlay(merged, o, id);
                        item = merged.ToObject<T>();
                    }
                    catch (Exception e) when (e is Newtonsoft.Json.JsonException or FormatException or OverflowException or InvalidCastException)
                    {
                        JObject typed = new();
                        Overlay(typed, o, id);
                        item = typed.ToObject<T>();
                    }
                    if (item is not null)
                        built.Add(item);
                }
                _lastState = state;
                _last = built;
                return new List<T>(built);
            }
        }
    }

    /// <summary>The typed state fields win over the game object: they are what BeastQuest saw last.</summary>
    private void Overlay(JObject merged, JsonObject s, int id)
    {
        merged["ItemID"] = id;
        merged["sName"] = GameHost.Str(s, "name");
        merged["iQty"] = GameHost.Int(s, "qty");
        if (GameHost.Has(s, "category"))
            merged["sType"] = GameHost.Str(s, "category");
        merged["bCoins"] = GameHost.Bool(s, "ac");
        if (GameHost.Has(s, "equipped"))
            merged["bEquip"] = GameHost.Bool(s, "equipped");
        if (GameHost.Int(s, "char_item_id") > 0)
            merged["CharItemID"] = GameHost.Int(s, "char_item_id");
        if (GameHost.Int(s, "max_stack") > 0)
            merged["iStk"] = GameHost.Int(s, "max_stack");
        if (GameHost.Has(s, "level"))
            merged["iLvl"] = GameHost.Int(s, "level");
        if (GameHost.Has(s, "enh_level"))
            merged["EnhLvl"] = GameHost.Int(s, "enh_level");
        if (GameHost.Has(s, "member"))
            merged["bUpg"] = GameHost.Bool(s, "member");
        if (GameHost.Str(s, "meta") is { Length: > 0 } meta)
            merged["sMeta"] = meta;
        if (_temp || GameHost.Bool(s, "temp"))
            merged["bTemp"] = true;
    }

    private void RefreshRichIfStale(JsonArray state)
    {
        List<int> ids = state.Select(i => GameHost.Int(i, "id")).ToList();
        long now = Environment.TickCount64;
        lock (_lock)
        {
            bool stale = now - _richAt > RefreshMs || (ids.Any(id => !_rich.ContainsKey(id)) && now - _richAt > RetryMs);
            if (!stale)
                return;
        }
        Dictionary<int, JObject> byId = new();
        if (GameHost.Parse<JArray?>(_host.Object(_objectPath, cache: false), null) is JArray array)
        {
            foreach (JToken t in array)
                if (t is JObject o && int.TryParse(o["ItemID"]?.ToString(), out int id))
                    byId.TryAdd(id, o);
        }
        lock (_lock)
        {
            if (byId.Count > 0 || _rich.Count == 0)
                _rich = byId;
            _richAt = now;
            _last = null;
            _lastState = null;
        }
    }
}

[CoverMembersOf(typeof(IScriptInventory))]
internal sealed partial class InventoryPart : BotPart, IScriptInventory
{
    private readonly ItemList<InventoryItem> _items;

    public InventoryPart(SkuaBot bot) : base(bot)
    {
        _items = new ItemList<InventoryItem>(bot.Host, "inventory", "world.myAvatar.items", temp: false);
    }

    [Partial("from BeastQuest's state (the game's own item records with raw:true); an older BeastQuest without raw fills the other fields from the game's item objects")]
    public List<InventoryItem> Items => _items.Items;

    public int Slots => Obj("world.myAvatar.objData.iBagSlots", 0);

    [Partial("counts every inventory item, items in the separate category pools too")]
    public int UsedSlots => Items.Count;

    [Partial("always false: BeastQuest does not say whether the inventory has category pools")]
    public bool HasCategories => false;

    [Partial("always 0: see HasCategories")]
    public int MiscSlots => 0;

    [Partial("always 0: see HasCategories")]
    public int MiscUsedSlots => 0;

    public int MiscFreeSlots => MiscSlots - MiscUsedSlots;

    [Partial("always \"bag\": see HasCategories")]
    public string GetPool(ItemBase item) => "bag";

    /// <summary>Room for the item: a stack already held with room left, or a free bag slot.</summary>
    [Partial("stack room or a free bag slot; the category pools are not checked")]
    public bool HasSpaceFor(ItemBase item, int quantity = 1)
    {
        if (item.Temp)
            return true;
        InventoryItem? held = Items.Find(i => i.ID == item.ID);
        if (held is not null)
            return held.MaxStack <= 0 || held.Quantity + quantity <= held.MaxStack;
        return Slots <= 0 || UsedSlots < Slots;
    }

    public bool CanBank(InventoryItem item) => (!HasCategories || item.Category != ItemCategory.Class) && Bot.Inventory.GetItem(item.ID) is not null;

    // The public API is binary. An unknown flag is protected just like a favorite.
    [Partial("treats an unknown favorite flag as protected")]
    public bool IsFavorited(int itemId)
        => Host.Items["inventory"] is not JsonArray items ||
           Favorite(items.OfType<JsonObject>().FirstOrDefault(i => GameHost.Int(i, "id") == itemId)) != false;

    internal static bool? Favorite(JsonObject? entry)
        => entry?["favorite"] is JsonValue v && v.TryGetValue(out bool favorite) ? favorite : null;

    public void EquipItem(int id)
    {
        if (Bot.Inventory.GetItem(id) is null) return;
        Bot.Wait.ForActionCooldown(GameActions.EquipItem);
        Host.Flash("equipItem", id);
        Bot.Wait.ForItemEquip(id);
    }

    public void EquipUsableItem(InventoryItem? item)
    {
        if (item is not null && Bot.Inventory.Contains(item.ID))
            Host.Flash("equipPotion", item.ID);
    }

    public bool ToBank(InventoryItem item)
    {
        if (!CanBank(item)) return false;
        Host.Soft("bank.deposit", new JsonObject { ["items"] = new JsonArray(item.Name) });
        Bot.Wait.ForInventoryToBank(item.ID);
        return Bot.Inventory.GetItem(item.ID) is null;
    }

    public bool EnsureToBank(string name) => Bot.Inventory.GetItem(name) is { } item && CanBank(item) && Retry(() => ToBank(item));

    public bool EnsureToBank(int id) => Bot.Inventory.GetItem(id) is { } item && CanBank(item) && Retry(() => ToBank(item));
}

[CoverMembersOf(typeof(IScriptTempInv))]
internal sealed partial class TempInventoryPart : BotPart, IScriptTempInv
{
    private readonly ItemList<ItemBase> _items;

    public TempInventoryPart(SkuaBot bot) : base(bot)
    {
        _items = new ItemList<ItemBase>(bot.Host, "temp_inventory", "world.myAvatar.tempitems", temp: true);
    }

    [Partial("from BeastQuest's state (the game's own item records with raw:true); an older BeastQuest without raw fills the other fields from the game's item objects")]
    public List<ItemBase> Items => _items.Items;
}

[CoverMembersOf(typeof(IScriptHouseInv))]
internal sealed partial class HouseInventoryPart : BotPart, IScriptHouseInv
{
    public HouseInventoryPart(SkuaBot bot) : base(bot) { }

    public List<InventoryItem> Items => Obj("world.myAvatar.houseitems", new List<InventoryItem>());
    public int Slots => Obj("world.myAvatar.objData.iHouseSlots", 0);
    public int UsedSlots => Obj("world.myAvatar.houseitems.length", 0);

    [Partial("BeastQuest's bank.deposit moves by name from the inventory; a house item is refused there")]
    public bool ToBank(InventoryItem item)
    {
        Runtime.LogWarning($"Cannot bank {item.Name}: BeastQuest only accepts backpack deposits.");
        return false;
    }

    public bool EnsureToBank(string name) => Bot.House.GetItem(name) is { } item && ToBank(item);

    public bool EnsureToBank(int id) => Bot.House.GetItem(id) is { } item && ToBank(item);
}

[CoverMembersOf(typeof(IScriptBank))]
internal sealed partial class BankPart : BotPart, IScriptBank
{
    private readonly ItemList<InventoryItem> _items;
    private bool _warnedNoBank;

    public BankPart(SkuaBot bot) : base(bot)
    {
        _items = new ItemList<InventoryItem>(bot.Host, "bank", "world.bankinfo.items", temp: false);
    }

    /// <summary>Set by the packet router on a loadBank reply, cleared on logout.</summary>
    public bool Loaded { get; set; }

    [Partial("from BeastQuest's state (the game's own item records with raw:true); an older BeastQuest without raw fills the other fields from the game's item objects")]
    public List<InventoryItem> Items => _items.Items;

    public int Slots => Obj("world.myAvatar.objData.iBankSlots", 0);
    public int UsedSlots => Obj("world.myAvatar.iBankCount", 0);

    /// <summary>
    /// Opens the bank window (BeastQuest's openBank, which needs the bank capability). Without it the call is
    /// skipped with one warning, so scripts that open the bank only to read it keep running.
    /// </summary>
    [Partial("skipped with a warning when BeastQuest did not grant the bank capability")]
    public void Open()
    {
        if (!HasBank())
            return;
        Host.Flash("openBank");
    }

    /// <summary>Loads the bank list by opening the bank.</summary>
    [Partial("loads through BeastQuest's openBank; skipped with a warning without the bank capability")]
    public void Load(bool waitForLoad = true)
    {
        if (Loaded || !HasBank())
            return;
        Host.Flash("openBank");
        if (waitForLoad)
            Bot.Wait.ForTrue(() => Loaded || Items.Count > 0, 20);
    }

    private bool HasBank()
    {
        if (Host.HasCap("bank"))
            return true;
        if (!_warnedNoBank)
        {
            _warnedNoBank = true;
            Runtime.LogWarning("not allowed by BeastQuest: bank (the bank is not opened; bank reads show what the game already loaded)");
        }
        return false;
    }

    public bool Swap(string invItem, string bankItem) => Bot.Inventory.GetItem(invItem) is { } a && Bot.Bank.GetItem(bankItem) is { } b && Swap(a, b);

    public bool Swap(int invItem, int bankItem) => Bot.Inventory.GetItem(invItem) is { } a && Bot.Bank.GetItem(bankItem) is { } b && Swap(a, b);

    [Partial("two BeastQuest moves (deposit, then withdraw) instead of the game's one swap message")]
    public bool Swap(InventoryItem invItem, InventoryItem bankItem) => Bot.Inventory.ToBank(invItem) && ToInventory(bankItem);

    public bool EnsureSwap(string invItem, string bankItem, bool loadBank = true)
    {
        if (loadBank) Load();
        return Bot.Bank.GetItem(bankItem) is { } item && Bot.Inventory.EnsureToBank(invItem)
            && EnsureToInventory(item.ID, false);
    }

    public bool EnsureSwap(int invItem, int bankItem, bool loadBank = true)
    {
        if (loadBank) Load();
        return Bot.Bank.GetItem(bankItem) is { } item && Bot.Inventory.EnsureToBank(invItem)
            && EnsureToInventory(item.ID, false);
    }

    public bool ToInventory(InventoryItem item)
    {
        if (!Bot.Bank.Contains(item.ID) || !Bot.Inventory.HasSpaceFor(item, item.Quantity)) return false;
        Host.Soft("bank.withdraw", new JsonObject { ["items"] = new JsonArray(item.Name) });
        Bot.Wait.ForBankToInventory(item.ID);
        return Bot.Inventory.Contains(item.ID);
    }

    public bool EnsureToInventory(string name, bool loadBank = true)
    {
        if (loadBank) Load();
        return Bot.Bank.GetItem(name) is { } item && Bot.Inventory.HasSpaceFor(item, item.Quantity)
            && Retry(() => ToInventory(item));
    }

    public bool EnsureToInventory(int id, bool loadBank = true)
    {
        if (loadBank) Load();
        return Bot.Bank.GetItem(id) is { } item && Bot.Inventory.HasSpaceFor(item, item.Quantity)
            && Retry(() => ToInventory(item));
    }
}

[CoverMembersOf(typeof(IScriptInventoryHelper))]
internal sealed partial class InventoryHelperPart : BotPart, IScriptInventoryHelper
{
    public InventoryHelperPart(SkuaBot bot) : base(bot) { }

    public bool Check(string name, int quantity = 1, bool moveToInventory = true) =>
        Locate(item => string.Equals(item.Name.Trim(), name.Trim(), StringComparison.OrdinalIgnoreCase),
            quantity, moveToInventory);

    public bool Check(int id, int quantity = 1, bool moveToInventory = true) =>
        Locate(item => item.ID == id, quantity, moveToInventory);

    private bool Locate(Predicate<ItemBase> matches, int quantity, bool withdraw)
    {
        if (quantity <= 0) return true;
        if (Covers(Bot.TempInv.Items.Find(matches), quantity)) return true;
        if (Covers(Bot.Inventory.Items.Find(matches), quantity)) return true;

        var stored = Bot.Bank.Items.Find(matches);
        if (!Covers(stored, quantity)) return Bot.House.Items.Exists(matches);
        return !withdraw || Bot.Bank.EnsureToInventory(stored!.ID, loadBank: false);
    }

    private static bool Covers(ItemBase? item, int quantity) =>
        item is not null && (item.Category == ItemCategory.Class || item.Quantity >= quantity);

    public bool HasAll(IEnumerable<string> itemNames, int quantity = 1, bool moveToInventory = true)
        => Scan(itemNames.ToArray(), i => i.Name, quantity, moveToInventory, any: false);

    public bool HasAny(IEnumerable<string> itemNames, int quantity = 1, bool moveToInventory = true)
        => Scan(itemNames.ToArray(), i => i.Name, quantity, moveToInventory, any: true);

    public bool HasAll(IEnumerable<int> itemIds, int quantity = 1, bool moveToInventory = true)
        => Scan(itemIds.ToArray(), i => i.ID, quantity, moveToInventory, any: false);

    public bool HasAny(IEnumerable<int> itemIds, int quantity = 1, bool moveToInventory = true)
        => Scan(itemIds.ToArray(), i => i.ID, quantity, moveToInventory, any: true);

    private bool Scan<TKey>(TKey[] keys, Func<ItemBase, TKey> keyOf, int quantity, bool moveToInventory, bool any) where TKey : notnull
    {
        Bot.Bank.Load();
        if (keys.Length == 0 || quantity <= 0) return true;
        var temp = ToMap(Bot.TempInv.Items, keyOf);
        var bag = ToMap(Bot.Inventory.Items, keyOf);
        var bank = ToMap(Bot.Bank.Items, keyOf);
        var house = ToMap(Bot.House.Items, keyOf);
        bool Has(TKey key)
        {
            if (Covers(temp.GetValueOrDefault(key), quantity) || Covers(bag.GetValueOrDefault(key), quantity)) return true;
            if (bank.TryGetValue(key, out var item) && Covers(item, quantity))
                return !moveToInventory || Bot.Bank.EnsureToInventory(item.ID, false);
            return house.ContainsKey(key);
        }
        return any ? keys.Any(Has) : keys.All(Has);
    }

    private static Dictionary<TKey, T> ToMap<T, TKey>(List<T> items, Func<ItemBase, TKey> keyOf) where T : ItemBase where TKey : notnull
    {
        Dictionary<TKey, T> map = new();
        foreach (T item in items)
            map.Add(keyOf(item), item);
        return map;
    }
}

[CoverMembersOf(typeof(IScriptFaction))]
internal sealed partial class FactionPart : BotPart, IScriptFaction
{
    public FactionPart(SkuaBot bot) : base(bot) { }

    public List<Faction> FactionList => Obj("world.myAvatar.factions", new List<Faction>());
}

using System.Text.Json.Nodes;

namespace SkuaRunner.FakeHost;

public sealed partial class FakeWorld
{
    private JsonNode? _servedShop;

    /// <summary>Shop contents by shop id, each shaped as the game's shopinfo. A shop not named here lists nothing.</summary>
    public IReadOnlyDictionary<int, JsonObject> Shops { get; set; } = new Dictionary<int, JsonObject>();

    // As the game does: the loaded shop can be read back. A shop a test wrote itself stays.
    private void ServeShop(int id)
    {
        JsonNode? now = Game["world"]!["shopinfo"];
        if (now is not null && !ReferenceEquals(now, _servedShop))
            return;
        _servedShop = Shops.TryGetValue(id, out JsonObject? known)
            ? known.DeepClone()
            : new JsonObject { ["ShopID"] = id, ["sName"] = "Fake Shop", ["items"] = new JsonArray() };
        Game["world"]!["shopinfo"] = _servedShop;
    }

    // Buys from a served shop: takes the merge items and adds what was bought. Nothing happens when one is short.
    private void BuyFromShop(JsonObject p)
    {
        lock (_lock)
        {
            string? name = p["item"]?.ToString();
            int id = p["item_id"]?.GetValue<int>() ?? 0;
            JsonObject? listing = (_servedShop?["items"] as JsonArray)?.OfType<JsonObject>().FirstOrDefault(i =>
                id > 0 ? i["ItemID"]!.GetValue<int>() == id : string.Equals(i["sName"]!.ToString(), name, StringComparison.OrdinalIgnoreCase));
            if (listing is null || !ReferenceEquals(Game["world"]!["shopinfo"], _servedShop))
                return;

            int qty = Math.Max(1, p["qty"]?.GetValue<int>() ?? 1);
            JsonArray bag = (JsonArray)Path("world.myAvatar.items")!;
            JsonObject? Held(int item) => bag.OfType<JsonObject>().FirstOrDefault(i => i["ItemID"]?.GetValue<int>() == item);
            var costs = ((JsonArray)listing["turnin"]!).OfType<JsonObject>()
                .Select(c => (Id: c["ItemID"]!.GetValue<int>(), Need: c["iQty"]!.GetValue<int>() * qty)).ToList();
            if (costs.Any(c => (Held(c.Id)?["iQty"]!.GetValue<int>() ?? 0) < c.Need))
                return;
            foreach (var c in costs)
            {
                JsonObject held = Held(c.Id)!;
                int left = held["iQty"]!.GetValue<int>() - c.Need;
                if (left > 0)
                    held["iQty"] = left;
                else
                    bag.Remove(held);
            }
            Add(new FakeItem(listing["ItemID"]!.GetValue<int>(), listing["sName"]!.ToString(), qty), temp: false);
        }
    }
}

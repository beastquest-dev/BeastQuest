namespace Skua.Core.Models.Shops;

/// <summary>An item for sale.</summary>
public class ShopItem : ItemBase
{
    /// <summary>Id of this entry in the shop. One item can have several entries.</summary>
    [JsonProperty("ShopItemID"), JsonConverter(typeof(LooseValue))]
    public int ShopItemID { get; set; }

    /// <summary>Price in gold, or in AC when Coins is true.</summary>
    [JsonProperty("iCost"), JsonConverter(typeof(LooseValue))]
    public int Cost { get; set; }

    /// <summary>Level needed.</summary>
    [JsonProperty("iLvl"), JsonConverter(typeof(LooseValue))]
    public int Level { get; set; }

    /// <summary>Faction needed, "None" for none.</summary>
    [JsonProperty("sFaction")]
    public string Faction { get; set; } = string.Empty;

    /// <summary>Reputation points needed.</summary>
    [JsonProperty("iReqRep"), JsonConverter(typeof(LooseValue))]
    public int RequiredReputation { get; set; }

    /// <summary>Items a merge shop takes.</summary>
    [JsonProperty("turnin"), JsonConverter(typeof(ItemGroups))]
    public List<ItemBase> Requirements { get; set; } = new();
}

/// <summary>A shop seen in this session. Two are equal when the id is.</summary>
public sealed class ShopInfo(int id, string name, List<ShopItem> items) : IEquatable<ShopInfo>
{
    public int ID { get; } = id;
    public string Name { get; } = name;
    public List<ShopItem> Items { get; } = items;

    public bool Equals(ShopInfo? other) => other?.ID == ID;
    public override bool Equals(object? obj) => Equals(obj as ShopInfo);
    public override int GetHashCode() => ID;
}

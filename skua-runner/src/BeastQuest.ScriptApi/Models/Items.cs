namespace Skua.Core.Models.Items;

/// <summary>Any item, read from the game's own item object.</summary>
[JsonObject(MemberSerialization.OptIn, ItemNullValueHandling = NullValueHandling.Ignore)]
public class ItemBase
{
    /// <summary><see cref="CategoryString"/> as an enum, Unknown when it does not match.</summary>
    public ItemCategory Category
        => Enum.TryParse(CategoryString.Replace(" ", string.Empty), ignoreCase: true, out ItemCategory category) && Enum.IsDefined(category)
            ? category
            : ItemCategory.Unknown;

    /// <summary>The category as the game writes it, for example "Server Use".</summary>
    [JsonProperty("sType")]
    public string CategoryString { get; set; } = string.Empty;

    /// <summary>Tagged AC.</summary>
    [JsonProperty("bCoins"), JsonConverter(typeof(LooseValue))]
    public bool Coins { get; set; }

    [JsonProperty("sDesc")]
    public string Description { get; set; } = string.Empty;

    /// <summary>The item's file on the game server.</summary>
    [JsonProperty("sFile")]
    public string FileLink { get; set; } = string.Empty;

    [JsonProperty("ItemID"), JsonConverter(typeof(LooseValue))]
    public int ID { get; set; }

    /// <summary>Equipment slot code, for example "Weapon", "he", "ba", "ar" or "co".</summary>
    [JsonProperty("sES")]
    public string ItemGroup { get; set; } = string.Empty;

    [JsonProperty("iStk"), JsonConverter(typeof(LooseValue))]
    public int MaxStack { get; set; }

    /// <summary>Damage and gain bonuses, for example "dmgAll:1.3,gold:1.25".</summary>
    [JsonProperty("sMeta")]
    public string Meta { get; set; } = string.Empty;

    [JsonProperty("sName")]
    public string Name { get; set; } = string.Empty;

    [JsonProperty("iQty"), JsonConverter(typeof(LooseValue))]
    public int Quantity { get; set; }

    /// <summary>A temporary quest item.</summary>
    [JsonProperty("bTemp"), JsonConverter(typeof(LooseValue))]
    public bool Temp { get; set; }

    /// <summary>Members only.</summary>
    [JsonProperty("bUpg"), JsonConverter(typeof(LooseValue))]
    public bool Upgrade { get; set; }

    public override string ToString() => $"{Name} [{ID}] x{Quantity}";
}

/// <summary>An owned item.</summary>
public class InventoryItem : ItemBase
{
    /// <summary>Id of this copy, needed in bank and sell packets.</summary>
    [JsonProperty("CharItemID"), JsonConverter(typeof(LooseValue))]
    public int CharItemID { get; set; }

    [JsonProperty("bEquip"), JsonConverter(typeof(LooseValue))]
    public bool Equipped { get; set; }

    /// <summary>Worn as a cosmetic, which can differ from <see cref="Equipped"/>.</summary>
    [JsonProperty("bWear"), JsonConverter(typeof(LooseValue))]
    public bool Wearing { get; set; }

    /// <summary>Level of its enhancement, 0 when not enhanced.</summary>
    [JsonProperty("EnhLvl"), JsonConverter(typeof(LooseValue))]
    public int EnhancementLevel { get; set; }

    /// <summary>Enhancement type (Fighter, Lucky and so on).</summary>
    [JsonProperty("EnhPatternID"), JsonConverter(typeof(LooseValue))]
    public int EnhancementPatternID { get; set; }

    [JsonProperty("ProcID")]
    private object? RawProc
    {
        get => ProcID;
        set => ProcID = int.TryParse(value?.ToString(), out int id) ? id : 1;
    }

    /// <summary>Special weapon enhancement (Forge and Awe kinds), 1 when the game names none.</summary>
    public int ProcID { get; set; } = 1;
}

/// <summary>Item categories. The names are the game's own, without spaces.</summary>
public enum ItemCategory
{
    Unknown,
    Amulet,
    Armor,
    Axe,
    Bow,
    Cape,
    Class,
    Dagger,
    Enhancement,
    FloorItem,
    Gauntlet,
    Gun,
    HandGun,
    Helm,
    House,
    Item,
    Mace,
    Misc,
    Necklace,
    Note,
    Pet,
    Polearm,
    QuestItem,
    Resource,
    Rifle,
    ServerUse,
    Staff,
    Sword,
    WallItem,
    Wand,
    Whip,
}

/// <summary>Kinds of boost item.</summary>
public enum BoostType
{
    Gold,
    Class,
    Reputation,
    Experience,
}

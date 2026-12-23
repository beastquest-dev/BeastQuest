using System.Runtime.Serialization;

namespace Skua.Core.Models.Quests;

/// <summary>A quest from the server.</summary>
[JsonObject(MemberSerialization.OptIn, ItemNullValueHandling = NullValueHandling.Ignore)]
public class Quest
{
    // One generator script fills this field by reflection, so its name is part of the script API.
    private List<ItemBase>? _reqCache;

    [JsonProperty("oItems"), JsonConverter(typeof(ItemGroups))]
    private List<ItemBase>? TurnInItems { get; set; }

    [JsonProperty("turnin"), JsonConverter(typeof(ItemGroups))]
    private List<ItemBase>? TurnInAmounts { get; set; }

    /// <summary>Items needed to accept.</summary>
    [JsonProperty("oReqd"), JsonConverter(typeof(ItemGroups))]
    public List<ItemBase> AcceptRequirements { get; set; } = new();

    /// <summary>Accepted.</summary>
    public bool Active => !string.IsNullOrEmpty(Status);

    [JsonProperty("sDesc")]
    public string Description { get; set; } = string.Empty;

    /// <summary>Text after turning in.</summary>
    [JsonProperty("sEndText")]
    public string EndText { get; set; } = string.Empty;

    /// <summary>Achievement field of a daily, weekly or monthly quest, for example "id0".</summary>
    [JsonProperty("sField")]
    public string Field { get; set; } = string.Empty;

    /// <summary>Gold reward.</summary>
    [JsonProperty("iGold"), JsonConverter(typeof(LooseValue))]
    public int Gold { get; set; }

    [JsonProperty("QuestID"), JsonConverter(typeof(LooseValue))]
    public int ID { get; set; }

    /// <summary>Bit in <see cref="Field"/>.</summary>
    [JsonProperty("iIndex"), JsonConverter(typeof(LooseValue))]
    public int Index { get; set; }

    /// <summary>Level needed.</summary>
    [JsonProperty("iLvl"), JsonConverter(typeof(LooseValue))]
    public int Level { get; set; }

    [JsonProperty("sName")]
    public string Name { get; set; } = string.Empty;

    /// <summary>Can be done one time.</summary>
    [JsonProperty("bOnce"), JsonConverter(typeof(LooseValue))]
    public bool Once { get; set; }

    /// <summary>Class needed.</summary>
    [JsonProperty("iClass"), JsonConverter(typeof(LooseValue))]
    public int RequiredClassID { get; set; }

    [JsonProperty("iReqCP"), JsonConverter(typeof(LooseValue))]
    public int RequiredClassPoints { get; set; }

    /// <summary>Faction needed, 1 or less for none.</summary>
    [JsonProperty("FactionID"), JsonConverter(typeof(LooseValue))]
    public int RequiredFactionId { get; set; }

    [JsonProperty("iReqRep"), JsonConverter(typeof(LooseValue))]
    public int RequiredFactionRep { get; set; }

    /// <summary>Items to turn in, with the amounts the turn-in takes.</summary>
    public List<ItemBase> Requirements => _reqCache ??= TurnIn();

    /// <summary>Reward items, choice rewards included.</summary>
    [JsonProperty("oRewards"), JsonConverter(typeof(ItemGroups))]
    public List<ItemBase> Rewards { get; set; } = new();

    /// <summary>Reward ids with type and rate.</summary>
    [JsonProperty("reward")]
    public List<SimpleReward> SimpleRewards { get; set; } = new();

    /// <summary>Story slot, below 0 for none.</summary>
    [JsonProperty("iSlot"), JsonConverter(typeof(LooseValue))]
    public int Slot { get; set; }

    /// <summary>"c" when it can be turned in, any other text while in progress, null when not accepted.</summary>
    [JsonProperty("status")]
    public string? Status { get; set; }

    /// <summary>Members only.</summary>
    [JsonProperty("bUpg"), JsonConverter(typeof(LooseValue))]
    public bool Upgrade { get; set; }

    /// <summary>Story value this quest sets.</summary>
    [JsonProperty("iValue"), JsonConverter(typeof(LooseValue))]
    public int Value { get; set; }

    /// <summary>Experience reward.</summary>
    [JsonProperty("iExp"), JsonConverter(typeof(LooseValue))]
    public int XP { get; set; }

    private List<ItemBase> TurnIn()
    {
        List<ItemBase> items = TurnInItems ?? new List<ItemBase>();
        var byId = FirstById(items);
        foreach (ItemBase amount in TurnInAmounts ?? new List<ItemBase>())
            if (amount is not null && byId.TryGetValue(amount.ID, out var item))
                item.Quantity = amount.Quantity;
        return items;
    }

    private static Dictionary<int, ItemBase> FirstById(List<ItemBase> items)
    {
        Dictionary<int, ItemBase> byId = new();
        foreach (var item in items)
            if (item is not null) byId.TryAdd(item.ID, item);
        return byId;
    }

    // The reward list has ids only; the reward items carry the names and stack sizes.
    [OnDeserialized]
    private void NameRewards(StreamingContext context)
    {
        SimpleRewards.RemoveAll(r => r is null);
        var byId = FirstById(Rewards);
        foreach (SimpleReward reward in SimpleRewards)
        {
            if (!byId.TryGetValue(reward.ID, out var item))
                continue;
            if (string.IsNullOrEmpty(reward.Name))
                reward.Name = item.Name;
            if (reward.MaxStack == 0)
                reward.MaxStack = item.MaxStack;
        }
    }

    public override string ToString() => $"{Name} [{ID}]";
}

/// <summary>One quest of the quest data file. The file uses these property names.</summary>
public class QuestData
{
    public List<ItemBase> AcceptRequirements { get; set; } = new();
    public string Field { get; set; } = string.Empty;
    public int Gold { get; set; }
    public int ID { get; set; }
    public int Index { get; set; }
    public int Level { get; set; }
    public string Name { get; set; } = string.Empty;
    public bool Once { get; set; }
    public int RequiredClassID { get; set; }
    public int RequiredClassPoints { get; set; }
    public int RequiredFactionId { get; set; }
    public int RequiredFactionRep { get; set; }
    public List<ItemBase> Requirements { get; set; } = new();
    public List<ItemBase> Rewards { get; set; } = new();
    public List<SimpleReward> SimpleRewards { get; set; } = new();
    public int Slot { get; set; }
    public bool Upgrade { get; set; }
    public int Value { get; set; }
    public int XP { get; set; }

    public override string ToString() => $"{Name} [{ID}]";
}

/// <summary>A reward without item details.</summary>
[JsonObject(ItemNullValueHandling = NullValueHandling.Ignore)]
public class SimpleReward
{
    [JsonProperty("ItemID"), JsonConverter(typeof(LooseValue))]
    public int ID { get; set; }

    [JsonProperty("sName")]
    public string Name { get; set; } = string.Empty;

    /// <summary>2 is a choice reward.</summary>
    [JsonProperty("iType"), JsonConverter(typeof(LooseValue))]
    public int Type { get; set; }

    /// <summary>Drop chance in percent.</summary>
    [JsonProperty("iRate"), JsonConverter(typeof(LooseValue))]
    public float Rate { get; set; }

    [JsonProperty("iQty"), JsonConverter(typeof(LooseValue))]
    public int Quantity { get; set; }

    /// <summary>Most that can be held.</summary>
    [JsonProperty("iStk"), JsonConverter(typeof(LooseValue))]
    public int MaxStack { get; set; }
}

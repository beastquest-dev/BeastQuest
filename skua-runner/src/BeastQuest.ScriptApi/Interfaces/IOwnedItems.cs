namespace Skua.Core.Interfaces;

/// <summary>An item list with slots: the backpack, the bank or the house.</summary>
public interface IOwnedItems : IItemStore<InventoryItem>
{
    /// <summary>Slots owned.</summary>
    int Slots { get; }

    /// <summary>Slots in use.</summary>
    int UsedSlots { get; }

    /// <summary>Slots left.</summary>
    int FreeSlots => Slots - UsedSlots;

    /// <summary>True when the item is worn or placed.</summary>
    bool IsEquipped(string name) => GetItem(name) is { Equipped: true };

    /// <summary>Same, by item id.</summary>
    bool IsEquipped(int id) => GetItem(id) is { Equipped: true };

    /// <summary>True when the held quantity reached the item's MaxStack.</summary>
    bool IsMaxStack(string name) => GetItem(name) is { } item && item.Quantity >= item.MaxStack;

    /// <summary>Same, by item id.</summary>
    bool IsMaxStack(int id) => GetItem(id) is { } item && item.Quantity >= item.MaxStack;
}

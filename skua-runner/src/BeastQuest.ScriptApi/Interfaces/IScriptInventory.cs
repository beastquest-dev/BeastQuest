namespace Skua.Core.Interfaces;

/// <summary>The backpack.</summary>
public interface IScriptInventory : IOwnedItems
{
    /// <summary>True when the player marked the item as a favorite.</summary>
    bool IsFavorited(int itemId);

    /// <summary>Asks the server to equip the item.</summary>
    void EquipItem(string name)
    {
        if (GetItem(name) is { } item)
            EquipItem(item.ID);
    }

    /// <summary>Same, by item id.</summary>
    void EquipItem(int id);

    /// <summary>Puts a potion or scroll in skill slot 5.</summary>
    void EquipUsableItem(string name)
        => EquipUsableItem(GetItem(name));

    /// <summary>Moves one item to the bank. True once it left the backpack.</summary>
    bool ToBank(string name)
        => GetItem(name) is { } item && ToBank(item);

    /// <summary>Same, by item id.</summary>
    bool ToBank(int id)
        => GetItem(id) is { } item && ToBank(item);

    /// <summary>Moves the item and retries until it left the backpack. True on success.</summary>
    bool EnsureToBank(string name);

    /// <summary>Same, by item id.</summary>
    bool EnsureToBank(int id);

    /// <summary>Same, for several items.</summary>
    void EnsureToBank(params int[] ids)
    {
        foreach (int id in ids)
            EnsureToBank(id);
    }

    /// <summary>Moves that item to the bank. True once it left the backpack.</summary>
    bool ToBank(InventoryItem item);

    /// <summary>Puts a potion or scroll in skill slot 5.</summary>
    void EquipUsableItem(InventoryItem? item);

    /// <summary>True when the backpack can take that many more, on a stack or in a new slot.</summary>
    bool HasSpaceFor(ItemBase item, int quantity = 1);
}

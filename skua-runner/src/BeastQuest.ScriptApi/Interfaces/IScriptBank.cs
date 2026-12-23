namespace Skua.Core.Interfaces;

/// <summary>The bank.</summary>
public interface IScriptBank : IOwnedItems
{
    /// <summary>True after the bank list arrived.</summary>
    bool Loaded { get; set; }

    /// <summary>Opens the bank window.</summary>
    void Open();

    /// <summary>Loads the bank list from the server.</summary>
    void Load(bool waitForLoad = true);

    /// <summary>Moves one item to the backpack. True once it arrived.</summary>
    bool ToInventory(string name)
        => GetItem(name) is { } item && ToInventory(item);

    /// <summary>Same, by item id.</summary>
    bool ToInventory(int id)
        => GetItem(id) is { } item && ToInventory(item);

    /// <summary>Moves the item and retries until it arrived. True on success.</summary>
    bool EnsureToInventory(string name, bool loadBank = true);

    /// <summary>Same, by item id.</summary>
    bool EnsureToInventory(int id, bool loadBank = true);

    /// <summary>Moves that item to the backpack. True once it arrived.</summary>
    bool ToInventory(InventoryItem item);
}

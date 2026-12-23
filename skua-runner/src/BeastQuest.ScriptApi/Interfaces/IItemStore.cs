namespace Skua.Core.Interfaces;

/// <summary>A list of items and the questions every item list answers. Names compare ignoring case.</summary>
public interface IItemStore<T> where T : ItemBase
{
    /// <summary>The items, as a fresh list on each read.</summary>
    List<T> Items { get; }

    /// <summary>The first item of that name, or null.</summary>
    T? GetItem(string name) => Items.Find(item => item.Name.Trim().Equals(name.Trim(), StringComparison.OrdinalIgnoreCase));

    /// <summary>The first item with that id, or null.</summary>
    T? GetItem(int id) => Items.Find(item => item.ID == id);

    /// <summary>Finds one item; null and false when missing.</summary>
    bool TryGetItem(string name, out T? item) => (item = GetItem(name)) is not null;

    /// <summary>Same, by item id.</summary>
    bool TryGetItem(int id, out T? item) => (item = GetItem(id)) is not null;

    /// <summary>How many are held, 0 when none.</summary>
    int GetQuantity(string name) => GetItem(name)?.Quantity ?? 0;

    /// <summary>Same, by item id.</summary>
    int GetQuantity(int id) => GetItem(id)?.Quantity ?? 0;

    /// <summary>True when at least that many are held.</summary>
    bool Contains(string name, int quantity = 1) => quantity <= 0 || Covers(GetItem(name), quantity);

    /// <summary>Same, by item id.</summary>
    bool Contains(int id, int quantity = 1) => quantity <= 0 || Covers(GetItem(id), quantity);

    // The game keeps class points in a class item's quantity, so owning the class is all that counts.
    private static bool Covers(T? item, int quantity)
        => item is not null && (item.Category == ItemCategory.Class || item.Quantity >= quantity);
}

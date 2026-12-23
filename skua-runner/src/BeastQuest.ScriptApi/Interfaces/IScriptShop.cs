namespace Skua.Core.Interfaces;

/// <summary>Shops.</summary>
public interface IScriptShop
{
    /// <summary>Id of the open shop.</summary>
    int ID { get; }

    /// <summary>Its name.</summary>
    string Name { get; }

    /// <summary>A shop is open and loaded.</summary>
    bool IsLoaded { get; }

    /// <summary>Its items.</summary>
    List<ShopItem> Items { get; }

    /// <summary>Shops loaded in this session.</summary>
    List<ShopInfo> LoadedCache { get; }

    /// <summary>Opens a shop and waits for it.</summary>
    void Load(int id);

    /// <summary>Buys from the open shop. -1 means one purchase.</summary>
    void BuyItem(string name, int quantity = -1);

    /// <summary>Same, by item id. shopItemId picks one of several entries of the same item.</summary>
    void BuyItem(int id, int shopItemId = -1, int quantity = -1);

    /// <summary>Sells an item of the backpack by name. -1 sells the whole stack.</summary>
    void SellItem(string name, int quantity = -1);

    /// <summary>Sells an item of the backpack. -1 sells the whole stack.</summary>
    void SellItem(int id, int quantity = -1);
}

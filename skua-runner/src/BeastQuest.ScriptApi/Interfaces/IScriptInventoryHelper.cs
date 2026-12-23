namespace Skua.Core.Interfaces;

/// <summary>Looks for items in the temporary items, the backpack, the bank and the house, in that order.</summary>
public interface IScriptInventoryHelper
{
    /// <summary>True when that many are held. A bank hit moves the stack to the backpack unless told not to; a house hit ignores the quantity.</summary>
    bool Check(string name, int quantity = 1, bool moveToInventory = true);

    /// <summary>Same, by item id.</summary>
    bool Check(int id, int quantity = 1, bool moveToInventory = true);
}

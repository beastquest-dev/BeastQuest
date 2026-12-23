namespace Skua.Core.Interfaces;

/// <summary>The house inventory.</summary>
public interface IScriptHouseInv : IOwnedItems
{
    /// <summary>Moves the item to the bank and retries. True on success.</summary>
    bool EnsureToBank(string name);

    /// <summary>Same, by item id.</summary>
    bool EnsureToBank(int id);
}

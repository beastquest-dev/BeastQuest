namespace Skua.Core.Interfaces;

/// <summary>Finds a monster anywhere in the map and kills it.</summary>
public interface IScriptHunt
{
    /// <summary>Finds the monster in any cell, jumps there and kills it once.</summary>
    void Monster(string name);

    /// <summary>Same, by id.</summary>
    void Monster(int id);

    /// <summary>Hunts until that many of the item are held.</summary>
    void ForItem(string name, string item, int quantity, bool tempItem = false);
}

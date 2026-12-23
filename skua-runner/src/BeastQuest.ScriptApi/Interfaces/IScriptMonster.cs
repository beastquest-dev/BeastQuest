namespace Skua.Core.Interfaces;

/// <summary>The monsters of the current map.</summary>
public interface IScriptMonster
{
    /// <summary>Every monster of the map, dead ones included.</summary>
    List<Monster> MapMonsters { get; }

    /// <summary>The monsters of the player's cell, dead ones included.</summary>
    List<Monster> CurrentMonsters { get; }

    /// <summary>The living monsters of the player's cell.</summary>
    List<Monster> CurrentAvailableMonsters { get; }

    /// <summary>The monsters of a cell.</summary>
    List<Monster> GetMonstersByCell(string cell)
        => MapMonsters.FindAll(monster => monster.Cell.Equals(cell, StringComparison.OrdinalIgnoreCase));

    /// <summary>The cells that have a monster of that name, dead ones included, each cell once.</summary>
    List<string> GetMonsterCells(string name)
        => MapMonsters.FindAll(monster => monster.Name.Trim().Equals(name.Trim(), StringComparison.OrdinalIgnoreCase))
            .Select(monster => monster.Cell).Distinct().ToList();

    /// <summary>Finds a monster of the map by map id, or else by kind id; null and false when there is none.</summary>
    bool TryGetMonster(int id, out Monster? monster)
        => (monster = MapMonsters.Find(m => m.MapID == id) ?? MapMonsters.Find(m => m.ID == id)) is not null;

    /// <summary>True when a living monster of that name is in the player's cell. The whole name counts; "*" means any.</summary>
    bool Exists(string name)
        => CurrentAvailableMonsters.Exists(monster => name == "*" || monster.Name.Trim() == name.Trim());

    /// <summary>True when a living monster with that map id or kind id is in the player's cell.</summary>
    bool Exists(int id)
        => CurrentAvailableMonsters.Exists(monster => monster.MapID == id || monster.ID == id);
}

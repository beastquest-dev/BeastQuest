namespace Skua.Core.Interfaces;

/// <summary>Kills monsters in the current cell.</summary>
public interface IScriptKill
{
    /// <summary>Attacks the monster of that name in this cell until it dies. "*" means any.</summary>
    void Monster(string name);

    /// <summary>Same, by monster map id.</summary>
    void Monster(int id);

    /// <summary>Same, for that monster.</summary>
    void Monster(Monster monster);
}

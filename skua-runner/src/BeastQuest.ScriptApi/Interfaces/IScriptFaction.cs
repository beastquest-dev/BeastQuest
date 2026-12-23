namespace Skua.Core.Interfaces;

/// <summary>Faction ranks.</summary>
public interface IScriptFaction
{
    /// <summary>Factions the player has reputation with.</summary>
    List<Faction> FactionList { get; }

    /// <summary>Rank 1 to 10, 0 when the faction is unknown.</summary>
    int GetRank(string name)
        => FactionList.Find(faction => faction.Name.Equals(name, StringComparison.OrdinalIgnoreCase))?.Rank ?? 0;

    /// <summary>GetRank is at least rank.</summary>
    bool HasRank(string name, int rank)
        => GetRank(name) >= rank;
}

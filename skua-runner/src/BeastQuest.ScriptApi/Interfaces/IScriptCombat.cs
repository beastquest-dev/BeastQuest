namespace Skua.Core.Interfaces;

/// <summary>Targeting and attacking.</summary>
public interface IScriptCombat
{
    /// <summary>While true, kill loops hold their attacks.</summary>
    bool StopAttacking { get; set; }

    /// <summary>Targets a living monster of that name in the cell and starts attacking. "*" means any.</summary>
    bool Attack(string name);

    /// <summary>Same, by monster map id (Monster.MapID), not by Monster.ID.</summary>
    bool Attack(int id);

    /// <summary>Same, for that monster.</summary>
    bool Attack(Monster monster)
        => Attack(monster.MapID);

    /// <summary>Targets a player in a PvP map.</summary>
    bool AttackPlayer(string name);

    /// <summary>Stops the auto attack and keeps the target.</summary>
    void CancelAutoAttack();

    /// <summary>Drops the target.</summary>
    void CancelTarget();

    /// <summary>Leaves combat: drops the target and gets out of reach.</summary>
    void Exit();
}

namespace Skua.Core.Interfaces;

/// <summary>Auras on the current target.</summary>
public interface IScriptTargetAuras : IScriptAuras
{
    /// <summary>Auras of a monster by map id, as JSON text the script deserializes to List&lt;Aura&gt;.</summary>
    string GetMonsterAura(int monID);
}

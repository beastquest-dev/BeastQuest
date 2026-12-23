namespace Skua.Core.Interfaces;

/// <summary>The auras of one subject.</summary>
public interface IScriptAuras
{
    /// <summary>Active auras. Each stack may be its own entry of the same name.</summary>
    List<Aura> Auras { get; }

    /// <summary>First aura of that name (ignoring case) or null.</summary>
    Aura? GetAura(string auraName);

    /// <summary>GetAura is not null.</summary>
    bool HasActiveAura(string auraName);

    /// <summary>Its value, 0 when missing.</summary>
    float GetAuraValue(string auraName);
}

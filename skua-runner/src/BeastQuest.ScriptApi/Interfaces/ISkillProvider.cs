namespace Skua.Core.Interfaces;

/// <summary>Decides which skill a rotation uses next.</summary>
public interface ISkillProvider
{
    /// <summary>Steps in the rotation.</summary>
    int SkillCount { get; }

    /// <summary>Starts over when the target changes.</summary>
    bool ResetOnTarget { get; set; }

    /// <summary>The next step and its skill, -1 and -1 when there is none.</summary>
    (int, int) GetNextSkill();

    /// <summary>Whether the step may be used now: yes, no, or null to skip it.</summary>
    bool? ShouldUseSkill(int skillIndex, bool canUse);

    /// <summary>Called on each round; true when the target changed and the rotation started over.</summary>
    bool OnTargetReset();

    /// <summary>The player died.</summary>
    void OnPlayerDeath();

    /// <summary>The loop stopped.</summary>
    void Stop();

    /// <summary>Reads a rotation text.</summary>
    void Load(string file);

    /// <summary>Writes the rotation to a file.</summary>
    void Save(string file);
}

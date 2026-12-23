namespace Skua.Core.Interfaces;

/// <summary>Skills are numbered 0 (auto attack) to 5 (potion).</summary>
public interface IScriptSkill
{
    /// <summary>The rotation set by the script, or null.</summary>
    ISkillProvider? OverrideProvider { get; set; }

    /// <summary>The rotation loop is running.</summary>
    bool TimerRunning { get; }

    /// <summary>Off cooldown and enough mana.</summary>
    bool CanUseSkill(int index);

    /// <summary>Uses a skill once.</summary>
    bool UseSkill(int index);

    /// <summary>Uses that rotation from now on.</summary>
    void SetProvider(ISkillProvider provider);

    /// <summary>Reads a rotation text into the current rotation without starting it. See "Rotation text".</summary>
    void LoadAdvanced(string skills, int skillTimeout = -1, SkillUseMode skillMode = SkillUseMode.UseIfAvailable);

    /// <summary>Reads a rotation text and starts the loop. skillTimeout is how long to wait for one skill.</summary>
    void StartAdvanced(string skills, int skillTimeout = -1, SkillUseMode skillMode = SkillUseMode.UseIfAvailable)
    {
        LoadAdvanced(skills, skillTimeout, skillMode);
        Start();
    }

    /// <summary>Starts the saved rotation of a class, and equips the class when autoEquip is true.</summary>
    void StartAdvanced(string className, bool autoEquip, ClassUseMode useMode = ClassUseMode.Base)
    {
        LoadAdvanced(className, autoEquip, useMode);
        Start();
    }

    /// <summary>Reads the saved rotation of a class without starting it.</summary>
    void LoadAdvanced(string className, bool autoEquip, ClassUseMode useMode = ClassUseMode.Base);

    /// <summary>Starts the loop with the current rotation.</summary>
    void Start();

    /// <summary>Stops the loop.</summary>
    void Stop();

    /// <summary>Holds the loop.</summary>
    void Pause();

    /// <summary>Continues after Pause.</summary>
    void Resume();
}

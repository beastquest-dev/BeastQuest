namespace Skua.Core.Interfaces;

/// <summary>Uses each wanted boost item again when it runs out.</summary>
public interface IScriptBoost
{
    /// <summary>True while the boost loop runs.</summary>
    bool Enabled { get; }

    /// <summary>Keep a class points boost running.</summary>
    bool UseClassBoost { get; set; }

    /// <summary>Keep an experience boost running.</summary>
    bool UseExperienceBoost { get; set; }

    /// <summary>Keep a gold boost running.</summary>
    bool UseGoldBoost { get; set; }

    /// <summary>Keep a reputation boost running.</summary>
    bool UseReputationBoost { get; set; }

    /// <summary>Finds an owned class boost and remembers its item id.</summary>
    void SetClassBoostID() => ClassBoostID = GetBoostID(BoostType.Class);

    /// <summary>Same for experience.</summary>
    void SetExperienceBoostID() => ExperienceBoostID = GetBoostID(BoostType.Experience);

    /// <summary>Same for gold.</summary>
    void SetGoldBoostID() => GoldBoostID = GetBoostID(BoostType.Gold);

    /// <summary>Same for reputation.</summary>
    void SetReputationBoostID() => ReputationBoostID = GetBoostID(BoostType.Reputation);

    /// <summary>Item id of an owned boost of that kind, 0 when there is none.</summary>
    int GetBoostID(BoostType boostType, bool searchBank = true);

    /// <summary>Starts the loop.</summary>
    void Start();

    /// <summary>Stops the loop.</summary>
    void Stop();

    /// <summary>The class boost item to use, 0 for none.</summary>
    int ClassBoostID { get; set; }

    /// <summary>The experience boost item to use, 0 for none.</summary>
    int ExperienceBoostID { get; set; }

    /// <summary>The gold boost item to use, 0 for none.</summary>
    int GoldBoostID { get; set; }

    /// <summary>The reputation boost item to use, 0 for none.</summary>
    int ReputationBoostID { get; set; }
}

namespace Skua.Core.Interfaces;

/// <summary>Each property is one switch of the game's Advanced Options.</summary>
public interface IScriptLite
{
    /// <summary>Show auras (litePreference key bAuras).</summary>
    bool AurasUI { get; set; }

    /// <summary>Character select screen at login (bCharSelect).</summary>
    bool CharacterSelectScreen { get; set; }

    /// <summary>New chat window (bChatUI).</summary>
    bool ChatUI { get; set; }

    /// <summary>New drops window (bCustomDrops).</summary>
    bool CustomDropsUI { get; set; }

    /// <summary>bDisAuraAnim.</summary>
    bool DisableAuraAnimations { get; set; }

    /// <summary>bDisDmgStrobe.</summary>
    bool DisableDamageStrobe { get; set; }

    /// <summary>bDisMonAnim.</summary>
    bool DisableMonsterAnimation { get; set; }

    /// <summary>Red warning circle (disRed, inside a nested preference object).</summary>
    bool DisableRedWarning { get; set; }

    /// <summary>bDisSelfMAnim.</summary>
    bool DisableSelfAnimation { get; set; }

    /// <summary>bDisSkillAnim.</summary>
    bool DisableSkillAnimation { get; set; }

    /// <summary>The same switch, under the name older scripts use.</summary>
    bool DisableSkillAnimations
    {
        get => DisableSkillAnimation;
        set => DisableSkillAnimation = value;
    }

    /// <summary>bDisSoundFX.</summary>
    bool DisableSoundFx { get; set; }

    /// <summary>bDisWepAnim.</summary>
    bool DisableWeaponAnimation { get; set; }

    /// <summary>bFreezeMons.</summary>
    bool FreezeMonsterPosition { get; set; }

    /// <summary>bHidePlayers.</summary>
    bool HidePlayers { get; set; }

    /// <summary>Ask before taking many drops (termsAgree, inside a nested preference object).</summary>
    bool QuantityWarnings { get; set; }

    /// <summary>Turn quests in from the quest log (bQuestLog).</summary>
    bool QuestLogTurnIns { get; set; }

    /// <summary>Accept a quest again after turning it in (bReaccept).</summary>
    bool ReacceptQuest { get; set; }

    /// <summary>bMonsType.</summary>
    bool ShowMonsterType { get; set; }

    /// <summary>bSmoothBG.</summary>
    bool SmoothBackground { get; set; }

    /// <summary>bUntargetDead.</summary>
    bool UntargetDead { get; set; }

    /// <summary>bUntargetSelf.</summary>
    bool UntargetSelf { get; set; }

    /// <summary>bSkillCD.</summary>
    bool VisualSkillCooldowns { get; set; }
}

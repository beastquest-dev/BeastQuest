namespace Skua.Core.Interfaces;

/// <summary>Client options.</summary>
public interface IScriptOption
{
    /// <summary>Take every drop that is tagged AC.</summary>
    bool AcceptACDrops { get; set; }

    /// <summary>Provoke every monster of the map. BeastQuest does not let agents turn it on.</summary>
    bool AggroAllMonsters { get; set; }

    /// <summary>Provoke every monster of the cell. BeastQuest does not let agents turn it on.</summary>
    bool AggroMonsters { get; set; }

    /// <summary>Let skills fire without a target.</summary>
    bool AttackWithoutTarget { get; set; }

    /// <summary>Log in again after a disconnect.</summary>
    bool AutoRelogin { get; set; }

    /// <summary>Relogin may pick any server.</summary>
    bool AutoReloginAny { get; set; }

    /// <summary>Guild text shown on this screen only.</summary>
    string CustomGuild { get; set; }

    /// <summary>Player name shown on this screen only.</summary>
    string CustomName { get; set; }

    /// <summary>Walk through walls.</summary>
    bool DisableCollisions { get; set; }

    /// <summary>Do not draw other players.</summary>
    bool HidePlayers { get; set; }

    /// <summary>Milliseconds between hunt attempts.</summary>
    int HuntDelay { get; set; }

    /// <summary>Skills reach any target in the cell.</summary>
    bool InfiniteRange { get; set; }

    /// <summary>How many times Map.Join tries. CoreBots treats 0 and 1 as mistakes and sets 3.</summary>
    int JoinMapTries { get; set; }

    /// <summary>Stop drawing the game world.</summary>
    bool LagKiller { get; set; }

    /// <summary>Map.Join adds a private room number.</summary>
    bool PrivateRooms { get; set; }

    /// <summary>How many times the Ensure methods of Quests try.</summary>
    int QuestAcceptAndCompleteTries { get; set; }

    /// <summary>Decline every drop.</summary>
    bool RejectAllDrops { get; set; }

    /// <summary>Server name used by relogin.</summary>
    string? ReloginServer { get; set; }

    /// <summary>Send a rest packet on a timer while out of combat.</summary>
    bool RestPackets { get; set; }

    /// <summary>Keep trying to relogin.</summary>
    bool RetryRelogin { get; set; }

    /// <summary>Wait longer before a relogin.</summary>
    bool SafeRelogin { get; set; }

    /// <summary>Wait for the server's cooldown before an action.</summary>
    bool SafeTimings { get; set; }

    /// <summary>Frame rate of the game.</summary>
    int SetFPS { get; set; }

    /// <summary>Skip cutscenes.</summary>
    bool SkipCutscenes { get; set; }

    /// <summary>Takes every drop. Turns RejectAllDrops off.</summary>
    bool AcceptAllDrops { get; set; }

    /// <summary>Pause around an action in milliseconds, 800 by default.</summary>
    int ActionDelay { get; set; }

    /// <summary>Most tries of an action that repeats, 10 by default.</summary>
    int MaximumTries { get; set; }

    /// <summary>Seconds to wait for the game to load, 30 by default.</summary>
    int LoadTimeout { get; set; }

    /// <summary>Most tries to log in again, 5 by default.</summary>
    int ReloginTries { get; set; }

    /// <summary>Pulls monsters to the player.</summary>
    bool Magnetise { get; set; }

    /// <summary>Room number PrivateRooms uses, or 0 for its own choice.</summary>
    int PrivateNumber { get; set; }
}

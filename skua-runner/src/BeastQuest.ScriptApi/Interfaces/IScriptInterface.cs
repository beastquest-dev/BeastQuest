namespace Skua.Core.Interfaces;

/// <summary>The bot object. A script's ScriptMain(IScriptInterface bot) receives it and reaches everything else through it.</summary>
public interface IScriptInterface
{
    /// <summary>The one bot of the process, set before the script starts.</summary>
    static IScriptInterface Instance { get; set; } = null!;

    /// <summary>True once a stop was asked for. Every loop in a script tests it.</summary>
    bool ShouldExit { get; }

    /// <summary>Client version.</summary>
    Version Version { get; }

    /// <summary>A shared random number source.</summary>
    Random Random { get; }

    /// <summary>Saved accounts and their tags.</summary>
    IScriptAccounts Accounts { get; }

    /// <summary>The bank.</summary>
    IScriptBank Bank { get; }

    /// <summary>Automatic use of boost items.</summary>
    IScriptBoost Boosts { get; }

    /// <summary>Targeting and attacking.</summary>
    IScriptCombat Combat { get; }

    /// <summary>The running script's own options.</summary>
    IScriptOptionContainer? Config { get; }

    /// <summary>The drop list and automatic pickup.</summary>
    IScriptDrop Drops { get; }

    /// <summary>Game and script events.</summary>
    IScriptEvent Events { get; }

    /// <summary>Direct reads and calls into the Flash game.</summary>
    IFlashUtil Flash { get; }

    /// <summary>Functions run on a timer.</summary>
    IScriptHandlers Handlers { get; }

    /// <summary>The house inventory.</summary>
    IScriptHouseInv House { get; }

    /// <summary>Finds a monster in the map, jumps to its cell and kills it.</summary>
    IScriptHunt Hunt { get; }

    /// <summary>The backpack.</summary>
    IScriptInventory Inventory { get; }

    /// <summary>Kills a monster in the current cell.</summary>
    IScriptKill Kill { get; }

    /// <summary>The game's own "Advanced Options" (AQLite) switches.</summary>
    IScriptLite Lite { get; }

    /// <summary>The script run itself.</summary>
    IScriptStatus Manager { get; }

    /// <summary>The current map, room and players.</summary>
    IScriptMap Map { get; }

    /// <summary>The monsters of the current map.</summary>
    IScriptMonster Monsters { get; }

    /// <summary>Client options.</summary>
    IScriptOption Options { get; }

    /// <summary>The logged-in player.</summary>
    IScriptPlayer Player { get; }

    /// <summary>Quests.</summary>
    IScriptQuest Quests { get; }

    /// <summary>Faction ranks.</summary>
    IScriptFaction Reputation { get; }

    /// <summary>Auras on the player.</summary>
    IScriptSelfAuras Self { get; }

    /// <summary>Raw packets.</summary>
    IScriptSend Send { get; }

    /// <summary>Server list, login and relogin.</summary>
    IScriptServers Servers { get; }

    /// <summary>Shops.</summary>
    IScriptShop Shops { get; }

    /// <summary>Skills and rotations.</summary>
    IScriptSkill Skills { get; }

    /// <summary>Auras on the current target.</summary>
    IScriptTargetAuras Target { get; }

    /// <summary>Temporary (quest) items.</summary>
    IScriptTempInv TempInv { get; }

    /// <summary>Pauses attacks while a boss reflects damage.</summary>
    IUltraBossHelper UltraBossHelper { get; }

    /// <summary>Waits with a timeout.</summary>
    IScriptWait Wait { get; }

    /// <summary>Writes one line to the script log.</summary>
    void Log(string message);

    /// <summary>Blocks the script thread.</summary>
    void Sleep(int ms);

    /// <summary>Stops the script. On the script's own thread nothing after this call runs. Older scripts use it.</summary>
    void Stop(bool runScriptStoppingEvent = true);

    /// <summary>Asks the run to stop.</summary>
    Task StopAsync(bool runScriptStoppingEvent = true);

    /// <summary>Modal box. With yesAndNo true: Yes is true, No is false, closed is null. Otherwise OK is true.</summary>
    bool? ShowMessageBox(string message, string caption, bool yesAndNo = false);

    /// <summary>Modal box with custom buttons; returns the one pressed.</summary>
    DialogResult ShowMessageBox(string message, string caption, params string[] buttons);

    /// <summary>Checks every place an item can be.</summary>
    IScriptInventoryHelper InvHelper { get; }

    /// <summary>Runs the action on another thread after that many milliseconds. A stop does not cancel it.</summary>
    Task Schedule(int delay, Action<IScriptInterface> action);
}

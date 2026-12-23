namespace Skua.Core.Interfaces;

/// <summary>The logged-in player.</summary>
public interface IScriptPlayer
{
    /// <summary>Character id.</summary>
    int ID { get; }

    /// <summary>Character name.</summary>
    string Username { get; }

    /// <summary>The login password.</summary>
    string Password { get; }

    /// <summary>Address of the connected server.</summary>
    string ServerIP { get; }

    /// <summary>Connected to a server.</summary>
    bool LoggedIn { get; }

    /// <summary>Logged in and the map and character finished loading.</summary>
    bool Loaded { get; }

    /// <summary>State is above 0.</summary>
    bool Alive { get; }

    /// <summary>State is 2.</summary>
    bool InCombat { get; }

    /// <summary>Marked as away.</summary>
    bool AFK { get; }

    /// <summary>0 dead, 1 idle, 2 in combat.</summary>
    int State { get; }

    /// <summary>Has an active membership.</summary>
    bool IsMember { get; }

    /// <summary>Character level, 1 to 100.</summary>
    int Level { get; }

    /// <summary>Gold held.</summary>
    int Gold { get; }

    /// <summary>Current hit points.</summary>
    int Health { get; }

    /// <summary>Full hit points.</summary>
    int MaxHealth { get; }

    /// <summary>Current mana.</summary>
    int Mana { get; }

    /// <summary>Full mana.</summary>
    int MaxMana { get; }

    /// <summary>Current cell.</summary>
    string Cell { get; }

    /// <summary>Current pad.</summary>
    string Pad { get; }

    /// <summary>Position in the cell.</summary>
    int X { get; }

    /// <summary>Position in the cell.</summary>
    int Y { get; }

    /// <summary>X and Y together (System.Drawing.Point).</summary>
    Point Position { get; }

    /// <summary>The equipped class item, null while loading.</summary>
    InventoryItem? CurrentClass { get; }

    /// <summary>Rank of the equipped class, 1 to 10.</summary>
    int CurrentClassRank { get; }

    /// <summary>A living target is selected.</summary>
    bool HasTarget { get; }

    /// <summary>The selected monster, or null.</summary>
    Monster? Target { get; }

    /// <summary>Combat stats.</summary>
    PlayerStats? Stats { get; }

    /// <summary>Sends /goto for a player.</summary>
    void Goto(string name);

    /// <summary>Rests; with full, waits until health and mana are full.</summary>
    void Rest(bool full = false);

    /// <summary>Makes the current cell and pad the respawn point.</summary>
    void SetSpawnPoint() => SetSpawnPoint(Cell, Pad);

    /// <summary>Makes that cell and pad the respawn point.</summary>
    void SetSpawnPoint(string cell, string pad);

    /// <summary>Walks to a position in the cell.</summary>
    void WalkTo(int x, int y, int speed = 8);

    /// <summary>Logged in and alive.</summary>
    bool Playing { get; }
}

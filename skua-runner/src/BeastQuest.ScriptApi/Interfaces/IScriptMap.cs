namespace Skua.Core.Interfaces;

/// <summary>The one part interface scripts do name.</summary>
public interface IScriptMap
{
    /// <summary>Map name in lower case without the room number, for example "battleon".</summary>
    string Name { get; }

    /// <summary>Map name with the room number, for example "battleon-1234".</summary>
    string FullName { get; }

    /// <summary>Name of the map joined last, as the server gave it; empty before the first join.</summary>
    string LastMap { get; }

    /// <summary>File name of the map's SWF.</summary>
    string FileName { get; }

    /// <summary>Path of the map's SWF on the game server.</summary>
    string FilePath { get; }

    /// <summary>True when the player is in a map and it finished loading.</summary>
    bool Loaded { get; }

    /// <summary>The room's number inside packets (the 5th field of %xt%zm%cmd%room%), not the number after the dash.</summary>
    int RoomID { get; }

    /// <summary>Players in the room, this one included.</summary>
    int PlayerCount { get; }

    /// <summary>Their names.</summary>
    List<string>? PlayerNames { get; }

    /// <summary>Players in the same cell.</summary>
    List<PlayerInfo>? CellPlayers { get; }

    /// <summary>Cell names of the map.</summary>
    List<string> Cells { get; }

    /// <summary>True when that player is in the room.</summary>
    bool PlayerExists(string username)
        => PlayerNames?.Exists(name => name is not null && name.Equals(username, StringComparison.OrdinalIgnoreCase)) == true;

    /// <summary>Finds a player of the room; null and false when missing.</summary>
    bool TryGetPlayer(string username, out PlayerInfo? player)
        => (player = GetPlayer(username)) is not null;

    /// <summary>Moves to a cell and pad of this map and waits for the change. autoCorrect swaps a pad the cell lacks for one it has.</summary>
    void Jump(string cell, string pad, bool autoCorrect = true, bool clientOnly = false);

    /// <summary>Travels to a map ("name" or "name-room") and waits for it.</summary>
    void Join(string map, string cell = "Enter", string pad = "Spawn", bool ignoreCheck = false, bool autoCorrect = true);

    /// <summary>Collects a quest item from the map ("getMapItem" packet).</summary>
    void GetMapItem(int id);

    /// <summary>Loads the current map again.</summary>
    void Reload();

    /// <summary>Reads a player of the room, or null.</summary>
    PlayerInfo? GetPlayer(string username);
}

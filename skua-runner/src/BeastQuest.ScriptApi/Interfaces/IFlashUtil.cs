namespace Skua.Core.Interfaces;

/// <summary>Paths are dotted ActionScript paths from the game root, for example "world.myAvatar.objData.intGold".</summary>
public interface IFlashUtil
{
    /// <summary>(name, args) for every call the game makes to the client. "pext" carries server packets.</summary>
    event FlashCallHandler? FlashCall;

    /// <summary>The value as JSON text: a string keeps its quotes, a missing path gives null or "null".</summary>
    string? GetGameObject(string path);

    /// <summary>The value converted to T.</summary>
    T? GetGameObject<T>(string path) => GetGameObject<T>(path, default);

    /// <summary>Same, with the value to give when the path is missing or does not convert.</summary>
    T? GetGameObject<T>(string path, T? def);

    /// <summary>Element of an ActionScript array.</summary>
    T? GetArrayObject<T>(string path, int index) => GetArrayObject<T>(path, index, default);

    /// <summary>Same, with the value to give when it is missing or does not convert.</summary>
    T? GetArrayObject<T>(string path, int index, T? def);

    /// <summary>Writes a value.</summary>
    void SetGameObject(string path, object value);

    /// <summary>Calls a game function; the result as JSON text.</summary>
    string? CallGameFunction(string path, params object[] args);

    /// <summary>Calls a game function; the result as T.</summary>
    T? CallGameFunction<T>(string path, params object[] args);

    /// <summary>Calls a function of the client's own SWF bridge, for example "availableMonsters" or "walkTo".</summary>
    string? Call(string function, params object[] args);
}

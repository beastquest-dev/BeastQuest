namespace Skua.Core.Interfaces;

/// <summary>Functions run on a timer.</summary>
public interface IScriptHandlers
{
    /// <summary>Length of one tick in milliseconds.</summary>
    const int TickMs = 20;

    /// <summary>Runs the function again and again, every ticks x 20 ms. The name can be passed to Remove.</summary>
    IHandler RegisterHandler(int ticks, Action<IScriptInterface> function, string? name = null)
        => RegisterHandler(ticks, bot =>
        {
            function(bot);
            return true;
        }, name);

    /// <summary>Runs the function one time after ticks x 20 ms.</summary>
    IHandler RegisterOnce(int ticks, Action<IScriptInterface> function, string? name = null)
    {
        long due = Environment.TickCount64 + ticks * TickMs;
        return RegisterHandler(1, bot =>
        {
            if (Environment.TickCount64 < due)
                return true;
            function(bot);
            return false;
        }, name);
    }

    /// <summary>Removes a handler by name.</summary>
    bool Remove(string name);

    /// <summary>Removes all handlers.</summary>
    void Clear();

    /// <summary>Same, and the function ends the handler by returning false.</summary>
    IHandler RegisterHandler(int ticks, Func<IScriptInterface, bool> function, string? name = null);
}

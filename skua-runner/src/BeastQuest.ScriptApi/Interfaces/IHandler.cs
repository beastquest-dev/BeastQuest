namespace Skua.Core.Interfaces;

/// <summary>A function run on a timer, as returned by <see cref="IScriptHandlers"/>.</summary>
public interface IHandler
{
    /// <summary>The name to remove it by.</summary>
    string Name { get; }

    /// <summary>How many ticks pass between two runs.</summary>
    int Ticks { get; }

    /// <summary>What runs. False ends the handler.</summary>
    Func<IScriptInterface, bool> Function { get; }
}

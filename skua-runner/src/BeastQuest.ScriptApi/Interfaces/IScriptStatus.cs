namespace Skua.Core.Interfaces;

/// <summary>The script run itself.</summary>
public interface IScriptStatus
{
    /// <summary>Full path of the running script file.</summary>
    string LoadedScript { get; }

    /// <summary>The source text that was compiled. One script splits it into lines.</summary>
    string CompiledScript { get; }

    /// <summary>Stops the script and starts it again. Awaited once.</summary>
    Task RestartScriptAsync();
}

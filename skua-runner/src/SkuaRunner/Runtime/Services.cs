using CommunityToolkit.Mvvm.DependencyInjection;
using Skua.Core.Interfaces;
using Skua.Core.Models;

namespace SkuaRunner.Runtime;

/// <summary>
/// What scripts get from CommunityToolkit's Ioc.Default. A few scripts reach past
/// IScriptInterface this way; CoreBots does it for the log (crash reports) and the quest data loader.
/// Known types are answered; every other type throws "not supported yet: Ioc service X" instead of the
/// toolkit's generic "no service registered" error.
/// </summary>
internal sealed class ScriptServices : IServiceProvider
{
    private readonly SkuaBot _bot;
    private readonly RunnerLogService _log;

    private ScriptServices(SkuaBot bot)
    {
        _bot = bot;
        _log = new RunnerLogService(bot.Runtime);
    }

    /// <summary>Installs the provider for this process. Ioc.Default accepts one configuration per process.</summary>
    public static void Install(SkuaBot bot) => Ioc.Default.ConfigureServices(new ScriptServices(bot));

    public object? GetService(Type serviceType)
    {
        if (serviceType == typeof(ILogService))
            return _log;
        if (serviceType == typeof(IScriptInterface))
            return _bot;
        if (serviceType == typeof(IFlashUtil))
            return _bot.Flash;
        if (serviceType == typeof(IDialogService))
            return new DialogService(_bot);
        if (serviceType == typeof(IFileDialogService))
            return new FileDialogService(_bot.Runtime);
        if (serviceType.IsInstanceOfType(_bot))
            return _bot;
        throw Unsupported.Member($"Ioc service {serviceType.FullName}");
    }
}

/// <summary>The script API's log service over the runner's log.</summary>
[CoverMembersOf(typeof(ILogService))]
internal sealed partial class RunnerLogService : ILogService
{
    private readonly ScriptRuntime _runtime;

    public RunnerLogService(ScriptRuntime runtime)
    {
        _runtime = runtime;
    }

    private static string Level(LogType type) => type switch
    {
        LogType.Script => "script",
        LogType.Debug => "debug",
        LogType.Flash => "flash",
        _ => throw new ArgumentOutOfRangeException(nameof(type), type, "unknown log type"),
    };

    public void DebugLog(string message) => _runtime.LogDebug(message);

    public void ScriptLog(string message) => _runtime.Log("script", message);

    public void FlashLog(string message) => _runtime.Log("flash", message);

    public void ClearLog(LogType logType) => _runtime.ClearHistory(Level(logType));

    public List<string> GetLogs(LogType logType) => _runtime.History(Level(logType));
}

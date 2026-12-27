using System.Text.Json.Nodes;
using SkuaRunner.Protocol;

namespace SkuaRunner.Runtime;

internal sealed record RuntimeSettings
{
    /// <summary>The script file the run started from, as given on the command line.</summary>
    public required string ScriptPath { get; init; }

    /// <summary>The scripts root folder.</summary>
    public required string ScriptsRoot { get; init; }

    /// <summary>Folder that stands in for %AppData% (options, logs, data files).</summary>
    public required string DataDir { get; init; }
    public string? OptionsDir { get; init; }

    /// <summary>Rest between fights below this health in percent (--rest-below); 0 means never.</summary>
    public int RestBelow { get; init; }

    /// <summary>Where compiled scripts are kept (read-only inside the runner's own sandbox).</summary>
    /// <summary>The compile cache folder (--cache-dir); null means none.</summary>
    public string? CacheDir { get; init; }

    /// <summary>What Bot.Version reports. 1.4.4.4 makes CoreBots skip its Windows-only updater.</summary>
    public Version ReportedVersion { get; init; } = new(1, 4, 4, 4);

    /// <summary>How long one request may wait for the host's reply.</summary>
    public TimeSpan RequestTimeout { get; init; } = TimeSpan.FromSeconds(10);

    // One clock for a stop, counted from the moment it was requested (README "Stopping"):
    // the script unwinds by itself, is interrupted at 1 s, is abandoned at 1.5 s; ScriptStopping
    // handlers run until 2.5 s at the latest; a stop from BeastQuest ends the process by 3 s whatever
    // still runs (BeastQuest itself kills the process group at 6 s).

    /// <summary>After a stop, when the script thread is interrupted if it has not ended by itself.</summary>
    public TimeSpan StopInterruptAt { get; init; } = TimeSpan.FromSeconds(1);

    /// <summary>After a stop, when a script thread that is still alive is abandoned (the run then ends as forced, exit 6).</summary>
    public TimeSpan StopAbandonAt { get; init; } = TimeSpan.FromSeconds(1.5);

    /// <summary>After a stop, when ScriptStopping handlers are cut off (each run gets at most 1.5 s of handlers).</summary>
    public TimeSpan StopHandlersUntil { get; init; } = TimeSpan.FromSeconds(2.5);

    /// <summary>After a stop from BeastQuest, when the process ends unconditionally.</summary>
    public TimeSpan StopExitBy { get; init; } = TimeSpan.FromSeconds(3);

    /// <summary>Answer every message box with Cancel instead of asking the host (--dialogs cancel).</summary>
    public bool AutoCancelDialogs { get; init; }

    /// <summary>How long a message box waits for the owner (BeastQuest's longest is 300 s).</summary>
    public TimeSpan DialogTimeout { get; init; } = TimeSpan.FromSeconds(300);

    /// <summary>Echo script log lines to stdout as well as sending them to the host.</summary>
    public bool EchoLogs { get; init; } = true;

    /// <summary>Script timer period.</summary>
    public int TimerPeriodMs { get; init; } = 20;
}

internal enum RunOutcome
{
    Finished,
    Stopped,
    Failed,
    HostLost,
    ForcedExit,
}

/// <summary>
/// Shared state for one script run: the host connection, logging, and the stop machinery.
/// The script runs on a thread named "Script Thread", because some scripts check the thread name.
/// </summary>
internal sealed class ScriptRuntime
{
    public const string ScriptThreadName = "Script Thread";

    /// <summary>Stop reason used when the script itself calls Bot.Stop or Manager.StopScript.</summary>
    public const string StoppedByScript = "stopped by the script";

    private readonly CancellationTokenSource _stopCts = new();
    private readonly CancellationTokenSource _shutdownCts = new();
    private readonly object _stopLock = new();
    private int _stopping;
    private long _stopAt;

    private readonly HostConnection? _host;

    public ScriptRuntime(RuntimeSettings settings, HostConnection? host)
    {
        Settings = settings;
        _host = host;
    }

    public RuntimeSettings Settings { get; }
    public HostConnection Host => _host ?? throw new InvalidOperationException("Game calls are unavailable while reading options.");

    public bool ShouldExit => _stopCts.IsCancellationRequested;
    public CancellationToken StopToken => _stopCts.Token;

    /// <summary>
    /// Cancelled only when the process is about to end. Work off the script thread (ScriptStopping
    /// handlers, cleanup) keeps talking to the host after a stop until this fires.
    /// </summary>
    public CancellationToken ShutdownToken => _shutdownCts.Token;

    /// <summary>The token a wait or host request on the current thread should honour.</summary>
    public CancellationToken CurrentToken => OnScriptThread ? _stopCts.Token : _shutdownCts.Token;

    public void Shutdown()
    {
        _stopCts.Cancel();
        _shutdownCts.Cancel();
    }

    /// <summary>Why the run is stopping, once a stop was requested.</summary>
    public string? StopReason { get; private set; }

    /// <summary>True when the stop came from Bot.Stop or the host, false when the script simply ended.</summary>
    public bool StopRequested => Volatile.Read(ref _stopping) == 1;

    /// <summary>Whether this stop raises ScriptStopping (StopScript(runScriptStoppingEvent)).</summary>
    public bool RunStoppingEvent { get; private set; } = true;

    public Thread? ScriptThread { get; set; }

    /// <summary>Raised once, on the thread that asked for the stop.</summary>
    public event Action<string>? Stopping;

    public static bool OnScriptThread => Thread.CurrentThread.Name == ScriptThreadName;

    public void CheckScriptTermination() => CurrentToken.ThrowIfCancellationRequested();

    /// <summary>
    /// Sleeps, waking early when a stop is requested. On the script thread an early wake ends in
    /// OperationCanceledException so the script unwinds. Other threads sleep through a stop and wake
    /// only on process shutdown, so cleanup code that pauses still pauses.
    /// </summary>
    public void Sleep(int ms)
    {
        CheckScriptTermination();
        if (ms <= 0)
            return;
        // Tells BeastQuest a long wait is on purpose, so it is not taken for being stuck. It reads
        // this line and does not show it.
        if (ms >= LongSleepMs && OnScriptThread)
            Console.Error.WriteLine($"{Marker}sleep {ms}");
        if (CurrentToken.WaitHandle.WaitOne(ms))
            CheckScriptTermination();
    }

    /// <summary>When the stop was requested (a Stopwatch timestamp); 0 while none was.</summary>
    public long StopAt => Interlocked.Read(ref _stopAt);

    /// <summary>The Stopwatch timestamp <paramref name="offset"/> after the stop.</summary>
    public long AfterStop(TimeSpan offset) => StopAt + (long)(offset.TotalSeconds * System.Diagnostics.Stopwatch.Frequency);

    public void RequestStop(string reason, bool runStoppingEvent = true)
    {
        lock (_stopLock)
        {
            if (StopRequested) return;
            Interlocked.Exchange(ref _stopAt, System.Diagnostics.Stopwatch.GetTimestamp());
            StopReason = reason;
            RunStoppingEvent = runStoppingEvent;
            Volatile.Write(ref _stopping, 1);
        }
        _stopCts.Cancel();
        try
        {
            Stopping?.Invoke(reason);
        }
        catch (Exception e)
        {
            Terminal.Error($"skua-runner: stop handler failed: {e.Message}");
        }
    }

    internal bool CanStart => !StopRequested && (_host is null || (_host.StopReason is null && _host.IsConnected));

    internal bool TryStart(Thread thread)
    {
        lock (_stopLock)
        {
            if (!CanStart) return false;
            if (_host is not null) return _host.TryStart(thread);
            thread.Start();
            return true;
        }
    }

    /// <summary>Starts the lines only the runner itself may print.</summary>
    private const string Marker = "@@bq-";
    private const int LongSleepMs = 60_000;

    private const int HistoryLimit = 10000;
    internal const int MaxMessage = 16 * 1024;
    private const int HistoryCharacters = 2 * 1024 * 1024;
    private readonly LinkedList<(string Level, string Text)> _history = new();
    private int _characters;

    public List<string> History(string level)
    {
        lock (_history)
            return _history.Where(l => l.Level == level).Select(l => l.Text).ToList();
    }

    public void ClearHistory(string level)
    {
        lock (_history)
        {
            for (var node = _history.First; node != null;)
            {
                var next = node.Next;
                if (node.Value.Level == level)
                {
                    _characters -= node.Value.Text.Length;
                    _history.Remove(node);
                }
                node = next;
            }
        }
    }

    /// <summary>
    /// Writes one log line: kept in history, echoed to the console (errors and warnings to stderr always,
    /// the rest to stdout unless --quiet), and sent to the host as a log note.
    /// </summary>
    public void Log(string level, string text)
    {
        // What a script logs never reads as a line of the runner's own.
        text = text[..Math.Min(text.Length, MaxMessage + 1)].Replace(Marker, "@ @bq-");
        if (text.Length > MaxMessage) text = text[..(MaxMessage - 1)] + "…";
        lock (_history)
        {
            while (_history.Count >= HistoryLimit || _characters + text.Length > HistoryCharacters)
            {
                _characters -= _history.First!.Value.Text.Length;
                _history.RemoveFirst();
            }
            _history.AddLast((level, text));
            _characters += text.Length;
        }
        if (level is "error" or "warn")
            Terminal.Error($"[{level}] {text}");
        else if (Settings.EchoLogs)
            Terminal.Print(level is "info" or "script" ? text : $"[{level}] {text}");
        if (_host?.IsConnected != true)
            return;
        try
        {
            Host.Notify("log", new JsonObject { ["level"] = WireLevel(level), ["text"] = text });
        }
        catch (HostDisconnectedException)
        {
            // The disconnect handler already stops the script; the line is on stdout.
        }
    }

    public void LogInfo(string text) => Log("info", text);
    public void LogWarning(string text) => Log("warn", text);
    public void LogError(string text) => Log("error", text);

    public void LogDebug(string text)
    {
        if (Environment.GetEnvironmentVariable("SKUA_RUNNER_DEBUG") == "1")
            Log("debug", text);
    }

    /// <summary>Control-protocol log levels are debug, info, warn and error; script lines are info, flash traces debug.</summary>
    private static string WireLevel(string level) => level switch
    {
        "error" => "error",
        "warn" => "warn",
        "debug" or "flash" => "debug",
        _ => "info",
    };

    /// <summary>
    /// Tells BeastQuest where the run is (script.status note): starting, running, stopped or failed,
    /// with the script name and an optional message.
    /// </summary>
    public void SendState(string state, string? detail = null)
    {
        if (_host?.IsConnected != true)
            return;
        JsonObject payload = new() { ["state"] = state, ["name"] = Path.GetFileName(Settings.ScriptPath) };
        if (detail is not null)
            payload["message"] = detail;
        try
        {
            Host.Notify("script.status", payload);
        }
        catch (HostDisconnectedException)
        {
            // Nothing left to tell.
        }
    }
}

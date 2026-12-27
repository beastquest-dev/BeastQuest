using System.Diagnostics;
using System.Globalization;
using System.Reflection;
using System.Runtime.Loader;
using System.Text.Json.Nodes;
using Microsoft.CodeAnalysis;
using Microsoft.CodeAnalysis.CSharp.Syntax;
using Skua.Core.Interfaces;
using SkuaRunner.Compile;
using SkuaRunner.Protocol;
using SkuaRunner.Runtime;

namespace SkuaRunner.Cli;

internal static class ExitCodes
{
    public const int Finished = 0;
    public const int ScriptFailed = 1;
    public const int CompileError = 2;
    public const int HostLost = 3;
    public const int BadArguments = 4;
    public const int StoppedByHost = 5;
    public const int ForcedExit = 6;
    public const int NetworkGuard = Runtime.NetworkGuard.ExitCode;
    public const int NoSandbox = Runtime.Sandbox.ExitCode;
}

/// <summary>
/// Run mode: connect to the host, compile, run ScriptMain on a thread named "Script Thread", and shut down
/// (ScriptStopping handlers only on a stop or an error, then the helpers stop).
/// </summary>
internal static class RunCommand
{
    /// <summary>The client name sent in hello: skua-runner/&lt;version of this build&gt;.</summary>
    public static string ClientName
        => "skua-runner/" + (typeof(RunCommand).Assembly.GetCustomAttribute<AssemblyInformationalVersionAttribute>()?.InformationalVersion.Split('+')[0] ?? "0");

    public static int Execute(CommandLine cl)
    {
        string scriptPath = Path.GetFullPath(cl.ScriptPath!);
        string scriptsRoot = Path.GetFullPath(cl.ScriptsRoot!);
        HostEndpoint endpoint = cl.Host!;

        try
        {
            Sandbox.Ensure(new SandboxPlan
            {
                DataDir = cl.DataDir,
                ControlFd = (endpoint as HostEndpoint.InheritedFd)?.Fd,
                OptionsDir = cl.OptionsDir,
                WriteOptions = true,
                CacheDir = cl.CacheDir,
                BeforeConfinement = cl.CacheDir is string cache ? () => CompileStep.Precompile(scriptPath, scriptsRoot, cache) : null,
                ScriptsRoot = scriptsRoot,
                ControlSocket = (endpoint as HostEndpoint.SocketPath)?.Path,
                TokenFile = (endpoint as HostEndpoint.SocketPath)?.TokenPath,
            });
            DataDir.Prepare(cl.DataDir, cl.OptionsDir);
        }
        catch (Exception e) when (e is SandboxException or IOException or UnauthorizedAccessException)
        {
            Terminal.Error($"skua-runner: {e.Message}");
            return ExitCodes.NoSandbox;
        }
        Sandbox.PrepareHome();
        // The folder the app started us in is closed to the sandbox, and .NET asks for it before it starts a
        // process or resolves a relative path: a script's stop handler would die there halfway.
        Directory.SetCurrentDirectory(cl.DataDir);

        HostConnection host;
        bool hostLost = false;
        ScriptRuntime? runtimeRef = null;
        HostConnection? hostRef = null;
        using NetworkGuard guard = NetworkGuard.Install(endpoint,
            onViolation: text =>
            {
                // Last words to BeastQuest, then the connection is closed before the guard ends the process.
                runtimeRef?.Host.TryNotifyQuickly("script.status",
                    new JsonObject { ["state"] = "failed", ["name"] = Path.GetFileName(scriptPath), ["message"] = text },
                    TimeSpan.FromMilliseconds(200));
                hostRef?.Dispose();
            },
            onBlockedRequest: text =>
            {
                if (runtimeRef is null)
                    Terminal.Error($"[warn] {text}");
                else
                    runtimeRef.LogWarning(text);
            });
        try
        {
            host = HostConnection.Connect(endpoint, ClientName, TimeSpan.FromSeconds(5));
        }
        catch (Exception e) when (e is IOException or TimeoutException or InvalidDataException or System.Net.Sockets.SocketException
                                       or HostDisconnectedException or UnauthorizedAccessException)
        {
            Terminal.Error($"skua-runner: could not connect to BeastQuest ({endpoint}): {e.Message}");
            return ExitCodes.HostLost;
        }
        hostRef = host;

        ScriptRuntime runtime = new(new RuntimeSettings
        {
            ScriptPath = scriptPath,
            ScriptsRoot = scriptsRoot,
            DataDir = cl.DataDir,
            CacheDir = cl.CacheDir,
            OptionsDir = cl.OptionsDir,
            ReportedVersion = cl.ReportedVersion,
            RequestTimeout = cl.RequestTimeout,
            AutoCancelDialogs = cl.CancelDialogs,
            RestBelow = cl.RestBelow,
            EchoLogs = !cl.Quiet,
        }, host);
        runtimeRef = runtime;
        // Handlers are latched: a stop or a disconnect that came before this line is delivered now.
        host.OnStop(reason => StopFromHost(runtime, string.IsNullOrEmpty(reason) ? "stopped in BeastQuest" : reason));
        host.OnDisconnected(e =>
        {
            if (runtime.ShutdownToken.IsCancellationRequested)
                return; // the runner closed it on the way out
            hostLost = true;
            StopFromHost(runtime, $"connection to BeastQuest lost: {e.Message}");
        });
        Unsupported.Reporter = member => runtime.LogError($"not supported yet: {member}");

        runtime.LogInfo(OperatingSystem.IsLinux() ? "Linux safety box enabled" : Sandbox.State == SandboxState.Host ? "macOS sandbox: on (BeastQuest)" : "macOS sandbox: on");
        if (!host.IsScript)
            runtime.LogWarning(AgentModeNotice(host));

        try
        {
            return RunScript(runtime, scriptPath, scriptsRoot, () => hostLost);
        }
        catch (Exception e) when (e is not OutOfMemoryException)
        {
            // Anything the steps above did not expect (an unreadable data file, a damaged assembly) ends the
            // run with its own words instead of an unhandled-exception dump.
            runtime.LogError($"the runner failed: {e.GetType().Name}: {e.Message}");
            runtime.LogDebug(e.ToString());
            runtime.SendState("failed", $"{e.GetType().Name}: {e.Message}");
            return hostLost ? ExitCodes.HostLost : ExitCodes.ScriptFailed;
        }
        finally
        {
            runtime.Shutdown();
            host.Dispose();
            Sandbox.RemoveRunTemp();
        }
    }

    /// <summary>
    /// A stop BeastQuest asked for (or a lost connection): starts the stop clock and arms the watchdog that
    /// ends the process at <see cref="RuntimeSettings.StopExitBy"/> whatever the script or its handlers do.
    /// Runs on a thread of its own, never behind script event handlers.
    /// </summary>
    private static void StopFromHost(ScriptRuntime runtime, string reason)
    {
        runtime.RequestStop(reason);
        Terminate.ArmWatchdog(runtime.AfterStop(runtime.Settings.StopExitBy), ExitCodes.ForcedExit);
    }

    /// <summary>What a --socket (agent) connection cannot do, in plain words, from BeastQuest's own grant.</summary>
    internal static string AgentModeNotice(HostConnection host)
    {
        List<string> refused = new() { "game calls (Bot.Flash.Call and the Skua members built on it)", "message boxes", "log notes (lines stay in this terminal)" };
        string[] ownerSwitch = { "shop", "trade", "bank", "packet.send" };
        string[] missing = ownerSwitch.Where(c => !host.Caps.Contains(c)).ToArray();
        if (missing.Length > 0)
            refused.Add($"commands that need {string.Join(", ", missing)} (the owner's risky-actions switch)");
        return "developer mode (--socket): connected as an agent, not as BeastQuest's script helper. "
            + "BeastQuest will refuse " + string.Join(", ", refused) + ". Launch from BeastQuest's Scripts window for a real run.";
    }

    /// <summary>
    /// Subscribes to BeastQuest's events: every typed event, plus the packet events when the connection may
    /// read packets.
    /// </summary>
    private static void Subscribe(ScriptRuntime runtime, SkuaBot bot)
    {
        HostConnection host = runtime.Host;
        if (!host.Caps.Contains("script"))
            runtime.LogWarning("BeastQuest did not grant the script capability: game calls (flash.call) will be refused");
        if (!host.Caps.Contains("read"))
        {
            runtime.LogWarning("BeastQuest did not grant the read capability: no game state or events");
            return;
        }
        JsonArray events = new("*");
        bool packets = host.Caps.Contains("packets.read");
        if (packets)
        {
            events.Add("packet.in");
            events.Add("packet.out");
        }
        else
        {
            runtime.LogWarning("BeastQuest did not grant packets.read: ExtensionPacketReceived and FlashCall stay silent; other events come from BeastQuest's typed events");
        }
        JsonObject p = new() { ["events"] = events };
        if (host.Tab is long tab)
            p["tabs"] = new JsonArray(tab);
        host.Request("events.subscribe", p, TimeSpan.FromSeconds(10), runtime.StopToken);
        bot.Router.FromPackets = packets;
        bot.Host.SetPacketFed(packets);
    }

    /// <summary>
    /// One info line per run: how hard the script leaned on BeastQuest (the target is single digits to low
    /// tens a second), split into state reads, game calls (flash.call) and typed commands. Events and notes
    /// the connection had to drop are reported too.
    /// </summary>
    private static void LogRequestRate(ScriptRuntime runtime, SkuaBot bot, (long State, long Flash, long Typed) start, TimeSpan elapsed)
    {
        (long state, long flash, long typed) = runtime.Host.RequestCounts;
        state -= start.State;
        flash -= start.Flash;
        typed -= start.Typed;
        long requests = state + flash + typed;
        (long live, long items) = bot.Host.MirrorReads;
        double seconds = Math.Max(0.001, elapsed.TotalSeconds);
        runtime.LogInfo(string.Create(CultureInfo.InvariantCulture,
            $"requests to BeastQuest while the script ran: {requests} in {seconds:0.0} s ({requests / seconds:0.0} a second): {state} state ({live} live, {items} items), {typed} typed commands, {flash} flash.call"));
        if (runtime.Host.DroppedEvents > 0)
            runtime.LogWarning($"{runtime.Host.DroppedEvents} events from BeastQuest were dropped because the script's event handlers fell behind");
    }

    private static int RunScript(ScriptRuntime runtime, string scriptPath, string scriptsRoot, Func<bool> hostLost)
    {
        int Stopped()
        {
            runtime.SendState("stopped", runtime.StopReason ?? runtime.Host.StopReason);
            return hostLost() || !runtime.Host.IsConnected ? ExitCodes.HostLost : ExitCodes.StoppedByHost;
        }

        if (!runtime.CanStart) return Stopped();
        runtime.SendState("starting");
        ResolvedScript resolved;
        try
        {
            resolved = new IncludeResolver(scriptsRoot).Resolve(scriptPath);
        }
        catch (Exception e) when (e is IOException or UnauthorizedAccessException)
        {
            runtime.LogError(e.Message);
            runtime.SendState("failed", e.Message);
            return ExitCodes.CompileError;
        }

        CompileCache? cache = runtime.Settings.CacheDir is string cacheDir ? new CompileCache(cacheDir) : null;
        string key = CompileCache.Key(resolved);
        Assembly? assembly = null;
        string? mainType = null;
        if (cache?.TryGet(key) is CachedScript hit)
        {
            try
            {
                if (!runtime.CanStart) return Stopped();
                assembly = AssemblyLoadContext.Default.LoadFromStream(new MemoryStream(hit.Assembly));
                mainType = hit.MainType;
                Terminal.Diagnostics(hit.Warnings, runtime.LogWarning);
                runtime.LogDebug($"compiled script taken from the cache ({key[..12]})");
            }
            catch (BadImageFormatException e)
            {
                runtime.LogWarning($"the cached compile of this script would not load ({e.Message}); compiling it again");
                cache!.Remove(key);
            }
        }
        if (assembly is null)
        {
            CompileStep.Outcome compiled = CompileStep.Compile(resolved);
            Terminal.Diagnostics(compiled.Warnings, runtime.LogWarning);
            if (compiled.Errors is CompileResult failed)
            {
                ReportCompileErrors(runtime, failed);
                return ExitCodes.CompileError;
            }
            if (compiled.LoadError is string loadError)
            {
                runtime.LogError(loadError);
                runtime.SendState("failed", loadError);
                return ExitCodes.ScriptFailed;
            }
            mainType = compiled.MainType!;
            // The run keeps nothing: the cache is filled before the sandbox (Precompile, or BeastQuest's
            // --compile-only step), so script code never runs where it could write a compile.
            if (!runtime.CanStart) return Stopped();
            assembly = AssemblyLoadContext.Default.LoadFromStream(new MemoryStream(compiled.Assembly!));
        }
        runtime.LogDebug($"compiled: {resolved.Includes.Count} includes");
        string mergedSource = string.Join("\n", resolved.AllSources.Select(s => s.Text));
        SkuaBot bot = new(runtime, mergedSource);
        ScriptServices.Install(bot);

        object script;
        MethodInfo main;
        try
        {
            if (!runtime.CanStart) return Stopped();
            (script, main) = Instantiate(assembly, mainType!);
        }
        catch (Exception e) when (e is ScriptLoadException or TargetInvocationException)
        {
            Exception inner = e is TargetInvocationException { InnerException: Exception ie } ? ie : e;
            runtime.LogError($"could not create the script object: {inner.GetType().Name}: {inner.Message}");
            runtime.SendState("failed", inner.Message);
            return ExitCodes.ScriptFailed;
        }
        if (!runtime.CanStart) return Stopped();
        bot.ConfigImpl.LoadFromScript(script);

        runtime.Host.EventReceived += bot.Router.OnHostEvent;
        try
        {
            Subscribe(runtime, bot);
        }
        catch (Exception e) when (e is HostErrorException or TimeoutException)
        {
            runtime.LogWarning($"could not subscribe to BeastQuest's events: {e.Message}");
        }
        catch (HostDisconnectedException e)
        {
            Terminal.Error($"skua-runner: connection to BeastQuest lost before the script started: {e.Message}");
            return ExitCodes.HostLost;
        }
        catch (OperationCanceledException) when (runtime.ShouldExit)
        {
            runtime.SendState("stopped", runtime.StopReason);
            return hostLost() ? ExitCodes.HostLost : ExitCodes.StoppedByHost;
        }
        if (!runtime.CanStart) return Stopped();
        bot.StartTimer();

        Exception? failure = null;
        Thread scriptThread = new(() =>
        {
            try
            {
                if (!runtime.CanStart) return;
                main.Invoke(script, new object[] { bot });
            }
            catch (TargetInvocationException e) when (e.InnerException is not null)
            {
                failure = e.InnerException;
            }
            catch (Exception e)
            {
                failure = e;
            }
        })
        {
            Name = ScriptRuntime.ScriptThreadName,
            IsBackground = true,
        };
        runtime.ScriptThread = scriptThread;
        bot.StatusImpl.ScriptRunning = true;
        (long State, long Flash, long Typed) requestsAtStart = runtime.Host.RequestCounts;
        Stopwatch running = Stopwatch.StartNew();
        if (!runtime.TryStart(scriptThread))
        {
            bot.StatusImpl.ScriptRunning = false;
            bot.StopTimer();
            runtime.Host.EventReceived -= bot.Router.OnHostEvent;
            return Stopped();
        }
        runtime.SendState("running");

        WaitForScript(runtime, scriptThread);
        LogRequestRate(runtime, bot, requestsAtStart, running.Elapsed);
        bot.StatusImpl.ScriptRunning = false;

        bool stoppedByScript = runtime.StopRequested && runtime.StopReason == ScriptRuntime.StoppedByScript;
        bool unwoundByStop = failure is OperationCanceledException or ThreadInterruptedException && runtime.StopRequested;
        bool scriptError = failure is not null && !unwoundByStop;
        if (scriptError || (runtime.StopRequested && runtime.RunStoppingEvent))
        {
            runtime.LogDebug($"script stopping: {(scriptError ? failure!.Message : runtime.StopReason)}");
            bot.EventsImpl.RaiseScriptStopping(scriptError ? failure : null, HandlerBudget(runtime));
        }
        bot.StopTimer();
        bot.AfterScript();
        runtime.Host.EventReceived -= bot.Router.OnHostEvent;

        if (scriptThread.IsAlive)
        {
            runtime.SendState("stopped", $"forced: the script did not end within {runtime.Settings.StopAbandonAt.TotalSeconds:0.#} s of the stop, even after its thread was interrupted");
            return ExitCodes.ForcedExit;
        }
        if (hostLost())
        {
            Terminal.Error($"skua-runner: {runtime.StopReason}");
            return ExitCodes.HostLost;
        }
        if (scriptError)
        {
            runtime.LogError(failure is NotAllowedException
                ? $"This script needs a right it was not given: {failure.Message}"
                : $"script failed: {failure!.GetType().Name}: {failure.Message}");
            if (failure.StackTrace is string trace)
                runtime.LogDebug(trace);
            runtime.SendState("failed", $"{failure.GetType().Name}: {failure.Message}");
            return ExitCodes.ScriptFailed;
        }
        if (runtime.StopRequested && !stoppedByScript)
        {
            runtime.SendState("stopped", runtime.StopReason);
            return ExitCodes.StoppedByHost;
        }
        runtime.SendState("stopped", stoppedByScript ? "the script called Stop" : "finished");
        return ExitCodes.Finished;
    }

    /// <summary>
    /// Waits for ScriptMain to return. After a stop, on the stop's own clock: the script unwinds by itself
    /// (its next Sleep, Log or game call throws), is interrupted at StopInterruptAt, and is left running
    /// (the run ends as forced) at StopAbandonAt.
    /// </summary>
    private static void WaitForScript(ScriptRuntime runtime, Thread scriptThread)
    {
        while (!scriptThread.Join(50))
        {
            if (!runtime.ShouldExit)
                continue;
            if (scriptThread.Join(Until(runtime.AfterStop(runtime.Settings.StopInterruptAt))))
                return;
            runtime.LogWarning("script did not unwind after the stop; interrupting its thread");
            scriptThread.Interrupt();
            scriptThread.Join(Until(runtime.AfterStop(runtime.Settings.StopAbandonAt)));
            return;
        }
    }

    /// <summary>
    /// How long ScriptStopping handlers may run: 1.5 s, and after a stop never past StopHandlersUntil on the
    /// stop's clock (so a stop from BeastQuest ends well before the watchdog). A failure or a natural end
    /// has no stop clock and gets the 1.5 s.
    /// </summary>
    private static TimeSpan HandlerBudget(ScriptRuntime runtime)
    {
        TimeSpan budget = TimeSpan.FromSeconds(1.5);
        if (!runtime.StopRequested)
            return budget;
        TimeSpan left = Until(runtime.AfterStop(runtime.Settings.StopHandlersUntil));
        return left < budget ? left : budget;
    }

    private static TimeSpan Until(long timestamp)
    {
        long ticks = timestamp - Stopwatch.GetTimestamp();
        return ticks <= 0 ? TimeSpan.Zero : TimeSpan.FromSeconds((double)ticks / Stopwatch.Frequency);
    }

    private static void ReportCompileErrors(ScriptRuntime runtime, CompileResult compiled)
    {
        IReadOnlyList<ScriptDiagnostic> errors = CompileReason.Report(compiled);
        Terminal.Diagnostics(errors.Select(e => e.ToString()), runtime.LogError);
        runtime.SendState("failed", $"compile failed: {errors.Count} error(s); first: {errors.FirstOrDefault()}");
    }

    internal sealed class ScriptLoadException : Exception
    {
        public ScriptLoadException(string message) : base(message) { }
    }

    /// <summary>
    /// Finds the name of the first class declared in the script file. Its public ScriptMain(IScriptInterface)
    /// is what runs.
    /// </summary>
    internal static string MainTypeName(CompileResult compiled)
    {
        SyntaxTree mainTree = compiled.Compilation.SyntaxTrees.First(t => t.FilePath == compiled.Script.Main.Path);
        ClassDeclarationSyntax? first = mainTree.GetRoot().DescendantNodes()
            .OfType<ClassDeclarationSyntax>()
            .FirstOrDefault(c => c.Parent is not ClassDeclarationSyntax);
        if (first is null)
            throw new ScriptLoadException($"{compiled.Script.Main.Path} declares no class");
        INamedTypeSymbol symbol = compiled.Compilation.GetSemanticModel(mainTree).GetDeclaredSymbol(first) as INamedTypeSymbol
                                  ?? throw new ScriptLoadException($"could not resolve class {first.Identifier.Text}");
        return symbol.ContainingNamespace.IsGlobalNamespace
            ? symbol.MetadataName
            : $"{symbol.ContainingNamespace.ToDisplayString()}.{symbol.MetadataName}";
    }

    /// <summary>Creates the script object and finds its public ScriptMain(IScriptInterface).</summary>
    internal static (object Script, MethodInfo Main) Instantiate(Assembly assembly, string metadataName)
    {
        Type type = assembly.GetType(metadataName) ?? throw new ScriptLoadException($"class {metadataName} not found in the compiled script");
        MethodInfo main = type.GetMethod("ScriptMain", BindingFlags.Public | BindingFlags.Instance, new[] { typeof(IScriptInterface) })
                          ?? throw new ScriptLoadException($"class {metadataName} has no public ScriptMain(IScriptInterface) method (Skua runs the first class in the file)");
        object instance = Activator.CreateInstance(type) ?? throw new ScriptLoadException($"could not create {metadataName}");
        return (instance, main);
    }

    /// <summary>Both steps for a fresh compile (used by --check and the tests).</summary>
    internal static (object Script, MethodInfo Main) CreateScript(Assembly assembly, CompileResult compiled)
        => Instantiate(assembly, MainTypeName(compiled));
}

/// <summary>The runner's stand-in for %AppData%: sets SKUA_RUNNER_DATA_DIR, which BeastQuest.ScriptApi/Models/Client.cs reads.</summary>
internal static class DataDir
{
    public static void Prepare(string dataDir, string? optionsDir = null, bool writable = true)
    {
        using var data = PrivateDirectory.Open(dataDir, create: true);
        Environment.SetEnvironmentVariable(Skua.Core.Models.ClientFileSources.DataDirVariable, dataDir);
        AppContext.SetData("Skua.OptionsDir", optionsDir);
        string skua = Path.Combine(dataDir, "Skua");
        if (!string.Equals(Skua.Core.Models.ClientFileSources.SkuaDIR, skua, StringComparison.Ordinal))
            throw new InvalidOperationException($"Skua's data folder resolved to {Skua.Core.Models.ClientFileSources.SkuaDIR}, expected {skua}; DataDir.Prepare must run before anything reads ClientFileSources");
        using var folder = data.Child("Skua");
        if (!writable)
            return;
        folder.Child("options").Dispose();
        // Every script has its own data folder, so CoreBots would ask its first-run questions again for each one.
        // Data collection starts as "None" (the sandbox blocks the upload anyway), and the Discord notice as read.
        // Files that are already there keep the owner's own answers.
        WriteOnce("DataCollectionSettings.txt",
            "UserID: null", "genericDataConsent: False", "scriptNameConsent: False", "stopTimeConsent: False");
        WriteOnce("OneTimeMessages.txt", "discordV11");

        void WriteOnce(string name, params string[] lines) =>
            folder.Write(name, System.Text.Encoding.UTF8.GetBytes(string.Join('\n', lines) + "\n"), overwrite: false);
    }
}

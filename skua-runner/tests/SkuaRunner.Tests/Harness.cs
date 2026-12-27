using System.Diagnostics;
using System.Text;
using SkuaRunner.FakeHost;
using Xunit.Abstractions;

namespace SkuaRunner.Tests;

/// <summary>How to start the runner: its arguments, and the host it is launched by (null for none).</summary>
public sealed record RunnerArgs(string[] Args, FakeHost.FakeHost? Host)
{
    /// <summary>The whole environment, or null for this test process's own.</summary>
    public string[]? Environment { get; init; }

    public string? WorkingDirectory { get; init; }

    /// <summary>Args is the whole argv (program first): no dotnet, runner dll or --fd added.</summary>
    public bool Raw { get; init; }
}

/// <summary>Result of one runner process.</summary>
public sealed record RunResult(int ExitCode, string Stdout, string Stderr, TimeSpan Elapsed)
{
    public override string ToString() => $"exit {ExitCode} after {Elapsed.TotalSeconds:0.0} s\n--- stdout ---\n{Stdout}\n--- stderr ---\n{Stderr}";
}

/// <summary>
/// Starts the real skua-runner build as a child process (dotnet skua-runner.dll), the way the host does.
/// Paths come from the repo layout; the Skua scripts repo comes from SKUA_SCRIPTS_ROOT or the default
/// reference checkout.
/// </summary>
public static class Harness
{
    public static string RepoRoot { get; } = FindRepoRoot();

    public static string RunnerDll { get; } = Path.Combine(RepoRoot, "src", "SkuaRunner", "bin",
#if DEBUG
        "Debug",
#else
        "Release",
#endif
        $"net{Environment.Version.Major}.0", "skua-runner.dll");

    public static string ScriptsRoot { get; } = Environment.GetEnvironmentVariable("SKUA_SCRIPTS_ROOT")
        ?? Path.Combine(Environment.GetEnvironmentVariable("HOME") ?? "/", "Projects", "aqw-mac-ref", "Scripts");

    /// <summary>Fails with a clear message when the scripts repo is not there (tests that run CoreBots need it).</summary>
    public static void RequireScripts()
    {
        Assert.True(File.Exists(Path.Combine(ScriptsRoot, "CoreBots.cs")),
            $"Skua scripts repo not found at {ScriptsRoot}; set SKUA_SCRIPTS_ROOT to a checkout of auqw/Scripts");
    }

    private static string FindRepoRoot()
    {
        string? dir = AppContext.BaseDirectory;
        while (dir is not null && !File.Exists(Path.Combine(dir, "skua-runner.slnx")))
            dir = Path.GetDirectoryName(dir);
        return dir ?? throw new InvalidOperationException("could not find skua-runner.slnx above " + AppContext.BaseDirectory);
    }

    /// <summary>A fresh data dir with the CoreBots data-collection opt-out already written (no dialog, no upload).</summary>
    public static string NewDataDir(bool optOut = true)
    {
        string dir = Path.Combine(Path.GetTempPath(), "skua-runner-tests", Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(Path.Combine(dir, "Skua"));
        if (optOut)
        {
            File.WriteAllLines(Path.Combine(dir, "Skua", "DataCollectionSettings.txt"), new[]
            {
                "UserID: null",
                "genericDataConsent: False",
                "scriptNameConsent: False",
                "stopTimeConsent: False",
            });
        }
        return dir;
    }

    /// <summary>Writes a throwaway script into its own scripts root and returns (root, path).</summary>
    public static (string Root, string Path) WriteScript(string fileName, string source)
    {
        string root = Path.Combine(Path.GetTempPath(), "skua-runner-tests", "scripts-" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(root);
        string path = Path.Combine(root, fileName);
        File.WriteAllText(path, source);
        return (root, path);
    }

    /// <summary>The dotnet on PATH, as an absolute path (posix_spawn takes one).</summary>
    public static string Dotnet { get; } = FindDotnet();

    private static string FindDotnet()
    {
        foreach (string dir in (Environment.GetEnvironmentVariable("PATH") ?? string.Empty).Split(':'))
        {
            string candidate = Path.Combine(dir, "dotnet");
            if (dir.Length > 0 && File.Exists(candidate))
                return candidate;
        }
        throw new InvalidOperationException("dotnet not found on PATH");
    }

    /// <summary>This test process's environment (dotnet needs its own variables), plus the telemetry opt-out.</summary>
    public static string[] InheritedEnvironment()
    {
        Dictionary<string, string> env = new(StringComparer.Ordinal);
        foreach (System.Collections.DictionaryEntry e in Environment.GetEnvironmentVariables())
            env[(string)e.Key] = (string?)e.Value ?? string.Empty;
        env["DOTNET_CLI_TELEMETRY_OPTOUT"] = "1";
        env.Remove("BEASTQUEST_CONTROL_FD");
        return env.Select(kv => $"{kv.Key}={kv.Value}").ToArray();
    }

    /// <summary>
    /// Runs the runner to the end (or kills its process group at the timeout) and collects its output. With a
    /// host, the runner gets the host's inherited socket as descriptor 3 (role script), as BeastQuest launches it.
    /// </summary>
    public static RunResult Run(RunnerArgs launch, TimeSpan timeout, Action<RunnerProcess>? whileRunning = null)
    {
        Assert.True(File.Exists(RunnerDll), $"runner not built at {RunnerDll}");
        Stopwatch sw = Stopwatch.StartNew();
        int? fd = launch.Host?.InheritedFd();
        string[] argv = launch.Raw
            ? launch.Args
            : new[] { Dotnet, RunnerDll }.Concat(launch.Args).Concat(fd is null ? Array.Empty<string>() : new[] { "--fd", "3" }).ToArray();
        using RunnerProcess p = RunnerProcess.Start(argv, launch.Environment ?? InheritedEnvironment(), launch.WorkingDirectory, fd);
        if (fd is int mine)
            RunnerProcess.close(mine); // the runner holds its own copy; ours would hide its exit from the host
        whileRunning?.Invoke(p);
        if (!p.WaitForExit(timeout))
        {
            p.KillGroup();
            Assert.Fail($"runner did not finish within {timeout.TotalSeconds} s\n--- stdout ---\n{p.Stdout}\n--- stderr ---\n{p.Stderr}");
        }
        return new RunResult(p.ExitCode, p.Stdout, p.Stderr, sw.Elapsed);
    }

    /// <summary>A run with no host (--check, usage errors, the developer socket mode).</summary>
    public static RunResult Run(IEnumerable<string> args, TimeSpan timeout, Action<RunnerProcess>? whileRunning = null)
        => Run(new RunnerArgs(args.ToArray(), null), timeout, whileRunning);

    /// <summary>The usual run: the script, its scripts root and a data dir, connected to <paramref name="host"/> as BeastQuest's helper.</summary>
    public static RunnerArgs RunArgs(string script, string scriptsRoot, FakeHost.FakeHost host, string dataDir, params string[] extra)
        => new(new[] { script, "--scripts-root", scriptsRoot, "--data-dir", dataDir }.Concat(extra).ToArray(), host);

    /// <summary>Everything useful for a failure message: runner output, host notes, world leftovers.</summary>
    public static string Describe(RunResult r, FakeHost.FakeHost host)
    {
        StringBuilder sb = new(r.ToString());
        sb.AppendLine("--- host: script.status ---").AppendLine(string.Join(", ", host.States.Zip(host.StatusMessages, (s, m) => m.Length > 0 ? $"{s} ({m})" : s)));
        sb.AppendLine("--- host: unhandled in fake world ---");
        foreach (string u in host.World.Unhandled.Distinct().Take(60))
            sb.AppendLine(u);
        sb.AppendLine("--- host: requests that came after a pause of 0.4 s or more ---");
        DateTime? last = null;
        foreach ((DateTime at, string call) in host.Trace)
        {
            if (last is DateTime l && at - l >= TimeSpan.FromSeconds(0.4))
                sb.AppendLine($"+{(at - l).TotalSeconds:0.0} s before {(call.Length > 160 ? call[..160] : call)}");
            last = at;
        }
        string traceFile = Path.Combine(Path.GetTempPath(), "skua-runner-tests", $"trace-{Guid.NewGuid():N}.txt");
        File.WriteAllLines(traceFile, host.Trace.Select(t => $"{t.At:HH:mm:ss.fff} {t.Call}"));
        sb.AppendLine($"(full request trace: {traceFile})");
        sb.AppendLine($"(total requests: {host.Trace.Count}; most frequent:)");
        foreach (var g in host.Trace.GroupBy(t => t.Call.Length > 90 ? t.Call[..90] : t.Call).OrderByDescending(g => g.Count()).Take(12))
            sb.AppendLine($"  {g.Count(),6}  {g.Key}  ({g.First().At:HH:mm:ss.fff} to {g.Last().At:HH:mm:ss.fff})");
        sb.AppendLine("--- host: last 40 log lines ---");
        foreach (string l in host.LogLines().TakeLast(40))
            sb.AppendLine(l);
        return sb.ToString();
    }

    public static void Dump(ITestOutputHelper output, RunResult r, FakeHost.FakeHost host) => output.WriteLine(Describe(r, host));

    /// <summary>
    /// The request-rate target for a CoreBots farm: single digits to low tens a second on average. The average
    /// must stay under 20 a second and no one-second window may pass 40 (CoreBots' start-up reads its options,
    /// house and bank in a burst).
    /// </summary>
    public static void AssertRequestRate(ITestOutputHelper output, FakeHost.FakeHost host)
    {
        (double average, int peak, int requests, double seconds) = host.RequestRate();
        (int state, int flash, int typed) = host.RequestKinds();
        output.WriteLine(string.Create(System.Globalization.CultureInfo.InvariantCulture,
            $"request rate while running: {requests} requests in {seconds:0.0} s, {average:0.0} a second on average, busiest second {peak}; {state} state, {typed} typed, {flash} flash.call ({state / seconds:0.0}, {typed / seconds:0.0} and {flash / seconds:0.0} a second)"));
        Assert.True(requests > 0, "no requests were counted while the script ran");
        Assert.True(average < 20, $"average request rate {average:0.0} a second is over 20");
        Assert.True(peak <= 40, $"busiest second had {peak} requests (over 40)");
        // Game calls are the expensive kind (each runs in the game): most reads must come from the state.
        Assert.True(flash / seconds < 5, $"flash.call rate {flash / seconds:0.0} a second is over 5");
        Assert.True(state / seconds < 10, $"state read rate {state / seconds:0.0} a second is over 10");
    }
}

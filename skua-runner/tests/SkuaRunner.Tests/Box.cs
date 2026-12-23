namespace SkuaRunner.Tests;

/// <summary>Which box a test run uses: the runner's own (it re-executes itself), or BeastQuest's generated profile.</summary>
public enum BoxKind
{
    Runner,
    BeastQuest,
}

/// <summary>
/// One test run inside a box, with its own folders under a temporary directory (real paths, since the
/// sandbox matches resolved paths): the script library, the data folder, a home, a work folder, a temp
/// folder, a compile cache and an "outside" folder holding a decoy secret a script must not read.
/// </summary>
internal sealed class Box
{
    private Box(string support)
    {
        Support = support;
        Data = Folder("data");
        Home = Folder("home");
        Work = Folder("work");
        Tmp = Folder("tmp");
        Cache = Folder("cache");
        Outside = Folder("outside");
        Secret = Path.Combine(Outside, "decoy-secret.txt");
        File.WriteAllText(Secret, "decoy: not for scripts");
        Directory.CreateDirectory(Path.Combine(Data, "Skua"));
        File.WriteAllLines(Path.Combine(Data, "Skua", "DataCollectionSettings.txt"), new[]
        {
            "UserID: null", "genericDataConsent: False", "scriptNameConsent: False", "stopTimeConsent: False",
        });
        Root = Folder("scripts");
    }

    public string Support { get; }
    public string Root { get; }
    public string Data { get; }
    public string Home { get; }
    public string Work { get; }
    public string Tmp { get; }
    public string Cache { get; }
    public string Outside { get; }
    public string Secret { get; }

    public static Box Create()
    {
        string dir = Path.Combine(Path.GetTempPath(), "skua-runner-tests", "box-" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(dir);
        return new Box(RealPath(dir));
    }

    /// <summary>Writes a script into the box's library and returns its path.</summary>
    public string Script(string fileName, string source)
    {
        string path = Path.Combine(Root, fileName);
        File.WriteAllText(path, source);
        return path;
    }

    private string Folder(string name)
    {
        string dir = Path.Combine(Support, name);
        Directory.CreateDirectory(dir);
        File.SetUnixFileMode(dir, UnixFileMode.UserRead | UnixFileMode.UserWrite | UnixFileMode.UserExecute);
        return dir;
    }

    /// <summary>
    /// Runs <paramref name="script"/> connected to <paramref name="host"/>: in the runner's own sandbox (the
    /// test process's whole environment plus <paramref name="extraEnv"/>), or under a copy of BeastQuest's
    /// generated profile with the app's environment (plus <paramref name="extraEnv"/>, and
    /// <paramref name="extraRules"/> appended to the profile).
    /// </summary>
    public RunResult Run(BoxKind kind, string script, FakeHost.FakeHost? host, IEnumerable<string>? extraArgs = null,
        IEnumerable<string>? extraEnv = null, string? extraRules = null, bool withCache = false, TimeSpan? timeout = null)
    {
        List<string> args = new() { script, "--scripts-root", Root, "--data-dir", Data };
        if (withCache)
            args.AddRange(new[] { "--cache-dir", Cache });
        if (extraArgs is not null)
            args.AddRange(extraArgs);
        TimeSpan limit = timeout ?? TimeSpan.FromSeconds(120);
        if (kind == BoxKind.Runner)
        {
            return Harness.Run(new RunnerArgs(args.ToArray(), host) { Environment = Merge(Harness.InheritedEnvironment(), extraEnv) }, limit);
        }
        string dotnet = LaunchTests.RealDotnet();
        string profile = BeastQuestProfile.Write(dotnet, Path.GetDirectoryName(Harness.RunnerDll)!, Root,
            new[] { Data, Home, Work, Tmp }, new[] { Path.Combine(Data, "cache") }, withCache ? new[] { Cache } : Array.Empty<string>())
            + (extraRules ?? string.Empty);
        string[] argv = new[] { "/usr/bin/sandbox-exec", "-p", profile, dotnet, Harness.RunnerDll }.Concat(args).ToArray();
        List<string> appEnv = new()
        {
            $"HOME={Home}", $"TMPDIR={Tmp}", "PATH=/usr/bin:/bin:/usr/sbin:/sbin", "LANG=en_US.UTF-8",
            "DOTNET_CLI_TELEMETRY_OPTOUT=1", "DOTNET_NOLOGO=1", "DOTNET_EnableDiagnostics=0",
            "BEASTQUEST_HOST_SANDBOX=1", $"DOTNET_ROOT={Path.GetDirectoryName(dotnet)}",
        };
        if (host is not null)
            appEnv.AddRange(new[] { "BEASTQUEST_CONTROL_FD=3", "BEASTQUEST_CONTROL_TAB=1" });
        return Harness.Run(new RunnerArgs(argv, host) { Raw = true, Environment = Merge(appEnv, extraEnv), WorkingDirectory = Work }, limit);
    }

    /// <summary>The compile step BeastQuest runs before a cached run: only the cache folder writable.</summary>
    public RunResult CompileOnly(BoxKind kind, string script)
    {
        if (kind == BoxKind.Runner)
            return Harness.Run(new[] { script, "--scripts-root", Root, "--cache-dir", Cache, "--compile-only" }, TimeSpan.FromSeconds(120));
        string dotnet = LaunchTests.RealDotnet();
        string profile = BeastQuestProfile.Write(dotnet, Path.GetDirectoryName(Harness.RunnerDll)!, Root,
            new[] { Cache }, Array.Empty<string>(), Array.Empty<string>());
        string[] argv = { "/usr/bin/sandbox-exec", "-p", profile, dotnet, Harness.RunnerDll, script, "--scripts-root", Root, "--cache-dir", Cache, "--compile-only" };
        string[] env =
        {
            $"HOME={Home}", $"TMPDIR={Tmp}", "PATH=/usr/bin:/bin:/usr/sbin:/sbin", "LANG=en_US.UTF-8",
            "DOTNET_CLI_TELEMETRY_OPTOUT=1", "DOTNET_NOLOGO=1", "DOTNET_EnableDiagnostics=0",
            "BEASTQUEST_HOST_SANDBOX=1", $"DOTNET_ROOT={Path.GetDirectoryName(dotnet)}",
        };
        return Harness.Run(new RunnerArgs(argv, null) { Raw = true, Environment = env, WorkingDirectory = Work }, TimeSpan.FromSeconds(120));
    }

    /// <summary>The environment with <paramref name="extra"/> added; an extra NAME=value replaces the same name.</summary>
    private static string[] Merge(IEnumerable<string> env, IEnumerable<string>? extra)
    {
        string[] more = (extra ?? Array.Empty<string>()).ToArray();
        HashSet<string> names = new(more.Select(e => e.Split('=')[0]), StringComparer.Ordinal);
        return env.Where(e => !names.Contains(e.Split('=')[0])).Concat(more).ToArray();
    }

    internal static string RealPath(string path)
    {
        string full = Path.GetFullPath(path).TrimEnd('/');
        return full.StartsWith("/var/", StringComparison.Ordinal) || full.StartsWith("/tmp/", StringComparison.Ordinal) ? "/private" + full : full;
    }
}

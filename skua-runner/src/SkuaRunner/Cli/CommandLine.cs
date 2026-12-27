using System.Reflection;
using System.Globalization;
using SkuaRunner.Protocol;

namespace SkuaRunner.Cli;

internal enum Mode
{
    Run,
    Check,
    Options,
    Inspect,
    Sweep,
    Index,
    Coverage,
    Compile,
    Version,
    Help,
}

/// <summary>Bad command line; the message is printed with the usage and the process exits 4.</summary>
internal sealed class UsageException : Exception
{
    public UsageException(string message) : base(message) { }
}

internal sealed record CommandLine
{
    public const string Usage = """
        usage:
          skua-runner <script.cs> --scripts-root <dir> [--fd <n>] [run options]
          skua-runner <script.cs> --scripts-root <dir> --socket <path> [--token <file>] [run options]
          skua-runner <script.cs> --scripts-root <dir> --compile-only --cache-dir <dir>
          skua-runner <script.cs> --scripts-root <dir> --check
          skua-runner --options <script.cs> --scripts-root <dir> --data-dir <dir> --options-dir <dir> [--cache-dir <dir>] [--set <json>]
          skua-runner <script.cs> --scripts-root <dir> --inspect [--json]
          skua-runner --sweep <scripts-root> [--json <file>] [--limit <n>]
          skua-runner --index <scripts-root> --out <dir> [--data <dir>] [--limit <n>]
          skua-runner --coverage [--markdown]
          skua-runner --version

        connection to BeastQuest (docs/CONTROL-PROTOCOL.md):
          --fd <n>                  the socket BeastQuest hands down when it launches the runner (default from
                                    BEASTQUEST_CONTROL_FD). The only way to run with the script capability.
          --socket <path>           developer mode: BeastQuest's control socket, as an agent. Game calls, message
                                    boxes, log notes and what agents may not do are refused; the runner lists them at start.
          --token <file>            token file for --socket (default: "token" in the socket's folder)

        run options:
          --data-dir <dir>          stands in for Skua's AppData folder (options, quest cache, AdvancedSkills.json)
                                    default: ~/Library/Application Support/skua-runner-data/<script path hash>
          --options-dir <dir>       saved options for this script
          --set <json>              with --options, save an object keyed by "group:name"
          --cache-dir <dir>         where compiled scripts are kept; without it there is no cache (every run
                            compiles, nothing is written). A run only reads it; --compile-only fills it
          --report-version <x.y.z.w> what Bot.Version returns to the script (default 1.4.4.4); not this
                                    runner's own version, which --version prints
          --request-timeout <ms>    how long one host request may take (default 10000)
          --dialogs ask|cancel      ask BeastQuest to show message boxes, or answer them all with Cancel (default ask)
          --rest-below <percent>    rest between fights below this health, 1 to 99; anything else means never (the default)
          --quiet                   do not echo script log lines to stdout

        item index (--index): reads every script under the root with Roslyn, runs none of them, and writes
        item-index.json and item-index.csv into --out. --data is the folder with quests.csv, items.csv and
        shops.csv (quest rewards, item ids and merge shops are named from them). It runs inside the sandbox:
        the root and --data are read only, --out is the only place written.

        exit codes: 0 finished, 1 script failed, 2 compile error, 3 host connection lost or refused,
                    4 bad arguments, 5 stopped by the host, 6 forced exit after a stop, 7 network guard,
                    8 no sandbox (the run did not start)
        """;

    public string? OptionsDir { get; init; }
    public string? SetJson { get; init; }
    public Mode Mode { get; init; } = Mode.Run;
    public string? ScriptPath { get; init; }
    public string? ScriptsRoot { get; init; }
    public HostEndpoint? Host { get; init; }
    public string DataDir { get; init; } = DefaultDataDir();
    public Version ReportedVersion { get; init; } = new(1, 4, 4, 4);
    public TimeSpan RequestTimeout { get; init; } = TimeSpan.FromSeconds(10);
    public bool CancelDialogs { get; init; }
    public int RestBelow { get; init; }
    public bool Quiet { get; init; }
    /// <summary>Where compiled scripts are kept; null means no cache at all (compile every run, write nothing).</summary>
    public string? CacheDir { get; init; }
    public bool Json { get; init; }
    public string? JsonOut { get; init; }
    public bool Markdown { get; init; }
    public int? Limit { get; init; }
    /// <summary>--index: where item-index.json and item-index.csv are written.</summary>
    public string? OutDir { get; init; }
    /// <summary>--index: the reference tables folder (quests.csv, items.csv, shops.csv), or null for none.</summary>
    public string? RefDataDir { get; init; }

    private static string DefaultDataDir()
        => Path.Combine(Environment.GetEnvironmentVariable("HOME") ?? ".", "Library", "Application Support", "skua-runner-data");

    /// <summary>This build's version, as --version prints it.</summary>
    public static string BuildVersion
        => typeof(CommandLine).Assembly.GetCustomAttribute<AssemblyInformationalVersionAttribute>()?.InformationalVersion.Split('+')[0] ?? "0";

    public static CommandLine Parse(string[] args)
    {
        if (args.Length == 0 || args.Contains("--help") || args.Contains("-h"))
            return new CommandLine { Mode = Mode.Help };
        if (args.Contains("--version"))
            return new CommandLine { Mode = Mode.Version };

        CommandLine cl = new();
        string? script = null;
        string? tokenPath = null;
        for (int i = 0; i < args.Length; i++)
        {
            string a = args[i];
            string Value()
            {
                if (i + 1 >= args.Length || args[i + 1].StartsWith("--", StringComparison.Ordinal))
                    throw new UsageException($"{a} needs a value");
                return args[++i];
            }
            switch (a)
            {
                case "--scripts-root": cl = cl with { ScriptsRoot = Value() }; break;
                case "--fd":
                    cl = cl with { Host = ParseFd(Value(), "--fd") };
                    break;
                case "--socket":
                    string sock = Path.GetFullPath(Value());
                    cl = cl with { Host = new HostEndpoint.SocketPath(sock, Path.Combine(Path.GetDirectoryName(sock)!, "token")) };
                    break;
                case "--token":
                    tokenPath = Path.GetFullPath(Value());
                    break;
                case "--options": cl = cl with { Mode = Mode.Options }; break;
                case "--options-dir": cl = cl with { OptionsDir = Path.GetFullPath(Value()) }; break;
                case "--set": cl = cl with { SetJson = Value() }; break;
                case "--data-dir": cl = cl with { DataDir = Path.GetFullPath(Value()) }; break;
                case "--report-version":
                    string v = Value();
                    cl = cl with { ReportedVersion = Version.TryParse(v, out Version? ver) ? ver : throw new UsageException($"not a version: {v}") };
                    break;
                case "--request-timeout":
                    string t = Value();
                    cl = cl with { RequestTimeout = int.TryParse(t, NumberStyles.None, CultureInfo.InvariantCulture, out int ms) && ms > 0 ? TimeSpan.FromMilliseconds(ms) : throw new UsageException($"not a timeout in ms: {t}") };
                    break;
                case "--dialogs":
                    string d = Value();
                    cl = cl with { CancelDialogs = d switch { "ask" => false, "cancel" => true, _ => throw new UsageException("--dialogs takes ask or cancel") } };
                    break;
                case "--rest-below":
                    cl = cl with { RestBelow = int.TryParse(Value(), NumberStyles.None, CultureInfo.InvariantCulture, out int percent) && percent is >= 1 and <= 99 ? percent : 0 };
                    break;
                case "--quiet": cl = cl with { Quiet = true }; break;
                case "--unsafe-no-sandbox" or "--no-sandbox":
                    throw new UsageException($"{a} is gone: a script runs only inside the macOS sandbox, and no switch turns it off");
                case "--cache-dir": cl = cl with { CacheDir = Path.GetFullPath(Value()) }; break;
                case "--compile-only": cl = cl with { Mode = Mode.Compile }; break;
                case "--check": cl = cl with { Mode = Mode.Check }; break;
                case "--inspect": cl = cl with { Mode = Mode.Inspect }; break;
                case "--coverage": cl = cl with { Mode = Mode.Coverage }; break;
                case "--markdown": cl = cl with { Markdown = true }; break;
                case "--sweep": cl = cl with { Mode = Mode.Sweep, ScriptsRoot = Value() }; break;
                case "--index": cl = cl with { Mode = Mode.Index, ScriptsRoot = Value() }; break;
                case "--out": cl = cl with { OutDir = Path.GetFullPath(Value()) }; break;
                case "--data": cl = cl with { RefDataDir = Path.GetFullPath(Value()) }; break;
                case "--limit":
                    string l = Value();
                    cl = cl with { Limit = int.TryParse(l, NumberStyles.None, CultureInfo.InvariantCulture, out int n) && n > 0 ? n : throw new UsageException($"not a count: {l}") };
                    break;
                case "--json":
                    // --json alone switches the output format; --json <file> (sweep) also writes a file.
                    if (i + 1 < args.Length && !args[i + 1].StartsWith("--", StringComparison.Ordinal) && args[i + 1].EndsWith(".json", StringComparison.OrdinalIgnoreCase))
                        cl = cl with { Json = true, JsonOut = args[++i] };
                    else
                        cl = cl with { Json = true };
                    break;
                default:
                    if (a.StartsWith("--", StringComparison.Ordinal))
                        throw new UsageException($"unknown option {a}");
                    if (script is not null)
                        throw new UsageException($"more than one script given: {script} and {a}");
                    script = a;
                    break;
            }
        }
        cl = cl with { ScriptPath = script };
        if (tokenPath is not null)
        {
            if (cl.Host is not HostEndpoint.SocketPath sp)
                throw new UsageException("--token goes with --socket");
            cl = cl with { Host = sp with { TokenPath = tokenPath } };
        }

        if (cl.Mode != Mode.Options && (cl.SetJson is not null || args.Contains("--options")))
            throw new UsageException("--options cannot be combined with another mode and --set requires --options");
        switch (cl.Mode)
        {
            case Mode.Run:
                Require(cl.ScriptPath, "a script path");
                if (!args.Contains("--data-dir"))
                {
                    string path = Runtime.Sandbox.RealPath(cl.ScriptPath!);
                    string key = Convert.ToHexString(System.Security.Cryptography.SHA256.HashData(System.Text.Encoding.UTF8.GetBytes(path)));
                    cl = cl with { DataDir = Path.Combine(DefaultDataDir(), key) };
                }
                Require(cl.ScriptsRoot, "--scripts-root");
                cl = cl with { Host = cl.Host ?? DefaultEndpoint() };
                break;
            case Mode.Options:
                Require(cl.ScriptPath, "a script path");
                Require(cl.ScriptsRoot, "--scripts-root");
                Require(cl.OptionsDir, "--options-dir");
                if (!args.Contains("--data-dir") || cl.Host is not null)
                    throw new UsageException("--options needs --data-dir and takes no control connection");
                break;
            case Mode.Check:
            case Mode.Inspect:
                Require(cl.ScriptPath, "a script path");
                Require(cl.ScriptsRoot, "--scripts-root");
                break;
            case Mode.Compile:
                Require(cl.ScriptPath, "a script path");
                Require(cl.ScriptsRoot, "--scripts-root");
                Require(cl.CacheDir, "--cache-dir");
                break;
            case Mode.Sweep:
                Require(cl.ScriptsRoot, "--sweep <scripts-root>");
                break;
            case Mode.Index:
                Require(cl.ScriptsRoot, "--index <scripts-root>");
                Require(cl.OutDir, "--out <dir>");
                if (cl.ScriptPath is not null)
                    throw new UsageException("--index reads a whole scripts root; it takes no script path");
                break;
        }
        return cl;
    }

    private static void Require(string? value, string what)
    {
        if (string.IsNullOrWhiteSpace(value))
            throw new UsageException($"missing {what}");
    }

    /// <summary>
    /// Where to reach BeastQuest when neither --fd nor --socket was given: the inherited descriptor BeastQuest
    /// names in BEASTQUEST_CONTROL_FD. There is no fallback to the control socket path, because a run over
    /// the path is an agent (developer mode) and must be asked for by name.
    /// </summary>
    public static HostEndpoint DefaultEndpoint()
    {
        string? fd = Environment.GetEnvironmentVariable("BEASTQUEST_CONTROL_FD");
        if (!string.IsNullOrEmpty(fd))
            return ParseFd(fd, "BEASTQUEST_CONTROL_FD");
        throw new UsageException("no connection to BeastQuest: it launches the runner with --fd (or BEASTQUEST_CONTROL_FD); for a developer run over the control socket, pass --socket <path>");
    }

    /// <summary>An inherited descriptor number: 3 or more (0 to 2 are the standard streams).</summary>
    public static HostEndpoint ParseFd(string text, string what)
    {
        if (!int.TryParse(text, NumberStyles.None, CultureInfo.InvariantCulture, out int fd) || fd < 3)
            throw new UsageException($"{what} must be a descriptor number of 3 or more (got \"{text}\")");
        return new HostEndpoint.InheritedFd(fd);
    }
}

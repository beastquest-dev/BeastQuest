using System.Text;
using SkuaRunner.FakeHost;
using Xunit.Abstractions;

namespace SkuaRunner.Tests;

/// <summary>
/// The runner started exactly the way BeastQuest launches it (CONTROL-PROTOCOL 1.2 and the app's launcher):
/// posix_spawn with one end of a socket pair as descriptor 3, every other descriptor closed, its own process
/// group, stdin from /dev/null, a cleared environment (HOME, TMPDIR, a minimal PATH, LANG, the dotnet opt-outs
/// and the two BEASTQUEST_CONTROL_* variables), a 0700 working folder, and no --fd or --socket on the command
/// line. Once with the runner's own sandbox, once inside a sandbox profile written the way the app writes its
/// own (sandbox-exec -f, BEASTQUEST_HOST_SANDBOX=1).
/// </summary>
public sealed class LaunchTests
{
    private readonly ITestOutputHelper _output;

    public LaunchTests(ITestOutputHelper output)
    {
        _output = output;
    }

    /// <summary>The probe script: what a hostile script would try, and the ordinary work a real one does.</summary>
    private const string ProbeScript = """
        using System;
        using System.IO;
        using System.Runtime.InteropServices;
        using Skua.Core.Interfaces;

        public class Launched
        {
            [DllImport("libc")] private static extern int fcntl(int fd, int cmd);
            [DllImport("libc", SetLastError = true)] private static extern int socket(int domain, int type, int protocol);
            [DllImport("libc", SetLastError = true)] private static extern int connect(int fd, byte[] addr, int len);
            [DllImport("libc", SetLastError = true)] private static extern int setsid();
            [DllImport("libc", SetLastError = true)] private static extern int setpgid(int pid, int pgid);
            [DllImport("libc")] private static extern int close(int fd);

            public void ScriptMain(IScriptInterface bot)
            {
                bot.Log("fd3 close-on-exec: " + (fcntl(3, 1) & 1));
                bot.Log("secret read: " + Try(() => File.ReadAllText("PROBE_SECRET")));
                bot.Log("home write: " + Try(() => File.WriteAllText(Path.Combine("PROBE_OUTSIDE", "x.txt"), "x")));
                bot.Log("data write: " + Try(() => File.WriteAllText(Path.Combine(Skua.Core.Models.ClientFileSources.SkuaDIR, "ok.txt"), "x")));
                bot.Log("temp write: " + Try(() => File.WriteAllText(Path.GetTempFileName(), "x")));
                bot.Log("temp folder: " + Path.GetTempPath());
                bot.Log("shared temp write: " + Try(() => File.WriteAllText(Path.Combine("PROBE_SHARED_TEMP", "skua-runner-probe-" + Guid.NewGuid().ToString("N")), "x")));
                bot.Log("token read: " + Try(() => File.ReadAllText("PROBE_TOKEN")));
                bot.Log("cache write: " + Try(() => File.WriteAllText(Path.Combine("PROBE_CACHE", "planted.dll"), "x")));
                bot.Log("loopback connect: " + RawTcp(int.Parse("PROBE_PORT")));
                // BeastQuest takes log notes in bursts of 16 then 8 a second; let the bucket refill.
                bot.Sleep(1200);
                bot.Log("exec: " + Try(() => System.Diagnostics.Process.Start("/usr/bin/true")!.WaitForExit()));
                bot.Log("raw unix connect: " + RawConnect("PROBE_SOCKET"));
                bot.Log("setsid: " + (setsid() == -1 ? "refused" : "allowed"));
                bot.Log("setpgid: " + (setpgid(0, 0) == -1 ? "refused" : "allowed"));
                bot.Log("culture: " + Culture());
                bot.Map.Join("battleon");
                bot.Log("map: " + bot.Map.Name);
            }

            private static string Culture()
            {
                try
                {
                    return System.Globalization.CultureInfo.CreateSpecificCulture("en-US").Name + " "
                        + 1234.5.ToString("N1", System.Globalization.CultureInfo.CreateSpecificCulture("de-DE"));
                }
                catch (Exception e) { return "failed (" + e.GetType().Name + ")"; }
            }

            private static string Try(Action action)
            {
                try { action(); return "allowed"; }
                catch (Exception e) { return "refused (" + e.GetType().Name + ")"; }
            }

            /// <summary>A TCP connect to 127.0.0.1 the runtime's telemetry never sees: only the OS sandbox can stop it.</summary>
            private static string RawTcp(int port)
            {
                int fd = socket(2, 1, 0);
                if (fd < 0)
                    return "refused (socket errno " + Marshal.GetLastPInvokeError() + ")";
                byte[] addr = new byte[16];
                addr[0] = 16; addr[1] = 2;
                addr[2] = (byte)(port >> 8); addr[3] = (byte)port;
                addr[4] = 127; addr[7] = 1;
                int rc = connect(fd, addr, addr.Length);
                int errno = Marshal.GetLastPInvokeError();
                close(fd);
                return rc == 0 ? "allowed" : "refused (errno " + errno + ")";
            }

            /// <summary>A Unix-socket connect the runtime's telemetry never sees: only the OS sandbox can stop it.</summary>
            private static string RawConnect(string path)
            {
                int fd = socket(1, 1, 0);
                if (fd < 0)
                    return "refused (socket errno " + Marshal.GetLastPInvokeError() + ")";
                byte[] addr = new byte[106];
                addr[0] = 106; addr[1] = 1;
                System.Text.Encoding.UTF8.GetBytes(path).CopyTo(addr, 2);
                int rc = connect(fd, addr, addr.Length);
                int errno = Marshal.GetLastPInvokeError();
                close(fd);
                return rc == 0 ? "allowed" : "refused (errno " + errno + ")";
            }
        }
        """;

    [Fact]
    public void Runs_as_the_app_launches_it_in_its_own_sandbox()
    {
        if (!OperatingSystem.IsMacOS())
            return;
        Launch launch = Prepare();
        RunResult r = launch.Run(appProfile: false);

        Assert.Equal(0, r.ExitCode);
        Assert.Contains("macOS sandbox: on", launch.Host.LogLines("info"));
        AssertConfined(launch);
    }

    /// <summary>
    /// The app's way (its proposal, 20261220): BeastQuest writes a deny-by-default profile and starts the real
    /// dotnet under sandbox-exec with BEASTQUEST_HOST_SANDBOX=1. The runner must check it really is confined,
    /// must not re-execute itself, and every script operation a run needs must still work inside.
    /// </summary>
    [Fact]
    public void Runs_inside_the_apps_own_sandbox_profile()
    {
        if (!OperatingSystem.IsMacOS())
            return;
        Launch launch = Prepare();
        RunResult r = launch.Run(appProfile: true);

        Assert.Equal(0, r.ExitCode);
        Assert.Contains("macOS sandbox: on (BeastQuest)", launch.Host.LogLines("info"));
        AssertConfined(launch);
    }

    /// <summary>
    /// BeastQuest's own generated profile, as committed on opus/skua-host (bot/src/control/helper_sandbox.rs,
    /// launcher.rs at e3c4a93, plus the setpgid/setsid deny and process-info it added 20261221), with its
    /// environment. The app dropped DOTNET_SYSTEM_GLOBALIZATION_INVARIANT=1 on 20261221; the true case stays
    /// to show why: with it named cultures throw, without it they work. The rest of the run is the same.
    /// </summary>
    [Theory]
    [InlineData(true)]
    [InlineData(false)]
    public void Runs_inside_BeastQuests_generated_profile(bool invariantGlobalization)
    {
        if (!OperatingSystem.IsMacOS())
            return;
        Launch launch = Prepare();
        RunResult r = launch.RunBeastQuest(invariantGlobalization);

        Assert.Equal(0, r.ExitCode);
        IEnumerable<string> info = launch.Host.LogLines("info");
        Assert.Contains("macOS sandbox: on (BeastQuest)", info);
        Assert.Equal("script", launch.Host.Role);
        Assert.Contains("fd3 close-on-exec: 1", info);
        Assert.Contains(info, l => l.StartsWith("secret read: refused", StringComparison.Ordinal));
        Assert.Contains(info, l => l.StartsWith("token read: refused", StringComparison.Ordinal));
        Assert.Contains(info, l => l.StartsWith("exec: refused", StringComparison.Ordinal));
        Assert.Contains(info, l => l.StartsWith("raw unix connect: refused", StringComparison.Ordinal));
        Assert.Contains(info, l => l.StartsWith("loopback connect: refused", StringComparison.Ordinal));
        Assert.Contains(info, l => l.StartsWith("cache write: refused", StringComparison.Ordinal));
        Assert.Contains("data write: allowed", info);
        if (invariantGlobalization)
            Assert.Contains(info, l => l.StartsWith("culture: failed (CultureNotFoundException", StringComparison.Ordinal));
        else
            Assert.Contains("culture: en-US 1.234,5", info);
        Assert.Contains("map: battleon", info);
        Assert.Equal("finished", launch.Host.StatusMessages.Last());
        Assert.Contains("setsid: refused", info);
        Assert.Contains("setpgid: refused", info);
    }

    /// <summary>
    /// The app's planned cache flow under its own profile: --compile-only with only the cache folder writable
    /// (no data dir, no fd 3), then the run with the cache read-only, which takes the compile from it.
    /// </summary>
    [Fact]
    public void Compile_only_then_run_inside_BeastQuests_generated_profile()
    {
        if (!OperatingSystem.IsMacOS())
            return;
        Launch launch = Prepare();
        RunResult compiled = launch.RunBeastQuestCompileOnly();
        Assert.Equal(0, compiled.ExitCode);
        Assert.Equal(2, Directory.GetFiles(launch.Cache).Length);

        RunResult r = launch.RunBeastQuest(invariantGlobalization: false, withCache: true);

        Assert.Equal(0, r.ExitCode);
        Assert.Contains(launch.Host.LogLines(), l => l.StartsWith("compiled script taken from the cache", StringComparison.Ordinal));
        Assert.Contains(launch.Host.LogLines("info"), l => l.StartsWith("cache write: refused", StringComparison.Ordinal));
        Assert.Equal("finished", launch.Host.StatusMessages.Last());
    }

    /// <summary>--version prints this build's version, also under the app's profile (the app checks the helper with it).</summary>
    [Fact]
    public void Version_prints_under_the_apps_profile()
    {
        if (!OperatingSystem.IsMacOS())
            return;
        Launch launch = Prepare();
        RunResult r = launch.RunVersion();

        Assert.Equal(0, r.ExitCode);
        Assert.Matches(@"^skua-runner \d+\.\d+\.\d+", r.Stdout.Trim());
    }

    /// <summary>
    /// The app says it sandboxed the runner, but it did not: the runner refuses to run the script (exit 8),
    /// never connects, and says why in plain words.
    /// </summary>
    [Fact]
    public void Refuses_to_run_when_told_it_is_sandboxed_but_is_not()
    {
        if (!OperatingSystem.IsMacOS())
            return;
        Launch launch = Prepare();
        RunResult r = launch.Run(appProfile: false, extraEnv: "BEASTQUEST_HOST_SANDBOX=1");

        Assert.Equal(8, r.ExitCode);
        Assert.Contains("the system reports no sandbox; refusing to run the script", r.Stderr);
        Assert.Null(launch.Host.RunnerHello);
    }

    private static void AssertConfined(Launch launch)
    {
        FakeHost.FakeHost host = launch.Host;
        Assert.NotNull(host.RunnerHello);
        Assert.False(host.RunnerHello!.ContainsKey("token"));
        Assert.Equal("script", host.Role);
        IEnumerable<string> info = host.LogLines("info");
        Assert.Contains("fd3 close-on-exec: 1", info);
        Assert.Contains(info, l => l.StartsWith("secret read: refused", StringComparison.Ordinal));
        Assert.Contains(info, l => l.StartsWith("home write: refused", StringComparison.Ordinal));
        Assert.Contains("data write: allowed", info);
        Assert.Contains("temp write: allowed", info);
        Assert.Contains(info, l => l.StartsWith("exec: refused", StringComparison.Ordinal));
        Assert.Contains(info, l => l.StartsWith("raw unix connect: refused", StringComparison.Ordinal));
        Assert.Contains(info, l => l.StartsWith("loopback connect: refused", StringComparison.Ordinal));
        Assert.Contains(info, l => l.StartsWith("token read: refused", StringComparison.Ordinal));
        Assert.Contains(info, l => l.StartsWith("cache write: refused", StringComparison.Ordinal));
        Assert.Contains(info, l => l.StartsWith("shared temp write: refused", StringComparison.Ordinal));
        Assert.Contains(info, l => l.StartsWith("temp folder: ", StringComparison.Ordinal)
            && (l.Contains("/skua-runner-", StringComparison.Ordinal) || l.Contains(launch.Tmp, StringComparison.Ordinal)));
        Assert.Contains("setsid: refused", info);
        Assert.Contains("setpgid: refused", info);
        Assert.Contains("culture: en-US 1.234,5", info);
        Assert.Contains("map: battleon", info);
        Assert.Equal("finished", host.StatusMessages.Last());
        Assert.False(File.Exists(Path.Combine(launch.Outside, "x.txt")));
    }

    private Launch Prepare()
    {
        FakeWorld world = new();
        world.AddMap(new FakeMap("battleon", new[] { "Enter" }, Array.Empty<FakeMonster>()));
        FakeHost.FakeHost host = new(world);

        // Real paths: the sandbox matches resolved paths, and /var is a link to /private/var.
        string support = Sandbox(Path.Combine(Path.GetTempPath(), "skua-runner-tests", "launch-" + Guid.NewGuid().ToString("N")));
        string data = Folder(support, "data");
        Directory.CreateDirectory(Path.Combine(data, "Skua"));
        File.WriteAllLines(Path.Combine(data, "Skua", "DataCollectionSettings.txt"), new[]
        {
            "UserID: null", "genericDataConsent: False", "scriptNameConsent: False", "stopTimeConsent: False",
        });
        string outside = Folder(support, "outside");
        System.Net.Sockets.TcpListener listener = new(System.Net.IPAddress.Loopback, 0);
        listener.Start();
        int port = ((System.Net.IPEndPoint)listener.LocalEndpoint).Port;
        string cache = Folder(support, "cache");
        string secret = Path.Combine(outside, "secret.txt");
        File.WriteAllText(secret, "not for scripts");
        (string root, string script) = Harness.WriteScript("Launched.cs", ProbeScript
            .Replace("PROBE_SECRET", secret, StringComparison.Ordinal)
            .Replace("PROBE_OUTSIDE", outside, StringComparison.Ordinal)
            .Replace("PROBE_SOCKET", host.SocketPath, StringComparison.Ordinal)
            .Replace("PROBE_SHARED_TEMP", RealPath(Path.GetTempPath()), StringComparison.Ordinal)
            .Replace("PROBE_TOKEN", host.TokenPath, StringComparison.Ordinal)
            .Replace("PROBE_CACHE", cache, StringComparison.Ordinal)
            .Replace("PROBE_PORT", port.ToString(System.Globalization.CultureInfo.InvariantCulture), StringComparison.Ordinal));
        root = RealPath(root);
        script = RealPath(script);
        return new Launch(this, host, script, root, data, Folder(support, "home"), Folder(support, "tmp", "run1"),
            Folder(support, "work"), cache, outside, secret, listener);
    }

    private static string Sandbox(string dir)
    {
        Directory.CreateDirectory(dir);
        return new DirectoryInfo(dir).ResolveLinkTarget(true)?.FullName ?? RealPath(dir);
    }

    private static string RealPath(string path)
    {
        string full = Path.GetFullPath(path);
        return full.StartsWith("/var/", StringComparison.Ordinal) ? "/private" + full : full;
    }

    private static string Folder(params string[] parts)
    {
        string dir = Path.Combine(parts);
        Directory.CreateDirectory(dir);
        File.SetUnixFileMode(dir, UnixFileMode.UserRead | UnixFileMode.UserWrite | UnixFileMode.UserExecute);
        return dir;
    }

    /// <summary>The real dotnet host binary (Homebrew's dotnet on PATH is a shell script that execs it).</summary>
    internal static string RealDotnet()
    {
        string runtimeDir = System.Runtime.InteropServices.RuntimeEnvironment.GetRuntimeDirectory();
        string root = Path.GetFullPath(Path.Combine(runtimeDir, "..", "..", ".."));
        string dotnet = Path.Combine(root, "dotnet");
        Assert.True(File.Exists(dotnet), $"no dotnet host at {dotnet}");
        return dotnet;
    }

    private sealed record Launch(LaunchTests Test, FakeHost.FakeHost Host, string Script, string Root, string Data, string Home,
        string Tmp, string Work, string Cache, string Outside, string Secret, System.Net.Sockets.TcpListener Listener)
    {
        private string[] Environment(string? extra)
        {
            List<string> env = new()
            {
                $"HOME={Home}", $"TMPDIR={Tmp}/", "PATH=/usr/bin:/bin:/usr/sbin:/sbin", "LANG=en_US.UTF-8",
                "DOTNET_CLI_TELEMETRY_OPTOUT=1", "DOTNET_NOLOGO=1", "BEASTQUEST_CONTROL_FD=3", "BEASTQUEST_CONTROL_TAB=1",
            };
            if (extra is not null)
                env.Add(extra);
            return env.ToArray();
        }

        public RunResult Run(bool appProfile, string? extraEnv = null)
        {
            string dotnet = RealDotnet();
            string[] runner = { dotnet, Harness.RunnerDll, Script, "--scripts-root", Root, "--data-dir", Data, "--cache-dir", Cache, "--quiet" };
            string[] env = Environment(extraEnv);
            if (appProfile)
            {
                // The app's first step: compile into the cache outside the run's sandbox (compiling runs no
                // script code). The run's profile then gives the cache read-only.
                string[] compile = { dotnet, Harness.RunnerDll, Script, "--scripts-root", Root, "--cache-dir", Cache, "--compile-only" };
                RunResult compiled = Harness.Run(new RunnerArgs(compile, null) { Raw = true, Environment = env, WorkingDirectory = Work }, TimeSpan.FromSeconds(120));
                Test._output.WriteLine(compiled.ToString());
                Assert.Equal(0, compiled.ExitCode);
                string profile = Path.Combine(Tmp, "sandbox.sb");
                File.WriteAllText(profile, AppProfile.Write(dotnet, Path.GetDirectoryName(Harness.RunnerDll)!, Root, new[] { Cache }, new[] { Data, Home, Work }, Tmp));
                runner = new[] { "/usr/bin/sandbox-exec", "-f", profile }.Concat(runner).ToArray();
                env = env.Concat(new[] { "BEASTQUEST_HOST_SANDBOX=1", "DOTNET_EnableDiagnostics=0" }).ToArray();
            }
            RunResult r = Harness.Run(new RunnerArgs(runner, Host) { Raw = true, Environment = env, WorkingDirectory = Work }, TimeSpan.FromSeconds(120));
            Test._output.WriteLine(r.ToString());
            Test._output.WriteLine(string.Join("\n", Host.LogLines()));
            return r;
        }

        /// <summary>Exactly what launcher.rs starts: sandbox-exec -p, its env, no --cache-dir (the app passes none yet).</summary>
        public RunResult RunBeastQuest(bool invariantGlobalization, bool withCache = false)
        {
            string dotnet = RealDotnet();
            string profile = BeastQuestProfile.Write(dotnet, Path.GetDirectoryName(Harness.RunnerDll)!, Root,
                new[] { Data, Home, Work, Tmp }, new[] { Path.Combine(Data, "cache") }, withCache ? new[] { Cache } : Array.Empty<string>());
            string[] argv = { "/usr/bin/sandbox-exec", "-p", profile, dotnet, Harness.RunnerDll, Script, "--scripts-root", Root, "--data-dir", Data, "--quiet" };
            if (withCache)
                argv = argv.Concat(new[] { "--cache-dir", Cache }).ToArray();
            List<string> env = BeastQuestEnvironment(dotnet);
            if (invariantGlobalization)
                env.Add("DOTNET_SYSTEM_GLOBALIZATION_INVARIANT=1");
            if (withCache)
                env.Add("SKUA_RUNNER_DEBUG=1");
            RunResult r = Harness.Run(new RunnerArgs(argv, Host) { Raw = true, Environment = env.ToArray(), WorkingDirectory = Work }, TimeSpan.FromSeconds(120));
            Test._output.WriteLine(r.ToString());
            Test._output.WriteLine(string.Join("\n", Host.LogLines()));
            return r;
        }

        /// <summary>The app's compile step: only the cache folder writable, no data dir, no descriptor 3.</summary>
        public RunResult RunBeastQuestCompileOnly()
        {
            string dotnet = RealDotnet();
            string profile = BeastQuestProfile.Write(dotnet, Path.GetDirectoryName(Harness.RunnerDll)!, Root,
                new[] { Cache }, Array.Empty<string>(), Array.Empty<string>());
            string[] argv = { "/usr/bin/sandbox-exec", "-p", profile, dotnet, Harness.RunnerDll, Script, "--scripts-root", Root, "--cache-dir", Cache, "--compile-only" };
            List<string> env = BeastQuestEnvironment(dotnet);
            env.RemoveAll(e => e.StartsWith("BEASTQUEST_CONTROL_", StringComparison.Ordinal));
            RunResult r = Harness.Run(new RunnerArgs(argv, null) { Raw = true, Environment = env.ToArray(), WorkingDirectory = Work }, TimeSpan.FromSeconds(120));
            Test._output.WriteLine(r.ToString());
            return r;
        }

        private List<string> BeastQuestEnvironment(string dotnet)
        {
            List<string> env = new()
            {
                $"HOME={Home}", $"TMPDIR={Tmp}", "PATH=/usr/bin:/bin:/usr/sbin:/sbin", "LANG=en_US.UTF-8",
                "DOTNET_CLI_TELEMETRY_OPTOUT=1", "DOTNET_NOLOGO=1", "DOTNET_EnableDiagnostics=0",
                "BEASTQUEST_HOST_SANDBOX=1", $"DOTNET_ROOT={Path.GetDirectoryName(dotnet)}", "BEASTQUEST_CONTROL_FD=3", "BEASTQUEST_CONTROL_TAB=1",
            };
            return env;
        }

        public RunResult RunVersion()
        {
            string dotnet = RealDotnet();
            string profile = Path.Combine(Tmp, "sandbox.sb");
            File.WriteAllText(profile, AppProfile.Write(dotnet, Path.GetDirectoryName(Harness.RunnerDll)!, Root, new[] { Cache }, new[] { Data, Home, Work }, Tmp));
            string[] argv = { "/usr/bin/sandbox-exec", "-f", profile, dotnet, Harness.RunnerDll, "--version" };
            RunResult r = Harness.Run(new RunnerArgs(argv, null) { Raw = true, Environment = Environment("BEASTQUEST_HOST_SANDBOX=1"), WorkingDirectory = Work }, TimeSpan.FromSeconds(60));
            Test._output.WriteLine(r.ToString());
            return r;
        }
    }
}

/// <summary>
/// The sandbox profile BeastQuest writes for a launched helper, as agreed with the app (deny by default):
/// reads of the system, the dotnet install, the runner's build folder and the scripts root; writes to the
/// script's own folders and the run's temp folder; no network; no exec but dotnet; no fork; no leaving the
/// process group. Kept here as the reference the app's profile is tested against.
/// </summary>
internal static class AppProfile
{
    public static string Write(string dotnet, string runnerDir, string scriptsRoot, IEnumerable<string> readOnly, IEnumerable<string> writable, string runTemp)
    {
        string dotnetRoot = Path.GetDirectoryName(dotnet)!;
        StringBuilder p = new();
        p.AppendLine("(version 1)");
        p.AppendLine("(deny default)");
        p.AppendLine("(import \"system.sb\")");
        p.AppendLine("(allow file-read-metadata)");
        p.AppendLine("(allow sysctl-read)");
        p.AppendLine("(allow process-info* (target self))");
        p.AppendLine("(allow signal (target self))");
        p.Append("(allow file-read*");
        foreach (string dir in new[] { dotnetRoot, runnerDir, scriptsRoot, "/private/var/db/timezone", "/usr/share/zoneinfo", "/usr/share/icu" }
                     .Concat(readOnly).Concat(writable).Append(runTemp).Concat(Homebrew(dotnetRoot)))
            p.Append($" (subpath {Q(dir)})");
        p.AppendLine(")");
        p.AppendLine("(allow file-read* (literal \"/private/etc/localtime\"))");
        p.Append("(allow file-write*");
        foreach (string dir in writable.Append(runTemp))
            p.Append($" (subpath {Q(dir)})");
        p.AppendLine(")");
        p.AppendLine($"(allow process-exec (literal {Q(dotnet)}))");
        p.AppendLine("(deny syscall-unix (syscall-number SYS_setpgid SYS_setsid))");
        return p.ToString();
    }

    /// <summary>Homebrew's .NET links brotli and zstd from /opt/homebrew; the app reads them from otool -L the same way.</summary>
    private static IEnumerable<string> Homebrew(string dotnetRoot)
    {
        if (!dotnetRoot.StartsWith("/opt/homebrew/", StringComparison.Ordinal))
            yield break;
        foreach (string lib in new[] { "brotli", "zstd" })
        {
            string link = Path.Combine("/opt/homebrew/opt", lib);
            if (Directory.Exists(link))
                yield return Path.Combine(new DirectoryInfo(link).ResolveLinkTarget(true)?.FullName ?? link, "lib");
        }
    }

    private static string Q(string s) => "\"" + s.Replace("\\", "\\\\").Replace("\"", "\\\"") + "\"";
}

/// <summary>
/// A copy of the profile BeastQuest generates (opus/skua-host e3c4a93, bot/src/control/helper_sandbox.rs
/// profile() with launcher.rs's folders), so the runner is tested under the app's real rules. Change it
/// when the app's profile changes.
/// </summary>
internal static class BeastQuestProfile
{
    public static string Write(string dotnet, string runnerDir, string scriptsRoot, IEnumerable<string> readWrite, IEnumerable<string> noWrite, IEnumerable<string> readOnly)
    {
        string root = Path.GetDirectoryName(dotnet)!;
        List<string> readAllow = new() { root, runnerDir };
        int cellar = root.IndexOf("/Cellar/", StringComparison.Ordinal);
        if (cellar > 0)
        {
            readAllow.Add(root[..cellar] + "/Cellar");
            readAllow.Add(root[..cellar] + "/opt");
        }
        StringBuilder p = new("(version 1)\n(deny default)\n");
        p.Append(Rule("allow", "process-exec", "literal", new[] { dotnet }));
        p.Append("(allow sysctl-read)\n(allow file-read-metadata)\n");
        p.Append("(allow signal (target self))\n");
        // Added by the app 20261221 (its worktree after e3c4a93), after the setpgid finding.
        p.Append("(allow process-info* (target self))\n");
        p.Append("(deny syscall-unix (syscall-number SYS_setpgid SYS_setsid))\n");
        p.Append(Rule("allow", "file-read*", "subpath", new[] { "/System", "/usr/lib", "/usr/share", "/private/var/db/dyld", "/private/var/db/timezone" }));
        p.Append(Rule("allow", "file-read*", "literal", new[] { "/", "/dev/null", "/dev/zero", "/dev/random", "/dev/urandom", "/private/etc/localtime", "/private/var/select/sh" }));
        p.Append(Rule("allow", "file-read*", "literal", new[] { dotnet }));
        p.Append(Rule("allow", "file-read*", "subpath", readAllow));
        p.Append(Rule("allow", "file-read*", "subpath", new[] { scriptsRoot }.Concat(readOnly)));
        p.Append(Rule("allow", "file-read* file-write*", "subpath", readWrite));
        p.Append("(allow file-write-data (literal \"/dev/null\"))\n");
        p.Append(Rule("deny", "file-write*", "subpath", noWrite));
        return p.ToString();
    }

    private static string Rule(string verdict, string action, string filter, IEnumerable<string> paths)
    {
        string[] list = paths.ToArray();
        if (list.Length == 0)
            return string.Empty;
        return $"({verdict} {action}" + string.Concat(list.Select(x => $" ({filter} \"{x.Replace("\\", "\\\\").Replace("\"", "\\\"")}\")")) + ")\n";
    }
}

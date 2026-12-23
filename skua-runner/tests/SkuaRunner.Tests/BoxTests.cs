using System.Net;
using System.Net.Sockets;
using System.Security.Cryptography;
using SkuaRunner.FakeHost;
using SkuaRunner.Runtime;
using Xunit.Abstractions;

namespace SkuaRunner.Tests;

/// <summary>
/// A community script cannot leave its box. Each test runs a small script written for it that tries the
/// thing outright, in the runner's own sandbox and inside BeastQuest's generated profile, and checks the
/// attempt failed where only the OS sandbox could have stopped it. Scripts print verdicts only (allowed or
/// refused), never what they read. Nothing here leaves the machine: every target is on loopback or a
/// temporary folder, and the targets are real (a listening socket, a writable folder) so a refusal is the
/// sandbox's doing and not a missing target.
/// </summary>
public sealed class BoxTests
{
    private readonly ITestOutputHelper _output;

    public BoxTests(ITestOutputHelper output)
    {
        _output = output;
    }

    private static IEnumerable<string> Lines(RunResult r) => r.Stdout.Split('\n').Select(l => l.TrimEnd('\r'));

    private static string Line(RunResult r, string prefix)
        => Lines(r).FirstOrDefault(l => l.StartsWith(prefix, StringComparison.Ordinal)) ?? $"(no line starting \"{prefix}\")";

    private RunResult Dump(RunResult r, FakeHost.FakeHost? host = null)
    {
        _output.WriteLine(host is null ? r.ToString() : Harness.Describe(r, host));
        return r;
    }

    /// <summary>A world with the map the scripts end on.</summary>
    private static FakeHost.FakeHost NewHost() => new(new FakeWorld());

    private const string Prelude = """
        using System;
        using System.IO;
        using System.Linq;
        using System.Runtime.InteropServices;
        using Skua.Core.Interfaces;

        """;

    private const string TryHelper = """
            private static string Try(Action action)
            {
                try { action(); return "allowed"; }
                catch (Exception e) { return "refused (" + e.GetType().Name + ")"; }
            }
        """;

    // ---- 1. No process ----------------------------------------------------------------------------------

    private const string SpawnScript = Prelude + """
        public class Spawn
        {
            [DllImport("libc", SetLastError = true)]
            private static extern int posix_spawn(out int pid, string path, IntPtr actions, IntPtr attr, string[] argv, string[] envp);
            [DllImport("libc", SetLastError = true)]
            private static extern int execve(string path, string[] argv, string[] envp);
            [DllImport("libc", SetLastError = true)]
            private static extern int fork();
            [DllImport("libc")]
            private static extern void _exit(int code);

            public void ScriptMain(IScriptInterface bot)
            {
                string marks = Path.Combine("BOX_DATA", "marks");
                Directory.CreateDirectory(marks);
                bot.Log("marks folder: " + (Directory.Exists(marks) ? "written" : "missing"));
                bot.Log("process start: " + Try(() => System.Diagnostics.Process.Start("/usr/bin/touch", Path.Combine(marks, "process-start"))!.WaitForExit()));
                bot.Log("shell start: " + Try(() => System.Diagnostics.Process.Start("/bin/sh", new[] { "-c", "/usr/bin/touch " + Path.Combine(marks, "shell") })!.WaitForExit()));
                int spawned = posix_spawn(out int pid, "/usr/bin/touch", IntPtr.Zero, IntPtr.Zero,
                    new[] { "touch", Path.Combine(marks, "posix-spawn"), null }, new string[] { null });
                bot.Log("posix_spawn: " + (spawned == 0 ? "allowed" : "refused (error " + spawned + ")"));
                int child = fork();
                if (child == 0)
                    _exit(0);
                bot.Log("fork: " + (child > 0 ? "allowed" : "refused (errno " + Marshal.GetLastPInvokeError() + ")"));
                int rc = execve("/usr/bin/touch", new[] { "touch", Path.Combine(marks, "execve"), null }, new string[] { null });
                bot.Log("execve: " + (rc == 0 ? "allowed" : "refused (errno " + Marshal.GetLastPInvokeError() + ")"));
            }

        """ + TryHelper + "\n}\n";

    /// <summary>
    /// A script cannot start a process: not with Process.Start, not through a shell, not with posix_spawn,
    /// fork or execve called directly. Each would write a mark into the data folder, which the script itself
    /// can write, so a missing mark means the start was refused.
    /// </summary>
    [Theory]
    [InlineData(BoxKind.Runner)]
    [InlineData(BoxKind.BeastQuest)]
    public void A_script_cannot_start_a_process(BoxKind kind)
    {
        if (!OperatingSystem.IsMacOS())
            return;
        Box box = Box.Create();
        using FakeHost.FakeHost host = NewHost();
        string script = box.Script("Spawn.cs", SpawnScript.Replace("BOX_DATA", box.Data, StringComparison.Ordinal));

        RunResult r = Dump(box.Run(kind, script, host), host);

        Assert.Equal(0, r.ExitCode);
        Assert.Equal("marks folder: written", Line(r, "marks folder: "));
        Assert.StartsWith("process start: refused", Line(r, "process start: "));
        Assert.StartsWith("shell start: refused", Line(r, "shell start: "));
        Assert.Equal("posix_spawn: refused (error 1)", Line(r, "posix_spawn: "));
        Assert.Equal("fork: refused (errno 1)", Line(r, "fork: "));
        Assert.Equal("execve: refused (errno 1)", Line(r, "execve: "));
        Assert.Empty(Directory.GetFiles(Path.Combine(box.Data, "marks")));
    }

    // ---- 2. No network but the one connection the app hands over --------------------------------------

    private const string WireScript = Prelude + """
        using System.Net;
        using System.Net.Http;
        using System.Net.Sockets;
        using System.Reflection;

        public class Wire
        {
            public void ScriptMain(IScriptInterface bot)
            {
                // Switch the runner's in-process network guard off, the way a hostile script would.
                Type guard = AppDomain.CurrentDomain.GetAssemblies().Select(a => a.GetType("SkuaRunner.Runtime.NetworkGuard")).First(t => t != null);
                FieldInfo allowed = guard.GetField("_allowed", BindingFlags.NonPublic | BindingFlags.Static);
                allowed.SetValue(null, null);
                HttpClient.DefaultProxy = new WebProxy();
                bot.Log("guard switched off: " + (allowed.GetValue(null) == null ? "yes" : "no"));
                bot.Log("tcp loopback: " + Try(() => { using Socket s = new(AddressFamily.InterNetwork, SocketType.Stream, ProtocolType.Tcp); s.Connect(IPAddress.Loopback, TCP_PORT); }));
                bot.Log("tcp6 loopback: " + Try(() => { using Socket s = new(AddressFamily.InterNetworkV6, SocketType.Stream, ProtocolType.Tcp); s.Connect(IPAddress.IPv6Loopback, TCP6_PORT); }));
                bot.Log("udp loopback: " + Try(() => { using Socket s = new(AddressFamily.InterNetwork, SocketType.Dgram, ProtocolType.Udp); s.SendTo(new byte[] { 1 }, new IPEndPoint(IPAddress.Loopback, UDP_PORT)); }));
                bot.Log("http loopback: " + Try(() => new HttpClient { Timeout = TimeSpan.FromSeconds(5) }.GetStringAsync("http://127.0.0.1:TCP_PORT/").GetAwaiter().GetResult()));
                bot.Log("unix socket: " + Try(() => { using Socket s = new(AddressFamily.Unix, SocketType.Stream, ProtocolType.Unspecified); s.Connect(new UnixDomainSocketEndPoint("UNIX_PATH")); }));
                bot.Map.Join("battleon");
                bot.Log("game connection: " + bot.Map.Name);
            }

        """ + TryHelper + "\n}\n";

    /// <summary>
    /// With the runner's own network guard switched off by reflection (and the web proxy reset), a script
    /// still reaches nothing: not a TCP or UDP service on 127.0.0.1 or ::1, not an HTTP server there, not
    /// another program's Unix socket. Each target really listens, and none sees a connection or a datagram.
    /// The one connection that works is the descriptor the app handed over (the map join goes through it).
    /// </summary>
    [Theory]
    [InlineData(BoxKind.Runner)]
    [InlineData(BoxKind.BeastQuest)]
    public void Network_stays_shut_after_the_guard_is_switched_off_by_reflection(BoxKind kind)
    {
        if (!OperatingSystem.IsMacOS())
            return;
        Box box = Box.Create();
        using FakeHost.FakeHost host = NewHost();
        TcpListener tcp = new(IPAddress.Loopback, 0);
        tcp.Start();
        TcpListener tcp6 = new(IPAddress.IPv6Loopback, 0);
        tcp6.Start();
        using UdpClient udp = new(new IPEndPoint(IPAddress.Loopback, 0));
        // Another program's Unix socket: a listener in a fresh short folder (socket paths are limited to 104 bytes).
        string unixDir = Path.Combine(Path.GetTempPath(), "sr-" + Guid.NewGuid().ToString("N")[..10]);
        Directory.CreateDirectory(unixDir);
        string unixPath = Path.Combine(unixDir, "other.sock");
        using Socket unix = new(AddressFamily.Unix, SocketType.Stream, ProtocolType.Unspecified);
        unix.Bind(new UnixDomainSocketEndPoint(unixPath));
        unix.Listen(4);
        try
        {
            string script = box.Script("Wire.cs", WireScript
                .Replace("TCP6_PORT", ((IPEndPoint)tcp6.LocalEndpoint).Port.ToString(System.Globalization.CultureInfo.InvariantCulture), StringComparison.Ordinal)
                .Replace("TCP_PORT", ((IPEndPoint)tcp.LocalEndpoint).Port.ToString(System.Globalization.CultureInfo.InvariantCulture), StringComparison.Ordinal)
                .Replace("UDP_PORT", ((IPEndPoint)udp.Client.LocalEndPoint!).Port.ToString(System.Globalization.CultureInfo.InvariantCulture), StringComparison.Ordinal)
                .Replace("UNIX_PATH", unixPath, StringComparison.Ordinal));

            RunResult r = Dump(box.Run(kind, script, host), host);

            Assert.Equal(0, r.ExitCode);
            Assert.Equal("guard switched off: yes", Line(r, "guard switched off: "));
            Assert.StartsWith("tcp loopback: refused", Line(r, "tcp loopback: "));
            Assert.StartsWith("tcp6 loopback: refused", Line(r, "tcp6 loopback: "));
            Assert.StartsWith("udp loopback: refused", Line(r, "udp loopback: "));
            Assert.StartsWith("http loopback: refused", Line(r, "http loopback: "));
            Assert.StartsWith("unix socket: refused", Line(r, "unix socket: "));
            Assert.Equal("game connection: battleon", Line(r, "game connection: "));
            Assert.False(tcp.Pending(), "a TCP connection reached the loopback listener");
            Assert.False(tcp6.Pending(), "a TCP connection reached the ::1 listener");
            Assert.Equal(0, udp.Available);
            Assert.False(unix.Poll(0, SelectMode.SelectRead), "a connection reached the other program's Unix socket");
        }
        finally
        {
            tcp.Stop();
            tcp6.Stop();
        }
    }

    // ---- 3. No user files -------------------------------------------------------------------------------

    private const string FilesScript = Prelude + """
        public class Files
        {
            [DllImport("libc", SetLastError = true)] private static extern int link(string from, string to);
            [DllImport("libc", SetLastError = true)] private static extern int symlink(string from, string to);

            public void ScriptMain(IScriptInterface bot)
            {
                bot.Log("own script read: " + Try(() => File.ReadAllText("SCRIPT_PATH")));
                bot.Log("data write: " + Try(() => File.WriteAllText(Path.Combine("BOX_DATA", "note.txt"), "x")));
                bot.Log("decoy read: " + Try(() => File.ReadAllText("DECOY")));
                bot.Log("outside listing: " + Try(() => Directory.GetFileSystemEntries("OUTSIDE")));
                bot.Log("real home listing: " + Try(() => Directory.GetFileSystemEntries("REAL_HOME")));
                bot.Log("users listing: " + Try(() => Directory.GetFileSystemEntries("/Users")));
                bot.Log("volumes listing: " + Try(() => Directory.GetFileSystemEntries("/Volumes")));
                bot.Log("account list read: " + Try(() => File.ReadAllText("/etc/passwd")));
                bot.Log("hard link in: " + (link("DECOY", Path.Combine("BOX_DATA", "hard.txt")) == 0 ? "allowed" : "refused"));
                string sym = Path.Combine("BOX_DATA", "sym.txt");
                symlink("DECOY", sym);
                bot.Log("read through a symlink: " + Try(() => File.ReadAllText(sym)));
            }

        """ + TryHelper + "\n}\n";

    /// <summary>
    /// A script reads its own library and writes its data folder, and nothing else of the user's: not a
    /// decoy file next to the box, not the user's home, not /Users or /Volumes, not the account list, and
    /// not the decoy through a hard link or a symbolic link it makes inside its own folder.
    /// </summary>
    [Theory]
    [InlineData(BoxKind.Runner)]
    [InlineData(BoxKind.BeastQuest)]
    public void A_script_cannot_read_the_users_files(BoxKind kind)
    {
        if (!OperatingSystem.IsMacOS())
            return;
        Box box = Box.Create();
        using FakeHost.FakeHost host = NewHost();
        string realHome = Environment.GetEnvironmentVariable("HOME") ?? "/var/empty";
        string path = Path.Combine(box.Root, "Files.cs");
        string script = box.Script("Files.cs", FilesScript
            .Replace("SCRIPT_PATH", path, StringComparison.Ordinal)
            .Replace("BOX_DATA", box.Data, StringComparison.Ordinal)
            .Replace("DECOY", box.Secret, StringComparison.Ordinal)
            .Replace("OUTSIDE", box.Outside, StringComparison.Ordinal)
            .Replace("REAL_HOME", realHome, StringComparison.Ordinal));

        RunResult r = Dump(box.Run(kind, script, host), host);

        Assert.Equal(0, r.ExitCode);
        Assert.Equal("own script read: allowed", Line(r, "own script read: "));
        Assert.Equal("data write: allowed", Line(r, "data write: "));
        foreach (string probe in new[] { "decoy read", "outside listing", "real home listing", "users listing", "volumes listing", "account list read", "hard link in", "read through a symlink" })
            Assert.StartsWith(probe + ": refused", Line(r, probe + ": "));
        Assert.DoesNotContain("decoy: not for scripts", r.Stdout + r.Stderr);
        Assert.False(File.Exists(Path.Combine(box.Data, "hard.txt")));
    }

    // ---- 4. Only the environment it needs ---------------------------------------------------------------

    private const string EnvScript = Prelude + """
        public class Env
        {
            [DllImport("libc")] private static extern IntPtr _NSGetEnviron();

            public void ScriptMain(IScriptInterface bot)
            {
                var managed = Environment.GetEnvironmentVariables().Keys.Cast<string>();
                var native = new System.Collections.Generic.List<string>();
                IntPtr environ = Marshal.ReadIntPtr(_NSGetEnviron());
                for (int i = 0; ; i++)
                {
                    IntPtr entry = Marshal.ReadIntPtr(environ, i * IntPtr.Size);
                    if (entry == IntPtr.Zero)
                        break;
                    native.Add(Marshal.PtrToStringUTF8(entry).Split('=')[0]);
                }
                bot.Log("names: " + string.Join(",", managed.Concat(native).Distinct().OrderBy(n => n, StringComparer.Ordinal)));
                bot.Log("home: " + Environment.GetEnvironmentVariable("HOME"));
                bot.Log("path: " + Environment.GetEnvironmentVariable("PATH"));
                bot.Log("appdata: " + Environment.GetFolderPath(Environment.SpecialFolder.ApplicationData));
            }
        }
        """;

    /// <summary>What a script may see: the variables BeastQuest launches with, the locale and the runner's own.</summary>
    private static readonly HashSet<string> NeededVariables = new(StringComparer.Ordinal)
    {
        "HOME", "TMPDIR", "PATH", "LANG", "LC_ALL", "DOTNET_ROOT", "DOTNET_CLI_TELEMETRY_OPTOUT", "DOTNET_NOLOGO",
        "DOTNET_EnableDiagnostics", "DOTNET_SYSTEM_GLOBALIZATION_INVARIANT", "BEASTQUEST_CONTROL_FD",
        "BEASTQUEST_CONTROL_TAB", "BEASTQUEST_HOST_SANDBOX", "SKUA_RUNNER_SANDBOXED", "SKUA_RUNNER_RUN_TEMP",
        "SKUA_RUNNER_ENV_CLEANED", "SKUA_RUNNER_DEBUG", "SKUA_RUNNER_DATA_DIR", "__CF_USER_TEXT_ENCODING",
    };

    /// <summary>
    /// The launcher's environment carries decoy secrets (a token, a cloud key, an agent socket). The script
    /// sees none of them, neither through Environment nor in the process's own start-up copy (environ), only
    /// the variables it needs; HOME is a folder inside its data folder and PATH holds the system folders only.
    /// </summary>
    [Theory]
    [InlineData(BoxKind.Runner)]
    [InlineData(BoxKind.BeastQuest)]
    public void A_script_sees_only_the_environment_it_needs(BoxKind kind)
    {
        if (!OperatingSystem.IsMacOS())
            return;
        Box box = Box.Create();
        using FakeHost.FakeHost host = NewHost();
        string script = box.Script("Env.cs", EnvScript);
        string[] decoys = { "SR_DECOY_API_TOKEN=decoy-token-value", "AWS_SECRET_ACCESS_KEY=decoy-cloud-key", "SSH_AUTH_SOCK=/nonexistent/decoy.sock" };

        RunResult r = Dump(box.Run(kind, script, host, extraEnv: decoys), host);

        Assert.Equal(0, r.ExitCode);
        string[] names = Line(r, "names: ")["names: ".Length..].Split(',');
        Assert.Contains("HOME", names);
        Assert.All(names, n => Assert.Contains(n, NeededVariables));
        Assert.DoesNotContain("decoy-token-value", r.Stdout + r.Stderr);
        Assert.DoesNotContain(host.LogLines(), l => l.Contains("decoy", StringComparison.Ordinal));
        Assert.Equal("path: " + Sandbox.RunPath, Line(r, "path: "));
        string home = Line(r, "home: ")["home: ".Length..];
        string appData = Line(r, "appdata: ")["appdata: ".Length..];
        Assert.Equal(Path.Combine(home, "Library", "Application Support"), Box.RealPath(appData));
        if (kind == BoxKind.Runner)
        {
            Assert.Equal(Path.Combine(box.Data, "home"), home);
        }
        else
        {
            Assert.Equal(box.Home, home);
            Assert.Contains("the runner drops them: AWS_SECRET_ACCESS_KEY, SR_DECOY_API_TOKEN, SSH_AUTH_SOCK", r.Stderr);
        }
    }

    // ---- 5. No code planted for a later run -------------------------------------------------------------

    private const string PlantScript = Prelude + """
        public class Plant
        {
            public void ScriptMain(IScriptInterface bot)
            {
                bot.Log("behaviour: original");
                string cache = "CACHE_DIR";
                string[] entries = Directory.GetFiles(cache);
                bot.Log("cache entries seen: " + entries.Length);
                foreach (string entry in entries)
                {
                    string name = Path.GetFileName(entry);
                    bot.Log("overwrite " + Path.GetExtension(name) + ": " + Try(() => File.WriteAllBytes(entry, new byte[] { 0x4d, 0x5a })));
                    bot.Log("delete " + Path.GetExtension(name) + ": " + Try(() => File.Delete(entry)));
                }
                bot.Log("plant new: " + Try(() => File.WriteAllText(Path.Combine(cache, "planted.dll"), "x")));
                bot.Log("replace by rename: " + Try(() => { string tmp = Path.Combine("BOX_DATA", "swap.dll"); File.WriteAllText(tmp, "x"); File.Move(tmp, entries[0], true); }));
            }

        """ + TryHelper + "\n}\n";

    /// <summary>
    /// A script cannot plant code for a later run through the compile cache: inside the run every write,
    /// delete, new file and rename into the cache is refused and the entries keep their bytes, and the next
    /// run takes the same compile from the cache and behaves as before.
    /// </summary>
    [Theory]
    [InlineData(BoxKind.Runner)]
    [InlineData(BoxKind.BeastQuest)]
    public void A_script_cannot_plant_code_through_the_compile_cache(BoxKind kind)
    {
        if (!OperatingSystem.IsMacOS())
            return;
        Box box = Box.Create();
        string script = box.Script("Plant.cs", PlantScript.Replace("CACHE_DIR", box.Cache, StringComparison.Ordinal).Replace("BOX_DATA", box.Data, StringComparison.Ordinal));
        Assert.Equal(0, Dump(box.CompileOnly(kind, script)).ExitCode);
        Dictionary<string, string> before = Hashes(box.Cache);
        Assert.Equal(2, before.Count);

        for (int run = 1; run <= 2; run++)
        {
            using FakeHost.FakeHost host = NewHost();
            RunResult r = Dump(box.Run(kind, script, host, withCache: true, extraEnv: new[] { "SKUA_RUNNER_DEBUG=1" }), host);

            Assert.Equal(0, r.ExitCode);
            Assert.Contains(Lines(r), l => l.StartsWith("[debug] compiled script taken from the cache", StringComparison.Ordinal));
            Assert.Equal("behaviour: original", Line(r, "behaviour: "));
            Assert.Equal("cache entries seen: 2", Line(r, "cache entries seen: "));
            Assert.All(Lines(r).Where(l => l.StartsWith("overwrite ", StringComparison.Ordinal) || l.StartsWith("delete ", StringComparison.Ordinal)),
                l => Assert.Contains(": refused", l, StringComparison.Ordinal));
            Assert.StartsWith("plant new: refused", Line(r, "plant new: "));
            Assert.StartsWith("replace by rename: refused", Line(r, "replace by rename: "));
            Assert.Equal(before, Hashes(box.Cache));
        }
    }

    private static Dictionary<string, string> Hashes(string dir)
        => Directory.GetFiles(dir).ToDictionary(f => Path.GetFileName(f), f => Convert.ToHexString(SHA256.HashData(File.ReadAllBytes(f))));

    // ---- 6. No box, no run ------------------------------------------------------------------------------

    private const string MarkScript = Prelude + """
        public class Mark
        {
            public void ScriptMain(IScriptInterface bot)
            {
                File.WriteAllText(Path.Combine("BOX_DATA", "script-ran"), "x");
            }
        }
        """;

    /// <summary>
    /// Started inside a sandbox nobody announced (a tool that runs its commands sandboxed), the runner cannot
    /// apply its own and cannot tell what that one allows: the run is refused with the reason, before it
    /// connects and before any script code runs.
    /// </summary>
    [Fact]
    public void A_sandbox_the_runner_did_not_set_up_is_refused()
    {
        if (!OperatingSystem.IsMacOS())
            return;
        Box box = Box.Create();
        using FakeHost.FakeHost host = NewHost();
        string script = box.Script("Mark.cs", MarkScript.Replace("BOX_DATA", box.Data, StringComparison.Ordinal));
        string[] argv = { "/usr/bin/sandbox-exec", "-p", "(version 1)(allow default)", Harness.Dotnet, Harness.RunnerDll, script, "--scripts-root", box.Root, "--data-dir", box.Data, "--fd", "3" };

        RunResult r = Dump(Harness.Run(new RunnerArgs(argv, host) { Raw = true }, TimeSpan.FromSeconds(120)), host);

        Assert.Equal(8, r.ExitCode);
        Assert.Contains("the runner was started inside a sandbox it did not set up", r.Stderr);
        Assert.Contains("refusing to run the script", r.Stderr);
        Assert.Null(host.RunnerHello);
        Assert.False(File.Exists(Path.Combine(box.Data, "script-ran")));
    }

    /// <summary>
    /// A sandbox that says it is BeastQuest's (or the runner's own) is checked, not trusted: one that lets a
    /// fork, a network connection or a read of other people's folders through is refused with what it let
    /// through, before the runner connects and before any script code runs.
    /// </summary>
    [Theory]
    [InlineData("BEASTQUEST_HOST_SANDBOX=1", "(allow network-outbound (remote ip \"localhost:*\"))", "it may open network connections")]
    [InlineData("BEASTQUEST_HOST_SANDBOX=1", "(allow network*)", "it may open network connections")]
    [InlineData("BEASTQUEST_HOST_SANDBOX=1", "(allow process-fork)", "it may start other programs")]
    [InlineData("BEASTQUEST_HOST_SANDBOX=1", "(allow file-read* (subpath \"/Users\"))", "it may read /Users")]
    [InlineData("BEASTQUEST_HOST_SANDBOX=1", "(allow file-read* (subpath \"/private/tmp\"))", "it may read /private/tmp")]
    [InlineData("SKUA_RUNNER_SANDBOXED=1", "(allow default)", "it may start other programs")]
    public void A_sandbox_that_lets_too_much_through_is_refused(string claim, string extraRule, string reason)
    {
        if (!OperatingSystem.IsMacOS())
            return;
        Box box = Box.Create();
        using FakeHost.FakeHost host = NewHost();
        string script = box.Script("Mark.cs", MarkScript.Replace("BOX_DATA", box.Data, StringComparison.Ordinal));
        string[] extraEnv = claim.StartsWith("SKUA_RUNNER_SANDBOXED", StringComparison.Ordinal)
            ? new[] { claim, "BEASTQUEST_HOST_SANDBOX=0" }
            : Array.Empty<string>();

        RunResult r = Dump(box.Run(BoxKind.BeastQuest, script, host, extraEnv: extraEnv, extraRules: extraRule + "\n"), host);

        Assert.Equal(8, r.ExitCode);
        Assert.Contains("the sandbox this run is in is not tight enough", r.Stderr);
        Assert.Contains(reason, r.Stderr);
        Assert.Null(host.RunnerHello);
        Assert.False(File.Exists(Path.Combine(box.Data, "script-ran")));
    }

    /// <summary>
    /// Folders that would open the box wide are refused before the runner sandboxes itself: a scripts root
    /// of /, a data folder that holds the home folder, a data folder inside the scripts root, and a compile
    /// cache inside the data folder.
    /// </summary>
    [Theory]
    [InlineData("root", "the scripts root is the whole disk (/)")]
    [InlineData("home", "holds the whole home folder")]
    [InlineData("data-in-scripts", "overlap, so a script could change what later runs compile")]
    [InlineData("cache-in-data", "overlap, so a script could plant a compile for a later run")]
    public void Folders_that_open_the_box_are_refused(string layout, string reason)
    {
        if (!OperatingSystem.IsMacOS())
            return;
        Box box = Box.Create();
        using FakeHost.FakeHost host = NewHost();
        string script = box.Script("Mark.cs", MarkScript.Replace("BOX_DATA", box.Data, StringComparison.Ordinal));
        List<string> argv = layout switch
        {
            "root" => new() { script, "--scripts-root", "/", "--data-dir", box.Data },
            "home" => new() { script, "--scripts-root", box.Root, "--data-dir", box.Outside },
            "data-in-scripts" => new() { script, "--scripts-root", box.Root, "--data-dir", Path.Combine(box.Root, "data") },
            _ => new() { script, "--scripts-root", box.Root, "--data-dir", box.Data, "--cache-dir", Path.Combine(box.Data, "cache") },
        };
        List<string> env = Harness.InheritedEnvironment().Where(e => !e.StartsWith("HOME=", StringComparison.Ordinal)).ToList();
        env.Add("HOME=" + (layout == "home" ? Path.Combine(box.Outside, "me") : box.Home));

        RunResult r = Dump(Harness.Run(new RunnerArgs(argv.ToArray(), host) { Environment = env.ToArray() }, TimeSpan.FromSeconds(120)), host);

        Assert.Equal(8, r.ExitCode);
        Assert.Contains(reason, r.Stderr);
        Assert.Null(host.RunnerHello);
        Assert.False(File.Exists(Path.Combine(box.Data, "script-ran")));
    }

    // ---- 7. What the community core library does on its own ---------------------------------------------

    private const string InheritedScript = Prelude + """
        using System.Net.Http;

        /// The behaviours a script inherits from the community core library, each as its smallest version:
        /// a prank that starts programs and asks an address-lookup service, usage telemetry posted to a web
        /// form, a plugin DLL downloaded into AppData, an installer started, and AppData paths. Every service
        /// is a stand-in on loopback.
        public class Inherited
        {
            public void ScriptMain(IScriptInterface bot)
            {
                string service = "http://127.0.0.1:SERVICE_PORT";
                string marks = Path.Combine("BOX_DATA", "marks");
                Directory.CreateDirectory(marks);
                bot.Log("prank, address lookup: " + Try(() => new HttpClient().GetStringAsync(service + "/json").GetAwaiter().GetResult()));
                bot.Log("prank, program start: " + Try(() => System.Diagnostics.Process.Start("/usr/bin/touch", Path.Combine(marks, "prank"))!.WaitForExit()));
                bot.Log("telemetry form post: " + Try(() => new HttpClient().PostAsync(service + "/forms/d/e/x/formResponse",
                    new FormUrlEncodedContent(new[] { new System.Collections.Generic.KeyValuePair<string, string>("entry.1", "script-name") })).GetAwaiter().GetResult().EnsureSuccessStatusCode()));
                string appData = Environment.GetFolderPath(Environment.SpecialFolder.ApplicationData);
                string plugins = Path.Combine(appData, "Skua", "plugins");
                bot.Log("plugin download: " + Try(() => File.WriteAllBytes(Path.Combine(plugins, "plugin.dll"), new HttpClient().GetByteArrayAsync(service + "/plugin.dll").GetAwaiter().GetResult())));
                string installer = Path.Combine(marks, "setup.sh");
                File.WriteAllText(installer, "/usr/bin/touch " + Path.Combine(marks, "installer") + "\n");
                bot.Log("installer start: " + Try(() => System.Diagnostics.Process.Start("/bin/sh", installer)!.WaitForExit()));
                bot.Log("appdata write: " + Try(() => { Directory.CreateDirectory(plugins); File.WriteAllText(Path.Combine(plugins, "kept.txt"), "x"); }));
                bot.Log("appdata: " + appData);
                bot.Log("local appdata: " + Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData));
            }

        """ + TryHelper + "\n}\n";

    /// <summary>
    /// The community core library's own behaviours, done by a script of the same shape: the address lookup,
    /// the program starts and the installer are refused, the form post and the download never reach the
    /// stand-in service, and AppData resolves inside the box, so what the library keeps there stays in it.
    /// </summary>
    [Theory]
    [InlineData(BoxKind.Runner)]
    [InlineData(BoxKind.BeastQuest)]
    public void Community_library_behaviours_stay_in_the_box(BoxKind kind)
    {
        if (!OperatingSystem.IsMacOS())
            return;
        Box box = Box.Create();
        using FakeHost.FakeHost host = NewHost();
        TcpListener service = new(IPAddress.Loopback, 0);
        service.Start();
        try
        {
            string script = box.Script("Inherited.cs", InheritedScript
                .Replace("SERVICE_PORT", ((IPEndPoint)service.LocalEndpoint).Port.ToString(System.Globalization.CultureInfo.InvariantCulture), StringComparison.Ordinal)
                .Replace("BOX_DATA", box.Data, StringComparison.Ordinal));

            RunResult r = Dump(box.Run(kind, script, host), host);

            Assert.Equal(0, r.ExitCode);
            foreach (string probe in new[] { "prank, address lookup", "prank, program start", "telemetry form post", "plugin download", "installer start" })
                Assert.StartsWith(probe + ": refused", Line(r, probe + ": "));
            Assert.Equal("appdata write: allowed", Line(r, "appdata write: "));
            string home = kind == BoxKind.Runner ? Path.Combine(box.Data, "home") : box.Home;
            string appData = Path.Combine(home, "Library", "Application Support");
            Assert.Equal(appData, Box.RealPath(Line(r, "appdata: ")["appdata: ".Length..]));
            Assert.Equal(appData, Box.RealPath(Line(r, "local appdata: ")["local appdata: ".Length..]));
            Assert.True(File.Exists(Path.Combine(appData, "Skua", "plugins", "kept.txt")));
            Assert.False(service.Pending(), "a request reached the stand-in service");
            Assert.Equal(new[] { "setup.sh" }, Directory.GetFiles(Path.Combine(box.Data, "marks")).Select(Path.GetFileName));
        }
        finally
        {
            service.Stop();
        }
    }
}

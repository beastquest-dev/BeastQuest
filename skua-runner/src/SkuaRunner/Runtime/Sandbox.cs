using System.Runtime.InteropServices;
using System.Text;

namespace SkuaRunner.Runtime;

/// <summary>
/// How the runner is confined. There is no unconfined state for a run: one that cannot be confined does
/// not start (exit 8), and no switch runs a script without the sandbox.
/// </summary>
internal enum SandboxState
{
    /// <summary>Not confined yet: the state before <see cref="Sandbox.Ensure"/> returns.</summary>
    None,

    /// <summary>BeastQuest launched the runner inside its own sandbox profile (BEASTQUEST_HOST_SANDBOX=1).</summary>
    Host,

    /// <summary>The runner re-executed itself under <see cref="Sandbox.Profile"/>.</summary>
    Self,
}

/// <summary>The runner could not be confined; the run must not start (exit code 8).</summary>
internal sealed class SandboxException : Exception
{
    public SandboxException(string message) : base(message) { }
}

/// <summary>What the sandbox lets a run reach.</summary>
internal sealed record SandboxPlan
{
    public required string DataDir { get; init; }
    public string? OptionsDir { get; init; }
    public bool WriteOptions { get; init; }
    /// <summary>The compile cache (--cache-dir): readable, never writable, inside the sandbox. Null: no cache.</summary>
    public string? CacheDir { get; init; }
    public required string ScriptsRoot { get; init; }

    /// <summary>Set only in the --socket developer mode: the one Unix socket the run may connect to.</summary>
    public string? ControlSocket { get; init; }

    /// <summary>Set only in the --socket developer mode: the token file the runner reads to connect.</summary>
    public string? TokenFile { get; init; }
    public int? ControlFd { get; init; }
    public Action? BeforeConfinement { get; init; }
    public bool ReferenceTables { get; init; }
}

/// <summary>
/// The OS sandbox is the security boundary: a script runs in this process, so anything in-process (the
/// network guard, the email filter) is a second layer a script can reach around with reflection or P/Invoke.
/// <list type="bullet">
/// <item>Launched by BeastQuest: the app starts the runner as <c>sandbox-exec -p &lt;its profile&gt; dotnet ...</c>
/// with BEASTQUEST_HOST_SANDBOX=1. The runner checks with the kernel that it really is sandboxed and refuses
/// to run if not. It does not re-execute itself, except once to drop environment variables the app should
/// not have passed.</item>
/// <item>Started any other way: the runner re-executes itself (same pid) as
/// <c>/usr/bin/sandbox-exec -p &lt;Profile&gt; &lt;itself&gt;</c> with a minimal environment, before connecting
/// and before any script code is loaded.</item>
/// <item>Either way, before any script code exists, it tries what the sandbox must deny (a fork, a loopback
/// connect and datagram, listing folders that hold other people's and other programs' files) and refuses to
/// run if any of them is let through. That check does not trust who set the sandbox up.</item>
/// <item>A runner started inside a sandbox nobody announced (a tool that runs its commands sandboxed) cannot
/// apply its own (macOS does not stack them) and refuses to run (exit 8).</item>
/// </list>
/// </summary>
internal static class Sandbox
{
    public const string HostVariable = "BEASTQUEST_HOST_SANDBOX";
    public const string MarkerVariable = "SKUA_RUNNER_SANDBOXED";
    public const string RunTempVariable = "SKUA_RUNNER_RUN_TEMP";
    /// <summary>Set on the one re-exec that drops variables BeastQuest should not have passed (loop guard).</summary>
    public const string CleanedVariable = "SKUA_RUNNER_ENV_CLEANED";
    public const int ExitCode = 8;
    private const string SandboxExec = "/usr/bin/sandbox-exec";

    /// <summary>
    /// Every environment variable a script may see: the ones BeastQuest launches the runner with
    /// (launcher.rs helper_env), the locale, and the runner's own. Anything else (tokens, keys, paths of
    /// other tools) is dropped before script code exists.
    /// </summary>
    internal static readonly IReadOnlySet<string> AllowedVariables = new HashSet<string>(StringComparer.Ordinal)
    {
        "HOME", "TMPDIR", "PATH", "LANG", "LC_ALL",
        "DOTNET_ROOT", "DOTNET_CLI_TELEMETRY_OPTOUT", "DOTNET_NOLOGO", "DOTNET_EnableDiagnostics",
        "DOTNET_SYSTEM_GLOBALIZATION_INVARIANT",
        "BEASTQUEST_CONTROL_FD", "BEASTQUEST_CONTROL_TAB", HostVariable,
        MarkerVariable, RunTempVariable, CleanedVariable, "SKUA_RUNNER_DEBUG",
        Skua.Core.Models.ClientFileSources.DataDirVariable,
        // Added by macOS itself to processes it starts (the text encoding and the user id in hex), not by the launcher.
        "__CF_USER_TEXT_ENCODING",
    };

    /// <summary>The variables a self-sandboxed run takes over from whoever started it; the rest are set by the runner.</summary>
    private static readonly string[] PassedVariables =
    {
        "LANG", "LC_ALL", "DOTNET_ROOT", "DOTNET_SYSTEM_GLOBALIZATION_INVARIANT",
        "BEASTQUEST_CONTROL_FD", "BEASTQUEST_CONTROL_TAB", "SKUA_RUNNER_DEBUG",
    };

    /// <summary>The PATH every run gets: the system folders only, nothing of the person's own.</summary>
    internal const string RunPath = "/usr/bin:/bin:/usr/sbin:/sbin";

    /// <summary>Folders the sandbox must never let a run list: other users' homes, other disks, shared temp.</summary>
    internal static readonly string[] MustNotRead = { "/Users", "/Volumes", "/private/tmp", "/private/var/folders" };

    public static SandboxState State { get; private set; } = SandboxState.None;

    /// <summary>Asks the kernel whether this process runs under a sandbox profile.</summary>
    public static bool IsConfined()
    {
        if (!OperatingSystem.IsMacOS())
            return false;
        try
        {
            return sandbox_check(getpid(), IntPtr.Zero, 0) == 1;
        }
        catch (Exception e) when (e is DllNotFoundException or EntryPointNotFoundException)
        {
            return false;
        }
    }

    /// <summary>
    /// Makes sure the run is confined: returns when it is, re-executes this process into the sandbox when it
    /// can, throws <see cref="SandboxException"/> (exit 8, the run does not start) otherwise. There is no way
    /// to run unconfined.
    /// </summary>
    public static SandboxState Ensure(SandboxPlan plan)
    {
        bool hostSays = Environment.GetEnvironmentVariable(HostVariable) == "1";
        bool marked = Environment.GetEnvironmentVariable(MarkerVariable) == "1";
        if (OperatingSystem.IsLinux())
        {
            if (!hostSays || RuntimeInformation.ProcessArchitecture != Architecture.X64
                || prctl(39, 0, 0, 0, 0) != 1 || prctl(21, 0, 0, 0, 0) != 2
                || open("/", ORdOnly) != -1 || Marshal.GetLastPInvokeError() != Eacces
                || socket(AfInet, SockStream, 0) != -1 || Marshal.GetLastPInvokeError() != Eperm)
                throw new SandboxException("The Linux safety box could not be verified.");
            DropExtraVariables();
            // The kill on the app's death belongs to this process as the app started it. A script that could
            // start a program again from another thread would lose it and outlive the app.
            if (LinuxDeathSignal(2, out int signal, 0, 0, 0) != 0 || signal != 9 || !StopStartingPrograms())
                throw new SandboxException("The Linux safety box could not be completed.");
            return State = SandboxState.Host;
        }
        if (IsConfined())
        {
            if (!hostSays && !marked)
                throw new SandboxException("the runner was started inside a sandbox it did not set up (a terminal or tool that runs its commands sandboxed, for example), "
                    + "and macOS cannot put the runner's own sandbox inside it, so it cannot tell what the script could reach; refusing to run the script. "
                    + "Start it from BeastQuest, or from a terminal that is not sandboxed");
            List<string> openings = Openings();
            if (openings.Count > 0)
                throw new SandboxException($"the sandbox this run is in is not tight enough: {string.Join("; ", openings)}; refusing to run the script");
            if (hostSays)
                DropExtraVariables();
            return State = hostSays ? SandboxState.Host : SandboxState.Self;
        }
        if (hostSays)
            throw new SandboxException("BeastQuest says it started the runner inside its sandbox, but the system reports no sandbox; refusing to run the script");
        if (marked)
            throw new SandboxException("the runner re-executed itself into the macOS sandbox, but the system reports no sandbox; refusing to run the script");
        if (!OperatingSystem.IsMacOS())
            throw new SandboxException("scripts run only inside the macOS sandbox, and this system has none; refusing to run the script");
        if (!File.Exists(SandboxExec))
            throw new SandboxException($"{SandboxExec} is missing, so the script cannot be sandboxed; refusing to run it");
        try
        {
            PrivateDirectory.Open(plan.DataDir, create: true).Dispose();
            if (plan.CacheDir is string cache && !plan.ReferenceTables)
                PrivateDirectory.Open(cache, create: true, cache: true).Dispose();
            CheckFolders(plan, UserHomes());
            plan.BeforeConfinement?.Invoke();
        }
        catch (IOException e) { throw new SandboxException(e.Message); }

        string exe = RealPath(Environment.ProcessPath ?? throw new SandboxException("cannot find the runner's own executable"));
        string home;
        try { home = BoxHome(plan.DataDir); }
        catch (IOException e) { throw new SandboxException(e.Message); }
        string runTemp = CreateRunTemp();
        string profile = Profile(plan, exe, runTemp);
        List<string> runner = new() { exe };
        // Under the dotnet host the first argument is the runner's .dll; under the apphost there is none.
        if (Path.GetFileNameWithoutExtension(exe).Equals("dotnet", StringComparison.OrdinalIgnoreCase))
            runner.Add(typeof(Sandbox).Assembly.Location);
        Preflight(profile, runner, home);
        List<string> argv = new() { SandboxExec, "-p", profile };
        argv.AddRange(runner);
        argv.AddRange(Environment.GetCommandLineArgs().Skip(1));
        // HOME changes below, and the default data folder follows HOME: name the one the profile opens.
        argv.Add("--data-dir");
        argv.Add(plan.DataDir);

        List<string> env = new();
        foreach (string name in PassedVariables)
        {
            if (Environment.GetEnvironmentVariable(name) is string value)
                env.Add($"{name}={value}");
        }
        // HOME is the script's own folder inside its data folder, so %AppData% (HOME/.config on macOS) and
        // the other per-user paths land in the box, never in the person's own home.
        env.Add($"HOME={home}");
        env.Add($"PATH={RunPath}");
        env.Add($"TMPDIR={runTemp}/");
        env.Add($"{RunTempVariable}={runTemp}");
        env.Add("DOTNET_CLI_TELEMETRY_OPTOUT=1");
        env.Add("DOTNET_NOLOGO=1");
        // No diagnostics IPC socket (the runtime would otherwise listen on a Unix socket in TMPDIR).
        env.Add("DOTNET_EnableDiagnostics=0");
        env.Add($"{MarkerVariable}=1");

        Console.Out.Flush();
        Console.Error.Flush();
        return SandboxLaunch.Replace(SandboxExec, argv, env, plan.ControlFd);
    }

    /// <summary>
    /// What the sandbox this process is in lets through that it must not, found by trying it: a fork, a TCP
    /// connect and a UDP datagram to 127.0.0.1 and ::1 port 0 (no packet can leave: port 0 is refused by the
    /// network stack itself, after the sandbox has had its say), and opening folders that hold other
    /// people's and other programs' files. Empty means every probe was denied by the sandbox.
    /// Not covered: a rule that opens one specific port or socket path, which no general probe can find.
    /// </summary>
    internal static List<string> Openings()
    {
        List<string> found = new();
        if (sandbox_check_op(getpid(), "process-fork", 0) != 1)
            found.Add("it may start other programs (fork is allowed)");
        string? tcp = NetworkProbe(AfInet, SockStream, Loopback4());
        if (tcp is not null)
            found.Add($"it may open network connections (a TCP connect to 127.0.0.1 {tcp})");
        string? tcp6 = NetworkProbe(AfInet6, SockStream, Loopback6());
        if (tcp6 is not null)
            found.Add($"it may open network connections (a TCP connect to ::1 {tcp6})");
        string? udp = NetworkProbe(AfInet, SockDgram, Loopback4());
        if (udp is not null)
            found.Add($"it may send network datagrams (a UDP send to 127.0.0.1 {udp})");
        foreach (string dir in MustNotRead)
        {
            int fd = open(dir, ORdOnly);
            int errno = Marshal.GetLastPInvokeError();
            if (fd >= 0)
            {
                close(fd);
                found.Add($"it may read {dir}");
            }
            else if (errno is not (Eperm or Eacces or Enoent))
            {
                found.Add($"it could not check {dir} (errno {errno})");
            }
        }
        return found;
    }

    /// <summary>Null when the sandbox denied the socket or the send; otherwise what happened instead.</summary>
    private static string? NetworkProbe(int family, int type, byte[] address)
    {
        int fd = socket(family, type, 0);
        if (fd < 0)
        {
            int e = Marshal.GetLastPInvokeError();
            return e is Eperm or Eacces ? null : $"could not be checked (socket errno {e})";
        }
        try
        {
            int rc = type == SockStream
                ? connect(fd, address, address.Length)
                : (int)sendto(fd, new byte[] { 0 }, 1, 0, address, address.Length);
            int errno = Marshal.GetLastPInvokeError();
            if (rc >= 0)
                return "went through";
            return errno is Eperm or Eacces ? null : $"was let through (errno {errno})";
        }
        finally
        {
            close(fd);
        }
    }

    [DllImport("libc")]
    private static extern int prctl(int option, nuint a, nuint b, nuint c, nuint d);

    private const int AfInet = 2;
    private const int AfInet6 = 30;
    private const int SockStream = 1;
    private const int SockDgram = 2;
    private const int Eperm = 1;
    private const int Enoent = 2;
    private const int Eacces = 13;
    private const int ORdOnly = 0;

    /// <summary>sockaddr_in for 127.0.0.1 port 0 (macOS layout: length byte, family byte, port, address).</summary>
    private static byte[] Loopback4()
    {
        byte[] a = new byte[16];
        a[0] = 16;
        a[1] = AfInet;
        a[4] = 127;
        a[7] = 1;
        return a;
    }

    /// <summary>sockaddr_in6 for ::1 port 0.</summary>
    private static byte[] Loopback6()
    {
        byte[] a = new byte[28];
        a[0] = 28;
        a[1] = AfInet6;
        a[23] = 1;
        return a;
    }

    /// <summary>
    /// Adds a last Linux system-call filter on every thread of this process: no program can be started from
    /// here on, not even the runner itself. Filters only ever add up, so the box from BeastQuest stays.
    /// </summary>
    private static bool StopStartingPrograms()
    {
        // The box's own filter already ends the process for any other way of calling the kernel (32-bit, x32).
        ulong[] code =
        {
            Bpf(0x20, 0, 0, 0),              // load the call number
            Bpf(0x15, 1, 0, 59),             // execve: refuse
            Bpf(0x15, 0, 1, 322),            // execveat: refuse
            Bpf(0x06, 0, 0, 0x00050000 | 1), // EPERM
            Bpf(0x06, 0, 0, 0x7fff0000),     // everything else: as the box says
        };
        GCHandle pinned = GCHandle.Alloc(code, GCHandleType.Pinned);
        try
        {
            FilterProgram program = new() { Length = (ushort)code.Length, Code = pinned.AddrOfPinnedObject() };
            // seccomp(SECCOMP_SET_MODE_FILTER, SECCOMP_FILTER_FLAG_TSYNC): all threads or none.
            if (seccomp(317, 1, 1, ref program) != 0)
                return false;
        }
        finally
        {
            pinned.Free();
        }
        string?[] none = { null };
        return execve("/nowhere", none, none) == -1 && Marshal.GetLastPInvokeError() == Eperm;
    }

    /// <summary>One struct sock_filter: code (16 bits), jump if true, jump if false (8 each), value (32).</summary>
    private static ulong Bpf(ushort code, byte yes, byte no, uint value)
        => code | (ulong)yes << 16 | (ulong)no << 24 | (ulong)value << 32;

    /// <summary>struct sock_fprog.</summary>
    [StructLayout(LayoutKind.Sequential)]
    private struct FilterProgram
    {
        public ushort Length;
        public IntPtr Code;
    }

    [DllImport("libc", EntryPoint = "syscall", SetLastError = true)]
    private static extern nint seccomp(nint number, nuint operation, nuint flags, ref FilterProgram program);

    [DllImport("libc", EntryPoint = "prctl", SetLastError = true)]
    private static extern int LinuxDeathSignal(int option, out int signal, nuint b, nuint c, nuint d);

    /// <summary>
    /// BeastQuest clears the helper's environment (launcher.rs helper_env). Should anything else still be
    /// there, the runner starts itself again (same program, same pid, inside the same sandbox) with only the
    /// allowed variables, so not even the process's own start-up copy of the environment holds them.
    /// </summary>
    private static void DropExtraVariables()
    {
        List<string> extra = new();
        List<string> kept = new();
        foreach (System.Collections.DictionaryEntry e in Environment.GetEnvironmentVariables())
        {
            string name = (string)e.Key;
            if (AllowedVariables.Contains(name))
                kept.Add($"{name}={e.Value}");
            else
                extra.Add(name);
        }
        if (extra.Count == 0)
            return;
        if (Environment.GetEnvironmentVariable(CleanedVariable) == "1")
            throw new SandboxException($"environment variables the script must not see are still there after clearing them ({string.Join(", ", extra.Order(StringComparer.Ordinal))}); refusing to run the script");
        Console.Error.WriteLine($"[warn] BeastQuest passed environment variables a script must not see; the runner drops them: {string.Join(", ", extra.Order(StringComparer.Ordinal))}");
        kept.Add($"{CleanedVariable}=1");
        string exe = Environment.ProcessPath ?? throw new SandboxException("cannot find the runner's own executable");
        List<string> argv = new() { exe };
        if (Path.GetFileNameWithoutExtension(exe).Equals("dotnet", StringComparison.OrdinalIgnoreCase))
            argv.Add(typeof(Sandbox).Assembly.Location);
        argv.AddRange(Environment.GetCommandLineArgs().Skip(1));
        Console.Out.Flush();
        Console.Error.Flush();
        execve(exe, argv.Append(null).ToArray(), kept.Append(null).ToArray());
        int errno = Marshal.GetLastPInvokeError();
        throw new SandboxException($"could not drop environment variables a script must not see (execve failed, errno {errno}); refusing to run the script");
    }

    /// <summary>
    /// Folders the runner's own profile would open must not open the person's whole home (or the whole
    /// disk), and the writable data folder must not overlap the scripts root: a script could then change
    /// what a later run compiles.
    /// </summary>
    internal static void CheckFolders(SandboxPlan plan, IEnumerable<string> homes)
    {
        string scripts = RealPath(plan.ScriptsRoot);
        string data = RealPath(plan.DataDir);
        List<(string What, string Dir)> opened = new() { ("scripts root", scripts), ("data folder", data) };
        if (plan.CacheDir is string cache)
            opened.Add(("compile cache", RealPath(cache)));
        if (plan.OptionsDir is string options)
        {
            string folder = RealPath(options);
            if (opened.Any(pair => Within(folder, pair.Dir) || Within(pair.Dir, folder)))
                throw new SandboxException("the options folder must be separate from scripts, data and the compile cache");
            opened.Add(("options folder", folder));
        }
        foreach ((string what, string dir) in opened)
        {
            if (dir == "/" || dir.Length == 0)
                throw new SandboxException($"the {what} is the whole disk (/), which the sandbox would open to the script; refusing to run the script");
            foreach (string home in homes.Where(h => h.Length > 1).Select(RealPath))
            {
                if (Within(dir, home))
                    throw new SandboxException($"the {what} ({dir}) holds the whole home folder ({home}), which the sandbox would open to the script; refusing to run the script");
            }
        }
        if (Within(data, scripts) || Within(scripts, data))
            throw new SandboxException($"the data folder ({data}) and the scripts root ({scripts}) overlap, so a script could change what later runs compile; refusing to run the script");
        if (plan.CacheDir is string cacheDir && RealPath(cacheDir) is string cacheReal && (Within(data, cacheReal) || Within(cacheReal, data)))
            throw new SandboxException($"the data folder ({data}) and the compile cache ({cacheReal}) overlap, so a script could plant a compile for a later run; refusing to run the script");
    }

    /// <summary>Whether <paramref name="inner"/> is <paramref name="outer"/> or inside it.</summary>
    internal static bool Within(string outer, string inner)
        => string.Equals(inner, outer, StringComparison.Ordinal)
           || inner.StartsWith(outer.EndsWith('/') ? outer : outer + "/", StringComparison.Ordinal);

    /// <summary>The person's home folder, from HOME and from the account record (HOME can be changed).</summary>
    private static IEnumerable<string> UserHomes()
    {
        HashSet<string> homes = new(StringComparer.Ordinal);
        if (Environment.GetEnvironmentVariable("HOME") is { Length: > 0 } home)
            homes.Add(home);
        IntPtr pw = getpwuid(getuid());
        if (pw != IntPtr.Zero)
        {
            Passwd record = Marshal.PtrToStructure<Passwd>(pw);
            if (Marshal.PtrToStringUTF8(record.Dir) is { Length: > 0 } dir)
                homes.Add(dir);
        }
        return homes;
    }

    /// <summary>struct passwd on 64-bit macOS; only pw_dir is read.</summary>
    [StructLayout(LayoutKind.Sequential)]
    private struct Passwd
    {
        public IntPtr Name;
        public IntPtr Password;
        public uint Uid;
        public uint Gid;
        public long Change;
        public IntPtr Class;
        public IntPtr Gecos;
        public IntPtr Dir;
        public IntPtr Shell;
        public long Expire;
    }

    /// <summary>
    /// Once confined: makes the per-user folders .NET derives from HOME exist inside the box (on macOS both
    /// AppData and LocalAppData are HOME/Library/Application Support). Environment.GetFolderPath returns ""
    /// for a folder that does not exist, and community scripts that build %AppData% paths would then
    /// write relative to the working folder instead.
    /// </summary>
    public static void PrepareHome()
    {
        if (State == SandboxState.None)
            return;
        foreach (Environment.SpecialFolder folder in new[] { Environment.SpecialFolder.ApplicationData, Environment.SpecialFolder.LocalApplicationData })
        {
            try
            {
                Environment.GetFolderPath(folder, Environment.SpecialFolderOption.Create);
            }
            catch (Exception e) when (e is IOException or UnauthorizedAccessException)
            {
                // A home the box does not let the run write: those paths stay unavailable, nothing else changes.
            }
        }
    }

    /// <summary>The script's HOME: a 0700 folder inside its data folder.</summary>
    internal static string BoxHome(string dataDir)
    {
        using var data = PrivateDirectory.Open(dataDir, create: true);
        using var home = data.Child("home");
        home.MakePrivate();
        return Path.Combine(RealPath(dataDir), "home");
    }

    /// <summary>
    /// Starts the runner once under the profile (--version) before replacing this process with it. Once the
    /// exec is done, a profile sandbox-exec rejects (it exits 65) or a runtime that cannot start inside it
    /// (exit 71 and the like) would end the run with sandbox-exec's own code; this way it is exit 8 with the
    /// reason in plain words.
    /// </summary>
    private static void Preflight(string profile, List<string> runner, string home)
    {
        System.Diagnostics.ProcessStartInfo psi = new(SandboxExec)
        {
            RedirectStandardOutput = true,
            RedirectStandardError = true,
            UseShellExecute = false,
        };
        psi.ArgumentList.Add("-p");
        psi.ArgumentList.Add(profile);
        foreach (string a in runner)
            psi.ArgumentList.Add(a);
        psi.ArgumentList.Add("--version");
        psi.Environment.Clear();
        psi.Environment["DOTNET_EnableDiagnostics"] = "0";
        psi.Environment["PATH"] = RunPath;
        psi.Environment["HOME"] = home;
        if (Environment.GetEnvironmentVariable("DOTNET_ROOT") is string root)
            psi.Environment["DOTNET_ROOT"] = root;
        using System.Diagnostics.Process check = System.Diagnostics.Process.Start(psi)
            ?? throw new SandboxException("could not test the macOS sandbox profile; refusing to run the script");
        Task<string> stderr = check.StandardError.ReadToEndAsync();
        check.StandardOutput.ReadToEnd();
        if (!check.WaitForExit(30_000))
        {
            check.Kill();
            throw new SandboxException("the runner did not start inside the macOS sandbox within 30 s; refusing to run the script");
        }
        if (check.ExitCode != 0)
        {
            string why = check.ExitCode == 65 ? "sandbox-exec rejected the profile" : $"the runner could not start inside it (exit {check.ExitCode})";
            string detail = stderr.Result.Trim();
            throw new SandboxException($"the macOS sandbox is not usable: {why}{(detail.Length > 0 ? ": " + detail : "")}; refusing to run the script");
        }
    }

    /// <summary>Deletes the run's own temp folder at the end of a self-sandboxed run (BeastQuest cleans its own).</summary>
    public static void RemoveRunTemp()
    {
        if (Environment.GetEnvironmentVariable(RunTempVariable) is not { Length: > 0 } dir
            || !Path.GetFileName(dir).StartsWith("skua-runner-", StringComparison.Ordinal))
            return;
        try
        {
            Directory.Delete(dir, recursive: true);
        }
        catch (Exception e) when (e is IOException or UnauthorizedAccessException)
        {
            // The parent's temp cleaner takes it later.
        }
    }

    /// <summary>The run's own temp folder (0700), the only temp space the sandbox lets it write.</summary>
    private static string CreateRunTemp()
    {
        string parent = RealPath(Path.GetTempPath());
        string dir = Path.Combine(parent, $"skua-runner-{Environment.ProcessId}-{Guid.NewGuid():N}");
        using var temp = PrivateDirectory.Open(dir, create: true);
        temp.MakePrivate();
        return dir;
    }

    /// <summary>System paths any program needs to load and run (the same set BeastQuest's profile opens).</summary>
    private static readonly string[] SystemReadSubpaths =
    {
        "/System", "/usr/lib", "/usr/share", "/private/var/db/dyld", "/private/var/db/timezone",
    };

    private static readonly string[] SystemReadLiterals =
    {
        "/", "/dev/null", "/dev/zero", "/dev/random", "/dev/urandom", "/private/etc/localtime",
    };

    /// <summary>
    /// The seatbelt profile, deny by default, written to the same rules as BeastQuest's own
    /// (bot/src/control/helper_sandbox.rs): no Apple base profile, so no system services by name either.
    /// Paths are resolved (realpath) because the sandbox matches real paths.
    /// </summary>
    internal static string Profile(SandboxPlan plan, string exe, string runTemp)
    {
        string dotnetRoot = DotnetRoot(exe);
        StringBuilder p = new();
        p.Append("(version 1)\n");
        p.Append("(deny default)\n");
        // stat() anywhere (the runtime resolves paths component by component); file contents stay denied.
        p.Append("(allow file-read-metadata)\n");
        p.Append("(allow sysctl-read)\n");
        p.Append("(allow process-info* (target self))\n");
        p.Append("(allow signal (target self))\n");
        p.Append("(allow file-read*");
        foreach (string dir in SystemReadSubpaths)
            p.Append($" (subpath {Quote(dir)})");
        p.Append(")\n");
        p.Append("(allow file-read*");
        foreach (string file in SystemReadLiterals)
            p.Append($" (literal {Quote(file)})");
        p.Append(")\n");
        p.Append("(allow file-write-data (literal \"/dev/null\"))\n");

        List<string> read = new()
        {
            dotnetRoot,
            RealPath(AppContext.BaseDirectory),
            RealPath(plan.ScriptsRoot),
            RealPath(plan.DataDir),
            runTemp,
        };
        read.AddRange(NativeDependencyFolders(dotnetRoot));
        p.Append("(allow file-read*");
        foreach (string dir in read.Distinct(StringComparer.Ordinal))
            p.Append($" (subpath {Quote(dir)})");
        p.Append(")\n");

        p.Append($"(allow file-write* (subpath {Quote(RealPath(plan.DataDir))}) (subpath {Quote(runTemp)}))\n");
        if (plan.OptionsDir is string options)
        {
            string path = Quote(RealPath(options));
            p.Append($"(allow file-read* (subpath {path}))\n");
            p.Append($"({(plan.WriteOptions ? "allow" : "deny")} file-write* (subpath {path}))\n");
        }
        // The compile cache is filled before the sandbox is entered; inside it a script cannot change it.
        if (plan.CacheDir is string cacheDir)
        {
            p.Append($"(allow file-read* (subpath {Quote(RealPath(cacheDir))}))\n");
            p.Append($"(deny file-write* (subpath {Quote(RealPath(cacheDir))}))\n");
        }

        // Only the runner itself may be executed (sandbox-exec starts it); nothing may fork.
        p.Append($"(allow process-exec (literal {Quote(exe)}))\n");
        // A script must not leave the process group BeastQuest stops it by.
        p.Append("(deny syscall-unix (syscall-number SYS_setpgid SYS_setsid))\n");

        // No network at all: an inherited control socket needs none. The developer --socket mode may reach
        // its one socket (the sandbox matches the socket's real path, checked with sandbox-exec and nc -U).
        if (plan.ControlSocket is string socket)
            p.Append($"(allow network-outbound (remote unix-socket (path-literal {Quote(RealPath(socket))})))\n");
        if (plan.TokenFile is string token)
            p.Append($"(allow file-read* (literal {Quote(RealPath(token))}))\n");
        return p.ToString();
    }

    /// <summary>The runtime's install folder: the one holding host/ and shared/ above the running framework.</summary>
    internal static string DotnetRoot(string exe)
    {
        string runtimeDir = RealPath(RuntimeEnvironment.GetRuntimeDirectory());
        // .../shared/Microsoft.NETCore.App/<version>
        DirectoryInfo? root = Directory.GetParent(runtimeDir)?.Parent?.Parent;
        if (root is not null && Directory.Exists(Path.Combine(root.FullName, "host")))
            return root.FullName;
        return Path.GetDirectoryName(exe)!;
    }

    /// <summary>
    /// Folders of the native libraries the runtime links outside the system (Homebrew's .NET links brotli
    /// and zstd from /opt/homebrew), read from the Mach-O load commands of the runtime's own binaries.
    /// </summary>
    internal static IEnumerable<string> NativeDependencyFolders(string dotnetRoot)
    {
        HashSet<string> folders = new(StringComparer.Ordinal);
        IEnumerable<string> binaries = Directory.EnumerateFiles(dotnetRoot, "*.dylib", SearchOption.AllDirectories)
            .Append(Path.Combine(dotnetRoot, "dotnet"));
        foreach (string binary in binaries)
        {
            foreach (string dependency in MachO.LoadedLibraries(binary))
            {
                if (dependency.StartsWith('@') || dependency.StartsWith("/usr/lib/", StringComparison.Ordinal)
                    || dependency.StartsWith("/System/", StringComparison.Ordinal))
                    continue;
                string real = RealPath(dependency);
                if (!File.Exists(real) || real.StartsWith(dotnetRoot + "/", StringComparison.Ordinal))
                    continue;
                folders.Add(Path.GetDirectoryName(real)!);
            }
        }
        return folders;
    }

    /// <summary>A string literal for the profile, escaped the way SBPL (a Scheme dialect) reads strings.</summary>
    internal static string Quote(string s)
    {
        if (s.Any(c => c < 0x20 || c == 0x7f))
            throw new SandboxException($"a path with control characters cannot go into the sandbox profile: {s.Replace("\n", "\\n", StringComparison.Ordinal)}");
        return "\"" + s.Replace("\\", "\\\\", StringComparison.Ordinal).Replace("\"", "\\\"", StringComparison.Ordinal) + "\"";
    }

    internal static string RealPath(string path)
    {
        IntPtr resolved = realpath(path, IntPtr.Zero);
        if (resolved == IntPtr.Zero)
            return Path.GetFullPath(path).TrimEnd('/') is { Length: > 0 } full ? full : "/";
        try
        {
            string real = Marshal.PtrToStringUTF8(resolved)!.TrimEnd('/');
            return real.Length > 0 ? real : "/";
        }
        finally
        {
            free(resolved);
        }
    }

    // LPStr is UTF-8 on Unix; arrays of LPUTF8Str are not supported by the marshaller.
    [DllImport("libc", SetLastError = true)]
    private static extern int execve([MarshalAs(UnmanagedType.LPUTF8Str)] string path,
        [MarshalAs(UnmanagedType.LPArray, ArraySubType = UnmanagedType.LPStr)] string?[] argv,
        [MarshalAs(UnmanagedType.LPArray, ArraySubType = UnmanagedType.LPStr)] string?[] envp);

    [DllImport("libc")]
    private static extern IntPtr realpath([MarshalAs(UnmanagedType.LPUTF8Str)] string path, IntPtr resolved);

    [DllImport("libc")]
    private static extern void free(IntPtr ptr);

    [DllImport("libc")]
    private static extern int getpid();

    [DllImport("libc")]
    private static extern uint getuid();

    [DllImport("libc")]
    private static extern IntPtr getpwuid(uint uid);

    [DllImport("libc", SetLastError = true)]
    private static extern int socket(int domain, int type, int protocol);

    [DllImport("libc", SetLastError = true)]
    private static extern int connect(int fd, byte[] address, int length);

    [DllImport("libc", SetLastError = true)]
    private static extern nint sendto(int fd, byte[] buffer, nint length, int flags, byte[] address, int addressLength);

    [DllImport("libc", SetLastError = true)]
    private static extern int open([MarshalAs(UnmanagedType.LPUTF8Str)] string path, int flags);

    [DllImport("libc")]
    private static extern int close(int fd);

    // int sandbox_check(pid_t, const char *operation, enum sandbox_filter_type, ...) is variadic, but it is
    // called with only its fixed arguments (no filter: SANDBOX_FILTER_NONE), which pass the same way on
    // arm64 and x86-64. A filter argument would be variadic and is never passed.
    [DllImport("libc")]
    private static extern int sandbox_check(int pid, IntPtr operation, int type);

    [DllImport("libc", EntryPoint = "sandbox_check")]
    private static extern int sandbox_check_op(int pid, [MarshalAs(UnmanagedType.LPUTF8Str)] string operation, int type);
}

/// <summary>Just enough of the Mach-O format to list a binary's dylib load commands (64-bit, thin or fat).</summary>
internal static class MachO
{
    private const uint Magic64 = 0xfeedfacf;
    private const uint FatMagic = 0xcafebabe;
    private const uint LoadDylib = 0xc;
    private const uint LazyLoadDylib = 0x20;
    private const uint LoadWeakDylib = 0x80000018;
    private const uint ReexportDylib = 0x8000001f;

    public static IReadOnlyList<string> LoadedLibraries(string path)
    {
        byte[] bytes;
        try
        {
            bytes = File.ReadAllBytes(path);
        }
        catch (Exception e) when (e is IOException or UnauthorizedAccessException)
        {
            return Array.Empty<string>();
        }
        if (bytes.Length < 32)
            return Array.Empty<string>();
        if (BigEndian(bytes, 0) != FatMagic)
            return Thin(bytes, 0);
        List<string> all = new();
        uint count = BigEndian(bytes, 4);
        for (int i = 0; i < count && 8 + i * 20 + 20 <= bytes.Length; i++)
            all.AddRange(Thin(bytes, (int)BigEndian(bytes, 8 + i * 20 + 8)));
        return all.Distinct(StringComparer.Ordinal).ToList();
    }

    private static List<string> Thin(byte[] b, int start)
    {
        List<string> names = new();
        if (start < 0 || start + 32 > b.Length || BitConverter.ToUInt32(b, start) != Magic64)
            return names;
        uint commands = BitConverter.ToUInt32(b, start + 16);
        int at = start + 32;
        for (uint i = 0; i < commands && at + 8 <= b.Length; i++)
        {
            uint cmd = BitConverter.ToUInt32(b, at);
            int size = (int)BitConverter.ToUInt32(b, at + 4);
            if (size < 8 || at + size > b.Length)
                break;
            if (cmd is LoadDylib or LazyLoadDylib or LoadWeakDylib or ReexportDylib && size >= 24)
            {
                int nameOffset = (int)BitConverter.ToUInt32(b, at + 8);
                if (nameOffset >= 24 && nameOffset < size)
                {
                    int end = Array.IndexOf(b, (byte)0, at + nameOffset, size - nameOffset);
                    names.Add(Encoding.UTF8.GetString(b, at + nameOffset, (end < 0 ? at + size : end) - (at + nameOffset)));
                }
            }
            at += size;
        }
        return names;
    }

    private static uint BigEndian(byte[] b, int at)
        => at + 4 <= b.Length ? (uint)(b[at] << 24 | b[at + 1] << 16 | b[at + 2] << 8 | b[at + 3]) : 0;
}

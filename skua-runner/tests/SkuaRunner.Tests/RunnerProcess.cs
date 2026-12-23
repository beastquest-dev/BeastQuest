using System.Runtime.InteropServices;
using System.Text;
using Microsoft.Win32.SafeHandles;

namespace SkuaRunner.Tests;

/// <summary>
/// A runner started with posix_spawn the way BeastQuest's launcher starts it: an optional connected socket as
/// descriptor 3, every other descriptor closed (POSIX_SPAWN_CLOEXEC_DEFAULT), its own process group, stdin
/// from /dev/null, stdout and stderr on pipes read as they come.
/// </summary>
public sealed class RunnerProcess : IDisposable
{
    private const short SetPGroup = 0x0002;
    private const short CloexecDefault = 0x4000;
    private const int ORdOnly = 0;

    private readonly StringBuilder _stdout = new();
    private readonly StringBuilder _stderr = new();
    private readonly Thread _outReader;
    private readonly Thread _errReader;
    private readonly object _waitLock = new();
    private int? _exitCode;

    private RunnerProcess(int pid, int stdoutFd, int stderrFd)
    {
        Pid = pid;
        _outReader = Pump(stdoutFd, _stdout, "runner-stdout");
        _errReader = Pump(stderrFd, _stderr, "runner-stderr");
    }

    public int Pid { get; }

    public string Stdout
    {
        get
        {
            lock (_stdout)
                return _stdout.ToString();
        }
    }

    public string Stderr
    {
        get
        {
            lock (_stderr)
                return _stderr.ToString();
        }
    }

    /// <summary>Exit code (128 + signal when a signal ended it); valid once <see cref="HasExited"/>.</summary>
    public int ExitCode => _exitCode ?? throw new InvalidOperationException("the runner is still running");

    public bool HasExited => Reap(block: false);

    /// <param name="controlFd">The descriptor to hand down as 3, or null for none.</param>
    public static RunnerProcess Start(string[] argv, string[] env, string? cwd, int? controlFd, bool extraInput = false)
    {
        int[] stdout = new int[2];
        int[] stderr = new int[2];
        Check(pipe(stdout), "pipe");
        Check(pipe(stderr), "pipe");
        IntPtr actions = IntPtr.Zero;
        IntPtr attr = IntPtr.Zero;
        Check(posix_spawn_file_actions_init(ref actions), "file_actions_init");
        Check(posix_spawnattr_init(ref attr), "spawnattr_init");
        int pid;
        try
        {
            Check(posix_spawn_file_actions_addopen(ref actions, 0, "/dev/null", ORdOnly, 0), "addopen");
            if (extraInput)
            {
                Check(posix_spawn_file_actions_addopen(ref actions, 0, "/dev/zero", ORdOnly, 0), "stdin");
                Check(posix_spawn_file_actions_adddup2(ref actions, 0, 203), "extra input");
            }
            Check(posix_spawn_file_actions_adddup2(ref actions, stdout[1], 1), "adddup2 stdout");
            Check(posix_spawn_file_actions_adddup2(ref actions, stderr[1], 2), "adddup2 stderr");
            if (controlFd is int fd)
                Check(posix_spawn_file_actions_adddup2(ref actions, fd, 3), "adddup2 control");
            if (cwd is not null)
                Check(posix_spawn_file_actions_addchdir_np(ref actions, cwd), "addchdir");
            Check(posix_spawnattr_setflags(ref attr, (short)(SetPGroup | CloexecDefault)), "setflags");
            Check(posix_spawnattr_setpgroup(ref attr, 0), "setpgroup");
            Check(posix_spawn(out pid, argv[0], ref actions, ref attr, argv.Append(null).ToArray(), env.Append(null).ToArray()), "posix_spawn");
        }
        finally
        {
            posix_spawn_file_actions_destroy(ref actions);
            posix_spawnattr_destroy(ref attr);
            close(stdout[1]);
            close(stderr[1]);
        }
        return new RunnerProcess(pid, stdout[0], stderr[0]);
    }

    /// <summary>Waits for the exit; false at the timeout (the process is left running).</summary>
    public bool WaitForExit(TimeSpan timeout)
    {
        DateTime deadline = DateTime.UtcNow + timeout;
        while (!Reap(block: false))
        {
            if (DateTime.UtcNow >= deadline)
                return false;
            Thread.Sleep(20);
        }
        _outReader.Join(TimeSpan.FromSeconds(5));
        _errReader.Join(TimeSpan.FromSeconds(5));
        return true;
    }

    /// <summary>SIGKILL to the runner's whole process group, then reaps it.</summary>
    public void KillGroup()
    {
        if (Reap(block: false))
            return;
        kill(-Pid, 9);
        Reap(block: true);
    }

    /// <summary>A signal to the runner's process only (not its group).</summary>
    public void Signal(int signal) => kill(Pid, signal);

    private bool Reap(bool block)
    {
        lock (_waitLock)
        {
            if (_exitCode is not null)
                return true;
            int rc = waitpid(Pid, out int status, block ? 0 : 1 /* WNOHANG */);
            if (rc != Pid)
                return false;
            _exitCode = (status & 0x7f) == 0 ? (status >> 8) & 0xff : 128 + (status & 0x7f);
            return true;
        }
    }

    private static Thread Pump(int fd, StringBuilder into, string name)
    {
        Thread thread = new(() =>
        {
            using FileStream fs = new(new SafeFileHandle((IntPtr)fd, ownsHandle: true), FileAccess.Read, 1, false);
            using StreamReader reader = new(fs, Encoding.UTF8);
            char[] buffer = new char[4096];
            int n;
            while ((n = reader.Read(buffer, 0, buffer.Length)) > 0)
            {
                lock (into)
                    into.Append(buffer, 0, n);
            }
        })
        { Name = name, IsBackground = true };
        thread.Start();
        return thread;
    }

    public void Dispose() => KillGroup();

    private static void Check(int rc, string what)
    {
        if (rc != 0)
            throw new InvalidOperationException($"{what} failed: {rc} (errno {Marshal.GetLastPInvokeError()})");
    }

    [DllImport("libc", SetLastError = true)]
    internal static extern int close(int fd);

    [DllImport("libc", SetLastError = true)]
    private static extern int pipe(int[] fds);

    [DllImport("libc", SetLastError = true)]
    private static extern int kill(int pid, int sig);

    [DllImport("libc", SetLastError = true)]
    private static extern int waitpid(int pid, out int status, int options);

    [DllImport("libc")]
    private static extern int posix_spawn(out int pid, [MarshalAs(UnmanagedType.LPUTF8Str)] string path, ref IntPtr fileActions, ref IntPtr attr,
        [MarshalAs(UnmanagedType.LPArray, ArraySubType = UnmanagedType.LPStr)] string?[] argv,
        [MarshalAs(UnmanagedType.LPArray, ArraySubType = UnmanagedType.LPStr)] string?[] envp);

    [DllImport("libc")]
    private static extern int posix_spawn_file_actions_init(ref IntPtr actions);

    [DllImport("libc")]
    private static extern int posix_spawn_file_actions_destroy(ref IntPtr actions);

    [DllImport("libc")]
    private static extern int posix_spawn_file_actions_adddup2(ref IntPtr actions, int fd, int newFd);

    [DllImport("libc")]
    private static extern int posix_spawn_file_actions_addopen(ref IntPtr actions, int fd, [MarshalAs(UnmanagedType.LPUTF8Str)] string path, int oflag, ushort mode);

    [DllImport("libc")]
    private static extern int posix_spawn_file_actions_addchdir_np(ref IntPtr actions, [MarshalAs(UnmanagedType.LPUTF8Str)] string path);

    [DllImport("libc")]
    private static extern int posix_spawnattr_init(ref IntPtr attr);

    [DllImport("libc")]
    private static extern int posix_spawnattr_destroy(ref IntPtr attr);

    [DllImport("libc")]
    private static extern int posix_spawnattr_setflags(ref IntPtr attr, short flags);

    [DllImport("libc")]
    private static extern int posix_spawnattr_setpgroup(ref IntPtr attr, int pgroup);
}

using System.Runtime.InteropServices;

namespace SkuaRunner.Runtime;

internal static class SandboxLaunch
{
    private const short SetExec = 0x0040, CloseByDefault = 0x4000;

    public static SandboxState Replace(string path, List<string> args, List<string> env, int? control)
    {
        Spawn(path, args, env, control, replace: true);
        throw new SandboxException("Could not replace the runner with the sandboxed process");
    }

    internal static int Spawn(string path, List<string> args, List<string> env, int? control, bool replace)
    {
        static void Check(int error)
        {
            if (error != 0) throw new SandboxException($"Cannot start sandboxed process (errno {error})");
        }

        Check(posix_spawn_file_actions_init(out IntPtr actions));
        try
        {
            Check(posix_spawn_file_actions_addopen(ref actions, 0, "/dev/null", 0, 0));
            Check(posix_spawn_file_actions_addinherit_np(ref actions, 1));
            Check(posix_spawn_file_actions_addinherit_np(ref actions, 2));
            if (control is int fd)
                Check(posix_spawn_file_actions_addinherit_np(ref actions, fd));
            Check(posix_spawnattr_init(out IntPtr attr));
            try
            {
                Check(posix_spawnattr_setflags(ref attr, (short)(CloseByDefault | (replace ? SetExec : 0))));
                Check(posix_spawn(out int pid, path, ref actions, ref attr, args.Append(null).ToArray(), env.Append(null).ToArray()));
                return pid;
            }
            finally { posix_spawnattr_destroy(ref attr); }
        }
        finally { posix_spawn_file_actions_destroy(ref actions); }
    }

    [DllImport("libc")] private static extern int posix_spawn_file_actions_init(out IntPtr actions);
    [DllImport("libc")] private static extern int posix_spawn_file_actions_destroy(ref IntPtr actions);
    [DllImport("libc")] private static extern int posix_spawn_file_actions_addopen(ref IntPtr actions, int fd, string path, int flags, ushort mode);
    [DllImport("libc")] private static extern int posix_spawn_file_actions_addinherit_np(ref IntPtr actions, int fd);
    [DllImport("libc")] private static extern int posix_spawnattr_init(out IntPtr attr);
    [DllImport("libc")] private static extern int posix_spawnattr_destroy(ref IntPtr attr);
    [DllImport("libc")] private static extern int posix_spawnattr_setflags(ref IntPtr attr, short flags);
    [DllImport("libc")]
    private static extern int posix_spawn(out int pid, string path, ref IntPtr actions, ref IntPtr attr,
        [MarshalAs(UnmanagedType.LPArray, ArraySubType = UnmanagedType.LPStr)] string?[] argv,
        [MarshalAs(UnmanagedType.LPArray, ArraySubType = UnmanagedType.LPStr)] string?[] envp);
}

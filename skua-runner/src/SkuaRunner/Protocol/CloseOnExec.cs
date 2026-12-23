using System.Runtime.InteropServices;

namespace SkuaRunner.Protocol;

/// <summary>
/// Sets FD_CLOEXEC on an inherited descriptor. fcntl(F_SETFD) is variadic, and a variadic argument cannot be
/// passed safely through P/Invoke on Apple arm64 (it goes on the stack there), so this uses ioctl(FIOCLEX),
/// which takes no third argument, and checks the result with fcntl(F_GETFD), which takes none either.
/// </summary>
internal static class CloseOnExec
{
    private const int FGetFd = 1;
    private const int FdCloexec = 1;

    public static bool Set(int fd)
    {
        if (OperatingSystem.IsWindows())
            return false;
        nuint fioclex = OperatingSystem.IsMacOS() || OperatingSystem.IsFreeBSD() ? 0x20006601u : 0x5451u;
        if (ioctl(fd, fioclex) != 0)
            return false;
        return IsSet(fd);
    }

    public static bool IsSet(int fd) => !OperatingSystem.IsWindows() && (fcntl(fd, FGetFd) & FdCloexec) != 0;

    [DllImport("libc", SetLastError = true)]
    private static extern int ioctl(int fd, nuint request);

    [DllImport("libc", SetLastError = true)]
    private static extern int fcntl(int fd, int cmd);
}

using System.Runtime.InteropServices;
using System.Text;
using Microsoft.Win32.SafeHandles;

namespace SkuaRunner;

/// <summary>A pinned macOS directory. All child operations accept a single name.</summary>
internal sealed class PrivateDirectory : IDisposable
{
    private const int DirectoryFlag = 0x100000, NoFollow = 0x100, NoFollowAny = 0x20000000,
        CloseOnExec = 0x1000000, NonBlock = 4, CreateNew = 0x200 | 0x800 | 1;
    private const int Missing = 2, Exists = 17, AtSymlinkNoFollow = 0x20;
    private const int DirMode = 0x1c0, FileMode = 0x180; // 0700, 0600
    private readonly SafeFileHandle handle;
    private PrivateDirectory(int fd) => handle = new((IntPtr)fd, true);
    public void Dispose() => handle.Dispose();

    private static IOException Error(string name, int error) => new($"Cannot open or update {name} (errno {error})");

    private static string Leaf(string name) =>
        name is "" or "." or ".." || name.IndexOfAny(['/', '\0']) >= 0
            ? throw new IOException("Expected a single file name") : name;

    public static PrivateDirectory Open(string path, bool create = false, bool cache = false)
    {
        if (!OperatingSystem.IsMacOS()) throw new IOException("Private storage requires macOS");
        string full = Path.TrimEndingDirectorySeparator(Path.GetFullPath(path));
        // macOS exposes these system directories through aliases at the volume root.
        if (full is "/var" or "/tmp" || full.StartsWith("/var/", StringComparison.Ordinal) || full.StartsWith("/tmp/", StringComparison.Ordinal))
            full = "/private" + full;
        int fd = open(full, DirectoryFlag | NoFollowAny | CloseOnExec);
        if (fd < 0)
        {
            int error = Marshal.GetLastPInvokeError();
            if (!create || error != Missing || Path.GetDirectoryName(full) is not string parent)
                throw Error(full, error);
            using var dir = Open(parent, create: true);
            fd = dir.OpenChild(Path.GetFileName(full));
        }
        var result = new PrivateDirectory(fd);
        try
        {
            if (cache)
            {
                Stat info = Inspect(result.handle);
                if (info.Owner != geteuid() || (info.Mode & 0x12) != 0 || ((info.Mode & 0x3f) != 0 && !PrivatePath(full)))
                    throw new IOException("The cache must be private and writable only by you");
            }
            return result;
        }
        catch { result.Dispose(); throw; }
    }

    // Older cache folders can inherit privacy from their enclosing per-user directory.
    [System.Runtime.Versioning.UnsupportedOSPlatform("windows")]
    private static bool PrivatePath(string path)
    {
        for (string? current = path; current is not null; current = Path.GetDirectoryName(current))
        {
            if (((int)File.GetUnixFileMode(current) & 0x3f) == 0) return true;
        }
        return false;
    }

    private int OpenChild(string name)
    {
        Leaf(name);
        int fd = openat(handle, name, DirectoryFlag | NoFollow | CloseOnExec);
        if (fd >= 0) return fd;
        int error = Marshal.GetLastPInvokeError();
        if (error != Missing) throw Error(name, error);
        if (mkdirat(handle, name, DirMode) != 0 && (error = Marshal.GetLastPInvokeError()) != Exists)
            throw Error(name, error);
        fd = openat(handle, name, DirectoryFlag | NoFollow | CloseOnExec);
        return fd >= 0 ? fd : throw Error(name, Marshal.GetLastPInvokeError());
    }

    public PrivateDirectory Child(string name) => new(OpenChild(name));

    public void MakePrivate()
    {
        if (Inspect(handle).Owner != geteuid() || fchmod(handle, DirMode) != 0)
            throw new IOException("Cannot set private directory permissions");
    }

    private static Stat Inspect(SafeFileHandle file)
    {
        int status = Arm ? fstat(file, out Stat info) : fstat64(file, out info);
        return status == 0 ? info : throw Error("file metadata", Marshal.GetLastPInvokeError());
    }

    private Stat? Entry(string name)
    {
        Leaf(name);
        int status = Arm ? fstatat(handle, name, out Stat info, AtSymlinkNoFollow)
                         : fstatat64(handle, name, out info, AtSymlinkNoFollow);
        if (status == 0) return info;
        int error = Marshal.GetLastPInvokeError();
        return error == Missing ? null : throw Error(name, error);
    }

    private static bool Regular(Stat info) =>
        (info.Mode & 0xf000) == 0x8000 && info.Links == 1 && info.Owner == geteuid();

    public DateTime? Modified(string name) =>
        Entry(name) is Stat s && Regular(s)
            ? DateTimeOffset.FromUnixTimeSeconds(s.Modified).UtcDateTime.AddTicks(s.Nanoseconds / 100)
            : null;

    public void Remove(string name)
    {
        if (Modified(name) != null) unlinkat(handle, name, 0);
    }

    public byte[] Read(string name, int limit, bool cache = false, bool touch = false)
    {
        int fd = openat(handle, Leaf(name), NoFollow | CloseOnExec | NonBlock);
        if (fd < 0) throw Error(name, Marshal.GetLastPInvokeError());
        using SafeFileHandle file = new((IntPtr)fd, true);
        Stat info = Inspect(file);
        if (!Regular(info) || (cache && (info.Mode & 0x3f) != 0) || info.Size < 0 || info.Size > limit)
            throw new IOException($"Expected a private regular file of at most {limit} bytes: {name}");
        byte[] bytes = new byte[(int)info.Size];
        using FileStream stream = new(file, FileAccess.Read);
        stream.ReadExactly(bytes);
        if (stream.ReadByte() >= 0) throw new IOException($"File changed during read: {name}");
        if (touch) futimes(file, IntPtr.Zero);
        return bytes;
    }

    public static string ReadText(string path, int limit)
    {
        using var dir = Open(Path.GetDirectoryName(Path.GetFullPath(path))!);
        using StreamReader reader = new(new MemoryStream(dir.Read(Path.GetFileName(path), limit)));
        return reader.ReadToEnd();
    }

    public static void WriteText(string path, string text, bool overwrite = true)
    {
        using var dir = Open(Path.GetDirectoryName(Path.GetFullPath(path))!, create: true);
        dir.Write(Path.GetFileName(path), Encoding.UTF8.GetBytes(text), overwrite);
    }

    public void Write(string name, byte[] bytes, bool overwrite = true, string? key = null)
    {
        if (Entry(name) is Stat existing)
        {
            if (!Regular(existing)) throw new IOException($"Expected a regular file: {name}");
            if (!overwrite) return;
        }
        string tmp = $"{key ?? ".write"}.{Guid.NewGuid():N}.tmp";
        const int flags = CreateNew | NoFollow | CloseOnExec;
        int fd = Arm ? createArm(handle, Leaf(tmp), flags, 0, 0, 0, 0, 0, FileMode)
                     : createIntel(handle, Leaf(tmp), flags, FileMode);
        if (fd < 0) throw Error(tmp, Marshal.GetLastPInvokeError());
        using SafeFileHandle file = new((IntPtr)fd, true);
        bool moved = false;
        try
        {
            RandomAccess.Write(file, bytes, 0);
            const uint RenameExcl = 4;
            moved = renameatx_np(handle, tmp, handle, name, overwrite ? 0u : RenameExcl) == 0;
            if (!moved)
            {
                int error = Marshal.GetLastPInvokeError();
                if (overwrite || error != Exists) throw Error(name, error);
            }
        }
        finally { if (!moved) unlinkat(handle, tmp, 0); }
    }

    // Darwin's 64-bit stat layout. Intel names the 64-bit inode entry points explicitly.
    [StructLayout(LayoutKind.Explicit, Size = 144)]
    private struct Stat
    {
        [FieldOffset(4)] public ushort Mode;
        [FieldOffset(6)] public ushort Links;
        [FieldOffset(16)] public uint Owner;
        [FieldOffset(48)] public long Modified;
        [FieldOffset(56)] public long Nanoseconds;
        [FieldOffset(96)] public long Size;
    }

    private static bool Arm => RuntimeInformation.ProcessArchitecture == Architecture.Arm64;
    [DllImport("libc")] private static extern uint geteuid();
    [DllImport("libc", SetLastError = true)] private static extern int open(string path, int flags);
    [DllImport("libc", SetLastError = true)] private static extern int openat(SafeFileHandle dir, string name, int flags);
    // Darwin arm64 passes the variadic mode on the stack after the eight integer registers.
    [DllImport("libc", EntryPoint = "openat", SetLastError = true)]
    private static extern int createArm(SafeFileHandle dir, string name, int flags, long x3, long x4, long x5, long x6, long x7, int mode);
    [DllImport("libc", EntryPoint = "openat", SetLastError = true)]
    private static extern int createIntel(SafeFileHandle dir, string name, int flags, int mode);
    [DllImport("libc", SetLastError = true)] private static extern int mkdirat(SafeFileHandle dir, string name, int mode);
    [DllImport("libc", SetLastError = true)] private static extern int fchmod(SafeFileHandle dir, int mode);
    [DllImport("libc", SetLastError = true)] private static extern int fstat(SafeFileHandle file, out Stat s);
    [DllImport("libc", EntryPoint = "fstat$INODE64", SetLastError = true)] private static extern int fstat64(SafeFileHandle file, out Stat s);
    [DllImport("libc", SetLastError = true)] private static extern int fstatat(SafeFileHandle dir, string name, out Stat s, int flags);
    [DllImport("libc", EntryPoint = "fstatat$INODE64", SetLastError = true)] private static extern int fstatat64(SafeFileHandle dir, string name, out Stat s, int flags);
    [DllImport("libc")] private static extern int futimes(SafeFileHandle file, IntPtr times);
    [DllImport("libc")] private static extern int unlinkat(SafeFileHandle dir, string name, int flags);
    [DllImport("libc", SetLastError = true)] private static extern int renameatx_np(SafeFileHandle from, string oldName, SafeFileHandle to, string newName, uint flags);
}

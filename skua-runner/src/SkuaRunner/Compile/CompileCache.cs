using System.Security.Cryptography;
using System.Text;
using System.Text.Json;

namespace SkuaRunner.Compile;

/// <summary>A compiled script from the cache: the assembly, the class to run, and the warnings to show.</summary>
public sealed record CachedScript(byte[] Assembly, string MainType, IReadOnlyList<string> Warnings);

/// <summary>
/// Compiled scripts by content hash, so a script that did not change since its last run starts without
/// Roslyn (a CoreBots-sized compile takes seconds).
/// <list type="bullet">
/// <item>The key covers the runner build, every source file's path and text, and every <c>//cs_ref</c>
/// assembly's path and bytes, so a change to any of them makes a new entry.</item>
/// <item>Entries are <c>KEY.dll</c> and <c>KEY.json</c> in <c>&lt;cache dir&gt;</c>. The json holds the
/// SHA-256 of the dll; an entry whose dll does not match it, or that will not load, is dropped and the
/// script is compiled again.</item>
/// <item>The cache is written before the sandbox is entered; inside a run the sandbox makes it read-only,
/// so a script cannot plant code for a later run.</item>
/// <item>Entries unused for 30 days, and all but the newest 100, are removed when a new entry is stored.</item>
/// </list>
/// </summary>
public sealed class CompileCache
{
    public const int MaxEntries = 100;
    public static readonly TimeSpan MaxAge = TimeSpan.FromDays(30);

    private readonly string _dir;

    public CompileCache(string cacheDir)
    {
        _dir = cacheDir;
    }

    public string Folder => _dir;

    public static string Key(ResolvedScript script)
    {
        using IncrementalHash hash = IncrementalHash.CreateHash(HashAlgorithmName.SHA256);
        hash.AppendData(typeof(CompileCache).Assembly.ManifestModule.ModuleVersionId.ToByteArray());
        // Each source by its path under the scripts root, not its absolute path: BeastQuest stages the
        // approved bytes in a fresh folder for every run, and the same bytes must find the same entry.
        // Includes resolve only inside the root, so the relative path and the text decide the compile.
        foreach (SourceFile source in script.AllSources)
        {
            Append(hash, "source");
            Append(hash, Path.GetRelativePath(script.ScriptsRoot, source.Path).Replace('\\', '/'));
            Append(hash, source.Text);
        }
        foreach (string reference in script.References)
        {
            Append(hash, "reference");
            Append(hash, reference);
            hash.AppendData(SHA256.HashData(script.ReferenceImages[reference]));
            hash.AppendData(new byte[] { 0 });
        }
        return Convert.ToHexString(hash.GetHashAndReset()).ToLowerInvariant();
    }

    private static void Append(IncrementalHash hash, string text)
    {
        hash.AppendData(Encoding.UTF8.GetBytes(text));
        hash.AppendData(new byte[] { 0 });
    }

    public CachedScript? TryGet(string key)
    {
        if (!ValidKey(key)) return null;
        try
        {
            using var dir = PrivateDirectory.Open(_dir, cache: true);
            if (dir.Modified(key + ".json") == null || dir.Modified(key + ".dll") == null) return null;
            using JsonDocument doc = JsonDocument.Parse(dir.Read(key + ".json", MaxMetadata, cache: true, touch: true));
            string? mainType = doc.RootElement.GetProperty("mainType").GetString();
            string? sha = doc.RootElement.TryGetProperty("sha256", out JsonElement s) ? s.GetString() : null;
            byte[] bytes = dir.Read(key + ".dll", MaxAssembly, cache: true);
            if (string.IsNullOrEmpty(mainType) || sha is null
                || !string.Equals(sha, Convert.ToHexString(SHA256.HashData(bytes)), StringComparison.OrdinalIgnoreCase)
                || !IsAssembly(bytes))
            {
                Remove(key);
                return null;
            }
            List<string> warnings = doc.RootElement.TryGetProperty("warnings", out JsonElement w) && w.ValueKind == JsonValueKind.Array
                ? w.EnumerateArray().Select(e => e.GetString() ?? string.Empty).Where(t => t.Length > 0).ToList()
                : new List<string>();
            return new CachedScript(bytes, mainType, warnings);
        }
        catch (Exception e) when (e is IOException or JsonException or KeyNotFoundException or InvalidOperationException or UnauthorizedAccessException)
        {
            Remove(key);
            return null;
        }
    }

    /// <summary>
    /// Reads the PE headers and metadata without loading anything into the process. Catches an entry whose
    /// hash matches but whose bytes were never a compile of ours (a damaged write, or a planted file with a
    /// json to match), before the outside-the-sandbox step accepts it and leaves the read-only run to fail.
    /// </summary>
    private static bool IsAssembly(byte[] bytes)
    {
        try
        {
            using System.Reflection.PortableExecutable.PEReader pe = new(new MemoryStream(bytes));
            if (!pe.HasMetadata)
                return false;
            System.Reflection.Metadata.MetadataReader md = System.Reflection.Metadata.PEReaderExtensions.GetMetadataReader(pe);
            return md.IsAssembly;
        }
        catch (Exception e) when (e is BadImageFormatException or InvalidOperationException)
        {
            return false;
        }
    }

    /// <summary>Drops an entry (a damaged one, or one that would not load). Best effort: inside the sandbox the cache is read-only.</summary>
    public void Remove(string key)
    {
        if (!ValidKey(key)) return;
        try
        {
            using var dir = PrivateDirectory.Open(_dir, cache: true);
            Remove(dir, key);
        }
        catch (Exception e) when (e is IOException or UnauthorizedAccessException) { }
    }

    private const int MaxMetadata = 4 * 1024 * 1024, MaxAssembly = 64 * 1024 * 1024;
    private static bool ValidKey(string key) => key.Length == 64 && key.All(char.IsAsciiHexDigitLower);

    private static void Remove(PrivateDirectory dir, string key)
    {
        dir.Remove(key + ".dll");
        dir.Remove(key + ".json");
    }

    public void Put(string key, byte[] assembly, string mainType, IEnumerable<string> warnings, Action<string> onError)
    {
        try
        {
            if (!ValidKey(key)) throw new IOException("Invalid cache key");
            using var dir = PrivateDirectory.Open(_dir, create: true, cache: true);
            byte[] meta = JsonSerializer.SerializeToUtf8Bytes(new { mainType, sha256 = Convert.ToHexString(SHA256.HashData(assembly)), warnings = warnings.ToArray() });
            if (meta.Length > MaxMetadata || assembly.Length > MaxAssembly) throw new IOException("Compile exceeds cache limits");
            dir.Write(key + ".dll", assembly, key: key);
            dir.Write(key + ".json", meta, key: key);
        }
        catch (Exception e) when (e is IOException or UnauthorizedAccessException)
        {
            onError($"could not store the compiled script in the cache: {e.Message}");
            return;
        }
        Prune();
    }

    private static bool Temporary(string name)
    {
        if (!name.EndsWith(".tmp", StringComparison.Ordinal) || name.Length < 70 || name[64] != '.') return false;
        string suffix = name[65..^4];
        return (suffix.Length == 32 && suffix.All(char.IsAsciiHexDigitLower))
            || (suffix.All(char.IsAsciiDigit) && suffix[0] != '0' && int.TryParse(suffix, out _));
    }

    public void Prune()
    {
        try
        {
            using var dir = PrivateDirectory.Open(_dir, cache: true);
            DateTime now = DateTime.UtcNow;
            List<(string Key, DateTime Time)> metas = new();
            List<(string Name, DateTime Time)> others = new();
            foreach (string path in Directory.EnumerateFiles(_dir))
            {
                string name = Path.GetFileName(path);
                if (name.Length < 68 || !ValidKey(name[..64])) continue;
                bool meta = name[64..] == ".json";
                if (!meta && name[64..] != ".dll" && !Temporary(name)) continue;
                if (dir.Modified(name) is not DateTime time) continue;
                if (meta) metas.Add((name[..64], time));
                else others.Add((name, time));
            }
            HashSet<string> kept = new(StringComparer.Ordinal);
            foreach (var entry in metas.OrderByDescending(m => m.Time))
            {
                if (kept.Count >= MaxEntries || now - entry.Time > MaxAge) Remove(dir, entry.Key);
                else kept.Add(entry.Key);
            }
            foreach (var file in others)
                if (now - file.Time > TimeSpan.FromHours(1) && (Temporary(file.Name) || !kept.Contains(file.Name[..64])))
                    dir.Remove(file.Name);
        }
        catch (Exception e) when (e is IOException or UnauthorizedAccessException)
        {
            // Pruning is housekeeping; the next run tries again.
        }
    }
}

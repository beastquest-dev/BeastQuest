namespace SkuaRunner.Compile;

internal sealed class InputLimitException(string message) : IOException(message);

/// <summary>One source file that goes into the compilation, with its directive lines blanked out.</summary>
/// <param name="Path">Absolute path on disk; used in diagnostics.</param>
/// <param name="Text">File text with every processed //cs_ line replaced by an empty line, so line numbers stay true.</param>
/// <param name="IsMain">True for the script the user asked to run.</param>
public sealed record SourceFile(string Path, string Text, bool IsMain);

/// <summary>An include or ref directive that named a file that does not exist, or one outside the scripts root.</summary>
public sealed record MissingInclude(string FromFile, int Line, string Directive, bool Refused = false, bool NotSource = false);

public sealed record ResolvedScript(
    SourceFile Main,
    IReadOnlyList<SourceFile> Includes,
    IReadOnlyList<string> References,
    IReadOnlyList<MissingInclude> Missing)
{
    /// <summary>The --scripts-root the sources were resolved under (absolute).</summary>
    public required string ScriptsRoot { get; init; }

    internal int InputBytes { get; init; }
    internal Dictionary<string, byte[]> ReferenceImages { get; init; } = new(StringComparer.Ordinal);

    public IEnumerable<SourceFile> AllSources => new[] { Main }.Concat(Includes);
}

/// <summary>
/// Resolves //cs_include and //cs_ref directives. A path is only ever looked up under the scripts root, the way
/// BeastQuest's approval reads it (bot/src/script_library/skua.rs include_rel): backslashes are read as "/", only
/// a leading "Scripts/" (any case) is removed, empty and "." parts are dropped, and an absolute path, a ".." part,
/// a ":" or a symlink leading out of the root is refused (reported, never read). Includes are de-duplicated by
/// file name, ignoring case, so cycles are impossible.
/// </summary>
public sealed class IncludeResolver
{
    private readonly string _scriptsRoot;

    public IncludeResolver(string scriptsRoot)
    {
        if (!Directory.Exists(scriptsRoot))
            throw new DirectoryNotFoundException($"scripts root not found: {scriptsRoot}");
        _scriptsRoot = System.IO.Path.GetFullPath(scriptsRoot);
    }

    internal const int MaxSource = 8 * 1024 * 1024;
    private const int MaxInput = 32 * 1024 * 1024;

    internal static byte[] ReadBytes(string path, int limit)
    {
        using FileStream stream = File.OpenRead(path);
        long length = stream.Length;
        if (length > limit) throw new InputLimitException("Script input exceeds the byte limit");
        byte[] bytes = new byte[(int)length];
        stream.ReadExactly(bytes);
        if (stream.ReadByte() >= 0) throw new IOException("Script input changed during read");
        return bytes;
    }

    public ResolvedScript Resolve(string scriptPath) => Resolve(scriptPath, null);

    internal ResolvedScript Resolve(string scriptPath, byte[]? mainBytes)
    {
        string mainPath = System.IO.Path.GetFullPath(scriptPath);
        if (!File.Exists(mainPath))
            throw new FileNotFoundException($"script not found: {mainPath}", mainPath);

        List<MissingInclude> missing = new();
        List<string> references = new();
        List<SourceFile> includes = new();
        HashSet<string> seenNames = new(StringComparer.OrdinalIgnoreCase);
        Queue<string> pending = new();

        int remaining = MaxInput, directives = 8192;
        string Source(string path, byte[]? data = null)
        {
            data ??= ReadBytes(path, Math.Min(remaining, MaxSource));
            remaining -= data.Length;
            using StreamReader reader = new(new MemoryStream(data));
            return reader.ReadToEnd();
        }
        seenNames.Add(Path.GetFileName(mainPath));
        string mainText = Source(mainPath, mainBytes);
        SourceFile main = new(mainPath, Strip(mainPath, mainText, wholeFile: true, pending, references, missing, seenNames, ref directives), IsMain: true);

        while (pending.Count > 0)
        {
            string next = pending.Dequeue();
            string text = Source(next);
            includes.Add(new SourceFile(next, Strip(next, text, wholeFile: false, pending, references, missing, seenNames, ref directives), IsMain: false));
        }

        Dictionary<string, byte[]> images = new(StringComparer.Ordinal);
        foreach (string path in references.Distinct(StringComparer.Ordinal))
        {
            byte[] image = ReadBytes(path, Math.Min(remaining, 16 * 1024 * 1024));
            remaining -= image.Length;
            images.Add(path, image);
        }
        return new ResolvedScript(main, includes, images.Keys.ToList(), missing)
        {
            ScriptsRoot = _scriptsRoot, ReferenceImages = images, InputBytes = MaxInput - remaining,
        };
    }

    private string Strip(string filePath, string text, bool wholeFile, Queue<string> pending, List<string> references, List<MissingInclude> missing, HashSet<string> seen, ref int directives)
    {
        string[] lines = text.Split('\n');
        for (int i = 0; i < lines.Length; i++)
        {
            string line = lines[i].Trim();
            if (!wholeFile && line.StartsWith("using ", StringComparison.Ordinal))
                break;
            string[] parts = line.Split((char[]?)null, 2, StringSplitOptions.RemoveEmptyEntries);
            if (parts.Length != 2 || parts[0] is not ("//cs_include" or "//cs_ref"))
                continue;
            if (--directives < 0) throw new InputLimitException("Too many script directives");
            lines[i] = string.Empty;
            string argument = parts[1].Trim('"');
            // Only source is included: anything else would be compiled as text the approval never read as code.
            if (parts[0] == "//cs_include" && !argument.EndsWith(".cs", StringComparison.OrdinalIgnoreCase))
            {
                missing.Add(new(filePath, i + 1, line, Refused: true, NotSource: true));
                continue;
            }
            (string? path, bool refused) = Locate(argument);
            if (path is null)
                missing.Add(new(filePath, i + 1, line, refused));
            else if (parts[0] == "//cs_ref")
                references.Add(path);
            else if (seen.Add(Path.GetFileName(path)))
            {
                if (seen.Count > 2001) throw new InputLimitException("Too many included scripts");
                pending.Enqueue(path);
            }
        }
        return string.Join('\n', lines);
    }

    /// <summary>The path under the scripts root a directive names, or null; Refused when it would leave the root.</summary>
    private (string? Path, bool Refused) Locate(string argument)
    {
        if (RelativeUnderRoot(argument) is not string relative)
            return (null, true);
        string path = System.IO.Path.Combine(_scriptsRoot, relative);
        if (!File.Exists(path))
            return (null, false);
        // A symlink inside the root (a file or any folder on the way) must not lead out of it.
        bool inside = IsUnder(SkuaRunner.Runtime.Sandbox.RealPath(path), SkuaRunner.Runtime.Sandbox.RealPath(_scriptsRoot));
        return inside ? (path, false) : (null, true);
    }

    private static bool IsUnder(string path, string root)
        => path.StartsWith(root.TrimEnd('/') + "/", StringComparison.Ordinal);

    /// <summary>
    /// "Scripts/Farm/X.cs" to "Farm/X.cs"; null for anything that could leave the scripts root. Same rule as
    /// BeastQuest's include_rel, so the files compiled are the files the owner approved.
    /// </summary>
    internal static string? RelativeUnderRoot(string written)
    {
        string p = written.Replace('\\', '/');
        if (p.Length >= 8 && p[..8].Equals("scripts/", StringComparison.OrdinalIgnoreCase))
            p = p[8..];
        string[] parts = p.Split('/').Where(c => c.Length > 0 && c != ".").ToArray();
        if (parts.Length == 0 || p.StartsWith('/') || parts.Any(c => c == ".." || c.Contains(':')))
            return null;
        return string.Join('/', parts);
    }
}

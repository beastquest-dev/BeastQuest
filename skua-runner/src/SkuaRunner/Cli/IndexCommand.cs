using System.Collections.Concurrent;
using System.Diagnostics;
using System.Globalization;
using System.Text;
using System.Text.Encodings.Web;
using System.Text.Json;
using System.Text.Json.Nodes;
using System.Text.RegularExpressions;
using SkuaRunner.Compile;
using SkuaRunner.Index;
using SkuaRunner.Runtime;

namespace SkuaRunner.Cli;

/// <summary>
/// --index: the item index of a scripts root, for BeastQuest's search by item. Every runnable script (one with a
/// ScriptMain) is read with Roslyn (see <see cref="FactFinder"/>); none is compiled to code, loaded or run.
/// Writes <c>item-index.json</c> (format <see cref="Version"/>) and <c>item-index.csv</c> into --out and prints
/// the coverage counts. Runs inside the sandbox: the scripts root and --data can only be read, --out is the
/// only folder written.
/// </summary>
internal static partial class IndexCommand
{
    /// <summary>The index format. BeastQuest reads only this version.</summary>
    public const int Version = 1;
    public const string JsonFile = "item-index.json";
    public const string CsvFile = "item-index.csv";

    [GeneratedRegex(@"public\s+void\s+ScriptMain\s*\(")]
    private static partial Regex ScriptMainPattern();

    /// <summary>Coverage of one index build.</summary>
    internal sealed record Counts(int Files, int Runnable, int Indexed, int Failed, int WithItemDirect, int WithItem, int WithQuantity, int Unknown);

    public static int Execute(CommandLine cl)
    {
        string root = Path.GetFullPath(cl.ScriptsRoot!);
        if (!Directory.Exists(root))
        {
            Terminal.Error($"skua-runner: scripts root not found: {root}");
            return ExitCodes.BadArguments;
        }
        string outDir = cl.OutDir!;
        try
        {
            Sandbox.Ensure(new SandboxPlan
            {
                ScriptsRoot = root,
                DataDir = outDir,
                // Indexing has no compile cache. Its reference tables use the same checked read-only directory.
                ReferenceTables = true,
                CacheDir = cl.RefDataDir is string data && Directory.Exists(data) ? data : null,
            });
        }
        catch (Exception e) when (e is SandboxException or IOException)
        {
            Terminal.Error($"skua-runner: {e.Message}");
            return ExitCodes.NoSandbox;
        }
        try
        {
            RefTables tables = RefTables.Load(cl.RefDataDir);
            Stopwatch sw = Stopwatch.StartNew();
            (List<ScriptFacts> scripts, Counts counts) = Build(root, tables, cl.Limit, Terminal.Error);
            JsonObject doc = ToJson(root, tables, scripts, counts, DateTime.UtcNow);
            PrivateDirectory.WriteText(Path.Combine(outDir, JsonFile), doc.ToJsonString(JsonOptions) + "\n");
            PrivateDirectory.WriteText(Path.Combine(outDir, CsvFile), ToCsv(scripts));
            Console.WriteLine(Summary(counts, sw.Elapsed));
            Console.WriteLine($"sandbox: {Sandbox.State}");
            return ExitCodes.Finished;
        }
        catch (Exception e) when (e is IOException or UnauthorizedAccessException)
        {
            Terminal.Error(e.Message);
            return ExitCodes.ScriptFailed;
        }
        finally
        {
            Sandbox.RemoveRunTemp();
        }
    }

    internal static readonly JsonSerializerOptions JsonOptions = new()
    {
        WriteIndented = true,
        // Item names keep their apostrophes and accents readable; the file is data, never HTML.
        Encoder = JavaScriptEncoder.UnsafeRelaxedJsonEscaping,
    };

    internal static string Summary(Counts c, TimeSpan elapsed) => string.Create(CultureInfo.InvariantCulture,
        $"item index: {c.Runnable} runnable scripts of {c.Files} files; {c.WithItemDirect} name an item in their own file, " +
        $"{c.WithItem} with the one-hop pass into included helpers; {c.WithQuantity} ask a fixed quantity; " +
        $"{c.Unknown} values not static (left unknown); {c.Failed} could not be read; {elapsed.TotalSeconds:0} s");

    /// <summary>Reads every runnable script under <paramref name="root"/>. Results are sorted by file.</summary>
    internal static (List<ScriptFacts> Scripts, Counts Counts) Build(string root, RefTables tables, int? limit, Action<string>? progress = null)
    {
        root = Path.GetFullPath(root);
        IncludeResolver resolver = new(root);
        SortedSet<string> selected = new(StringComparer.Ordinal);
        int seen = 0;
        long sourceBytes = 0, retained = 0, expanded = 0;
        int pathChars = 0;
        var options = new EnumerationOptions { RecurseSubdirectories = true, AttributesToSkip = FileAttributes.ReparsePoint, IgnoreInaccessible = false };
        foreach (string file in Directory.EnumerateFiles(root, "*.cs", options))
        {
            if (file.Contains($"{Path.DirectorySeparatorChar}.git{Path.DirectorySeparatorChar}", StringComparison.Ordinal)) continue;
            if (++seen > 50000 || (pathChars += file.Length) > 8 * 1024 * 1024)
                throw new IOException("Too many files for the item index");
            selected.Add(file);
            if (limit is int n && selected.Count > n) selected.Remove(selected.Max!);
        }
        List<string> files = selected.ToList();
        foreach (string file in files)
        {
            long length = new FileInfo(file).Length;
            if (length > IncludeResolver.MaxSource || (sourceBytes += length) > 256 * 1024 * 1024)
                throw new IOException("Item index source limit exceeded");
        }
        sourceBytes = 0;
        int overLimit = 0;

        ConcurrentBag<ScriptFacts> found = new();
        int runnable = 0;
        int failed = 0;
        int done = 0;
        Parallel.ForEach(files, new ParallelOptions { MaxDegreeOfParallelism = Math.Clamp(Environment.ProcessorCount - 1, 1, 4) }, (file, loop) =>
        {
            try
            {
                byte[] bytes = IncludeResolver.ReadBytes(file, IncludeResolver.MaxSource);
                if (Interlocked.Add(ref sourceBytes, bytes.Length) > 256 * 1024 * 1024)
                {
                    Interlocked.Exchange(ref overLimit, 1);
                    loop.Stop();
                    return;
                }
                if (!ScriptMainPattern().IsMatch(Encoding.UTF8.GetString(bytes)))
                    return;
                Interlocked.Increment(ref runnable);
                ResolvedScript script = resolver.Resolve(file, bytes);
                if (Interlocked.Add(ref expanded, script.InputBytes) > 8L * 1024 * 1024 * 1024)
                {
                    Interlocked.Exchange(ref overLimit, 1);
                    loop.Stop();
                    return;
                }
                ScriptFacts facts = FactFinder.Find(script, root, tables, bytes);
                long size = JsonSerializer.SerializeToUtf8Bytes(facts).Length
                    + (long)facts.Items.Count * (facts.File.Length + 128);
                if (Interlocked.Add(ref retained, size) > 32 * 1024 * 1024)
                {
                    Interlocked.Exchange(ref overLimit, 1);
                    loop.Stop();
                    return;
                }
                found.Add(facts);
            }
            catch (InputLimitException)
            {
                Interlocked.Exchange(ref overLimit, 1);
                loop.Stop();
            }
            catch (Exception e) when (e is not OutOfMemoryException)
            {
                Interlocked.Increment(ref failed);
                progress?.Invoke($"  not indexed: {Path.GetRelativePath(root, file)} ({e.GetType().Name}: {e.Message})");
            }
            finally
            {
                int d = Interlocked.Increment(ref done);
                if (d % 250 == 0)
                    progress?.Invoke($"  {d}/{files.Count}");
            }
        });
        if (overLimit != 0) throw new IOException("Item index exceeds the input or result limit");
        List<ScriptFacts> scripts = found.OrderBy(s => s.File, StringComparer.Ordinal).ToList();
        Counts counts = new(
            files.Count,
            runnable,
            scripts.Count,
            failed,
            scripts.Count(s => s.HasDirectItem),
            scripts.Count(s => s.Items.Count > 0),
            scripts.Count(s => s.Quantities.Count > 0),
            scripts.Sum(s => s.Unknown));
        return (scripts, counts);
    }

    internal static JsonObject ToJson(string root, RefTables tables, List<ScriptFacts> scripts, Counts c, DateTime generated)
    {
        JsonArray list = new();
        foreach (ScriptFacts s in scripts)
        {
            JsonArray items = new();
            foreach (ItemFact item in s.Items.Values.OrderBy(i => i.Name, StringComparer.OrdinalIgnoreCase).ThenBy(i => i.Name, StringComparer.Ordinal))
            {
                items.Add(new JsonObject
                {
                    ["name"] = item.Name,
                    ["via"] = new JsonArray(ViaNames(item).Select(v => (JsonNode)v).ToArray()),
                    ["helper"] = item.Direct ? null : item.Helpers.FirstOrDefault(),
                });
            }
            JsonArray quantities = new();
            foreach (QuantityFact q in s.Quantities.OrderBy(q => q.Line).ThenBy(q => q.Item, StringComparer.Ordinal))
            {
                quantities.Add(new JsonObject
                {
                    ["item"] = q.Item,
                    ["qty"] = q.Quantity,
                    ["from"] = q.From switch { ValueFrom.Literal => "literal", ValueFrom.Default => "default", _ => "constant" },
                    ["where"] = q.Where,
                    ["line"] = q.Line,
                });
            }
            list.Add(new JsonObject
            {
                ["file"] = s.File,
                ["sha256"] = s.Sha256,
                ["class"] = s.Class,
                ["items"] = items,
                ["maps"] = Strings(s.Maps),
                ["monsters"] = Strings(s.Monsters),
                ["quests"] = Numbers(s.Quests),
                ["shops"] = Numbers(s.Shops),
                ["merge_shops"] = Numbers(s.MergeShops),
                ["includes"] = Strings(s.Includes),
                ["quantities"] = quantities,
                ["unknown"] = s.Unknown,
            });
        }
        return new JsonObject
        {
            ["version"] = Version,
            ["generator"] = $"skua-runner {CommandLine.BuildVersion} --index",
            ["generated"] = generated.ToString("yyyy-MM-ddTHH:mm:ssZ", CultureInfo.InvariantCulture),
            // The folder's own name only: never a path from the machine that built it.
            ["scripts_root"] = Path.GetFileName(Path.GetFullPath(root).TrimEnd(Path.DirectorySeparatorChar)),
            ["tables"] = new JsonObject { ["quests"] = tables.HasQuests, ["items"] = tables.HasItems, ["shops"] = tables.HasShops },
            ["counts"] = new JsonObject
            {
                ["files"] = c.Files,
                ["runnable"] = c.Runnable,
                ["indexed"] = c.Indexed,
                ["failed"] = c.Failed,
                ["with_item_direct"] = c.WithItemDirect,
                ["with_item"] = c.WithItem,
                ["with_quantity"] = c.WithQuantity,
                ["unknown_values"] = c.Unknown,
            },
            ["scripts"] = list,
        };
    }

    /// <summary>How an item was found. "other" (passed to a helper by a parameter named for an item) is left out
    /// when a more telling way is known.</summary>
    internal static IEnumerable<string> ViaNames(ItemFact item)
        => (item.Via.Count > 1 ? item.Via.Where(v => v != Via.Other) : item.Via).Select(IndexRules.ViaName);

    private static JsonArray Strings(IEnumerable<string> values) => new(values.Select(v => (JsonNode)v).ToArray());

    private static JsonArray Numbers(IEnumerable<long> values) => new(values.Select(v => (JsonNode)v).ToArray());

    /// <summary>One row per script and item: file, sha256, item, via (";" separated), helper.</summary>
    internal static string ToCsv(List<ScriptFacts> scripts)
    {
        StringBuilder sb = new("file,sha256,item,via,helper\r\n");
        foreach (ScriptFacts s in scripts)
        {
            foreach (ItemFact item in s.Items.Values.OrderBy(i => i.Name, StringComparer.OrdinalIgnoreCase).ThenBy(i => i.Name, StringComparer.Ordinal))
            {
                string via = string.Join(";", ViaNames(item));
                string helper = item.Direct ? string.Empty : item.Helpers.FirstOrDefault() ?? string.Empty;
                sb.Append(Cell(s.File)).Append(',').Append(s.Sha256).Append(',').Append(Cell(item.Name)).Append(',')
                    .Append(Cell(via)).Append(',').Append(Cell(helper)).Append("\r\n");
            }
        }
        return sb.ToString();
    }

    /// <summary>
    /// One CSV cell. Names come from community scripts, so a cell a spreadsheet would read as a
    /// formula (starting with =, +, -, @, a tab or a carriage return, even after spaces or
    /// invisible characters) is written as text with a leading '. Cells with a comma, semicolon, quote or
    /// line break are quoted. The app and the importer use the same rule.
    /// </summary>
    internal static string Cell(string v)
    {
        string text = v.Contains(';') ? string.Join(';', v.Split(';').Select(AsText)) : AsText(v);
        return text.IndexOfAny([',', ';', '"', '\r', '\n']) >= 0 ? "\"" + text.Replace("\"", "\"\"", StringComparison.Ordinal) + "\"" : text;
    }

    private static string AsText(string v)
    {
        int i = 0;
        while (i < v.Length && Rune.TryGetRuneAt(v, i, out Rune r) && (r.Value == ' ' || FactFinder.IsFormat(r)))
            i += r.Utf16SequenceLength;
        bool formula = (v.Length > 0 && v[0] is '\t' or '\r') || (i < v.Length && v[i] is '=' or '+' or '-' or '@' or '\t' or '\r');
        return formula ? "'" + v : v;
    }
}

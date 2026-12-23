using System.Collections.Concurrent;
using System.Diagnostics;
using System.Text.Json;
using System.Text.Json.Nodes;
using System.Text.RegularExpressions;
using Microsoft.CodeAnalysis;
using Microsoft.CodeAnalysis.CSharp.Syntax;
using SkuaRunner.Compile;
using SkuaRunner.Runtime;

namespace SkuaRunner.Cli;

/// <summary>
/// --sweep: compile every .cs file under a scripts root (no run) and report how many compile cleanly and the
/// top reasons for the rest. Files without a ScriptMain (helpers like CoreBots.cs) are counted separately,
/// since only files that have one can run.
/// <para>
/// It also counts which bot interface members (IScriptInterface and everything it reaches) the code uses:
/// each file's own text only, so CoreBots.cs counts once rather than once per script that includes it.
/// "files" is how many files name the member, "uses" how many times in all.
/// </para>
/// </summary>
internal static partial class Sweep
{
    private sealed record Outcome(string File, bool HasScriptMain, bool Compiles, string? FirstErrorId, string? FirstError, string? FirstErrorFile, int Errors, CompileCause? Cause, string? Reason,
        IReadOnlyDictionary<string, int> Usage);

    [GeneratedRegex(@"public\s+void\s+ScriptMain\s*\(")]
    private static partial Regex ScriptMainPattern();

    [GeneratedRegex("'[^']*'")]
    private static partial Regex QuotedName();

    public static int Execute(CommandLine cl)
    {
        string root = Path.GetFullPath(cl.ScriptsRoot!);
        IncludeResolver resolver = new(root);
        List<string> files = Directory.EnumerateFiles(root, "*.cs", SearchOption.AllDirectories)
            .Where(f => !f.Contains($"{Path.DirectorySeparatorChar}.git{Path.DirectorySeparatorChar}", StringComparison.Ordinal))
            .Order(StringComparer.Ordinal)
            .ToList();
        if (cl.Limit is int limit)
            files = files.Take(limit).ToList();

        Stopwatch sw = Stopwatch.StartNew();
        ConcurrentBag<Outcome> outcomes = new();
        int done = 0;
        Parallel.ForEach(files, new ParallelOptions { MaxDegreeOfParallelism = Math.Max(1, Environment.ProcessorCount - 1) }, file =>
        {
            outcomes.Add(CompileOne(resolver, file));
            int n = Interlocked.Increment(ref done);
            if (n % 100 == 0)
                Terminal.Error($"  {n}/{files.Count} ({sw.Elapsed.TotalSeconds:0} s)");
        });

        List<Outcome> runnable = outcomes.Where(o => o.HasScriptMain).ToList();
        List<Outcome> helpers = outcomes.Where(o => !o.HasScriptMain).ToList();
        List<Outcome> failed = runnable.Where(o => !o.Compiles).ToList();

        Terminal.Print($"scripts root: {root}");
        Terminal.Print($"files: {outcomes.Count} ({runnable.Count} with ScriptMain, {helpers.Count} helpers/includes) in {sw.Elapsed.TotalSeconds:0} s");
        Terminal.Print($"runnable scripts that compile cleanly: {runnable.Count - failed.Count} of {runnable.Count} ({Percent(runnable.Count - failed.Count, runnable.Count)})");
        Terminal.Print($"helper files that compile on their own: {helpers.Count(h => h.Compiles)} of {helpers.Count}");
        Console.WriteLine();
        Console.WriteLine("failing scripts by likely cause:");
        foreach (var g in failed.GroupBy(o => o.Cause).OrderByDescending(g => g.Count()).ThenBy(g => g.Key))
        {
            Terminal.Print($"  {g.Count(),5}  {(g.Key is CompileCause cause ? CompileReason.Label(cause) : "the file could not be read")}");
            foreach (Outcome o in g.OrderBy(o => o.File, StringComparer.Ordinal).Take(20))
                Terminal.Print($"           {Path.GetRelativePath(root, o.File)}: {o.Reason ?? o.FirstError}");
        }
        Console.WriteLine();
        Console.WriteLine("top reasons for the failures (first error of each failing script, names in quotes folded):");
        foreach (var g in failed.GroupBy(o => $"{o.FirstErrorId}: {Fold(o.FirstError)}").OrderByDescending(g => g.Count()).Take(15))
            Terminal.Print($"  {g.Count(),5}  {g.Key}   e.g. {Path.GetRelativePath(root, g.First().File)}");
        Console.WriteLine();
        Console.WriteLine("failing scripts by the file the first error is in:");
        foreach (var g in failed.GroupBy(o => o.FirstErrorFile is null ? "?" : Path.GetRelativePath(root, o.FirstErrorFile)).OrderByDescending(g => g.Count()).Take(10))
            Terminal.Print($"  {g.Count(),5}  {g.Key}");

        List<(string Member, int Files, int Uses)> usage = outcomes
            .SelectMany(o => o.Usage)
            .GroupBy(kv => kv.Key, StringComparer.Ordinal)
            .Select(g => (g.Key, g.Count(), g.Sum(kv => kv.Value)))
            .OrderByDescending(u => u.Item2).ThenByDescending(u => u.Item3).ThenBy(u => u.Key, StringComparer.Ordinal)
            .ToList();
        Console.WriteLine();
        Terminal.Print($"bot interface members used: {usage.Count}; most used (files, uses):");
        foreach ((string member, int inFiles, int uses) in usage.Take(40))
            Terminal.Print($"  {inFiles,5} {uses,6}  {member}");

        if (cl.JsonOut is not null)
        {
            try { WriteJson(cl.JsonOut, root, outcomes.OrderBy(o => o.File, StringComparer.Ordinal).ToList(), usage, sw.Elapsed); }
            catch (Exception e) when (e is IOException or UnauthorizedAccessException)
            {
                Terminal.Error($"Cannot write report: {e.Message}");
                return ExitCodes.ScriptFailed;
            }
        }
        return ExitCodes.Finished;
    }

    /// <summary>
    /// Members of the script API's interfaces named in the file's own syntax tree, by "Interface.Member", with counts.
    /// Extension methods and members reached through a class that implements an interface are counted on the
    /// interface that declares them.
    /// </summary>
    private static Dictionary<string, int> CountUsage(CompileResult result)
    {
        Dictionary<string, int> counts = new(StringComparer.Ordinal);
        SyntaxTree? tree = result.Compilation.SyntaxTrees.FirstOrDefault(t => t.FilePath == result.Script.Main.Path);
        if (tree is null)
            return counts;
        SemanticModel model = result.Compilation.GetSemanticModel(tree);
        foreach (SimpleNameSyntax name in tree.GetRoot().DescendantNodes().OfType<SimpleNameSyntax>())
        {
            // Only the member name of a.b or a?.b, not the left side or plain locals.
            bool isMemberName = name.Parent switch
            {
                MemberAccessExpressionSyntax access => access.Name == name,
                MemberBindingExpressionSyntax binding => binding.Name == name,
                _ => false,
            };
            if (!isMemberName)
                continue;
            ISymbol? symbol = model.GetSymbolInfo(name).Symbol;
            if (symbol is IMethodSymbol { ReducedFrom: { } reduced })
                symbol = reduced;
            if (symbol is null || symbol.ContainingType is not { TypeKind: TypeKind.Interface } type)
                continue;
            if (!type.ContainingNamespace.ToDisplayString().StartsWith("Skua.Core.Interfaces", StringComparison.Ordinal))
                continue;
            string key = $"{type.Name}.{symbol.Name}";
            counts[key] = counts.GetValueOrDefault(key) + 1;
        }
        return counts;
    }

    private static Outcome CompileOne(IncludeResolver resolver, string file)
    {
        bool hasMain;
        try
        {
            ResolvedScript resolved = resolver.Resolve(file);
            hasMain = ScriptMainPattern().IsMatch(resolved.Main.Text);
            CompileResult result = new ScriptCompiler().Compile(resolved, emit: false);
            List<ScriptDiagnostic> errors = result.Errors.ToList();
            ScriptDiagnostic? first = errors.FirstOrDefault();
            CompileReason? reason = CompileReason.Find(result);
            return new Outcome(file, hasMain, result.Success, first?.Id, first?.Message, first?.File, errors.Count, reason?.Cause, reason?.Text, CountUsage(result));
        }
        catch (Exception e) when (e is IOException or UnauthorizedAccessException)
        {
            return new Outcome(file, false, false, "IO", e.Message, file, 1, null, null, new Dictionary<string, int>());
        }
    }

    private static string Fold(string? message) => message is null ? "?" : QuotedName().Replace(message, "'…'");

    private static string Percent(int part, int whole) => whole == 0 ? "n/a" : $"{100.0 * part / whole:0.0}%";

    private static void WriteJson(string path, string root, List<Outcome> outcomes, List<(string Member, int Files, int Uses)> usage, TimeSpan elapsed)
    {
        JsonArray items = new();
        foreach (Outcome o in outcomes)
        {
            items.Add(new JsonObject
            {
                ["file"] = Path.GetRelativePath(root, o.File),
                ["scriptMain"] = o.HasScriptMain,
                ["compiles"] = o.Compiles,
                ["errors"] = o.Errors,
                ["cause"] = o.Cause?.ToString(),
                ["reason"] = o.Reason,
                ["firstErrorId"] = o.FirstErrorId,
                ["firstError"] = o.FirstError,
                ["firstErrorFile"] = o.FirstErrorFile is null ? null : Path.GetRelativePath(root, o.FirstErrorFile),
            });
        }
        JsonObject doc = new()
        {
            ["root"] = root,
            ["seconds"] = Math.Round(elapsed.TotalSeconds),
            ["results"] = items,
            ["usage"] = new JsonArray(usage.Select(u => (JsonNode)new JsonObject { ["member"] = u.Member, ["files"] = u.Files, ["uses"] = u.Uses }).ToArray()),
        };
        PrivateDirectory.WriteText(path, doc.ToJsonString(new JsonSerializerOptions { WriteIndented = true }));
        Terminal.Print($"wrote {path}");
    }
}

/// <summary>--coverage: prints the generated member table (from SkuaRunner.Generators.CoverageGenerator).</summary>
internal static class CoverageCommand
{
    public static int Execute(CommandLine cl)
    {
        CoverageRow[] rows = CoverageTable.Rows;
        if (!cl.Markdown)
        {
            foreach (CoverageRow r in rows)
                Terminal.Print($"{r.Status,-11} {r.Interface}.{r.Member}{(r.Note is null ? string.Empty : "  -- " + r.Note)}");
            return ExitCodes.Finished;
        }

        Console.WriteLine("| Status | Count |");
        Console.WriteLine("|---|---|");
        foreach (CoverageStatus s in Enum.GetValues<CoverageStatus>())
            Terminal.Print($"| {s} | {rows.Count(r => r.Status == s)} |");
        Terminal.Print($"| Total | {rows.Length} |");
        foreach (IGrouping<string, CoverageRow> root in rows.GroupBy(r => r.Root).OrderBy(g => g.Key == "IScriptInterface" ? "" : g.Key, StringComparer.Ordinal))
        {
            Console.WriteLine();
            Terminal.Print($"### {root.Key}");
            Console.WriteLine();
            Console.WriteLine("| Member | Kind | Status | Note |");
            Console.WriteLine("|---|---|---|---|");
            foreach (CoverageRow r in root.OrderBy(r => r.Interface == root.Key ? 0 : 1).ThenBy(r => r.Interface, StringComparer.Ordinal).ThenBy(r => r.Member, StringComparer.Ordinal))
            {
                string member = r.Interface == root.Key ? r.Member : $"{r.Interface}.{r.Member}";
                string note = (r.Note ?? (r.Status == CoverageStatus.Default ? "interface default body, built on implemented members" : string.Empty)).Replace("|", "\\|");
                Terminal.Print($"| `{member.Replace("|", "\\|")}` | {r.Kind} | {r.Status.ToString().ToLowerInvariant()} | {note} |");
            }
        }
        return ExitCodes.Finished;
    }
}

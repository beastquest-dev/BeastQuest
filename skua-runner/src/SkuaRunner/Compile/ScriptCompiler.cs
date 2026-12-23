using System.Collections.Concurrent;
using System.Collections.Immutable;
using System.Reflection;
using Microsoft.CodeAnalysis;
using Microsoft.CodeAnalysis.CSharp;
using Microsoft.CodeAnalysis.Emit;
using Microsoft.CodeAnalysis.Text;

namespace SkuaRunner.Compile;

/// <summary>One compiler message, already mapped to a real file and 1-based line and column.</summary>
public sealed record ScriptDiagnostic(string Severity, string Id, string File, int Line, int Column, string Message)
{
    internal Location? Physical { get; init; }
    public override string ToString() => $"{File}({Line},{Column}): {Severity} {Id}: {Message}";
}

public sealed record CompileResult(
    bool Success,
    byte[]? Assembly,
    IReadOnlyList<ScriptDiagnostic> Diagnostics,
    CSharpCompilation Compilation,
    ResolvedScript Script)
{
    public IEnumerable<ScriptDiagnostic> Errors => Diagnostics.Where(d => d.Severity == "error");
}

/// <summary>
/// Compiles a resolved script with Roslyn against BeastQuest.ScriptApi.
/// <para>
/// Scripts leave out the using directives they rely on. Adding them to each file would shift every line number,
/// so here they are a separate tree of <c>global using</c> directives, which has the same effect on name lookup.
/// </para>
/// <para>
/// The main script and all includes compile as one assembly with one syntax tree per file. Two includes that
/// define the same type therefore fail here with CS0101. The sweep counts that case.
/// </para>
/// </summary>
public sealed class ScriptCompiler
{
    /// <summary>The namespaces scripts use without a using directive, grouped by framework, script API, models and libraries.</summary>
    public static readonly ImmutableArray<string> GlobalNamespaces = ImmutableArray.Create(
        "System",
        "System.Collections",
        "System.Collections.Concurrent",
        "System.Collections.Generic",
        "System.Diagnostics",
        "System.Drawing",
        "System.Dynamic",
        "System.Globalization",
        "System.IO",
        "System.Linq",
        "System.Net",
        "System.Net.Http",
        "System.Reflection",
        "System.Runtime.CompilerServices",
        "System.Text",
        "System.Text.RegularExpressions",
        "System.Threading",
        "System.Threading.Tasks",
        "System.Timers",
        "System.Windows.Forms",

        "Skua.Core",
        "Skua.Core.Interfaces",
        "Skua.Core.Options",
        "Skua.Core.Utils",

        "Skua.Core.Models",
        "Skua.Core.Models.Auras",
        "Skua.Core.Models.Factions",
        "Skua.Core.Models.Items",
        "Skua.Core.Models.Monsters",
        "Skua.Core.Models.Players",
        "Skua.Core.Models.Quests",
        "Skua.Core.Models.Servers",
        "Skua.Core.Models.Shops",
        "Skua.Core.Models.Skills",

        "CommunityToolkit.Mvvm.DependencyInjection",
        "Newtonsoft.Json",
        "Newtonsoft.Json.Linq");

    /// <summary>
    /// Names two of those namespaces share, with the one scripts mean: what Bot.ShowMessageBox returns, and the
    /// delegate a window's Invoke takes. Older scripts write both without a namespace.
    /// </summary>
    private const string SettledNames = """
        global using DialogResult = Skua.Core.Models.DialogResult;
        global using MethodInvoker = System.Windows.Forms.MethodInvoker;

        """;

    private const string GlobalUsingsPath = "<skua-runner global usings>";

    private static readonly Lazy<ImmutableArray<MetadataReference>> BaseReferences = new(LoadBaseReferences);

    private static readonly CSharpParseOptions ParseOptions = new(LanguageVersion.Latest, DocumentationMode.None);

    private static readonly CSharpCompilationOptions CompilationOptions = new(
        OutputKind.DynamicallyLinkedLibrary,
        optimizationLevel: OptimizationLevel.Release,
        concurrentBuild: true,
        deterministic: true,
        nullableContextOptions: NullableContextOptions.Disable,
        allowUnsafe: false);

    /// <summary>
    /// The compilation of a resolved script, with nothing bound yet: no diagnostics are computed and nothing is
    /// emitted. The item index asks it only about the calls it reads, which is far cheaper than a full compile.
    /// </summary>
    public CSharpCompilation CreateCompilation(ResolvedScript script)
    {
        List<SyntaxTree> trees = new()
        {
            CSharpSyntaxTree.ParseText(
                SourceText.From(string.Concat(GlobalNamespaces.Select(n => $"global using {n};\n")) + SettledNames, System.Text.Encoding.UTF8),
                ParseOptions,
                GlobalUsingsPath),
        };
        foreach (SourceFile source in script.AllSources)
            trees.Add(Parse(source));

        List<MetadataReference> references = new(BaseReferences.Value);
        foreach (string reference in script.References)
            references.Add(MetadataReference.CreateFromImage(script.ReferenceImages[reference], filePath: reference));

        string assemblyName = "SkuaScript_" + Path.GetFileNameWithoutExtension(script.Main.Path).Replace(' ', '_') + "_" + Guid.NewGuid().ToString("N")[..8];
        return CSharpCompilation.Create(assemblyName, trees, references, CompilationOptions);
    }

    public CompileResult Compile(ResolvedScript script, bool emit = true)
    {
        CSharpCompilation compilation = CreateCompilation(script);

        List<ScriptDiagnostic> diagnostics = new();
        foreach (MissingInclude miss in script.Missing)
            diagnostics.Add(miss.NotSource
                ? new ScriptDiagnostic("warning", "SKUA002", miss.FromFile, miss.Line, 1, $"include refused, only .cs files can be included: {miss.Directive}")
                : miss.Refused
                ? new ScriptDiagnostic("warning", "SKUA002", miss.FromFile, miss.Line, 1, $"include refused, it would leave the scripts root: {miss.Directive}")
                : new ScriptDiagnostic("warning", "SKUA001", miss.FromFile, miss.Line, 1, $"include not found: {miss.Directive}"));

        if (!emit)
        {
            ImmutableArray<Diagnostic> found = compilation.GetDiagnostics();
            diagnostics.AddRange(found.Where(Relevant).Select(Map));
            return new CompileResult(!found.Any(d => d.Severity == DiagnosticSeverity.Error), null, diagnostics, compilation, script);
        }

        using MemoryStream stream = new();
        EmitResult result = compilation.Emit(stream, options: new EmitOptions(debugInformationFormat: DebugInformationFormat.Embedded));
        diagnostics.AddRange(result.Diagnostics.Where(Relevant).Select(Map));
        return new CompileResult(result.Success, result.Success ? stream.ToArray() : null, diagnostics, compilation, script);
    }

    /// <summary>
    /// Parsed include files are reused across compilations in one process (the sweep compiles CoreBots.cs
    /// almost 2,000 times). A cached tree is used only when the file text is identical.
    /// </summary>
    private static readonly ConcurrentDictionary<string, (string Text, SyntaxTree Tree)> TreeCache = new(StringComparer.Ordinal);

    private static long _cachedChars;

    private static SyntaxTree Parse(SourceFile source)
    {
        if (TreeCache.TryGetValue(source.Path, out (string Text, SyntaxTree Tree) hit) && string.Equals(hit.Text, source.Text, StringComparison.Ordinal))
            return hit.Tree;
        SyntaxTree tree = CSharpSyntaxTree.ParseText(SourceText.From(source.Text, System.Text.Encoding.UTF8), ParseOptions, source.Path);
        if (!source.IsMain)
        {
            lock (TreeCache)
            {
                if (_cachedChars + source.Text.Length > 16 * 1024 * 1024)
                {
                    TreeCache.Clear();
                    _cachedChars = 0;
                }
                _cachedChars += source.Text.Length;
                TreeCache[source.Path] = (source.Text, tree);
            }
        }
        return tree;
    }

    private static bool Relevant(Diagnostic d) =>
        d.Severity == DiagnosticSeverity.Error || (d.Severity == DiagnosticSeverity.Warning && d.WarningLevel <= 1);

    private static ScriptDiagnostic Map(Diagnostic d)
    {
        FileLinePositionSpan span = d.Location.GetMappedLineSpan();
        string file = d.Location.IsInSource ? span.Path : "<no file>";
        return new ScriptDiagnostic(
            d.Severity == DiagnosticSeverity.Error ? "error" : "warning",
            d.Id,
            file,
            span.StartLinePosition.Line + 1,
            span.StartLinePosition.Character + 1,
            d.GetMessage(System.Globalization.CultureInfo.InvariantCulture)) { Physical = d.Location };
    }

    /// <summary>
    /// The framework's own assemblies plus the script-facing libraries. The runner's own assembly and Roslyn are
    /// left out on purpose so scripts cannot reach the runner's internals by name.
    /// </summary>
    private static ImmutableArray<MetadataReference> LoadBaseReferences()
    {
        string frameworkDir = Path.GetDirectoryName(typeof(object).Assembly.Location)!;
        List<MetadataReference> refs = new();
        foreach (string dll in Directory.EnumerateFiles(frameworkDir, "*.dll"))
        {
            if (!IsManagedAssembly(dll))
                continue;
            refs.Add(MetadataReference.CreateFromFile(dll));
        }

        Assembly[] scriptFacing =
        {
            typeof(Skua.Core.Interfaces.IScriptInterface).Assembly,
            typeof(Newtonsoft.Json.JsonConvert).Assembly,
            typeof(CommunityToolkit.Mvvm.DependencyInjection.Ioc).Assembly,
        };
        foreach (Assembly a in scriptFacing)
            refs.Add(MetadataReference.CreateFromFile(a.Location));
        return refs.ToImmutableArray();
    }

    private static bool IsManagedAssembly(string path)
    {
        try
        {
            AssemblyName.GetAssemblyName(path);
            return true;
        }
        catch (BadImageFormatException)
        {
            return false;
        }
    }
}

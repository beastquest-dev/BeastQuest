#:package Microsoft.CodeAnalysis.CSharp@5.12.0
#:package Newtonsoft.Json@13.0.4
#:package CommunityToolkit.Mvvm@8.4.0
#:property PublishAot=false
#:property Nullable=disable
// Compiles every community script against Declarations.cs (our own, inferred declarations; no Skua
// file is read or referenced) and prints JSON: what does not compile, and which declared types and
// members each script uses. Run by scripts/skua-api-usage.ts.
//
//   dotnet run Usage.cs -- <scripts root> <Declarations.cs>
using System.Collections.Concurrent;
using System.Text.Json;
using Microsoft.CodeAnalysis;
using Microsoft.CodeAnalysis.CSharp;
using Microsoft.CodeAnalysis.CSharp.Syntax;

string root = Path.GetFullPath(args[0]);
var parse = new CSharpParseOptions(LanguageVersion.Latest, DocumentationMode.None);
var options = new CSharpCompilationOptions(OutputKind.DynamicallyLinkedLibrary, nullableContextOptions: NullableContextOptions.Disable);

var references = new List<MetadataReference>();
foreach (string dll in Directory.EnumerateFiles(Path.GetDirectoryName(typeof(object).Assembly.Location), "*.dll"))
{
    try { System.Reflection.AssemblyName.GetAssemblyName(dll); references.Add(MetadataReference.CreateFromFile(dll)); }
    catch (BadImageFormatException) { }
}
references.Add(MetadataReference.CreateFromFile(typeof(Newtonsoft.Json.JsonConvert).Assembly.Location));
references.Add(MetadataReference.CreateFromFile(typeof(CommunityToolkit.Mvvm.DependencyInjection.Ioc).Assembly.Location));

var declarations = CSharpCompilation.Create("ScriptApi",
    new[] { CSharpSyntaxTree.ParseText(File.ReadAllText(args[1]), parse, args[1]) }, references, options);
var broken = declarations.GetDiagnostics().Where(d => d.Severity == DiagnosticSeverity.Error).ToList();
if (broken.Count > 0)
{
    foreach (var d in broken) Console.Error.WriteLine(d);
    return 2;
}
references.Add(declarations.ToMetadataReference());

// The namespaces a script sees without a using line; one that is not declared yet is left out.
string[] global = """
    System System.Collections System.Collections.Concurrent System.Collections.Generic System.Diagnostics System.Drawing
    System.Dynamic System.Globalization System.IO System.Linq System.Net System.Net.Http System.Reflection
    System.Runtime.CompilerServices System.Text System.Text.RegularExpressions System.Threading System.Threading.Tasks
    System.Timers System.Windows.Forms Skua.Core Skua.Core.Interfaces Skua.Core.Models Skua.Core.Models.Items
    Skua.Core.Models.Monsters Skua.Core.Models.Players Skua.Core.Models.Quests Skua.Core.Models.Servers
    Skua.Core.Models.Shops Skua.Core.Models.Skills Skua.Core.Models.Auras Skua.Core.Models.Factions Skua.Core.Options
    Skua.Core.Utils CommunityToolkit.Mvvm.DependencyInjection Newtonsoft.Json Newtonsoft.Json.Linq
    """.Split((char[])null, StringSplitOptions.RemoveEmptyEntries);
var probe = CSharpCompilation.Create("probe", null, references, options);
var usings = CSharpSyntaxTree.ParseText(string.Concat(global.Where(Exists).Select(n => $"global using {n};\n")), parse, "usings");
bool Exists(string name)
{
    INamespaceSymbol at = probe.GlobalNamespace;
    foreach (string part in name.Split('.'))
        if ((at = at.GetNamespaceMembers().FirstOrDefault(n => n.Name == part)) is null) return false;
    return true;
}

var files = new DirectoryInfo(root).EnumerateFiles("*", SearchOption.AllDirectories)
    .Where(f => f.Extension.Equals(".cs", StringComparison.OrdinalIgnoreCase))
    .Select(f => f.FullName).Order(StringComparer.Ordinal).ToList();
var trees = new ConcurrentDictionary<string, SyntaxTree>();
SyntaxTree Tree(string path) => trees.GetOrAdd(path, p => CSharpSyntaxTree.ParseText(File.ReadAllText(p), parse, p));

// "//cs_include Scripts/CoreBots.cs": looked up under the root, once per file name.
List<string> Includes(string main)
{
    var seen = new HashSet<string>(StringComparer.OrdinalIgnoreCase) { Path.GetFileName(main) };
    var found = new List<string>();
    var pending = new Queue<string>(new[] { main });
    while (pending.TryDequeue(out string file))
        foreach (string line in File.ReadLines(file))
        {
            string t = line.Trim();
            if (file != main && t.StartsWith("using", StringComparison.Ordinal)) break;
            if (!t.StartsWith("//cs_include ", StringComparison.Ordinal)) continue;
            string rel = t["//cs_include ".Length..].Trim().Replace('\\', '/');
            if (rel.StartsWith("scripts/", StringComparison.OrdinalIgnoreCase)) rel = rel[8..];
            string path = Path.GetFullPath(Path.Combine(root, rel));
            if (path.StartsWith(root + "/", StringComparison.Ordinal) && File.Exists(path) && seen.Add(Path.GetFileName(path)))
            {
                found.Add(path);
                pending.Enqueue(path);
            }
        }
    return found;
}

var errors = new ConcurrentBag<(string File, int Line, string Id, string Message, string Text)>();
var includes = new ConcurrentDictionary<string, string[]>();
var uses = new ConcurrentDictionary<string, ConcurrentDictionary<string, int>>();
Parallel.ForEach(files, file =>
{
    SyntaxTree main = Tree(file);
    List<string> included = Includes(file);
    includes[Path.GetRelativePath(root, file)] = included.Select(p => Path.GetRelativePath(root, p)).ToArray();
    var compilation = CSharpCompilation.Create("script", included.Select(Tree).Append(main).Append(usings), references, options);
    SemanticModel model = compilation.GetSemanticModel(main);
    string rel = Path.GetRelativePath(root, file);
    foreach (var d in model.GetDiagnostics().Where(d => d.Severity == DiagnosticSeverity.Error))
    {
        int line = d.Location.GetLineSpan().StartLinePosition.Line;
        errors.Add((rel, line + 1, d.Id, d.GetMessage(System.Globalization.CultureInfo.InvariantCulture), main.GetText().Lines[line].ToString().Trim()));
    }
    void Use(ISymbol symbol)
    {
        if (symbol is IMethodSymbol { ReducedFrom: { } from }) symbol = from;
        if (symbol is IMethodSymbol { AssociatedSymbol: not null }) return; // event += and -=, counted by the event's name
        symbol = symbol?.OriginalDefinition;
        if (symbol is null || symbol is INamespaceSymbol or IParameterSymbol or ITypeParameterSymbol
            || symbol.ContainingAssembly?.Name != "ScriptApi") return;
        string id = symbol.GetDocumentationCommentId();
        if (id is not null) uses.GetOrAdd(id, _ => new()).AddOrUpdate(rel, 1, (_, n) => n + 1);
    }
    foreach (SyntaxNode node in main.GetRoot().DescendantNodes())
        switch (node)
        {
            case SimpleNameSyntax or BaseObjectCreationExpressionSyntax or ElementAccessExpressionSyntax or ConstructorInitializerSyntax:
                Use(model.GetSymbolInfo(node).Symbol);
                break;
            case AssignmentExpressionSyntax or BinaryExpressionSyntax:
                Use(model.GetSymbolInfo(node).Symbol);
                break;
            case ForEachStatementSyntax each:
                Use(model.GetForEachStatementInfo(each).GetEnumeratorMethod);
                break;
        }
});

Console.WriteLine(JsonSerializer.Serialize(new
{
    scripts = files.Count,
    errors = errors.OrderBy(e => e.File, StringComparer.Ordinal).ThenBy(e => e.Line).ThenBy(e => e.Message, StringComparer.Ordinal).Select(e => new { file = e.File, line = e.Line, id = e.Id, message = e.Message, text = e.Text }),
    uses = uses.OrderBy(u => u.Key, StringComparer.Ordinal).ToDictionary(u => u.Key, u => u.Value.OrderBy(f => f.Key, StringComparer.Ordinal).ToDictionary(f => f.Key, f => f.Value)),
    includes = includes.OrderBy(i => i.Key, StringComparer.Ordinal).ToDictionary(i => i.Key, i => i.Value),
    declared = Declared(declarations.Assembly.GlobalNamespace).Select(s => new { id = s.GetDocumentationCommentId(), ns = s.ContainingNamespace.ToDisplayString(), type = s.ContainingType?.GetDocumentationCommentId(), line = SourceLine(s) }),
}));
return 0;

static string SourceLine(ISymbol s)
{
    Location at = s.Locations[0];
    return at.SourceTree.GetText().Lines[at.GetLineSpan().StartLinePosition.Line].ToString().Trim();
}

static IEnumerable<ISymbol> Declared(INamespaceOrTypeSymbol at)
{
    foreach (ISymbol s in at.GetMembers())
    {
        if (s.IsImplicitlyDeclared || s is IMethodSymbol { AssociatedSymbol: not null }) continue;
        if (s is not INamespaceSymbol) yield return s;
        if (s is INamespaceOrTypeSymbol inner)
            foreach (ISymbol d in Declared(inner)) yield return d;
    }
}

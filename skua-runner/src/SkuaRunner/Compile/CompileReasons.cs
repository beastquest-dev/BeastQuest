using System.Collections.Immutable;
using System.Text.RegularExpressions;
using Microsoft.CodeAnalysis;
using Microsoft.CodeAnalysis.CSharp.Syntax;

namespace SkuaRunner.Compile;

/// <summary>What kept a script from compiling, for grouping failures.</summary>
public enum CompileCause
{
    /// <summary>An include names a file that is not in the library, or one outside it.</summary>
    MissingInclude,
    /// <summary>The library has the file that defines a name, but the script does not include it.</summary>
    FileNotIncluded,
    /// <summary>The script calls a shared library file in a way that file does not offer.</summary>
    LibraryMismatch,
    /// <summary>The script uses something BeastQuest's script API does not have.</summary>
    NotSupported,
    /// <summary>The text is not valid C#.</summary>
    Syntax,
    /// <summary>Any other mistake in the script itself.</summary>
    ScriptMistake,
}

/// <summary>
/// The likely cause of a failed compile in plain words. The compiler reports symptoms: an include that is not
/// there shows up as a dozen unknown names, none of which say "include".
/// </summary>
public sealed partial record CompileReason(CompileCause Cause, string Text, ScriptDiagnostic Error)
{
    [GeneratedRegex("'([^']*)'")]
    private static partial Regex Quoted();

    private static readonly ImmutableHashSet<string> UnknownNameIds = ImmutableHashSet.Create("CS0246", "CS0103", "CS0234");
    private static readonly ImmutableHashSet<string> UnknownMemberIds = ImmutableHashSet.Create("CS1061", "CS0117");

    public static string Label(CompileCause cause) => cause switch
    {
        CompileCause.MissingInclude => "an included file is not in the library",
        CompileCause.FileNotIncluded => "a library file is used but not included",
        CompileCause.LibraryMismatch => "the script does not match the library file it calls",
        CompileCause.NotSupported => "BeastQuest does not support something it uses",
        CompileCause.Syntax => "the text is not valid C#",
        _ => "another mistake in the script",
    };

    /// <summary>
    /// The errors to show, the likely cause first and worded plainly. The compiler's own text stays behind it,
    /// and every line keeps the "file(line,column): error id: message" form BeastQuest reads.
    /// </summary>
    public static IReadOnlyList<ScriptDiagnostic> Report(CompileResult result)
    {
        List<ScriptDiagnostic> errors = result.Errors.ToList();
        if (Find(result) is not CompileReason reason)
            return errors;
        ScriptDiagnostic first = reason.Error with { Severity = "error", Message = $"{reason.Text} [{reason.Error.Message}]" };
        errors.Remove(reason.Error);
        errors.Insert(0, first);
        return errors;
    }

    /// <summary>The likely cause, or null when the script compiled.</summary>
    public static CompileReason? Find(CompileResult result)
    {
        List<ScriptDiagnostic> errors = result.Errors.ToList();
        if (errors.Count == 0)
            return null;

        List<string> unknown = errors.Where(e => UnknownNameIds.Contains(e.Id)).Select(e => Names(e).FirstOrDefault() ?? string.Empty).ToList();
        if (unknown.Count > 0 && result.Script.Missing.Count > 0)
        {
            MissingInclude miss = result.Script.Missing.FirstOrDefault(m => unknown.Contains(Path.GetFileNameWithoutExtension(IncludedPath(m))))
                                  ?? result.Script.Missing[0];
            string path = IncludedPath(miss);
            string text = miss.NotSource
                ? $"This file includes {path}, which is not a .cs file, so it was not read."
                : miss.Refused
                ? $"This file includes {path}, which is outside the script library, so it was not read."
                : $"This file includes {path}, which is not in the script library.";
            return new(CompileCause.MissingInclude, text, result.Diagnostics.First(d =>
                d.Id is "SKUA001" or "SKUA002" && d.File == miss.FromFile && d.Line == miss.Line));
        }

        HashSet<(string, int, int)> syntax = result.Compilation.SyntaxTrees
            .SelectMany(t => t.GetDiagnostics()).Where(d => d.Severity == DiagnosticSeverity.Error)
            .Select(d => d.Location.GetMappedLineSpan())
            .Select(s => (s.Path, s.StartLinePosition.Line + 1, s.StartLinePosition.Character + 1)).ToHashSet();
        if (errors.Find(e => syntax.Contains((e.File, e.Line, e.Column))) is ScriptDiagnostic typo)
            return new(CompileCause.Syntax, "This line is not valid C#, so the script cannot be read past it.", typo);

        // A later error can be the telling one: an unknown type often makes the first line that uses it fail oddly.
        return errors.Select(e => Explain(result, e)).OfType<CompileReason>().FirstOrDefault()
               ?? new(CompileCause.ScriptMistake, "The script has a mistake on this line.", errors[0]);
    }

    private static CompileReason? Explain(CompileResult result, ScriptDiagnostic error)
    {
        string[] names = Names(error);
        if (UnknownNameIds.Contains(error.Id) && names.Length > 0)
        {
            if (error.Id == "CS0234" && names.Length > 1 && names[1].StartsWith("Skua.", StringComparison.Ordinal))
                return new(CompileCause.NotSupported, $"The script uses {names[1]}.{names[0]}, which BeastQuest does not have.", error);
            if (LibraryFile(result.Script, names[0]) is string file)
                return new(CompileCause.FileNotIncluded, $"The script uses {names[0]} but does not include Scripts/{file}.", error);
            return new(CompileCause.ScriptMistake, $"The script uses {names[0]}, but none of its files define it.", error);
        }
        if (UnknownMemberIds.Contains(error.Id) && names.Length > 1)
        {
            INamedTypeSymbol? type = TypeNamed(result.Compilation, names[0]);
            return SpelledAs(type, names[1]) is string right
                ? new(CompileCause.ScriptMistake, $"The script writes {names[0]}.{names[1]}, but it is spelled {right}.", error)
                : Mismatch(result, error, type, $"{names[0]}.{names[1]}");
        }
        if (CalledMethod(result, error) is IMethodSymbol method)
            return Mismatch(result, error, method.ContainingType, $"{method.ContainingType.Name}.{method.Name}", "with different values than it takes");
        return null;
    }

    /// <summary>The member that differs from the written name only in its capitals, or null.</summary>
    private static string? SpelledAs(INamedTypeSymbol? type, string written)
    {
        IEnumerable<INamedTypeSymbol> family = type?.AllInterfaces ?? Enumerable.Empty<INamedTypeSymbol>();
        for (INamedTypeSymbol? t = type; t is not null; t = t.BaseType)
            family = family.Append(t);
        return family.SelectMany(t => t.GetMembers())
            .FirstOrDefault(m => m.CanBeReferencedByName && m.Name.Equals(written, StringComparison.OrdinalIgnoreCase))?.Name;
    }

    private static CompileReason? Mismatch(CompileResult result, ScriptDiagnostic error, INamedTypeSymbol? type, string member, string? how = null)
    {
        if (type is null)
            return null;
        string? home = type.DeclaringSyntaxReferences.FirstOrDefault()?.SyntaxTree.FilePath;
        if (home is not null)
        {
            if (home == error.File)
                return null; // its own class: an ordinary mistake
            string file = Path.GetRelativePath(result.Script.ScriptsRoot, home);
            string text = how is null
                ? $"The script uses {member}, which Scripts/{file} does not have. They are probably from different versions of the library."
                : $"The script calls {member} from Scripts/{file} {how}. They are probably from different versions of the library.";
            return new(CompileCause.LibraryMismatch, text, error);
        }
        if (type.ContainingAssembly?.Name != typeof(Skua.Core.Interfaces.IScriptInterface).Assembly.GetName().Name)
            return null;
        return new(CompileCause.NotSupported, how is null
            ? $"The script uses {member}, which BeastQuest does not have."
            : $"The script calls {member} in a form BeastQuest does not have.", error);
    }

    private static string[] Names(ScriptDiagnostic error) => Quoted().Matches(error.Message).Select(m => m.Groups[1].Value).ToArray();

    private static string IncludedPath(MissingInclude miss) =>
        miss.Directive.Split((char[]?)null, 2, StringSplitOptions.RemoveEmptyEntries)[1].Trim('"');

    /// <summary>The type a compiler message names: one of the script's own files first, then the script API.</summary>
    private static INamedTypeSymbol? TypeNamed(Compilation compilation, string written)
    {
        string name = written.Split('<')[0].Split('.').Last();
        if (compilation.GetSymbolsWithName(name, SymbolFilter.Type).OfType<INamedTypeSymbol>().FirstOrDefault() is INamedTypeSymbol own)
            return own;
        Type? api = typeof(Skua.Core.Interfaces.IScriptInterface).Assembly.GetExportedTypes().FirstOrDefault(t => t.Name.Split('`')[0] == name);
        return api is null ? null : compilation.GetTypeByMetadataName(api.FullName!);
    }

    /// <summary>The method a wrong call was meant for, when the error sits on a call or one of its arguments.</summary>
    private static IMethodSymbol? CalledMethod(CompileResult result, ScriptDiagnostic error)
    {
        if (error.Id is not ("CS1501" or "CS1503" or "CS1739" or "CS7036" or "CS1744"))
            return null;
        if (error.Physical?.SourceTree is not SyntaxTree tree) return null;
        int at = error.Physical.SourceSpan.Start;
        if ((uint)at >= (uint)tree.Length) return null;
        InvocationExpressionSyntax? call = tree.GetRoot().FindToken(at).Parent?.AncestorsAndSelf().OfType<InvocationExpressionSyntax>().FirstOrDefault();
        if (call is null)
            return null;
        SymbolInfo found = result.Compilation.GetSemanticModel(tree).GetSymbolInfo(call);
        return (found.Symbol ?? found.CandidateSymbols.FirstOrDefault()) as IMethodSymbol;
    }

    /// <summary>The library file named after a type, relative to the scripts root. Looks at names only, never at contents.</summary>
    private static string? LibraryFile(ResolvedScript script, string type)
    {
        if (type.Length == 0 || type.Any(c => !char.IsLetterOrDigit(c) && c != '_') || !Directory.Exists(script.ScriptsRoot))
            return null;
        EnumerationOptions quiet = new() { RecurseSubdirectories = true, IgnoreInaccessible = true, MatchCasing = MatchCasing.CaseSensitive };
        string? file = Directory.EnumerateFiles(script.ScriptsRoot, type + ".cs", quiet).Order(StringComparer.Ordinal).FirstOrDefault();
        return file is null || script.AllSources.Any(s => s.Path == file) ? null : Path.GetRelativePath(script.ScriptsRoot, file);
    }
}

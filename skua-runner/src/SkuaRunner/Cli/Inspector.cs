using System.Text.Json;
using System.Text.Json.Nodes;
using Microsoft.CodeAnalysis;
using Microsoft.CodeAnalysis.CSharp;
using Microsoft.CodeAnalysis.CSharp.Syntax;
using SkuaRunner.Compile;

namespace SkuaRunner.Cli;

/// <summary>One thing the script would touch, with where it is.</summary>
internal sealed record Finding(string Kind, string What, string File, int Line, bool Risk);

/// <summary>
/// --inspect: compile the script (no run) and walk every file with the semantic model, listing includes,
/// packets, shop loads, and use of network, process, file, reflection, dynamic-loading and native-code
/// APIs. Network, process start, native code (P/Invoke, extern, function pointers, Marshal), reflection
/// (System.Reflection, Activator, Type.GetMethod and the like), dynamic loading or code generation
/// (Assembly.Load, AssemblyLoadContext, Reflection.Emit, expression Compile, module initializers) and
/// late-bound dynamic calls are flagged as risks, whether called, passed as a method group or read as a
/// property.
/// </summary>
internal static class Inspector
{
    /// <summary>
    /// Types whose use is listed, by namespace or type prefix (first match wins). Risk: network, process
    /// start, native code, reflection and dynamic loading or code generation. Not risk: files, environment.
    /// </summary>
    private static readonly (string Prefix, string Kind, bool Risk)[] ApiRules =
    {
        ("System.Net.Http.", "network", true),
        ("System.Net.WebClient", "network", true),
        ("System.Net.WebRequest", "network", true),
        ("System.Net.HttpWebRequest", "network", true),
        ("System.Net.FtpWebRequest", "network", true),
        ("System.Net.FileWebRequest", "network", true),
        ("System.Net.WebProxy", "network", true),
        ("System.Net.Sockets.", "network", true),
        ("System.Net.Dns", "network", true),
        ("System.Net.WebSockets.", "network", true),
        ("System.Net.NetworkInformation.", "network", true),
        ("System.Net.Mail.", "network", true),
        ("System.Net.Security.", "network", true),
        ("System.Net.Quic.", "network", true),
        ("System.Diagnostics.Process", "process", true),
        ("System.Runtime.InteropServices.Marshal", "native", true),
        ("System.Runtime.InteropServices.NativeLibrary", "native", true),
        ("System.Runtime.InteropServices.NativeMemory", "native", true),
        ("System.Runtime.CompilerServices.Unsafe", "native", true),
        ("System.Reflection.Assembly", "loading", true),
        ("System.Reflection.Emit.", "loading", true),
        ("System.Reflection.Metadata.", "loading", true),
        ("System.Runtime.Loader.", "loading", true),
        ("System.AppDomain", "loading", true),
        ("System.Reflection.", "reflection", true),
        ("System.Activator", "reflection", true),
        ("System.IO.File", "file", false),
        ("System.IO.Directory", "file", false),
        ("System.IO.FileStream", "file", false),
        ("System.IO.StreamWriter", "file", false),
        ("System.IO.StreamReader", "file", false),
        ("System.IO.FileInfo", "file", false),
        ("System.IO.DirectoryInfo", "file", false),
        ("System.Environment", "environment", false),
    };

    /// <summary>Members that reflect or load code on types that are otherwise ordinary (System.Type, delegates, expression trees).</summary>
    private static readonly (string Type, string[] Members, string Kind)[] MemberRules =
    {
        ("System.Type", new[]
        {
            "GetType", "GetMethod", "GetMethods", "GetField", "GetFields", "GetProperty", "GetProperties", "GetMember",
            "GetMembers", "GetConstructor", "GetConstructors", "GetEvent", "GetEvents", "GetNestedType", "GetNestedTypes",
            "GetInterface", "GetInterfaces", "InvokeMember", "MakeGenericType", "GetTypeFromHandle", "GetTypeFromProgID",
            "GetTypeFromCLSID", "Assembly", "Module", "TypeInitializer",
        }, "reflection"),
        ("System.Delegate", new[] { "CreateDelegate", "DynamicInvoke", "Method" }, "reflection"),
        ("System.MulticastDelegate", new[] { "DynamicInvoke", "Method" }, "reflection"),
        ("System.Linq.Expressions.LambdaExpression", new[] { "Compile", "CompileToMethod" }, "loading"),
        ("System.Linq.Expressions.Expression", new[] { "Compile" }, "loading"),
        ("System.RuntimeMethodHandle", new[] { "GetFunctionPointer" }, "native"),
        ("System.Runtime.CompilerServices.RuntimeHelpers", new[] { "RunClassConstructor", "RunModuleConstructor", "GetUninitializedObject" }, "reflection"),
    };

    /// <summary>Attributes that bind native code or run code as the script assembly loads.</summary>
    private static readonly (string Type, string Kind)[] AttributeRules =
    {
        ("System.Runtime.InteropServices.DllImportAttribute", "native"),
        ("System.Runtime.InteropServices.LibraryImportAttribute", "native"),
        ("System.Runtime.InteropServices.UnmanagedCallersOnlyAttribute", "native"),
        ("System.Runtime.InteropServices.UnmanagedFunctionPointerAttribute", "native"),
        ("System.Runtime.InteropServices.DefaultDllImportSearchPathsAttribute", "native"),
        ("System.Runtime.CompilerServices.ModuleInitializerAttribute", "loading"),
    };


    private static readonly HashSet<string> ShopLoadMethods = new(StringComparer.Ordinal)
    {
        "Load", "LoadAndBuyItem", "EnsureLoadAndBuyItem", "LoadHairShop",
    };

    public static int Execute(CommandLine cl)
    {
        ResolvedScript resolved;
        try
        {
            resolved = new IncludeResolver(cl.ScriptsRoot!).Resolve(cl.ScriptPath!);
        }
        catch (Exception e) when (e is IOException or UnauthorizedAccessException)
        {
            Terminal.Error($"skua-runner: {e.Message}");
            return ExitCodes.CompileError;
        }
        CompileResult compiled = new ScriptCompiler().Compile(resolved, emit: false);
        List<Finding> findings = Inspect(compiled);
        if (cl.Json)
            Console.WriteLine(ToJson(resolved, compiled, findings).ToJsonString(new JsonSerializerOptions { WriteIndented = true }));
        else
            Print(resolved, compiled, findings);
        return compiled.Success ? ExitCodes.Finished : ExitCodes.CompileError;
    }

    internal static List<Finding> Inspect(CompileResult compiled)
    {
        List<Finding> findings = new();
        foreach (SyntaxTree tree in compiled.Compilation.SyntaxTrees)
        {
            if (!File.Exists(tree.FilePath))
                continue;
            SemanticModel model = compiled.Compilation.GetSemanticModel(tree);
            SyntaxNode root = tree.GetRoot();
            string file = tree.FilePath;
            foreach (SyntaxNode node in root.DescendantNodes())
            {
                switch (node)
                {
                    case LiteralExpressionSyntax lit when lit.IsKind(SyntaxKind.StringLiteralExpression) && lit.Token.ValueText.Contains("%xt%", StringComparison.Ordinal):
                        findings.Add(new Finding("packet", lit.Token.ValueText, file, Line(lit), false));
                        break;
                    case InterpolatedStringExpressionSyntax interp when interp.Contents.ToString().Contains("%xt%", StringComparison.Ordinal):
                        findings.Add(new Finding("packet", interp.Contents.ToString(), file, Line(interp), false));
                        break;
                    case InvocationExpressionSyntax call:
                        InspectCall(model, call, file, findings);
                        break;
                    case ObjectCreationExpressionSyntax or ImplicitObjectCreationExpressionSyntax:
                        if (model.GetSymbolInfo(node).Symbol is IMethodSymbol ctor)
                            AddApi(ctor.ContainingType, null, "new " + ctor.ContainingType.Name, file, Line(node), findings);
                        break;
                    case AttributeSyntax attr:
                        InspectAttribute(model, attr, file, findings);
                        break;
                    case MethodDeclarationSyntax method when method.Modifiers.Any(SyntaxKind.ExternKeyword):
                        findings.Add(new Finding("native", $"extern method {method.Identifier.ValueText}", file, Line(method), true));
                        break;
                    case LocalFunctionStatementSyntax local when local.Modifiers.Any(SyntaxKind.ExternKeyword):
                        findings.Add(new Finding("native", $"extern method {local.Identifier.ValueText}", file, Line(local), true));
                        break;
                    case FunctionPointerTypeSyntax pointer:
                        findings.Add(new Finding("native", $"function pointer {pointer}", file, Line(pointer), true));
                        break;
                    case UnsafeStatementSyntax unsafeBlock:
                        findings.Add(new Finding("native", "unsafe block", file, Line(unsafeBlock), true));
                        break;
                    case MemberAccessExpressionSyntax access when !IsInvoked(access) && !InNameof(model, access):
                        InspectReference(model, access, file, findings);
                        break;
                    case IdentifierNameSyntax id when !IsInvoked(id) && !InNameof(model, id) && !IsMemberName(id):
                        InspectReference(model, (ExpressionSyntax)node, file, findings);
                        break;
                }
            }
        }
        // One finding per thing per line: a chain such as AppDomain.CurrentDomain.GetAssemblies() is seen twice.
        return findings.Distinct().ToList();
    }

    /// <summary>Whether the expression is what an invocation calls (its finding comes from the invocation).</summary>
    private static bool IsInvoked(ExpressionSyntax e) => e.Parent is InvocationExpressionSyntax inv && inv.Expression == e;

    /// <summary>The name half of a member access (its finding comes from the member access).</summary>
    private static bool IsMemberName(IdentifierNameSyntax id) => id.Parent is MemberAccessExpressionSyntax access && access.Name == id;

    private static bool InNameof(SemanticModel model, SyntaxNode node)
        => node.Ancestors().OfType<InvocationExpressionSyntax>().Any(i => i.Expression is IdentifierNameSyntax { Identifier.ValueText: "nameof" }
            && model.GetOperation(i) is Microsoft.CodeAnalysis.Operations.INameOfOperation);

    /// <summary>
    /// A member used without being called: a method group (Func&lt;string, Process&gt; f = Process.Start), a
    /// property or a field (AppDomain.CurrentDomain), an event. Late-bound access on a dynamic value too.
    /// </summary>
    private static void InspectReference(SemanticModel model, ExpressionSyntax e, string file, List<Finding> findings)
    {
        if (e is MemberAccessExpressionSyntax access && model.GetTypeInfo(access.Expression).Type is { TypeKind: TypeKind.Dynamic })
        {
            findings.Add(new Finding("dynamic", $"late-bound member {access}", file, Line(e), true));
            return;
        }
        SymbolInfo info = model.GetSymbolInfo(e);
        ISymbol? symbol = info.Symbol ?? info.CandidateSymbols.FirstOrDefault();
        if (symbol is not (IMethodSymbol or IPropertySymbol or IFieldSymbol or IEventSymbol) || symbol.ContainingType is not INamedTypeSymbol type)
            return;
        if (symbol is IFieldSymbol { IsConst: true } || type.TypeKind == TypeKind.Enum)
            return;
        string what = symbol is IMethodSymbol ? $"{type.Name}.{symbol.Name} (method group)" : $"{type.Name}.{symbol.Name}";
        AddApi(type, symbol.Name, what, file, Line(e), findings);
    }

    private static void InspectAttribute(SemanticModel model, AttributeSyntax attr, string file, List<Finding> findings)
    {
        string? type = (model.GetSymbolInfo(attr).Symbol as IMethodSymbol)?.ContainingType.ToDisplayString();
        foreach ((string name, string kind) in AttributeRules)
        {
            if (type == name)
            {
                findings.Add(new Finding(kind, attr.ToString(), file, Line(attr), true));
                return;
            }
        }
        // Not bound (a compile error, or an alias the model could not resolve): go by the name.
        string text = attr.Name.ToString();
        if (type is null && (text.Contains("DllImport", StringComparison.Ordinal) || text.Contains("LibraryImport", StringComparison.Ordinal)))
            findings.Add(new Finding("native", attr.ToString(), file, Line(attr), true));
    }

    private static void InspectCall(SemanticModel model, InvocationExpressionSyntax call, string file, List<Finding> findings)
    {
        SymbolInfo info = model.GetSymbolInfo(call);
        if (info.Symbol is not IMethodSymbol method)
        {
            // A call bound at run time (a dynamic receiver or argument) can reach anything by name.
            bool lateBound = info.CandidateReason == CandidateReason.LateBound
                             || model.GetTypeInfo(call).Type is { TypeKind: TypeKind.Dynamic }
                             || call.Expression is MemberAccessExpressionSyntax { Expression: var receiver } && model.GetTypeInfo(receiver).Type is { TypeKind: TypeKind.Dynamic };
            if (lateBound)
                findings.Add(new Finding("dynamic", $"late-bound call {call.Expression}", file, Line(call), true));
            return;
        }
        INamedTypeSymbol type = method.ContainingType;
        string typeName = type.ToDisplayString();
        if (typeName == "Skua.Core.Interfaces.IScriptShop" && ShopLoadMethods.Contains(method.Name))
        {
            string shop = call.ArgumentList.Arguments.FirstOrDefault() is { } arg && model.GetConstantValue(arg.Expression) is { HasValue: true } c
                ? c.Value?.ToString() ?? "?"
                : "(computed)";
            findings.Add(new Finding("shop", $"{method.Name} shop {shop}", file, Line(call), false));
            return;
        }
        if (typeName is "Skua.Core.Interfaces.IScriptSend" && method.Name is "Packet" or "ClientPacket" or "PacketSpam" or "ClientPacketSpam")
        {
            string text = call.ArgumentList.Arguments.FirstOrDefault()?.Expression.ToString() ?? "?";
            findings.Add(new Finding("packet-send", $"{method.Name}({text})", file, Line(call), false));
            return;
        }
        // CoreBots wrappers such as Core.BuyItem(map, shopId, item) pass the shop id as a named parameter.
        for (int i = 0; i < method.Parameters.Length && i < call.ArgumentList.Arguments.Count; i++)
        {
            IParameterSymbol p = method.Parameters[i];
            if (!p.Name.Equals("shopId", StringComparison.OrdinalIgnoreCase) && !p.Name.Equals("shopID", StringComparison.Ordinal))
                continue;
            ArgumentSyntax arg = call.ArgumentList.Arguments[i];
            if (arg.NameColon is null && model.GetConstantValue(arg.Expression) is { HasValue: true } c)
                findings.Add(new Finding("shop", $"{type.Name}.{method.Name} shop {c.Value}", file, Line(call), false));
        }
        AddApi(type, method.Name, $"{type.Name}.{method.Name}", file, Line(call), findings);
    }

    private static void AddApi(INamedTypeSymbol type, string? member, string what, string file, int line, List<Finding> findings)
    {
        if (member is not null)
        {
            string plain = PlainName(type);
            foreach ((string ruleType, string[] members, string kind) in MemberRules)
            {
                if (plain == ruleType && members.Contains(member, StringComparer.Ordinal))
                {
                    findings.Add(new Finding(kind, what, file, line, true));
                    return;
                }
            }
        }
        string full = type.ToDisplayString();
        foreach ((string prefix, string kind, bool risk) in ApiRules)
        {
            if (!full.StartsWith(prefix, StringComparison.Ordinal))
                continue;
            findings.Add(new Finding(kind, what, file, line, risk));
            return;
        }
    }

    /// <summary>The type's full name without type arguments (System.Linq.Expressions.Expression for Expression&lt;T&gt;).</summary>
    private static string PlainName(INamedTypeSymbol type)
    {
        string s = type.OriginalDefinition.ToDisplayString();
        int lt = s.IndexOf('<');
        return lt < 0 ? s : s[..lt];
    }

    private static int Line(SyntaxNode node) => node.GetLocation().GetMappedLineSpan().StartLinePosition.Line + 1;

    private static void Print(ResolvedScript resolved, CompileResult compiled, List<Finding> findings)
    {
        Terminal.Print($"script: {resolved.Main.Path}");
        Terminal.Print($"compiles: {(compiled.Success ? "yes" : $"no ({compiled.Errors.Count()} errors, first: {compiled.Errors.First()})")}");
        Terminal.Print($"includes ({resolved.Includes.Count}):");
        foreach (SourceFile inc in resolved.Includes)
            Terminal.Print($"  {inc.Path}");
        foreach (MissingInclude miss in resolved.Missing)
            Terminal.Print($"  MISSING {miss.Directive} ({miss.FromFile}:{miss.Line})");

        List<Finding> risks = findings.Where(f => f.Risk).ToList();
        Console.WriteLine();
        Console.WriteLine(risks.Count == 0 ? "risks: none found" : $"RISKS ({risks.Count}): the runner blocks network use, but review these:");
        foreach (Finding f in risks)
            Terminal.Print($"  [{f.Kind}] {f.What}  {Rel(f.File, resolved)}:{f.Line}");

        foreach (IGrouping<string, Finding> group in findings.Where(f => !f.Risk).GroupBy(f => f.Kind).OrderBy(g => g.Key))
        {
            Console.WriteLine();
            Terminal.Print($"{group.Key} ({group.Count()}):");
            foreach (IGrouping<string, Finding> byFile in group.GroupBy(f => f.File))
            {
                List<Finding> items = byFile.ToList();
                bool isMain = byFile.Key == resolved.Main.Path;
                Terminal.Print($"  {Rel(byFile.Key, resolved)}: {items.Count}");
                foreach (Finding f in isMain ? items : items.Take(8))
                    Terminal.Print($"    {f.Line}: {Trim(f.What)}");
                if (!isMain && items.Count > 8)
                    Terminal.Print($"    ... {items.Count - 8} more (use --json for all)");
            }
        }
    }

    private static string Trim(string s) => s.Length > 140 ? s[..137] + "..." : s;

    private static string Rel(string path, ResolvedScript resolved)
    {
        string dir = Path.GetDirectoryName(resolved.Main.Path)!;
        return path.StartsWith(dir, StringComparison.Ordinal) ? Path.GetRelativePath(dir, path) : path;
    }

    private static JsonObject ToJson(ResolvedScript resolved, CompileResult compiled, List<Finding> findings)
    {
        JsonArray includes = new();
        foreach (SourceFile s in resolved.Includes)
            includes.Add(s.Path);
        JsonArray missing = new();
        foreach (MissingInclude m in resolved.Missing)
            missing.Add(new JsonObject { ["directive"] = m.Directive, ["file"] = m.FromFile, ["line"] = m.Line });
        JsonArray items = new();
        foreach (Finding f in findings)
            items.Add(new JsonObject { ["kind"] = f.Kind, ["what"] = f.What, ["file"] = f.File, ["line"] = f.Line, ["risk"] = f.Risk });
        return new JsonObject
        {
            ["script"] = resolved.Main.Path,
            ["compiles"] = compiled.Success,
            ["errors"] = compiled.Errors.Count(),
            ["includes"] = includes,
            ["missingIncludes"] = missing,
            ["findings"] = items,
        };
    }
}

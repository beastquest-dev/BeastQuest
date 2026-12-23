using System.Globalization;
using System.Security.Cryptography;
using System.Text;
using Microsoft.CodeAnalysis;
using Microsoft.CodeAnalysis.CSharp;
using Microsoft.CodeAnalysis.CSharp.Syntax;
using Microsoft.CodeAnalysis.Operations;
using SkuaRunner.Compile;

namespace SkuaRunner.Index;

/// <summary>Where a static value came from. Only exact values (not <see cref="Branch"/>) count as quantities.</summary>
internal enum ValueFrom
{
    /// <summary>Written in the call itself.</summary>
    Literal,

    /// <summary>A constant, a declared value or a value passed in from the caller.</summary>
    Constant,

    /// <summary>A parameter's default value, used because the caller gave none.</summary>
    Default,

    /// <summary>One side of a condition: a value the code may use, not the one it always uses.</summary>
    Branch,
}

internal readonly record struct Val(object Value, ValueFrom From);

/// <summary>A literal or default quantity asked for one item, and where.</summary>
internal sealed record QuantityFact(string Item, long Quantity, ValueFrom From, string Where, int Line);

internal sealed class ItemFact
{
    public required string Name { get; init; }
    public SortedSet<Via> Via { get; } = new();

    /// <summary>Found in the script's own file (not only through an included helper).</summary>
    public bool Direct { get; set; }

    /// <summary>Helpers ("CoreNation.FarmVoidAura") it was found through by the one-hop pass.</summary>
    public SortedSet<string> Helpers { get; } = new(StringComparer.Ordinal);
}

/// <summary>What the index knows about one runnable script. Names only: no script text is kept.</summary>
internal sealed class ScriptFacts
{
    public required string File { get; init; }
    public required string Sha256 { get; init; }
    public string? Class { get; set; }
    public Dictionary<string, ItemFact> Items { get; } = new(StringComparer.OrdinalIgnoreCase);
    public SortedSet<string> Maps { get; } = new(StringComparer.Ordinal);
    public SortedSet<string> Monsters { get; } = new(StringComparer.OrdinalIgnoreCase);
    public SortedSet<long> Quests { get; } = new();
    public SortedSet<long> Shops { get; } = new();
    public SortedSet<long> MergeShops { get; } = new();
    public List<string> Includes { get; } = new();
    public List<QuantityFact> Quantities { get; } = new();

    /// <summary>Arguments in an item, quantity, map, monster, quest or shop place whose value is not static.</summary>
    public int Unknown { get; set; }

    public bool HasDirectItem => Items.Values.Any(i => i.Direct);
}

/// <summary>
/// Reads one script with Roslyn's semantic model and lists the items, maps, monsters, quests and shops it names.
/// Nothing is emitted, loaded or run: Roslyn only binds the calls this class asks about.
/// <list type="bullet">
/// <item>Every call in the script's own file is read by the parameters it passes to (see <see cref="IndexRules"/>).</item>
/// <item>A value is kept only when it is static: a literal, a constant, a declared value nothing assigns again,
/// each element of a declared list, or a parameter's default when the method never assigns that parameter.
/// Anything else is counted as unknown and never guessed.</item>
/// <item>One hop: a call into a method of an included helper (not the framework files in
/// <see cref="IndexRules.NoHopFiles"/>) is followed into that method's body once, with the values the script
/// passed standing in for its parameters. Calls found there are read, never followed further.</item>
/// <item>Quest ids are named through the quest table (their rewards), item ids through the item table,
/// merge shop ids through the shop table.</item>
/// </list>
/// </summary>
internal sealed class FactFinder
{
    private sealed record Given(List<Val> Values, bool Unknown);

    private sealed record Scope(string? Helper, IReadOnlyDictionary<IParameterSymbol, Given>? Args);

    private static readonly Scope Direct = new(null, null);
    private const int MaxDepth = 8;
    private int _work = 2_000_000, _values = 100_000, _characters = 4 * 1024 * 1024;
    private sealed class BudgetExceeded : Exception;

    private void Charge(int work = 1)
    {
        if ((_work -= work) < 0) throw new BudgetExceeded();
    }

    private readonly CSharpCompilation _compilation;
    private readonly RefTables _tables;
    private readonly HashSet<SyntaxTree> _hopTrees;
    private readonly Dictionary<SyntaxTree, SemanticModel> _models = new();
    private readonly Dictionary<ISymbol, bool> _reassigned = new(SymbolEqualityComparer.Default);
    private readonly HashSet<string> _hops = new(StringComparer.Ordinal);
    private readonly ScriptFacts _facts;

    private FactFinder(CSharpCompilation compilation, RefTables tables, HashSet<SyntaxTree> hopTrees, ScriptFacts facts)
    {
        _compilation = compilation;
        _tables = tables;
        _hopTrees = hopTrees;
        _facts = facts;
    }

    /// <summary>The facts of one resolved script. <paramref name="bytes"/> is the file as stored (its hash is the key).</summary>
    public static ScriptFacts Find(ResolvedScript resolved, string scriptsRoot, RefTables tables, byte[] bytes)
    {
        CSharpCompilation compilation = new ScriptCompiler().CreateCompilation(resolved);
        SyntaxTree main = compilation.SyntaxTrees.First(t => t.FilePath == resolved.Main.Path);
        HashSet<string> hopPaths = resolved.Includes
            .Where(i => !IndexRules.NoHopFiles.Contains(Path.GetFileName(i.Path)))
            .Select(i => i.Path)
            .ToHashSet(StringComparer.Ordinal);
        HashSet<SyntaxTree> hopTrees = compilation.SyntaxTrees.Where(t => hopPaths.Contains(t.FilePath)).ToHashSet();
        ScriptFacts facts = new()
        {
            File = Relative(scriptsRoot, resolved.Main.Path),
            Sha256 = Convert.ToHexString(SHA256.HashData(bytes)).ToLowerInvariant(),
        };
        facts.Includes.AddRange(resolved.Includes.Select(i => Relative(scriptsRoot, i.Path)));
        facts.Class = main.GetRoot().DescendantNodes().OfType<MethodDeclarationSyntax>()
            .FirstOrDefault(m => m.Identifier.Text == "ScriptMain")?
            .Ancestors().OfType<BaseTypeDeclarationSyntax>().FirstOrDefault()?.Identifier.Text;

        FactFinder finder = new(compilation, tables, hopTrees, facts);
        try { finder.Walk(main.GetRoot(), finder.Model(main), Direct); }
        catch (BudgetExceeded) { facts.Unknown++; }
        return facts;
    }

    private static string Relative(string root, string path) => Path.GetRelativePath(root, path).Replace('\\', '/');

    private SemanticModel Model(SyntaxTree tree)
    {
        if (!_models.TryGetValue(tree, out SemanticModel? model))
            _models[tree] = model = _compilation.GetSemanticModel(tree);
        return model;
    }

    private void Walk(SyntaxNode root, SemanticModel model, Scope scope)
    {
        foreach (SyntaxNode node in root.DescendantNodesAndSelf())
        {
            Charge();
            switch (node)
            {
                case InvocationExpressionSyntax inv when model.GetOperation(inv) is IInvocationOperation call:
                    OnCall(call, scope);
                    if (scope.Helper is null)
                        Hop(call, scope);
                    break;
                case BaseObjectCreationExpressionSyntax create when model.GetOperation(create) is IObjectCreationOperation made:
                    OnCreate(made, scope);
                    break;
            }
        }
    }

    private void OnCall(IInvocationOperation call, Scope scope)
    {
        IMethodSymbol method = call.TargetMethod.ReducedFrom ?? call.TargetMethod;
        Via via = IndexRules.ViaFor(method.ContainingType?.Name ?? string.Empty, method.Name);
        Dictionary<Role, List<Val>> found = new();
        bool quantityUnknown = false;
        foreach (IArgumentOperation arg in call.Arguments)
        {
            if (arg.Parameter is not IParameterSymbol p)
                continue;
            Role role = IndexRules.RoleFor(p, method);
            if (role == Role.None)
                continue;
            Given given = ArgValues(arg, scope);
            if (given.Unknown && arg.ArgumentKind != ArgumentKind.DefaultValue)
                _facts.Unknown++;
            if (role == Role.Quantity && given.Unknown)
                quantityUnknown = true;
            if (!found.TryGetValue(role, out List<Val>? list))
                found[role] = list = new List<Val>();
            list.AddRange(given.Values);
        }
        if (found.Count == 0)
            return;

        List<string> names = new();
        foreach (Val v in found.GetValueOrDefault(Role.Item) ?? new())
        {
            if (v.Value is string s)
                names.Add(s);
        }
        foreach (Val v in found.GetValueOrDefault(Role.ItemId) ?? new())
        {
            if (v.Value is long id && id > 0 && _tables.ItemName(id) is string name)
                names.Add(name);
        }
        foreach (string name in names)
            AddItem(name, via, scope.Helper);

        bool doesQuest = IndexRules.DoesQuest(method.Name);
        foreach (Val v in found.GetValueOrDefault(Role.Quest) ?? new())
        {
            if (v.Value is not long quest || quest <= 0)
                continue;
            _facts.Quests.Add(quest);
            if (!doesQuest)
                continue;
            foreach (string reward in _tables.QuestRewards(quest))
                AddItem(reward, Via.QuestReward, scope.Helper);
        }
        foreach (Val v in found.GetValueOrDefault(Role.Shop) ?? new())
        {
            if (v.Value is not long shop || shop <= 0)
                continue;
            if (via != Via.MergeShop)
            {
                _facts.Shops.Add(shop);
                continue;
            }
            _facts.MergeShops.Add(shop);
            foreach (string seen in _tables.ShopItems(shop))
                AddItem(seen, Via.MergeShop, scope.Helper);
        }
        foreach (Val v in found.GetValueOrDefault(Role.Map) ?? new())
        {
            if (v.Value is string s && CleanMap(s) is string map)
                _facts.Maps.Add(map);
        }
        foreach (Val v in found.GetValueOrDefault(Role.Monster) ?? new())
        {
            if (v.Value is string s && CleanMonster(s) is string monster)
                _facts.Monsters.Add(monster);
        }

        List<Val> quantities = found.GetValueOrDefault(Role.Quantity) ?? new();
        if (IndexRules.CountsQuantity(via) && names.Count == 1 && !quantityUnknown && quantities.Count == 1
            && quantities[0] is { Value: long q, From: not ValueFrom.Branch } exact && q > 1
            && Clean(names[0]) is string item)
        {
            string where = scope.Helper ?? Label(call.Syntax);
            int line = call.Syntax.GetLocation().GetLineSpan().StartLinePosition.Line + 1;
            Charge(_facts.Quantities.Count);
            if (!_facts.Quantities.Any(f => f.Quantity == q && f.Where == where && f.Item.Equals(item, StringComparison.OrdinalIgnoreCase)))
                _facts.Quantities.Add(new QuantityFact(item, q, exact.From, where, line));
        }
    }

    /// <summary>Merge scripts list what can be bought as <c>new Option&lt;bool&gt;("12345", "Item name", ...)</c>.</summary>
    private void OnCreate(IObjectCreationOperation made, Scope scope)
    {
        if (made.Type is not INamedTypeSymbol type || !IndexRules.IsSkuaOption(type))
            return;
        string? id = null;
        string? display = null;
        foreach (IArgumentOperation arg in made.Arguments)
        {
            Given given = ArgValues(arg, scope);
            if (given.Values is not [{ Value: string s }])
                continue;
            if (arg.Parameter?.Name == "name")
                id = s;
            else if (arg.Parameter?.Name == "displayName")
                display = s;
        }
        if (id is { Length: > 0 } && id.All(char.IsAsciiDigit) && display is not null)
            AddItem(display, Via.MergeOption, scope.Helper);
    }

    /// <summary>Follows a call into an included helper's body, once, with the script's values for its parameters.</summary>
    private void Hop(IInvocationOperation call, Scope scope)
    {
        IMethodSymbol target = (call.TargetMethod.ReducedFrom ?? call.TargetMethod).OriginalDefinition;
        foreach (SyntaxReference reference in target.DeclaringSyntaxReferences)
        {
            if (!_hopTrees.Contains(reference.SyntaxTree) || _hops.Count >= IndexRules.MaxHopsPerScript)
                continue;
            SyntaxNode? body = reference.GetSyntax() switch
            {
                BaseMethodDeclarationSyntax m => (SyntaxNode?)m.Body ?? m.ExpressionBody,
                LocalFunctionStatementSyntax f => (SyntaxNode?)f.Body ?? f.ExpressionBody,
                _ => null,
            };
            if (body is null)
                continue;
            Dictionary<IParameterSymbol, Given> args = new(SymbolEqualityComparer.Default);
            foreach (IArgumentOperation arg in call.Arguments)
            {
                if (arg.Parameter is IParameterSymbol p)
                    args[p.OriginalDefinition] = ArgValues(arg, scope);
            }
            string key = target.ToDisplayString() + "(" + string.Join(";", args.OrderBy(a => a.Key.Ordinal)
                .Select(a => string.Join(",", a.Value.Values.Select(v => v.Value)) + (a.Value.Unknown ? "?" : ""))) + ")";
            if (!_hops.Add(key))
                continue;
            Walk(body, Model(reference.SyntaxTree), new Scope($"{target.ContainingType?.Name}.{target.Name}", args));
        }
    }

    private Given ArgValues(IArgumentOperation arg, Scope scope)
    {
        Given given = ValuesOf(arg.Value, scope, 0);
        return arg.ArgumentKind == ArgumentKind.DefaultValue
            ? given with { Values = given.Values.Select(v => v with { From = ValueFrom.Default }).ToList() }
            : given;
    }

    private Given ValuesOf(IOperation? op, Scope scope, int depth)
    {
        Charge();
        Given result = Evaluate(op, scope, depth);
        if ((_values -= result.Values.Count) < 0) throw new BudgetExceeded();
        foreach (Val value in result.Values)
            if (value.Value is string text && (_characters -= text.Length) < 0) throw new BudgetExceeded();
        return result;
    }

    private Given Evaluate(IOperation? op, Scope scope, int depth)
    {
        if (op is null || depth > MaxDepth)
            return new Given(new(), true);
        if (op.ConstantValue.HasValue)
        {
            ValueFrom from = Unwrap(op) is ILiteralOperation ? ValueFrom.Literal : ValueFrom.Constant;
            return Constant(op.ConstantValue.Value, from);
        }
        switch (op)
        {
            case IConversionOperation c:
                return ValuesOf(c.Operand, scope, depth + 1);
            case IArrayCreationOperation a:
                return a.Initializer is { } init ? Many(init.ElementValues, scope, depth) : new Given(new(), a.DimensionSizes.Any(d => d.ConstantValue is not { HasValue: true, Value: 0 }));
            case IArrayInitializerOperation ai:
                return Many(ai.ElementValues, scope, depth);
            case ICollectionExpressionOperation ce:
                return Many(ce.Elements, scope, depth);
            case IObjectCreationOperation oc when oc.Initializer is { } objectInit:
                List<IOperation> added = new();
                bool other = false;
                foreach (IOperation i in objectInit.Initializers)
                {
                    Charge();
                    if (i is IInvocationOperation add)
                        added.AddRange(add.Arguments.Select(x => x.Value));
                    else
                        other = true;
                }
                Given fromAdds = Many(added, scope, depth);
                return fromAdds with { Unknown = fromAdds.Unknown || other };
            case IConditionalOperation { WhenFalse: not null } cond:
                return Branches(ValuesOf(cond.WhenTrue, scope, depth + 1), ValuesOf(cond.WhenFalse, scope, depth + 1));
            case ICoalesceOperation co:
                return Branches(ValuesOf(co.Value, scope, depth + 1), ValuesOf(co.WhenNull, scope, depth + 1));
            case IParameterReferenceOperation pr:
                return Parameter(pr.Parameter.OriginalDefinition, scope);
            case ILocalReferenceOperation lr:
                return Local(lr.Local, scope, depth);
            case IFieldReferenceOperation fr:
                return Declared(fr.Field.OriginalDefinition, depth);
            case IPropertyReferenceOperation { Arguments.Length: 0 } prop:
                return Declared(prop.Property.OriginalDefinition, depth);
            default:
                return new Given(new(), true);
        }
    }

    private static IOperation Unwrap(IOperation op)
    {
        while (op is IConversionOperation c)
            op = c.Operand;
        return op;
    }

    private static Given Constant(object? value, ValueFrom from) => value switch
    {
        null => new Given(new(), false),
        string s => new Given(new() { new Val(s, from) }, false),
        bool => new Given(new(), false),
        sbyte or byte or short or ushort or int or uint or long => new Given(new() { new Val(Convert.ToInt64(value, CultureInfo.InvariantCulture), from) }, false),
        _ => new Given(new(), true),
    };

    private Given Many(IEnumerable<IOperation> ops, Scope scope, int depth)
    {
        List<Val> values = new();
        bool unknown = false;
        foreach (IOperation op in ops)
        {
            Given g = ValuesOf(op, scope, depth + 1);
            values.AddRange(g.Values);
            unknown |= g.Unknown;
        }
        return new Given(values, unknown);
    }

    private static Given Branches(Given a, Given b)
        => new(a.Values.Concat(b.Values).Select(v => v with { From = ValueFrom.Branch }).ToList(), a.Unknown || b.Unknown);

    private Given Parameter(IParameterSymbol p, Scope scope)
    {
        // A parameter the method assigns again holds no fixed value, whatever the caller passed
        // or the default says.
        if (Reassigned(p))
            return new Given(new(), true);
        if (scope.Args is { } args && args.TryGetValue(p, out Given? given))
            return given;
        if (p.HasExplicitDefaultValue)
            return Constant(p.ExplicitDefaultValue, ValueFrom.Default);
        return new Given(new(), true);
    }

    private Given Local(ILocalSymbol local, Scope scope, int depth)
    {
        SyntaxNode? decl = local.DeclaringSyntaxReferences.FirstOrDefault()?.GetSyntax();
        if (decl is null)
            return new Given(new(), true);
        SemanticModel model = Model(decl.SyntaxTree);
        if (decl is ForEachStatementSyntax each && model.GetOperation(each) is IForEachLoopOperation loop)
            return ValuesOf(loop.Collection, scope, depth + 1);
        if (decl is VariableDeclaratorSyntax { Initializer: { } init } && !Reassigned(local)
            && model.GetOperation(init) is IVariableInitializerOperation vi)
            return ValuesOf(vi.Value, scope, depth + 1);
        return new Given(new(), true);
    }

    /// <summary>A field's or property's declared value, when nothing in its type assigns it again.</summary>
    private Given Declared(ISymbol member, int depth)
    {
        EqualsValueClauseSyntax? init = member.DeclaringSyntaxReferences.FirstOrDefault()?.GetSyntax() switch
        {
            VariableDeclaratorSyntax v => v.Initializer,
            PropertyDeclarationSyntax p => p.Initializer,
            _ => null,
        };
        if (init is null || Reassigned(member))
            return new Given(new(), true);
        return Model(init.SyntaxTree).GetOperation(init) is ISymbolInitializerOperation si
            ? ValuesOf(si.Value, Direct, depth + 1)
            : new Given(new(), true);
    }

    /// <summary>
    /// Whether anything assigns <paramref name="symbol"/> after its declaration (=, +=, ++, ref or out): a
    /// parameter or local within its method, a field or property anywhere in its type.
    /// </summary>
    private bool Reassigned(ISymbol symbol)
    {
        if (_reassigned.TryGetValue(symbol, out bool known))
            return known;
        IEnumerable<SyntaxNode> scopes = symbol switch
        {
            IParameterSymbol p => p.ContainingSymbol.DeclaringSyntaxReferences.Select(r => r.GetSyntax()),
            ILocalSymbol l => l.DeclaringSyntaxReferences.Select(r => EnclosingMember(r.GetSyntax())),
            _ => symbol.ContainingType?.DeclaringSyntaxReferences.Select(r => r.GetSyntax()) ?? Enumerable.Empty<SyntaxNode>(),
        };
        bool found = false;
        foreach (SyntaxNode scopeNode in scopes)
        {
            foreach (SyntaxNode n in scopeNode.DescendantNodes())
            {
                Charge();
                ExpressionSyntax? target = n switch
                {
                    AssignmentExpressionSyntax a => a.Left,
                    PrefixUnaryExpressionSyntax u when u.IsKind(SyntaxKind.PreIncrementExpression) || u.IsKind(SyntaxKind.PreDecrementExpression) => u.Operand,
                    PostfixUnaryExpressionSyntax u => u.Operand,
                    ArgumentSyntax arg when arg.RefKindKeyword.IsKind(SyntaxKind.RefKeyword) || arg.RefKindKeyword.IsKind(SyntaxKind.OutKeyword) => arg.Expression,
                    _ => null,
                };
                if (target is null || LastName(target) != symbol.Name)
                    continue;
                ISymbol? assigned = Model(n.SyntaxTree).GetSymbolInfo(target).Symbol;
                if (SymbolEqualityComparer.Default.Equals(assigned?.OriginalDefinition, symbol.OriginalDefinition))
                {
                    found = true;
                    break;
                }
            }
            if (found)
                break;
        }
        _reassigned[symbol] = found;
        return found;
    }

    private static SyntaxNode EnclosingMember(SyntaxNode node)
        => node.AncestorsAndSelf().FirstOrDefault(a => a is BaseMethodDeclarationSyntax or LocalFunctionStatementSyntax or AccessorDeclarationSyntax
            or AnonymousFunctionExpressionSyntax) ?? node.SyntaxTree.GetRoot();

    private static string? LastName(ExpressionSyntax e) => e switch
    {
        IdentifierNameSyntax id => id.Identifier.Text,
        MemberAccessExpressionSyntax m => m.Name.Identifier.Text,
        _ => null,
    };

    /// <summary>"Type.Method" of the member a call sits in, for quantity warnings.</summary>
    private static string Label(SyntaxNode node)
    {
        string? member = null;
        foreach (SyntaxNode a in node.AncestorsAndSelf())
        {
            member ??= a switch
            {
                MethodDeclarationSyntax m => m.Identifier.Text,
                ConstructorDeclarationSyntax c => c.Identifier.Text,
                PropertyDeclarationSyntax p => p.Identifier.Text,
                FieldDeclarationSyntax f => f.Declaration.Variables.FirstOrDefault()?.Identifier.Text,
                _ => null,
            };
            if (a is BaseTypeDeclarationSyntax t)
                return member is null ? t.Identifier.Text : $"{t.Identifier.Text}.{member}";
        }
        return member ?? "?";
    }

    private void AddItem(string raw, Via via, string? helper)
    {
        if (Clean(raw) is not string name || name.Length < 2 || name.All(char.IsAsciiDigit) || name == "*")
            return;
        if (!_facts.Items.TryGetValue(name, out ItemFact? item))
            _facts.Items[name] = item = new ItemFact { Name = name };
        item.Via.Add(via);
        if (helper is null)
            item.Direct = true;
        else
            item.Helpers.Add(helper);
    }

    /// <summary>
    /// Plain text: whitespace, control and invisible format characters (bidirectional controls,
    /// zero-width characters, tag characters) become spaces, runs of space fold, the length is capped.
    /// </summary>
    internal static string? Clean(string raw, int max = IndexRules.MaxNameLength)
    {
        StringBuilder sb = new(Math.Min(raw.Length, max + 8));
        bool space = false;
        foreach (Rune r in raw.EnumerateRunes())
        {
            if (Rune.IsWhiteSpace(r) || Rune.IsControl(r) || IsFormat(r))
            {
                space = sb.Length > 0;
                continue;
            }
            // Room for the character, and for the space before it when there is one.
            if (sb.Length + (space ? 1 : 0) + r.Utf16SequenceLength > max)
                break;
            if (space)
            {
                sb.Append(' ');
                space = false;
            }
            sb.Append(r.ToString());
        }
        return sb.Length == 0 ? null : sb.ToString();
    }

    /// <summary>
    /// Invisible characters that change how the text around them is shown: Unicode format
    /// characters, plus the blank fillers and variation selectors. The app's own reader uses the
    /// same list.
    /// </summary>
    internal static bool IsFormat(Rune r)
        => Rune.GetUnicodeCategory(r) == UnicodeCategory.Format
            || r.Value is 0x034F or 0x115F or 0x1160 or 0x17B4 or 0x17B5 or 0x3164 or 0xFFA0
            || r.Value is >= 0x180B and <= 0x180F
            || r.Value is >= 0xFE00 and <= 0xFE0F
            || r.Value is >= 0xE0000 and <= 0xE0FFF;

    /// <summary>A map name, lower case, without a room number ("ultra-12345" is "ultra").</summary>
    internal static string? CleanMap(string raw)
    {
        string? s = Clean(raw)?.ToLowerInvariant();
        if (s is null)
            return null;
        int dash = s.IndexOf('-');
        if (dash >= 0)
            s = s[..dash];
        return s.Length > 0 && s.All(c => char.IsAsciiLetterOrDigit(c) || c == '_') ? s : null;
    }

    private static string? CleanMonster(string raw)
    {
        string? s = Clean(raw);
        if (s is null || s == "*")
            return null;
        // Scripts pick a monster by its map id with "id.N" or "id'N"; that is not a name.
        if (s.Length > 2 && s.StartsWith("id", StringComparison.OrdinalIgnoreCase) && !char.IsLetter(s[2]))
            return null;
        return s;
    }
}

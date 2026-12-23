using Microsoft.CodeAnalysis;

namespace SkuaRunner.Index;

/// <summary>How an item name was found in a script. Written to the index in snake case.</summary>
internal enum Via
{
    Hunt,
    Kill,
    Drop,
    Buy,
    Goal,
    QuestReward,
    MergeOption,
    MergeShop,
    Inventory,
    Bank,
    Sell,
    Equip,
    Other,
}

/// <summary>What an argument of a call stands for, read from the parameter it is passed to.</summary>
internal enum Role
{
    None,
    Item,
    ItemId,
    Quantity,
    Map,
    Monster,
    Quest,
    Shop,
}

/// <summary>
/// The rules the item index reads calls by, all in one place. They are our own reading of how community scripts
/// name things: a call's meaning comes from the parameter names of the method it calls (a helper's
/// <c>item</c>, <c>quant</c>, <c>map</c>, <c>monster</c>, <c>questID</c>, <c>shopID</c>, case ignored) and how
/// it was found comes from the method's name. The script API's own interfaces name their parameters <c>name</c> and
/// <c>id</c>, so those are read by the interface they belong to.
/// </summary>
internal static class IndexRules
{
    /// <summary>
    /// Included files the one-hop pass never walks into: the general framework, whose method bodies pass their
    /// own parameters along and would only add noise. Every other included helper (farms, stories, nations,
    /// dailies) is walked one level deep.
    /// </summary>
    public static readonly HashSet<string> NoHopFiles = new(StringComparer.OrdinalIgnoreCase)
    {
        "CoreBots.cs",
        "CoreAdvanced.cs",
    };

    /// <summary>Most hop bodies walked for one script, so a script that calls hundreds of helpers stays bounded.</summary>
    public const int MaxHopsPerScript = 600;

    /// <summary>Longest item, map or monster name kept; longer text is cut.</summary>
    public const int MaxNameLength = 100;

    private static readonly HashSet<string> ItemNames = new(StringComparer.OrdinalIgnoreCase)
    {
        "item", "itemname", "items", "itemnames", "itemlist", "buyonlythis",
    };

    private static readonly HashSet<string> ItemIdNames = new(StringComparer.OrdinalIgnoreCase)
    {
        "itemid", "itemids",
    };

    private static readonly HashSet<string> QuantityNames = new(StringComparer.OrdinalIgnoreCase)
    {
        "quant", "quantity",
    };

    private static readonly HashSet<string> MapNames = new(StringComparer.OrdinalIgnoreCase)
    {
        "map", "mapname",
    };

    private static readonly HashSet<string> MonsterNames = new(StringComparer.OrdinalIgnoreCase)
    {
        "monster", "monstername", "monsters", "monsternames",
    };

    private static readonly HashSet<string> QuestNames = new(StringComparer.OrdinalIgnoreCase)
    {
        "questid", "questids",
    };

    /// <summary>The role of the argument passed to <paramref name="p"/> of <paramref name="method"/>.</summary>
    public static Role RoleFor(IParameterSymbol p, IMethodSymbol method)
    {
        string name = p.Name;
        INamedTypeSymbol? type = method.ContainingType;
        if (type is null)
            return Role.None;
        bool text = IsText(p.Type);
        bool number = IsNumber(p.Type);
        if (IsSkuaInterface(type))
            return SkuaRole(type.Name, method.Name, name, text, number);
        // Parameter names are read only on methods the scripts themselves declare (CoreBots and the other
        // helpers). Library types are left out: List<string>.Add(string item) names no game item.
        if (type.DeclaringSyntaxReferences.IsEmpty)
            return Role.None;
        if (text && ItemNames.Contains(name))
            return Role.Item;
        if (number && ItemIdNames.Contains(name))
            return Role.ItemId;
        if (number && QuantityNames.Contains(name))
            return Role.Quantity;
        if (text && MapNames.Contains(name))
            return Role.Map;
        if (text && MonsterNames.Contains(name))
            return Role.Monster;
        if (number && QuestNames.Contains(name))
            return Role.Quest;
        if (number && name.Equals("shopid", StringComparison.OrdinalIgnoreCase))
            return Role.Shop;
        return Role.None;
    }

    private static Role SkuaRole(string type, string method, string name, bool text, bool number)
    {
        bool combat = type.Contains("Kill", StringComparison.Ordinal) || type.Contains("Hunt", StringComparison.Ordinal);
        if (combat)
        {
            if (text && name is "name" or "names")
                return Role.Monster;
            if (text && name is "item" or "items")
                return Role.Item;
            if (number && name is "quantity" or "quantities")
                return Role.Quantity;
            return Role.None;
        }
        if (type.Contains("Shop", StringComparison.Ordinal))
        {
            if (number && (name is "shopId" || (name is "id" && method.StartsWith("Load", StringComparison.Ordinal))))
                return Role.Shop;
            if (text && name is "name" or "itemName")
                return Role.Item;
            if (number && name is "id" or "itemId")
                return Role.ItemId;
            if (number && name is "quantity")
                return Role.Quantity;
            return Role.None;
        }
        if (type.Contains("Quest", StringComparison.Ordinal))
            return number && name is "id" or "ids" or "questId" ? Role.Quest : Role.None;
        if (type.Contains("Map", StringComparison.Ordinal))
            return text && name is "map" or "mapName" ? Role.Map : Role.None;
        bool holdsItems = type.Contains("Drop", StringComparison.Ordinal) || type.Contains("Inv", StringComparison.Ordinal)
            || type.Contains("Bank", StringComparison.Ordinal) || type.Contains("Wait", StringComparison.Ordinal)
            || type.Contains("Inventory", StringComparison.Ordinal) || type.Contains("ItemContainer", StringComparison.Ordinal);
        if (!holdsItems)
            return Role.None;
        if (text && name is "name" or "names" or "item" or "itemName")
            return Role.Item;
        if (number && name is "id" or "ids" or "itemId")
            return Role.ItemId;
        if (number && name is "quantity" or "quant")
            return Role.Quantity;
        return Role.None;
    }

    /// <summary>How the items of a call to <paramref name="method"/> on <paramref name="typeName"/> were found.</summary>
    public static Via ViaFor(string typeName, string method)
    {
        string m = method.ToLowerInvariant();
        if (m.Contains("merge", StringComparison.Ordinal))
            return Via.MergeShop;
        if (m.Contains("hunt", StringComparison.Ordinal) || typeName.Contains("Hunt", StringComparison.Ordinal))
            return Via.Hunt;
        if (m.Contains("kill", StringComparison.Ordinal) || typeName.Contains("Kill", StringComparison.Ordinal))
            return Via.Kill;
        if (typeName.Contains("Drop", StringComparison.Ordinal) || m.Contains("drop", StringComparison.Ordinal) || m.Contains("pickup", StringComparison.Ordinal))
            return Via.Drop;
        if (m.Contains("farminglogger", StringComparison.Ordinal))
            return Via.Goal;
        if (m.Contains("buy", StringComparison.Ordinal))
            return Via.Buy;
        if (m.Contains("sell", StringComparison.Ordinal))
            return Via.Sell;
        if (m.Contains("bank", StringComparison.Ordinal) || m.Contains("toinv", StringComparison.Ordinal))
            return Via.Bank;
        if (m.Contains("equip", StringComparison.Ordinal))
            return Via.Equip;
        if (m.Contains("complete", StringComparison.Ordinal) && DoesQuest(method))
            return Via.QuestReward;
        if (m.Contains("inventory", StringComparison.Ordinal) || m.Contains("contains", StringComparison.Ordinal)
            || m.StartsWith("check", StringComparison.Ordinal) || m.StartsWith("has", StringComparison.Ordinal))
            return Via.Inventory;
        return Via.Other;
    }

    /// <summary>
    /// A call that takes a quest on (accepts, completes, registers or runs it, or adds its rewards as drops).
    /// Only these count the quest's rewards as items the script works for; a call that only asks about a quest
    /// (has it been done, is it open, load its data) keeps its quest id and nothing more. A quest's requirements
    /// are not counted: they are what the script spends, not what it is for.
    /// </summary>
    public static bool DoesQuest(string method)
    {
        string m = method.ToLowerInvariant();
        if (m.StartsWith("is", StringComparison.Ordinal) || m.StartsWith("has", StringComparison.Ordinal)
            || m.StartsWith("can", StringComparison.Ordinal) || m.Contains("completedbefore", StringComparison.Ordinal)
            || m.Contains("unregister", StringComparison.Ordinal))
            return false;
        return m.Contains("accept", StringComparison.Ordinal) || m.Contains("complete", StringComparison.Ordinal)
            || m.Contains("registerquest", StringComparison.Ordinal) || m.Contains("killquest", StringComparison.Ordinal)
            || m.Contains("mapitemquest", StringComparison.Ordinal) || m.Contains("chainquest", StringComparison.Ordinal)
            || m.Contains("questreward", StringComparison.Ordinal);
    }

    /// <summary>Whether quantities passed to this kind of call are amounts the script wants to hold.</summary>
    public static bool CountsQuantity(Via via) => via is not (Via.Sell or Via.Bank or Via.Equip or Via.Other);

    /// <summary>The script interfaces (BeastQuest.ScriptApi's Skua.Core.Interfaces).</summary>
    public static bool IsSkuaInterface(INamedTypeSymbol type)
        => type.ContainingNamespace?.ToDisplayString().StartsWith("Skua.Core.Interfaces", StringComparison.Ordinal) == true;

    /// <summary>The script API's <c>Option&lt;T&gt;</c>, which merge scripts use to list what can be bought ("12345", "Item name").</summary>
    public static bool IsSkuaOption(INamedTypeSymbol type)
        => type.Name == "Option" && type.ContainingNamespace?.ToDisplayString() == "Skua.Core.Options";

    public static string ViaName(Via via) => via switch
    {
        Via.Hunt => "hunt",
        Via.Kill => "kill",
        Via.Drop => "drop",
        Via.Buy => "buy",
        Via.Goal => "goal",
        Via.QuestReward => "quest_reward",
        Via.MergeOption => "merge_option",
        Via.MergeShop => "merge_shop",
        Via.Inventory => "inventory",
        Via.Bank => "bank",
        Via.Sell => "sell",
        Via.Equip => "equip",
        _ => "other",
    };

    private static bool IsText(ITypeSymbol t) => t.SpecialType == SpecialType.System_String || ElementOf(t)?.SpecialType == SpecialType.System_String;

    private static bool IsNumber(ITypeSymbol t)
    {
        ITypeSymbol x = Nullable(t);
        if (IsInteger(x))
            return true;
        ITypeSymbol? e = ElementOf(x);
        return e is not null && IsInteger(Nullable(e));
    }

    private static ITypeSymbol Nullable(ITypeSymbol t)
        => t is INamedTypeSymbol { OriginalDefinition.SpecialType: SpecialType.System_Nullable_T } n ? n.TypeArguments[0] : t;

    private static bool IsInteger(ITypeSymbol t) => t.SpecialType is SpecialType.System_Int32 or SpecialType.System_Int64
        or SpecialType.System_Int16 or SpecialType.System_UInt16 or SpecialType.System_UInt32 or SpecialType.System_UInt64 or SpecialType.System_Byte;

    /// <summary>The element type of an array or of a generic collection of one type argument (List, IEnumerable).</summary>
    private static ITypeSymbol? ElementOf(ITypeSymbol t) => t switch
    {
        IArrayTypeSymbol a => a.ElementType,
        INamedTypeSymbol { IsGenericType: true, TypeArguments.Length: 1 } g when g.Name is "List" or "IEnumerable" or "IList" or "ICollection" or "IReadOnlyList" or "IReadOnlyCollection" or "HashSet" => g.TypeArguments[0],
        _ => null,
    };
}

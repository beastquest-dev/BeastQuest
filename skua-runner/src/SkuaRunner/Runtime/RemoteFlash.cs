using System.Globalization;
using Newtonsoft.Json;
using Newtonsoft.Json.Linq;
using Skua.Core.Interfaces;

namespace SkuaRunner.Runtime;

/// <summary>
/// Bot.Flash for scripts. BeastQuest offers an allowlisted set of calls (CONTROL-PROTOCOL section 7). This
/// class keeps scripts working where an honest translation exists and says so loudly where none does:
/// <list type="bullet">
/// <item>GetGameObject on <c>world.*</c> goes to BeastQuest's getGameObject; a few paths outside it are
/// answered here (<c>sfc.myUserName</c> from the state, any <c>*email*</c> path as ""); others read as null
/// with one warning per path.</item>
/// <item>Call with a name that has a state-based equivalent (getMonsters, availableMonsters,
/// getTargetMonster, isLoggedIn) is answered from the state in the JSON shape scripts read; any other name goes to
/// BeastQuest as is, which offers its own names and refuses the rest with "unsupported".</item>
/// <item>SetGameObject and CallGameFunction are never offered by BeastQuest. The few CoreBots uses with a
/// typed equivalent are translated; harmless client-memory writes are skipped with a debug line; anything
/// else throws <see cref="NotAllowedException"/> naming the path.</item>
/// </list>
/// </summary>
[CoverMembersOf(typeof(IFlashUtil))]
[MissingNote("CreateFlashObject", "BeastQuest has no remote object registry")]
internal sealed partial class RemoteFlash : IFlashUtil
{
    private readonly SkuaBot _bot;

    public RemoteFlash(SkuaBot bot)
    {
        _bot = bot;
    }

    private GameHost Host => _bot.Host;
    private ScriptRuntime Runtime => _bot.Runtime;

    public event FlashCallHandler? FlashCall;

    /// <summary>Raises FlashCall: each subscriber isolated, failures logged.</summary>
    internal void RaiseFlashCall(string function, params object[] args)
    {
        FlashCallHandler? handlers = FlashCall;
        if (handlers is null)
            return;
        foreach (FlashCallHandler handler in handlers.GetInvocationList().Cast<FlashCallHandler>())
        {
            try
            {
                handler(function, args);
            }
            catch (Exception e)
            {
                Runtime.LogWarning($"FlashCall handler failed on \"{function}\": {e.GetType().Name}: {e.Message}");
            }
        }
    }

    public string? Call(string function, params object[] args) => (string?)Call(function, typeof(string), args);

    private T? Call<T>(string function, params object[] args)
    {
        object? o = Call(function, typeof(T), args);
        return o is null ? default : (T)o;
    }

    private object? Call(string function, Type type, params object[] args)
    {
        Runtime.CheckScriptTermination();
        string? raw = function switch
        {
            "getMonsters" => JsonConvert.SerializeObject(_bot.MonstersImpl.MapMonsters),
            "availableMonsters" => JsonConvert.SerializeObject(_bot.MonstersImpl.CurrentAvailableMonsters),
            "getTargetMonster" => JsonConvert.SerializeObject(_bot.PlayerImpl.Target),
            "isLoggedIn" => _bot.PlayerImpl.LoggedIn ? "true" : "false",
            _ => Host.Flash(function, args),
        };
        if (raw is null)
            return null;
        if (type == typeof(string) || type == typeof(object))
            return raw;
        try
        {
            Type target = Nullable.GetUnderlyingType(type) ?? type;
            string text = raw.Trim('"');
            return target.IsEnum
                ? Enum.Parse(target, text, ignoreCase: true)
                : Convert.ChangeType(text, target, CultureInfo.InvariantCulture);
        }
        catch (Exception e) when (e is FormatException or InvalidCastException or OverflowException or ArgumentException)
        {
            // A value that does not convert reads as the default.
            return null;
        }
    }

    /// <summary>Exceptions that must reach the script instead of turning into a default value.</summary>
    internal static bool IsLoud(Exception e) => e is OperationCanceledException or HostUnsupportedException or TimeoutException
        or Protocol.HostDisconnectedException or NotSupportedYetException or ThreadInterruptedException or NotAllowedException;

    public string? GetGameObject(string path)
    {
        Runtime.CheckScriptTermination();
        string p = GameHost.NormalizePath(path);
        return p switch
        {
            "sfc.myUserName" => JsonConvert.SerializeObject(_bot.PlayerImpl.Username),
            "world" => _bot.PlayerImpl.LoggedIn ? "{}" : null,
            _ => Host.Object(p, cache: false),
        };
    }

    public T? GetGameObject<T>(string path, T? def) => GameHost.Parse(GetGameObject(path), def);

    private readonly HashSet<string> _warned = new(StringComparer.Ordinal);
    private int _saidBagOnly;

    private string? WarnNull(string what)
    {
        lock (_warned)
        {
            if (_warned.Add(what))
                Runtime.LogWarning($"not allowed by BeastQuest: {what} (the script reads it as null)");
        }
        return null;
    }

    public void SetGameObject(string path, object value)
    {
        Runtime.CheckScriptTermination();
        string p = GameHost.NormalizePath(path);
        switch (p)
        {
            case "world.questTree":
                // CoreBots empties the client's quest cache when it grows; BeastQuest keeps its own copy.
                Runtime.LogDebug("Flash.SetGameObject(world.questTree) skipped: client memory cleanup");
                return;
            case "world.WALKSPEED":
                _bot.PlayerImpl.WalkSpeed = Convert.ToInt32(value, CultureInfo.InvariantCulture);
                return;
            case "stage.frameRate":
                _bot.Host.Soft("options.set", new System.Text.Json.Nodes.JsonObject { ["fps"] = Convert.ToInt32(value, CultureInfo.InvariantCulture) });
                return;
            default:
                throw new NotAllowedException($"not allowed by BeastQuest: Flash.SetGameObject(\"{p}\")");
        }
    }

    public string? CallGameFunction(string path, params object[] args)
    {
        Runtime.CheckScriptTermination();
        switch (path)
        {
            case "world.toggleMonsters":
                Runtime.LogDebug("Flash.CallGameFunction(world.toggleMonsters) skipped: BeastQuest's lag killer covers monster art");
                return null;
            case "world.isQuestInProgress":
                return _bot.QuestsImpl.IsInProgress(ArgInt(args, 0)) ? "true" : "false";
            case "world.getAchievement":
                return Achievement(args);
            case "world.getQuestValue":
                return QuestValue(ArgInt(args, 0));
            case "world.myAvatar.isEmailVerified":
                // The game's own test (Avatar.isEmailVerified): a flag, never the address.
                return Host.Object<double>("world.myAvatar.objData.intActivationFlag", 0, cache: false) == 5 ? "true" : "false";
            case "loaderInfo.applicationDomain.hasDefinition" when args.Length > 0 && args[0] as string == "InvCat":
                // CoreBots asks this before it counts bag space. BeastQuest does not say whether the client keeps
                // misc items apart, so the answer is the careful one: every item counts against the bag. A script
                // can then find the bag full too early, never too late.
                if (Interlocked.Exchange(ref _saidBagOnly, 1) == 0)
                    Runtime.LogInfo("bag space: every item counts as a bag item, because BeastQuest does not report the game's separate misc slots");
                return "false";
            case "world.toggleQuestLog":
            case "world.abandonQuest":
                // Both only change this window's quest log; the server is not told.
                WarnNull($"Flash.CallGameFunction(\"{path}\")");
                return null;
            case "world.maximumQuestTurnIns":
                return _bot.QuestsImpl.MaxTurnIns(ArgInt(args, 0)).ToString(CultureInfo.InvariantCulture);
            case "world.sendBuyItemRequestWithQuantity" when args.Length > 0 && args[0] is not null:
                // CoreBots buys this way. It goes through the same shop.buy and checks as Bot.Shops.BuyItem.
                JObject order = JObject.FromObject(args[0]);
                JToken? sel = order["iSel"];
                _bot.ShopsImpl.BuyItem(sel?.Value<int?>("ItemID") ?? 0, sel?.Value<int?>("ShopItemID") is > 0 and int listed ? listed : -1, order.Value<int?>("iQty") ?? -1);
                return null;
            case "world.acceptQuest":
                _bot.QuestsImpl.Accept(ArgInt(args, 0));
                return null;
            case "world.tryQuestComplete":
                _bot.QuestsImpl.Complete(ArgInt(args, 0), args.Length > 1 ? ArgInt(args, 1) : -1, false);
                return null;
            case "world.showQuests":
                _bot.QuestsImpl.Load(args.Select(a => Convert.ToInt32(a, CultureInfo.InvariantCulture)).ToArray());
                return null;
            case "world.setSpawnPoint":
                _bot.PlayerImpl.SetSpawnPoint();
                return null;
            case "world.cancelTarget":
                _bot.CombatImpl.CancelTarget();
                return null;
            case "world.cancelAutoAttack":
                _bot.CombatImpl.CancelAutoAttack();
                return null;
            case "world.rest":
                _bot.PlayerImpl.Rest();
                return null;
            default:
                throw new NotAllowedException($"not allowed by BeastQuest: Flash.CallGameFunction(\"{path}\")");
        }
    }

    /// <summary>
    /// How far the character is in quest chain <paramref name="slot"/>, as the game's World.getQuestValue reads it:
    /// one base 36 digit per slot, 100 slots to a field (strQuests, strQuests2, ...), -1 when the field is missing.
    /// A character that is not loaded throws, so a script never takes a failed read for "not started".
    /// </summary>
    private string QuestValue(int slot)
    {
        if (slot < 0)
            return "-1";
        int page = slot / 100;
        string field = page > 0 ? $"strQuests{page + 1}" : "strQuests";
        string? digits = GameHost.Parse<string?>(Host.Object($"world.myAvatar.objData.{field}", cache: false), null);
        if (digits is null)
        {
            if (page == 0 || Host.Object("world.myAvatar.objData.strQuests", cache: false) is null)
                throw new NotAllowedException("BeastQuest could not read the character's quest progress (is the character logged in?)");
            return "-1";
        }
        int at = slot % 100;
        char c = at < digits.Length ? digits[at] : '0';
        return (char.IsAsciiDigit(c) ? c - '0' : char.IsAsciiLetter(c) ? char.ToUpperInvariant(c) - 'A' + 10 : 0)
            .ToString(CultureInfo.InvariantCulture);
    }

    /// <summary>
    /// The game's achievement flag, "1" or "0": bit <c>args[1]</c> of the player field <c>args[0]</c> (ia0, ia1, ...).
    /// A field that does not read as a number throws, so a script never takes a failed read for "not earned"
    /// and tries to set the badge.
    /// </summary>
    private string Achievement(object[] args)
    {
        string field = args.Length > 0 ? args[0] as string ?? string.Empty : string.Empty;
        int bit = args.Length > 1 ? ArgInt(args, 1) : -1;
        if (!AchievementField().IsMatch(field) || bit is < 0 or > 31)
            throw new NotAllowedException($"not allowed by BeastQuest: Flash.CallGameFunction(\"world.getAchievement\") with field \"{field}\", index {bit}");
        double? value = GameHost.Parse<double?>(Host.Object($"world.myAvatar.objData.{field}", cache: false), null);
        if (value is not double flags || flags is < int.MinValue or > uint.MaxValue)
            throw new NotAllowedException($"BeastQuest could not read achievement field \"{field}\" (is the character logged in?)");
        // Flash hands the field over signed or unsigned; bit 31 is the sign bit.
        return ((long)flags >> bit & 1) == 1 ? "1" : "0";
    }

    [System.Text.RegularExpressions.GeneratedRegex(@"\A[a-z]{1,4}[0-9]{1,2}\z")]
    private static partial System.Text.RegularExpressions.Regex AchievementField();

    private static int ArgInt(object[] args, int index)
        => index < args.Length ? Convert.ToInt32(args[index], CultureInfo.InvariantCulture) : 0;

    public T? CallGameFunction<T>(string path, params object[] args) => GameHost.Parse<T>(CallGameFunction(path, args), default!);

    public string? GetArrayObject(string path, int index) => GetGameObject($"{GameHost.NormalizePath(path)}.{index}");

    public T? GetArrayObject<T>(string path, int index, T? def) => GameHost.Parse(GetArrayObject(path, index), def);
}

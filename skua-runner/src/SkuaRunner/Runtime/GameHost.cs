using System.Collections;
using System.Dynamic;
using System.Globalization;
using System.Text.Json.Nodes;
using Newtonsoft.Json;
using SkuaRunner.Protocol;

namespace SkuaRunner.Runtime;

/// <summary>BeastQuest refused a call on purpose: a capability the owner did not grant, or a guard.</summary>
public sealed class NotAllowedException : InvalidOperationException
{
    public NotAllowedException(string message) : base(message) { }
}

/// <summary>
/// BeastQuest refused a request's text (bad_request): a name or text with characters the server does not
/// let reach the game (CONTROL-PROTOCOL section 6), or a parameter it does not take.
/// </summary>
public sealed class HostRefusedException : InvalidOperationException
{
    public HostRefusedException(string message) : base(message) { }
}

/// <summary>BeastQuest has no game function by this name for script helpers.</summary>
public sealed class HostUnsupportedException : NotSupportedException
{
    public HostUnsupportedException(string function, string message)
        : base($"BeastQuest does not offer \"{function}\" to scripts: {message}")
    {
        Function = function;
    }

    public string Function { get; }
}

/// <summary>
/// Everything the runtime asks of BeastQuest, on top of <see cref="HostConnection"/>
/// (docs/CONTROL-PROTOCOL.md):
/// <list type="bullet">
/// <item>typed commands (map.join, combat.rest, quest.accept, ...), with the protocol's error codes turned
/// into exceptions the script understands;</item>
/// <item>a local mirror of BeastQuest's <c>state</c> (section <see cref="Mirror"/>): every getter reads
/// it with no round trip, and it is refreshed only when an action or an event says it changed;</item>
/// <item>allowlisted flash.call names and getGameObject on <c>world.*</c> paths, which cost one game frame
/// each, for the reads <c>state</c> does not carry.</item>
/// </list>
/// Error rules: unsupported, forbidden, blocked and needs_approval always reach the script, as do stops,
/// timeouts and a lost connection. Ordinary game failures (not_logged_in, no_game, game_error, not_found)
/// become the default value with a debug line.
/// </summary>
internal sealed class GameHost
{
    private static readonly HashSet<string> SoftCodes = new(StringComparer.Ordinal)
    {
        "not_logged_in", "no_game", "game_error", "not_found", "app_unavailable", "no_tab", "internal", "busy",
    };

    /// <summary>The state sections read most often: refreshed together.</summary>
    private static readonly string[] LiveSections = { "player", "map", "monsters", "drops", "skills", "auras" };

    /// <summary>The item lists, with the game's own item objects (<c>raw</c>): refreshed when items change.</summary>
    private static readonly string[] ItemSections = { "inventory", "temp_inventory", "bank", "quests" };

    /// <summary>
    /// getGameObject answers (values the state lacks: slots, house items, factions, guild) live this long, or
    /// until one of our actions that touches items.
    /// </summary>
    private const int ObjectMaxAgeMs = 5000;

    /// <summary>
    /// When the mirror asks BeastQuest again. A group is re-read when one of our own actions just ran (once,
    /// right away), when an event marked it changed (at most once per <c>MinIntervalMs</c>), or when it is
    /// older than <c>MaxStaleMs</c> (BeastQuest's player snapshot moves about twice a second on its own).
    /// </summary>
    private sealed class MirrorGroup
    {
        public required string Name { get; init; }
        public required string[] Sections { get; init; }
        public required bool Raw { get; init; }
        public required int MinIntervalMs { get; init; }
        public int MaxStaleMs { get; set; }
        public JsonObject? Value;
        public long At;
        public bool Dirty;
        public bool Force;
        public long Reads;
    }

    private readonly MirrorGroup _live = new() { Name = "live", Sections = LiveSections, Raw = false, MinIntervalMs = 200, MaxStaleMs = 1000 };
    private readonly MirrorGroup _items = new() { Name = "items", Sections = ItemSections, Raw = true, MinIntervalMs = 300, MaxStaleMs = 5000 };

    private readonly ScriptRuntime _runtime;
    private readonly object _cacheLock = new();
    private long _epoch;
    private readonly Dictionary<string, (long epoch, long at, string? json)> _objects = new(StringComparer.Ordinal);
    private readonly HashSet<string> _refusedPaths = new(StringComparer.Ordinal);
    private readonly HashSet<string> _reportedRefusals = new(StringComparer.Ordinal);
    private HashSet<string>? _catalogue;

    public GameHost(ScriptRuntime runtime)
    {
        _runtime = runtime;
    }

    private HostConnection Connection => _runtime.Host;

    public bool HasCap(string cap) => Connection.Caps.Contains(cap);

    private (long At, JsonObject? Value, bool Dirty) _cooldowns = (long.MinValue / 2, null, true);

    /// <summary>
    /// Milliseconds left on one cooldown from BeastQuest's player.cooldowns ({gcd_ms, skills_ms[], locks_ms{}}),
    /// counted down locally from the last read. A new read happens after one of our skills or game actions
    /// (cooldowns start then), or when the last one is two seconds old. Null when BeastQuest does not offer
    /// player.cooldowns or the read failed.
    /// </summary>
    public int? CooldownLeft(Func<JsonObject, JsonNode?> pick)
    {
        if (!Offers("player.cooldowns"))
            return null;
        long now = Environment.TickCount64;
        (long at, JsonObject? value, bool dirty) snap;
        lock (_cacheLock)
            snap = _cooldowns;
        if (snap.value is null || snap.dirty || now - snap.at > 2000)
        {
            JsonObject? fresh = Soft("player.cooldowns", null) as JsonObject;
            now = Environment.TickCount64;
            lock (_cacheLock)
                _cooldowns = (now, fresh, false);
            snap = (now, fresh, false);
        }
        if (snap.value is null || pick(snap.value) is not JsonValue v || !v.TryGetValue(out double ms))
            return null;
        return (int)Math.Max(0, ms - (now - snap.at));
    }

    /// <summary>Our own skill or game action just went out: the next cooldown read asks BeastQuest again.</summary>
    public void CooldownsChanged()
    {
        lock (_cacheLock)
            _cooldowns.Dirty = true;
    }

    public bool Offers(string op)
    {
        if (_catalogue is null)
        {
            HashSet<string> ids = new(StringComparer.Ordinal);
            try
            {
                JsonNode? value = Connection.Request("commands", null, TimeSpan.FromSeconds(10), _runtime.ShutdownToken);
                JsonArray? list = value as JsonArray ?? (value as JsonObject)?["commands"] as JsonArray;
                foreach (JsonNode? c in list ?? new JsonArray())
                    if (c?["id"]?.GetValue<string>() is string id)
                        ids.Add(id);
            }
            catch (HostErrorException e)
            {
                _runtime.LogDebug($"commands catalogue not available: {e.Message}");
            }
            _catalogue = ids;
        }
        return _catalogue.Contains(op);
    }

    // ---- the mirror -------------------------------------------------------------------------------------

    /// <summary>
    /// The live sections are re-read at least once a second; without packet events (no packets.read) the
    /// typed events say less, so twice a second.
    /// </summary>
    public void SetPacketFed(bool packetFed)
    {
        lock (_cacheLock)
            _live.MaxStaleMs = packetFed ? 1000 : 500;
    }

    /// <summary>Our own action just ran: the next read of the named groups asks BeastQuest right away.</summary>
    public void Invalidate(bool items = true)
    {
        lock (_cacheLock)
        {
            _live.Force = true;
            if (items)
            {
                _items.Force = true;
                _epoch++;
            }
        }
        CooldownsChanged();
    }

    /// <summary>An event says the game changed: re-read the named groups at the next read, within their rate.</summary>
    public void MarkChanged(bool live, bool items)
    {
        lock (_cacheLock)
        {
            if (live)
                _live.Dirty = true;
            if (items)
                _items.Dirty = true;
        }
    }

    /// <summary>How many state reads each group made, for the run's request-rate line.</summary>
    public (long Live, long Items) MirrorReads
    {
        get
        {
            lock (_cacheLock)
                return (_live.Reads, _items.Reads);
        }
    }

    private JsonObject Mirror(MirrorGroup g)
    {
        _runtime.CheckScriptTermination();
        long now = Environment.TickCount64;
        lock (_cacheLock)
        {
            if (g.Value is not null && !g.Force)
            {
                long age = now - g.At;
                if (age < g.MaxStaleMs && (!g.Dirty || age < g.MinIntervalMs))
                    return g.Value;
            }
            // Cleared before the read, so a change reported while it is in flight is read next time.
            g.Force = false;
            g.Dirty = false;
        }
        JsonObject fresh = ReadState(g.Raw, g.Sections);
        lock (_cacheLock)
        {
            g.Reads++;
            // A failed read (no game yet, a busy app) keeps the last good copy and tries again soon.
            if (!g.Sections.Any(fresh.ContainsKey) && g.Value is not null)
            {
                g.Dirty = true;
                return g.Value;
            }
            g.Value = fresh;
            g.At = Environment.TickCount64;
        }
        return fresh;
    }

    /// <summary>Inventory, temp inventory, bank and quests (with the game's item objects) from the mirror.</summary>
    public JsonObject Items => Mirror(_items);

    /// <summary>Player, map, monsters, drops, skills and auras from the mirror.</summary>
    public JsonObject Live => Mirror(_live);

    public JsonObject Player => Live["player"] as JsonObject ?? new JsonObject();
    public JsonObject MapState => Live["map"] as JsonObject ?? new JsonObject();
    public JsonArray Monsters => Live["monsters"] as JsonArray ?? new JsonArray();
    public JsonArray Drops => Live["drops"] as JsonArray ?? new JsonArray();
    public JsonArray Skills => Live["skills"] as JsonArray ?? new JsonArray();
    public JsonObject Auras => Live["auras"] as JsonObject ?? new JsonObject();

    /// <summary>One uncached state read of the named sections.</summary>
    public JsonObject ReadState(bool raw, params string[] sections)
    {
        JsonArray list = new();
        foreach (string s in sections)
            list.Add(s);
        JsonObject p = new() { ["sections"] = list };
        if (raw)
            p["raw"] = true;
        JsonNode? value = Soft("state", p, null);
        return value as JsonObject ?? new JsonObject();
    }

    /// <summary>
    /// Reads, and commands that change nothing the state carries (client-only messages, options, social
    /// settings): they do not make the mirror re-read.
    /// </summary>
    private static bool LeavesStateAlone(string op)
        => op is "state" or "flash.call" or "commands" or "player.cooldowns" or "quest.values" or "events.subscribe"
            or "chat.local" or "options.lite" or "options.set" or "player.pref" or "player.afk_clear" or "mail.list"
            or "quest.update_client";

    /// <summary>Commands whose effect shows in the item lists (the rest only touch the live sections).</summary>
    private static bool TouchesItems(string op)
        => op.StartsWith("drops.", StringComparison.Ordinal) || op.StartsWith("quest.", StringComparison.Ordinal)
           || op.StartsWith("shop.", StringComparison.Ordinal) || op.StartsWith("bank.", StringComparison.Ordinal)
           || op.StartsWith("mail.", StringComparison.Ordinal) || op is "packet.send" or "map.join" or "map.house";

    private static bool FlashTouchesItems(string fn)
        => fn is "equipItem" or "equipPotion" or "getMapItem" or "openBank" or "transferToBank" or "transferToInv"
            or "buyItem" or "buyItemQty" or "buyItemQtyById" or "sellItem" or "loadQuest" or "acceptQuest" or "completeQuest" or "rejectDrop";

    // ---- typed commands ---------------------------------------------------------------------------------

    /// <summary>Runs a command; ordinary game failures throw <see cref="HostErrorException"/>.</summary>
    public JsonNode? Command(string op, JsonObject? parameters = null, TimeSpan? timeout = null)
    {
        _runtime.CheckScriptTermination();
        try
        {
            return Connection.Request(op, parameters, timeout ?? _runtime.Settings.RequestTimeout, _runtime.CurrentToken);
        }
        catch (OperationCanceledException) when (_runtime.CurrentToken.IsCancellationRequested)
        {
            _runtime.CheckScriptTermination();
            throw;
        }
        catch (HostErrorException e)
        {
            throw Translate(e);
        }
        finally
        {
            if (!LeavesStateAlone(op))
                Invalidate(TouchesItems(op));
        }
    }

    /// <summary>Runs a command; ordinary game failures return null with a debug line.</summary>
    public JsonNode? Soft(string op, JsonObject? parameters = null, TimeSpan? timeout = null)
        => Soft(op, parameters, timeout, out _);

    /// <summary>The same, with the game's own words for a failure in <paramref name="why"/> (null when it worked).</summary>
    public JsonNode? Soft(string op, JsonObject? parameters, TimeSpan? timeout, out string? why)
    {
        why = null;
        try
        {
            return Command(op, parameters, timeout);
        }
        catch (HostErrorException e) when (SoftCodes.Contains(e.Code))
        {
            _runtime.LogDebug($"{op} failed in BeastQuest: {e.Code}: {e.HostMessage}");
            why = e.HostMessage;
            return null;
        }
    }

    /// <summary>
    /// Turns BeastQuest's error codes into the exceptions a script expects. Refusals (bad text, a missing
    /// permission) are also written to the log once each, in plain words, so a script that catches and
    /// ignores them still leaves a trace the owner can read.
    /// </summary>
    private Exception Translate(HostErrorException e)
    {
        switch (e.Code)
        {
            case "forbidden":
                return Refusal(new NotAllowedException(
                    $"BeastQuest did not allow {e.Op} ({e.HostMessage}); the script was not approved for it, or this connection may not do it"));
            case "blocked":
                return Refusal(new NotAllowedException($"BeastQuest blocks {e.Op}: {e.HostMessage}"));
            case "needs_approval":
                return Refusal(new NotAllowedException($"{e.Op} needs the owner's approval in BeastQuest first: {e.HostMessage}"));
            case "unsupported":
                return new HostUnsupportedException(e.Op, e.HostMessage);
            case "stopped":
            case "cancelled":
                _runtime.CheckScriptTermination();
                return new OperationCanceledException($"{e.Op} ended: {e.Code}");
            case "timeout":
                return new TimeoutException($"{e.Op} did not finish in time: {e.HostMessage}");
            case "bad_request":
                return Refusal(new HostRefusedException($"BeastQuest refused {e.Op}: {e.HostMessage}"));
            case "unknown_command":
            case "bad_frame":
                return new InvalidOperationException($"BeastQuest rejected {e.Op}: {e.Code}: {e.HostMessage}");
            default:
                return e;
        }
    }

    private Exception Refusal(Exception e)
    {
        bool first;
        lock (_reportedRefusals)
            first = _reportedRefusals.Add(e.Message);
        if (first)
            _runtime.LogWarning(e.Message);
        return e;
    }

    // ---- flash.call -------------------------------------------------------------------------------------

    /// <summary>
    /// One allowlisted game call (CONTROL-PROTOCOL section 7); returns its string result. Game failures
    /// read as null; a name BeastQuest does not offer throws <see cref="HostUnsupportedException"/> naming it.
    /// </summary>
    public string? Flash(string fn, params object?[] args)
    {
        // The same answers Object gives, for a script that calls getGameObject itself through Flash.Call:
        // the account email is never asked of BeastQuest, a credential path reads null.
        if (fn.StartsWith("getGameObject", StringComparison.Ordinal) && args.Length > 0 && args[0] is string rawPath)
        {
            string path = NormalizePath(rawPath);
            if (path.Contains("email", StringComparison.OrdinalIgnoreCase))
                return "\"\"";
            if (IsCredentialPath(path))
                return null;
        }
        JsonArray jsonArgs = new();
        foreach (object? a in args)
            jsonArgs.Add(ToJsonArg(a));
        try
        {
            JsonNode? value = Soft("flash.call", new JsonObject { ["fn"] = fn, ["args"] = jsonArgs });
            if (!IsReadName(fn))
                Invalidate(FlashTouchesItems(fn));
            // Whatever the call, the script never gets an email address or a secret field out of it
            // (a parent object such as world.myAvatar.objData carries the email).
            return value switch
            {
                null => null,
                JsonValue v when v.TryGetValue(out string? s) => CredentialFilter.ScrubGameValue(s),
                _ => CredentialFilter.ScrubGameValue(value.ToJsonString(WireJson.Options)),
            };
        }
        catch (HostUnsupportedException)
        {
            throw new HostUnsupportedException(fn, "not on BeastQuest's flash.call allowlist");
        }
        catch (HostRefusedException)
        {
            // The refusal is already in the log.
            return null;
        }
    }

    private static bool IsReadName(string fn)
        => fn.StartsWith("get", StringComparison.Ordinal) || fn.StartsWith("is", StringComparison.OrdinalIgnoreCase)
           || fn.StartsWith("has", StringComparison.Ordinal) || fn.StartsWith("can", StringComparison.Ordinal)
           || fn.StartsWith("are", StringComparison.Ordinal) || fn is "username" or "skillAvailable" or "playersInMap" or "findHuntCell";

    public bool FlashBool(string fn, params object?[] args)
        => string.Equals(Flash(fn, args)?.Trim('"'), "true", StringComparison.OrdinalIgnoreCase);

    public int FlashInt(string fn, params object?[] args)
        => int.TryParse(Flash(fn, args)?.Trim('"'), NumberStyles.Integer, CultureInfo.InvariantCulture, out int n) ? n : 0;

    // ---- getGameObject ----------------------------------------------------------------------------------

    /// <summary>
    /// JSON of a game object by dotted path. BeastQuest reads only <c>world.*</c>
    /// paths; any other root, or a path it refuses, reads as null with one warning per path. Results are
    /// cached until the next packet event, action, or two seconds.
    /// </summary>
    public string? Object(string path, bool cache = true)
    {
        _runtime.CheckScriptTermination();
        path = NormalizePath(path);
        // Never asked of BeastQuest: the account email reads "", a credential path null (BeastQuest refuses
        // those segments too, section 7).
        if (path.Contains("email", StringComparison.OrdinalIgnoreCase))
            return "\"\"";
        if (IsCredentialPath(path))
            return null;
        long epoch;
        lock (_cacheLock)
        {
            epoch = _epoch;
            if (_refusedPaths.Contains(path))
                return null;
            if (cache && _objects.TryGetValue(path, out (long epoch, long at, string? json) hit)
                && hit.epoch == epoch && Environment.TickCount64 - hit.at < ObjectMaxAgeMs)
                return hit.json;
        }
        string? json;
        try
        {
            json = Flash("getGameObject", path);
        }
        catch (NotAllowedException e)
        {
            lock (_cacheLock)
                _refusedPaths.Add(path);
            _runtime.LogWarning($"{e.Message} (the script reads it as null)");
            return null;
        }
        if (json is "null" or "undefined" or "")
            json = null;
        if (cache)
        {
            lock (_cacheLock)
                _objects[path] = (epoch, Environment.TickCount64, json);
        }
        return json;
    }

    public T Object<T>(string path, T def, bool cache = true) => Parse(Object(path, cache), def);

    /// <summary>A path segment BeastQuest treats as a credential: pass, pword, token, login, mcLogin.</summary>
    internal static bool IsCredentialPath(string path)
        => path.Split('.').Any(s => s.Contains("pass", StringComparison.OrdinalIgnoreCase)
                                    || s.Contains("pword", StringComparison.OrdinalIgnoreCase)
                                    || s.Contains("token", StringComparison.OrdinalIgnoreCase)
                                    || s.Contains("login", StringComparison.OrdinalIgnoreCase));

    /// <summary>Scripts write bracket keys (<c>a["b"]</c>); BeastQuest's walker takes dots only.</summary>
    internal static string NormalizePath(string path)
    {
        if (!path.Contains('['))
            return path.Trim();
        System.Text.StringBuilder sb = new();
        foreach (string part in path.Split(new[] { '[', ']' }, StringSplitOptions.RemoveEmptyEntries))
        {
            string p = part.Trim().Trim('"', '\'').Trim('.');
            if (p.Length == 0)
                continue;
            if (sb.Length > 0)
                sb.Append('.');
            sb.Append(p);
        }
        return sb.ToString();
    }

    public static T Parse<T>(string? json, T def)
    {
        if (string.IsNullOrEmpty(json))
            return def;
        try
        {
            return JsonConvert.DeserializeObject<T>(json) ?? def;
        }
        catch (JsonException)
        {
            return def;
        }
    }

    // ---- small JSON helpers -----------------------------------------------------------------------------

    public static string Str(JsonNode? node, string key, string def = "")
        => node?[key] is JsonValue v && v.TryGetValue(out string? s) ? s ?? def : node?[key] is JsonValue n ? n.ToString() : def;

    public static int Int(JsonNode? node, string key, int def = 0)
    {
        if (node?[key] is not JsonValue v)
            return def;
        if (v.TryGetValue(out int i))
            return i;
        if (v.TryGetValue(out long l))
            return (int)Math.Clamp(l, int.MinValue, int.MaxValue);
        if (v.TryGetValue(out double d))
            return (int)d;
        return v.TryGetValue(out string? s) && int.TryParse(s, NumberStyles.Integer, CultureInfo.InvariantCulture, out int p) ? p : def;
    }

    public static bool Bool(JsonNode? node, string key, bool def = false)
    {
        if (node?[key] is not JsonValue v)
            return def;
        if (v.TryGetValue(out bool b))
            return b;
        return v.TryGetValue(out string? s) ? string.Equals(s, "true", StringComparison.OrdinalIgnoreCase) : def;
    }

    public static bool Has(JsonNode? node, string key) => node is JsonObject o && o.ContainsKey(key) && o[key] is not null;

    /// <summary>Argument mapping for flash.call: strings, numbers, booleans and null only (section 7).</summary>
    internal static JsonNode? ToJsonArg(object? o)
    {
        switch (o)
        {
            case null:
                return null;
            case bool b:
                return JsonValue.Create(b);
            case int i:
                return JsonValue.Create(i);
            case long l:
                return JsonValue.Create(l);
            case short s:
                return JsonValue.Create(s);
            case byte by:
                return JsonValue.Create(by);
            case double d:
                return JsonValue.Create(d);
            case float f:
                return JsonValue.Create(f);
            case decimal m:
                return JsonValue.Create(m);
            case Enum e:
                return JsonValue.Create(e.ToString());
            case ExpandoObject or IDictionary or Array:
                return JsonValue.Create(JsonConvert.SerializeObject(o));
            default:
                return JsonValue.Create(Convert.ToString(o, CultureInfo.InvariantCulture));
        }
    }
}

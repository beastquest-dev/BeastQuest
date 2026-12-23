using System.Globalization;
using Newtonsoft.Json;
using Newtonsoft.Json.Linq;
using Skua.Core.Interfaces;
using Skua.Core.Models.Auras;
using Skua.Core.Models.Items;

namespace SkuaRunner.Runtime.Parts;

/// <summary>Shared aura reads; the subject is "Self" or "Target".</summary>
internal abstract class AurasBase : BotPart
{
    private readonly bool _ofTarget;

    protected AurasBase(SkuaBot bot, bool ofTarget) : base(bot)
    {
        _ofTarget = ofTarget;
    }

    protected abstract string? AuraJson();

    /// <summary>"self" or "target": this subject's list in BeastQuest's auras state section.</summary>
    private string StateKey => _ofTarget ? "target" : "self";

    /// <summary>
    /// This subject's auras from the mirrored state (no request), as the game's own aura records: BeastQuest
    /// merges entries of one name into {name, value, stacks, duration_s, started_ms}, so each comes back as
    /// <c>stacks</c> records carrying an equal share of the value.
    /// Null when BeastQuest's state has no auras section (an older BeastQuest).
    /// </summary>
    protected string? StateAuraJson()
    {
        if (Host.Auras[StateKey] is not System.Text.Json.Nodes.JsonArray list)
            return null;
        JArray auras = new();
        long remaining = 1024 * 1024;
        foreach (System.Text.Json.Nodes.JsonNode? a in list)
        {
            if (a is null)
                continue;
            int stacks = Math.Max(1, GameHost.Int(a, "stacks"));
            string name = GameHost.Str(a, "name");
            if (stacks > 1024 || stacks > 4096 - auras.Count || (remaining -= (long)name.Length * stacks) < 0)
                return "[]";
            double value = a["value"] is System.Text.Json.Nodes.JsonValue v && v.TryGetValue(out double d) ? d : stacks;
            double? duration = a["duration_s"] is System.Text.Json.Nodes.JsonValue dv && dv.TryGetValue(out double ds) ? ds : null;
            long started = a["started_ms"] is System.Text.Json.Nodes.JsonValue sv && sv.TryGetValue(out double ms) ? (long)ms : 0;
            for (int i = 0; i < stacks; i++)
            {
                auras.Add(new JObject
                {
                    ["nam"] = name,
                    ["val"] = value / stacks,
                    ["dur"] = duration is double x ? (int)Math.Round(x) : 0,
                    ["ts"] = started,
                    ["isNew"] = false,
                });
            }
        }
        return auras.ToString(Formatting.None);
    }

    public List<Aura> Auras => GameHost.Parse(AuraJson(), new List<Aura>());

    public Aura? GetAura(string auraName) => Auras.Find(a => a.Name.Equals(auraName.Trim(), StringComparison.OrdinalIgnoreCase));

    public bool HasActiveAura(string auraName) => Auras.Any(a => auraName.Split(',', StringSplitOptions.TrimEntries).Contains(a.Name, StringComparer.OrdinalIgnoreCase));

    public float GetAuraValue(string auraName)
    {
        if (Host.Auras[StateKey] is System.Text.Json.Nodes.JsonArray list)
        {
            System.Text.Json.Nodes.JsonNode? hit = list.FirstOrDefault(a => a is not null && GameHost.Str(a, "name").Equals(auraName, StringComparison.OrdinalIgnoreCase));
            return hit?["value"] is System.Text.Json.Nodes.JsonValue v && v.TryGetValue(out double d) ? (float)d : hit is null ? 0 : 1;
        }
        return Host.FlashInt("getAurasValue", !_ofTarget, auraName);
    }

    /// <summary>Reads an aura array from a game object path, dropping the caster reference the game keeps in it.</summary>
    protected string? AurasAt(string path)
    {
        if (GameHost.Parse<JArray?>(Host.Object(path, cache: false), null) is not JArray auras)
            return null;
        foreach (JToken a in auras)
            if (a is JObject o)
                o.Remove("cLeaf");
        return auras.ToString(Formatting.None);
    }
}

[CoverMembersOf(typeof(IScriptSelfAuras))]
internal sealed partial class SelfAurasPart : AurasBase, IScriptSelfAuras
{
    public SelfAurasPart(SkuaBot bot) : base(bot, ofTarget: false) { }

    [Partial("from BeastQuest's auras state section (entries of one name merged, given back as one record per stack); the game's dataLeaf.auras on an older BeastQuest")]
    protected override string? AuraJson() => StateAuraJson() ?? AurasAt("world.myAvatar.dataLeaf.auras");
}

[CoverMembersOf(typeof(IScriptTargetAuras))]
internal sealed partial class TargetAurasPart : AurasBase, IScriptTargetAuras
{
    public TargetAurasPart(SkuaBot bot) : base(bot, ofTarget: true) { }

    protected override string? AuraJson() => StateAuraJson() ?? AurasAt("world.myAvatar.target.dataLeaf.auras");

    public string GetMonsterAura(int monID) => AurasAt($"world.monTree.{monID}.auras") ?? "[]";
}

[CoverMembersOf(typeof(IUltraBossHelper))]
internal sealed partial class UltraBossHelperPart : BotPart, IUltraBossHelper
{
    public UltraBossHelperPart(SkuaBot bot) : base(bot) { }

    public bool IsCounterAttackEnabled { get; private set; }
    public bool IsCounterAttackActive { get; private set; }

    public void EnableCounterAttack()
    {
        IsCounterAttackEnabled = true;
        Bot.CombatImpl.EnableCounterHandler = true;
        OnCounterAttack(!Bot.CounterAttacks.IsActive);
        SetAttacksStopped(IsCounterAttackActive);
        Host.Soft("options.set", new System.Text.Json.Nodes.JsonObject { ["anti_counter"] = true });
    }

    public void DisableCounterAttack()
    {
        Bot.CombatImpl.EnableCounterHandler = false;
        IsCounterAttackEnabled = IsCounterAttackActive = false;
        SetAttacksStopped(false);
        Host.Soft("options.set", new System.Text.Json.Nodes.JsonObject { ["anti_counter"] = false });
    }

    public void SetAttacksStopped(bool shouldStop) => Bot.Combat.StopAttacking = shouldStop;

    /// <summary>The router tells us when a counter attack starts or fades.</summary>
    internal void OnCounterAttack(bool faded)
    {
        if (IsCounterAttackEnabled)
            IsCounterAttackActive = !faded;
    }
}

[CoverMembersOf(typeof(IScriptBoost))]
internal sealed partial class BoostsPart : BotPart, IScriptBoost
{
    private Thread? _thread;
    private CancellationTokenSource? _cts;

    public BoostsPart(SkuaBot bot) : base(bot) { }

    public bool Enabled => _thread is { IsAlive: true };
    public int ClassBoostID { get; set; }
    public int ExperienceBoostID { get; set; }
    public int GoldBoostID { get; set; }
    public int ReputationBoostID { get; set; }
    public bool UseClassBoost { get; set; }
    public bool UseExperienceBoost { get; set; }
    public bool UseGoldBoost { get; set; }
    public bool UseReputationBoost { get; set; }

    private bool _warned;
    private static string BoostName(BoostType type) => type switch
    {
        BoostType.Class => "Class Boost",
        BoostType.Experience => "XP Boost",
        BoostType.Reputation => "Rep Boost",
        _ => "Gold Boost"
    };

    public bool IsBoostActive(BoostType boost) => Bot.Self.HasActiveAura(BoostName(boost));

    public void UseBoost(int id)
    {
        if (!_warned)
        {
            Runtime.LogWarning($"Cannot use boost {id}. BeastQuest offers no command for consuming a server-use item.");
            _warned = true;
        }
    }

    public int GetBoostID(BoostType boostType, bool searchBank = true) => FindServerUseItem(BoostName(boostType), searchBank);

    private int FindServerUseItem(string name, bool searchBank)
    {
        bool Match(InventoryItem item) => item.Category == ItemCategory.ServerUse &&
            item.Name.Contains(name, StringComparison.OrdinalIgnoreCase);
        return Bot.Inventory.Items.Find(Match)?.ID ?? (searchBank ? Bot.Bank.Items.Find(Match)?.ID : null) ?? 0;
    }

    [Partial("checks the chosen boosts and warns when one is needed. BeastQuest does not offer boost consumption")]
    public void Start()
    {
        if (Enabled)
            return;
        CancellationTokenSource cts = new();
        _cts = cts;
        _thread = new Thread(() => Loop(cts.Token)) { Name = "skua-boosts", IsBackground = true };
        _thread.Start();
    }

    public void Stop()
    {
        _cts?.Cancel();
        if (_thread is not null && Thread.CurrentThread != _thread)
            _thread.Join(TimeSpan.FromSeconds(2));
        _thread = null;
        _cts = null;
    }

    private void Loop(CancellationToken token)
    {
        try
        {
            while (!token.IsCancellationRequested && !Bot.ShouldExit)
            {
                CheckBoosts(token);
                if (token.WaitHandle.WaitOne(30000)) break;
            }
        }
        catch (OperationCanceledException) { }
        catch (Exception e) { Runtime.LogWarning($"Boost checking stopped: {e.Message}"); }
    }

    private IEnumerable<(BoostType Type, int Preferred)> RequestedBoosts()
    {
        if (UseClassBoost) yield return (BoostType.Class, ClassBoostID);
        if (UseExperienceBoost) yield return (BoostType.Experience, ExperienceBoostID);
        if (UseGoldBoost) yield return (BoostType.Gold, GoldBoostID);
        if (UseReputationBoost) yield return (BoostType.Reputation, ReputationBoostID);
    }

    private void CheckBoosts(CancellationToken token)
    {
        foreach (var (type, preferred) in RequestedBoosts())
        {
            if (token.IsCancellationRequested || !Bot.Player.Playing) break;
            if (IsBoostActive(type)) continue;
            int item = preferred > 0 ? preferred : GetBoostID(type);
            if (item <= 0) continue;

            UseBoost(item);
            if (token.WaitHandle.WaitOne(TimeSpan.FromSeconds(1))) break;
        }
    }
}

internal sealed class Handler : IHandler
{
    public Handler(string name, int ticks, Func<IScriptInterface, bool> function)
    {
        Name = name;
        Ticks = ticks;
        Function = function;
    }

    public string Name { get; }
    public int Ticks { get; }
    public Func<IScriptInterface, bool> Function { get; }

    /// <summary>Environment.TickCount64 of the last run; null until the first run.</summary>
    internal long? LastRun { get; set; }
}

[CoverMembersOf(typeof(IScriptHandlers))]
internal sealed partial class HandlersPart : IScriptHandlers
{
    private readonly object _lock = new();
    private readonly List<IHandler> _handlers = new();

    public IEnumerable<IHandler> CurrentHandlers
    {
        get { lock (_lock) return _handlers.ToList(); }
    }

    public IHandler RegisterHandler(int ticks, Func<IScriptInterface, bool> function, string? name = null)
    {
        Handler handler = new(name ?? function.Method.Name, ticks, function);
        lock (_lock) _handlers.Add(handler);
        return handler;
    }

    public bool Remove(string name)
    {
        lock (_lock) return _handlers.RemoveAll(h => h.Name == name) != 0;
    }

    public bool Remove(IHandler handler)
    {
        lock (_lock) return _handlers.Remove(handler);
    }

    public bool Remove(List<IHandler> handlers)
    {
        lock (_lock) return _handlers.RemoveAll(handlers.Contains) != 0;
    }

    public void Clear()
    {
        lock (_lock)
            _handlers.Clear();
    }

    /// <summary>
    /// One timer pass: run each handler at most once per Ticks timer periods, the first
    /// time straight away; drop it when it returns false.
    /// </summary>
    internal void Tick(SkuaBot bot, int timerPeriodMs)
    {
        long now = Environment.TickCount64;
        foreach (Handler h in CurrentHandlers.OfType<Handler>())
        {
            if (h.LastRun is long last && now - last < (long)h.Ticks * timerPeriodMs)
                continue;
            h.LastRun = now;
            bool keep;
            try
            {
                keep = h.Function(bot);
            }
            catch (Exception e) when (e is not OperationCanceledException)
            {
                bot.Runtime.LogWarning($"handler \"{h.Name}\" failed: {e.GetType().Name}: {e.Message}");
                keep = true;
            }
            if (!keep)
                Remove(h);
        }
    }
}

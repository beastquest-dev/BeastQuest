using System.Globalization;
using System.Text.Json.Nodes;
using Newtonsoft.Json.Linq;
using Skua.Core.Interfaces;
using Skua.Core.Models;
using Skua.Core.Models.Skills;

namespace SkuaRunner.Runtime.Parts;

/// <summary>
/// A skill rotation: the steps of an advanced-skill string or AdvancedSkills.json entry, in
/// order, each used only when its health, mana, aura and wait rules allow it.
/// </summary>
internal sealed class RotationSkillProvider : ISkillProvider
{
    /// <summary>Longest a single wait rule holds the rotation, as in BeastQuest's own rules.</summary>
    private const int MaxWaitMs = 60_000;

    private readonly Func<bool, CombatState?> _state;
    private readonly Func<string?> _targetKey;
    private readonly Action<int> _wait;
    private IReadOnlyList<SkillStep> _steps = Array.Empty<SkillStep>();
    private bool _readsParty;
    private int _next;
    private string? _lastTarget;

    /// <param name="state">Reads the combat state (the argument asks for the players in the cell too).</param>
    /// <param name="targetKey">The current target's identity, null without a target.</param>
    /// <param name="wait">Waits that many milliseconds, or until the skill timer stops.</param>
    public RotationSkillProvider(Func<bool, CombatState?> state, Func<string?> targetKey, Action<int> wait)
    {
        _state = state;
        _targetKey = targetKey;
        _wait = wait;
    }

    public int SkillCount => _steps.Count;
    public bool ResetOnTarget { get; set; }

    public (int, int) GetNextSkill()
    {
        if (_steps.Count == 0) return (-1, -1);
        int index = _next;
        _next = (index + 1) % _steps.Count;
        return (index, _steps[index].Skill);
    }

    public bool? ShouldUseSkill(int skillIndex, bool canUse)
    {
        if (skillIndex < 0 || skillIndex >= _steps.Count)
            return true;
        SkillStep step = _steps[skillIndex];
        if (!canUse && step.Skip)
            return null;
        if (step.Rules.Count == 0)
            return true;
        bool? otherwise = step.Skip ? null : false;
        bool anyCondition = false, anyHeld = false;
        CombatState? state = null;
        foreach (SkillRule rule in step.Rules)
        {
            // Read once a step, and again after a wait: the fight went on meanwhile.
            state ??= _state(_readsParty);
            if (state is not { Alive: true })
                return false;
            if (rule.Kind == RuleKind.Wait)
            {
                _wait(Math.Min(rule.Value, MaxWaitMs));
                state = null;
                continue;
            }
            bool holds = state.Holds(rule);
            if (step.Any)
            {
                anyCondition = true;
                anyHeld |= holds;
            }
            else if (!holds)
            {
                return otherwise;
            }
        }
        return !step.Any || !anyCondition || anyHeld ? true : otherwise;
    }

    /// <summary>With ResetOnTarget: a new target, or losing the target, starts the rotation over.</summary>
    public bool OnTargetReset()
    {
        if (!ResetOnTarget)
            return false;
        string? last = _lastTarget;
        _lastTarget = _targetKey();
        if (last is null || last == _lastTarget)
            return false;
        _next = 0;
        return true;
    }

    public void OnPlayerDeath() => Restart();

    public void Stop() => Restart();

    private void Restart()
    {
        _next = 0;
        _lastTarget = null;
    }

    public void Load(string file)
    {
        _steps = SkillRuleText.Parse(file);
        _readsParty = _steps.Any(s => s.Rules.Any(r => r.Kind == RuleKind.PartyHealth));
        Restart();
    }

    public void Save(string file) => throw Unsupported.Member("ISkillProvider.Save");
}

[CoverMembersOf(typeof(IScriptSkill))]
internal sealed partial class SkillsPart : BotPart, IScriptSkill
{
    private const string GenericSkills = "0 | 1 | 2 | 3 | 4";

    private readonly RotationSkillProvider _base;
    private ISkillProvider? _provider;
    private Thread? _thread;
    private CancellationTokenSource? _cts;
    private readonly ManualResetEventSlim _running = new(true);

    public SkillsPart(SkuaBot bot) : base(bot)
    {
        _base = NewProvider(GenericSkills);
    }

    private RotationSkillProvider NewProvider(string skills)
    {
        RotationSkillProvider provider = new(party => CombatState.Read(Host, party), TargetKey, Sleep);
        provider.Load(skills);
        return provider;
    }

    private string? TargetKey()
        => Host.Player["target"] is JsonObject t
            ? $"{GameHost.Int(t, "mon_map_id")}:{GameHost.Int(t, "mon_id")}:{GameHost.Str(t, "cell")}:{GameHost.Str(t, "name")}"
            : null;

    /// <summary>A wait rule's pause; Stop ends it at once.</summary>
    private void Sleep(int ms) => (_cts?.Token ?? Runtime.StopToken).WaitHandle.WaitOne(ms);

    public ISkillProvider BaseProvider => _base;
    public ISkillProvider? OverrideProvider { get; set; }
    public bool TimerRunning => _thread is { IsAlive: true };
    public int SkillInterval { get; set; } = 100;
    public SkillUseMode SkillUseMode { get; set; } = SkillUseMode.UseIfAvailable;

    private const int MillisecondsPerTurn = 100;
    public int SkillTimeoutMs { get; set; } = -1;

    public int SkillTimeout
    {
        get => SkillTimeoutMs switch
        {
            > 0 and var duration => duration / MillisecondsPerTurn,
            var unlimited => unlimited
        };
        set => SkillTimeoutMs = value switch
        {
            <= 0 => value,
            > int.MaxValue / MillisecondsPerTurn => int.MaxValue,
            _ => value * MillisecondsPerTurn
        };
    }

    /// <summary>Ready (BeastQuest's skillAvailable answers the milliseconds left, 0 when ready) and enough mana.</summary>
    [Partial("cooldown from BeastQuest's player.cooldowns counted down locally, mana from its state; skill locks are not checked")]
    public bool CanUseSkill(int index)
    {
        if (index is < 0 or > 5 || GlobalCooldownRemaining() > 0 || SkillCooldownRemaining(index) > 0)
            return false;
        JsonNode? skill = Host.Skills.ElementAtOrDefault(index);
        return skill is null || GameHost.Int(skill, "mana") <= Bot.Player.Mana;
    }

    public int SkillCooldownRemaining(int index)
    {
        if (index >= 0 && Host.CooldownLeft(c => (c["skills_ms"] as JsonArray) is JsonArray s && index < s.Count ? s[index] : null) is int left)
            return left;
        return Host.FlashInt("skillAvailable", index.ToString(CultureInfo.InvariantCulture));
    }

    [Partial("from BeastQuest's player.cooldowns; 0 on a BeastQuest without it")]
    public int GlobalCooldownRemaining()
        => Host.CooldownLeft(c => c["gcd_ms"]) ?? 0;

    /// <summary>Uses the skill through BeastQuest's useSkill; answers whether it was ready when asked.</summary>
    [Partial("true when the skill was ready and the call went out; the game may still refuse it (no target)")]
    public bool UseSkill(int index)
    {
        if (!CanUseSkill(index))
            return false;
        return Host.FlashBool("useSkill", index.ToString(CultureInfo.InvariantCulture));
    }

    public void SetProvider(ISkillProvider provider) => OverrideProvider = provider;
    public void UseBaseProvider() => OverrideProvider = null;

    public void Pause() => _running.Reset();
    public void Resume() => _running.Set();

    public void Start()
    {
        if (TimerRunning) { Resume(); return; }
        var cts = CancellationTokenSource.CreateLinkedTokenSource(Runtime.StopToken, Runtime.ShutdownToken);
        _cts = cts;
        Resume();
        _thread = new Thread(() => Loop(cts.Token)) { IsBackground = true, Name = "skua-skills" };
        _thread.Start();
    }

    public void Stop()
    {
        _cts?.Cancel();
        _running.Set();
        if (_thread is not null && Thread.CurrentThread != _thread)
            _thread.Join(200);
        _thread = null;
        _provider?.Stop();
        _provider = null;
    }

    public void LoadAdvanced(string skills, int skillTimeout = -1, SkillUseMode skillMode = SkillUseMode.UseIfAvailable)
    {
        OverrideProvider = NewProvider(skills);
        SkillTimeout = skillTimeout;
        SkillUseMode = skillMode;
    }

    public void LoadAdvanced(string className, bool autoEquip, ClassUseMode useMode = ClassUseMode.Base) => LoadFromFile(className, useMode.ToString(), autoEquip, fallbackToFirst: true);

    public void LoadAdvanced(string className, string mode, bool autoEquip = true) => LoadFromFile(className, mode, autoEquip, fallbackToFirst: true);

    private void UseGeneric()
    {
        OverrideProvider = NewProvider(GenericSkills);
        SkillUseMode = SkillUseMode.UseIfAvailable;
    }

    private void LoadFromFile(string className, string mode, bool autoEquip, bool fallbackToFirst)
    {
        if (className == "generic")
        {
            UseGeneric();
            return;
        }
        if (autoEquip)
        {
            Bot.Inventory.EquipItem(className);
            Bot.Wait.ForItemEquip(className);
        }
        JObject? classEntry = FindClass(className);
        JObject? modeEntry = classEntry?.Properties()
            .FirstOrDefault(p => p.Name.Equals(mode, StringComparison.OrdinalIgnoreCase))?.Value as JObject;
        if (modeEntry is null && fallbackToFirst)
            modeEntry = classEntry?.Properties().Select(p => p.Value).OfType<JObject>().FirstOrDefault();
        if (modeEntry is null)
        {
            UseGeneric();
            return;
        }
        RotationSkillProvider provider = NewProvider(SkillRuleText.FromJson(modeEntry["skills"] as JArray));
        if (provider.SkillCount == 0)
        {
            UseGeneric();
            return;
        }
        provider.ResetOnTarget = modeEntry["resetComboOnTargetChange"] is JValue { Type: JTokenType.Boolean } reset && (bool)reset;
        OverrideProvider = provider;
        // skillTimeoutMs is milliseconds; the older skillTimeout counts skill intervals (100 ms each), 100 when absent.
        if (modeEntry["skillTimeoutMs"] is JValue { Type: JTokenType.Integer } ms)
            SkillTimeoutMs = (int)ms;
        else
            SkillTimeout = modeEntry["skillTimeout"] is JValue { Type: JTokenType.Integer } ticks ? (int)ticks : 100;
        // Exactly UseIfAvailable (also when absent); anything else waits for cooldowns.
        SkillUseMode = modeEntry["skillUseMode"] is null || modeEntry["skillUseMode"]!.ToString() == nameof(SkillUseMode.UseIfAvailable)
            ? SkillUseMode.UseIfAvailable
            : SkillUseMode.WaitForCooldown;
    }

    /// <summary>Data dir copy first, then the scripts repo's Skills/AdvancedSkills.json.</summary>
    private JObject? FindClass(string className)
    {
        string[] candidates =
        {
            ClientFileSources.SkuaAdvancedSkillsFile,
            Path.Combine(Runtime.Settings.ScriptsRoot, "Skills", "AdvancedSkills.json"),
        };
        foreach (string file in candidates.Where(File.Exists))
        {
            JObject all = JObject.Parse(File.ReadAllText(file));
            JProperty? match = all.Properties().FirstOrDefault(p => p.Name.Equals(className, StringComparison.OrdinalIgnoreCase));
            if (match?.Value is JObject entry)
                return entry;
        }
        return null;
    }

    private void Loop(CancellationToken token)
    {
        try
        {
            while (!token.IsCancellationRequested)
            {
                _running.Wait(token);
                if (token.WaitHandle.WaitOne(Math.Max(1, Step(token)))) break;
            }
        }
        catch (OperationCanceledException) when (token.IsCancellationRequested) { }
        catch (Exception e) { Runtime.LogWarning($"Skill rotation stopped: {e.Message}"); }
    }

    private (bool Ready, bool? Decision) EvaluateSkill(ISkillProvider provider, int position, int slot)
    {
        bool ready = CanUseSkill(slot);
        return (ready, provider.ShouldUseSkill(position, ready));
    }

    private int Step(CancellationToken token)
    {
        var provider = _provider = OverrideProvider ?? BaseProvider;
        if (!Bot.Player.Playing)
        {
            provider.OnPlayerDeath();
            return SkillInterval;
        }
        provider.OnTargetReset();
        if (Bot.Combat.StopAttacking || (!Bot.Options.AttackWithoutTarget && !Bot.Player.HasTarget))
            return SkillInterval;
        for (int i = 0; i < provider.SkillCount && !token.IsCancellationRequested; i++)
        {
            var (index, skill) = provider.GetNextSkill();
            if (index < 0 || skill < 0) break;
            var (ready, use) = EvaluateSkill(provider, index, skill);
            if (use == null) continue;
            if (!use.Value) break;
            if (!ready)
            {
                if (SkillUseMode == SkillUseMode.UseIfAvailable) continue;
                if (!AwaitSkillReadiness(provider, skill, token)) break;
            }
            _running.Wait(token);
            if (!token.IsCancellationRequested && !Bot.Combat.StopAttacking) UseSkill(skill);
            break;
        }
        return SkillInterval;
    }

    private bool AwaitSkillReadiness(ISkillProvider provider, int skill, CancellationToken token)
    {
        long started = Environment.TickCount64;
        while (SkillTimeoutMs <= 0 || Environment.TickCount64 - started < SkillTimeoutMs)
        {
            if (token.WaitHandle.WaitOne(Math.Max(1, SkillInterval))) break;
            _running.Wait(token);
            if (provider != (OverrideProvider ?? BaseProvider) || provider.OnTargetReset() ||
                !Bot.Player.Playing || (!Bot.Options.AttackWithoutTarget && !Bot.Player.HasTarget)) break;
            if (CanUseSkill(skill)) return true;
        }
        return false;
    }
}

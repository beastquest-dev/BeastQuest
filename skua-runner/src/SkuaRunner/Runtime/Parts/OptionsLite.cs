using System.Collections.Immutable;
using System.ComponentModel;
using System.Reflection;
using System.Runtime.CompilerServices;
using System.Text.Json.Nodes;
using Skua.Core.Interfaces;
using Skua.Core.Models;

namespace SkuaRunner.Runtime.Parts;

/// <summary>
/// Script options. The options BeastQuest also has (infinite range,
/// lag killer, enemy magnet, provoke, hide players, skip cutscenes, walk speed, FPS) are passed to its
/// options.set when they change; BeastQuest keeps them applied, so the runner does not re-apply them.
/// Cosmetic options that write game memory are kept here only.
/// </summary>
[CoverMembersOf(typeof(IScriptOption))]
internal sealed partial class OptionsPart : BotPart, IScriptOption
{
    private static readonly HashSet<string> NotOptions = new() { nameof(OptionDictionary) };

    public OptionsPart(SkuaBot bot) : base(bot)
    {
        OptionDictionary = typeof(IScriptOption).GetProperties()
            .Where(p => !NotOptions.Contains(p.Name))
            .ToImmutableDictionary(p => p.Name, p => (Func<object>)(() => p.GetValue(this)!));
    }

    public event PropertyChangedEventHandler? PropertyChanged;

    private void Changed([CallerMemberName] string? name = null)
        => PropertyChanged?.Invoke(this, new PropertyChangedEventArgs(name));

    public ImmutableDictionary<string, Func<object>> OptionDictionary { get; }

    public int ReloginTryDelay { get; set; } = 800;
    public int LoginTimeout { get; set; } = 30000;

    private bool _acceptACDrops;
    public bool AcceptACDrops
    {
        get => _acceptACDrops;
        set { _acceptACDrops = value; if (value) Bot.Drops.Start(); Changed(); }
    }

    public bool AcceptAllDrops
    {
        get => field;
        set
        {
            field = value;
            if (value)
            {
                RejectAllDrops = false;
                Bot.Drops.Start();
            }
            Changed();
        }
    }

    public bool RejectAllDrops
    {
        get => field;
        set
        {
            field = value;
            if (value)
            {
                AcceptAllDrops = false;
                Bot.Drops.Start();
            }
            Changed();
        }
    }

    private bool _aggroAllMonsters;
    [Partial("BeastQuest's provoke_monsters option (it provokes the monsters in the cell)")]
    public bool AggroAllMonsters
    {
        get => _aggroAllMonsters;
        set { _aggroAllMonsters = value; Push("provoke_monsters", value || _aggroMonsters); }
    }

    private bool _aggroMonsters;
    [Partial("BeastQuest's provoke_monsters option")]
    public bool AggroMonsters
    {
        get => _aggroMonsters;
        set { _aggroMonsters = value; Push("provoke_monsters", value || _aggroAllMonsters); }
    }

    private readonly Dictionary<string, string> _pushed = new(StringComparer.Ordinal);

    /// <summary>
    /// Sends one option to BeastQuest when its value differs from the last one sent (CoreBots sets the same
    /// option on every kill). Detached copies (ResetToDefault's defaults) never send.
    /// </summary>
    private void Push(string key, JsonNode? value)
    {
        if (_detached)
            return;
        string text = value?.ToJsonString() ?? "null";
        lock (_pushed)
        {
            if (_pushed.TryGetValue(key, out string? last) && last == text)
                return;
            _pushed[key] = text;
        }
        Host.Soft("options.set", new JsonObject { [key] = value });
    }

    private void Push(JsonObject options)
    {
        if (!_detached)
            Host.Soft("options.set", options);
    }

    private readonly bool _detached;
    public bool AttackWithoutTarget { get; set; }

    [Partial("stored only: the runner never re-logs in")]
    public bool AutoRelogin { get; set; }
    [Partial("stored only: the runner never re-logs in")]
    public bool AutoReloginAny { get; set; }
    [Partial("stored only: the runner never re-logs in")]
    public bool RetryRelogin { get; set; } = true;
    [Partial("stored only: the runner never re-logs in")]
    public bool SafeRelogin { get; set; }
    [Partial("stored only: the runner never re-logs in")]
    public string? ReloginServer { get; set; } = "Twilly";
    [Partial("stored only: the runner never re-logs in")]
    public int ReloginTries { get; set; } = 5;

    [Partial("stored only: BeastQuest does not let scripts write the name tags")]
    public string CustomGuild { get; set; } = string.Empty;

    [Partial("stored only: BeastQuest does not let scripts write the name tags")]
    public string CustomName { get; set; } = string.Empty;

    /// <summary>On a fresh login the game shows the real name again; forget the custom ones without touching Flash.</summary>
    internal void ClearCustomNameAndGuild()
    {
        CustomName = string.Empty;
        CustomGuild = string.Empty;
    }

    [Partial("stored only: BeastQuest has no such client module")]
    public bool DisableCollisions { get; set; }

    [Partial("stored only: BeastQuest has no such client module")]
    public bool DisableDeathAds { get; set; }

    private bool _disableFX;
    [Partial("BeastQuest's disable_animations option")]
    public bool DisableFX
    {
        get => _disableFX;
        set { _disableFX = value; Push("disable_animations", value); }
    }

    public int MaximumTries { get; set; } = 10;
    public int ActionDelay { get; set; } = 800;

    [Partial("stored only: BeastQuest does not let scripts write the name tags")]
    public int GuildColor { get; set; }

    private bool _hidePlayers;
    public bool HidePlayers
    {
        get => _hidePlayers;
        set { _hidePlayers = value; Push("hide_players", value); }
    }

    public int HuntBuffer { get; set; } = 1;
    public int HuntDelay { get; set; } = 1000;

    private bool _infiniteRange;
    public bool InfiniteRange
    {
        get => _infiniteRange;
        set { _infiniteRange = value; Push("infinite_range", value); }
    }

    private bool _lagKiller;
    public bool LagKiller
    {
        get => _lagKiller;
        set { _lagKiller = value; Push("lag_killer", value); }
    }

    public int LoadTimeout { get; set; } = 30000;

    private bool _magnetise;
    public bool Magnetise
    {
        get => _magnetise;
        set { _magnetise = value; Push("enemy_magnet", value); }
    }

    [Partial("stored only: BeastQuest does not let scripts write the name tags")]
    public int NameColor { get; set; } = 0xFFFFFF;

    public bool PrivateRooms { get; set; }
    public bool LogServerWarnings { get; set; } = true;
    public bool LogServerMessages { get; set; }
    [Partial("rests through BeastQuest's rest call every 1.2 s out of combat")]
    public bool RestPackets { get; set; }
    public bool SafeTimings { get; set; } = true;

    private int _setFPS = 30;
    public int SetFPS
    {
        get => _setFPS;
        set { _setFPS = value; Push("fps", value); }
    }

    [Partial("stored only: the FPS counter belongs to BeastQuest's window")]
    public bool ShowFPS { get; set; }

    private bool _skipCutscenes;
    public bool SkipCutscenes
    {
        get => _skipCutscenes;
        set { _skipCutscenes = value; Push("skip_cutscenes", value); }
    }

    private int _walkSpeed = 8;
    public int WalkSpeed
    {
        get => _walkSpeed;
        set { _walkSpeed = value; Push(new JsonObject { ["walk_speed_enabled"] = value != 8, ["walk_speed"] = value }); }
    }

    public int PrivateNumber { get; set; }
    public int JoinMapTries { get; set; } = 3;
    public int QuestAcceptAndCompleteTries { get; set; } = 30;

    [Partial("same as ResetToDefault: the runner has no saved user options")]
    public void Reset() => ResetToDefault();

    public void ResetToDefault()
    {
        ResetToDefaultCore();
    }

    private void ResetToDefaultCore()
    {
        OptionsPart defaults = new(Bot, detached: true);
        foreach (var property in typeof(OptionsPart).GetProperties())
            if (property.CanWrite && !Equals(property.GetValue(this), property.GetValue(defaults)))
                property.SetValue(this, property.GetValue(defaults));
    }

    private OptionsPart(SkuaBot bot, bool detached) : base(bot)
    {
        _detached = detached;
        OptionDictionary = ImmutableDictionary<string, Func<object>>.Empty;
    }

    [Partial("does nothing: the runner has no app settings store to save into")]
    public void Save() { }

    internal void OnScriptStopped()
    {
        Bot.CombatImpl.ResetStopAttacking();
        AutoRelogin = false;
        if (LagKiller) LagKiller = false;
        if (AggroMonsters) AggroMonsters = false;
        if (AggroAllMonsters) AggroAllMonsters = false;
        if (SkipCutscenes) SkipCutscenes = false;
    }
}

/// <summary>
/// AQLite preferences (the game's litePreference.data keys). Writes of true or false go to the game through
/// BeastQuest's options.lite (which takes only the Lite flags it lists); reads give what the script last set
/// (false before that), since BeastQuest does not let scripts read litePreference. On a BeastQuest without
/// options.lite, or for a value that is not true or false, the value is kept by the runner only and the log
/// says so once.
/// </summary>
[CoverMembersOf(typeof(IScriptLite))]
internal sealed partial class LitePart : BotPart, IScriptLite
{
    /// <summary>Flags BeastQuest's options.lite list leaves out (section 7.1): kept by the runner only.</summary>
    private static readonly HashSet<string> NotOffered = new(StringComparer.Ordinal) { "termsAgree" };

    /// <summary>CoreBots sets a dozen flags in a row; they go to BeastQuest as one options.lite this long after the first.</summary>
    private const int BatchMs = 50;

    private readonly Dictionary<string, object?> _store = new(StringComparer.Ordinal);
    private readonly Dictionary<string, bool> _pending = new(StringComparer.Ordinal);
    private readonly HashSet<string> _refused = new(StringComparer.Ordinal);
    private bool _flushScheduled;
    private bool _warned;

    public LitePart(SkuaBot bot) : base(bot) { }

    private bool B(string key) => Get<bool>(key);
    private void B(string key, bool value) => Set(key, value);
    private bool D(string key) => Get<bool>("dOptions." + key);
    private void D(string key, bool value) => Set("dOptions." + key, value);

    [Partial("a per-run store: BeastQuest does not let scripts read the game's lite preferences")]
    public T? Get<T>(string optionName)
    {
        lock (_store)
            return _store.TryGetValue(optionName, out object? v) && v is T t ? t : default;
    }

    [Partial("true or false goes to the game through BeastQuest's options.lite; reads give the last value set")]
    public void Set<T>(string optionName, T value)
    {
        bool changed;
        lock (_store)
        {
            changed = !_store.TryGetValue(optionName, out object? old) || !Equals(old, value);
            _store[optionName] = value;
        }
        if (!changed)
            return;
        string flag = optionName.StartsWith("dOptions.", StringComparison.Ordinal) ? optionName["dOptions.".Length..] : optionName;
        if (value is bool on && !NotOffered.Contains(flag) && Host.Offers("options.lite"))
        {
            bool schedule;
            lock (_store)
            {
                _pending[flag] = on;
                schedule = !_flushScheduled;
                _flushScheduled = true;
            }
            if (schedule)
                ThreadPool.QueueUserWorkItem(_ => { Thread.Sleep(BatchMs); Flush(); });
            return;
        }
        KeptLocally(flag);
    }

    /// <summary>Sends the flags set since the last flush as one options.lite. Also called when the script ends.</summary>
    internal void Flush()
    {
        Dictionary<string, bool> batch;
        lock (_store)
        {
            batch = new Dictionary<string, bool>(_pending, StringComparer.Ordinal);
            _pending.Clear();
            _flushScheduled = false;
        }
        if (batch.Count == 0)
            return;
        if (Send(batch))
            return;
        // The batch was refused as a whole (a flag BeastQuest does not list): send each alone to find it.
        if (batch.Count > 1)
        {
            foreach ((string flag, bool on) in batch)
            {
                if (!Send(new Dictionary<string, bool> { [flag] = on }))
                    KeptLocally(flag);
            }
            return;
        }
        KeptLocally(batch.Keys.First());
    }

    private bool Send(Dictionary<string, bool> flags)
    {
        JsonObject f = new();
        foreach ((string flag, bool on) in flags)
            f[flag] = on;
        try
        {
            return Host.Soft("options.lite", new JsonObject { ["flags"] = f }) is not null;
        }
        catch (Exception e) when (e is InvalidOperationException or OperationCanceledException or TimeoutException or SkuaRunner.Protocol.HostDisconnectedException)
        {
            // Cosmetic, and possibly on a background thread: logged, never thrown into the script.
            Runtime.LogDebug($"options.lite {string.Join(", ", flags.Keys)}: {e.Message}");
            return false;
        }
    }

    private void KeptLocally(string flag)
    {
        bool warn;
        lock (_store)
        {
            _refused.Add(flag);
            warn = !_warned;
            _warned = true;
        }
        if (warn)
            Runtime.LogWarning($"Lite option {flag} is kept by the runner only: BeastQuest did not apply it to the game");
    }

    public bool CharacterSelectScreen { get => B("bCharSelect"); set => B("bCharSelect", value); }
    public bool CustomDropsUI { get => B("bCustomDrops"); set => B("bCustomDrops", value); }
    public bool QuestLogTurnIns { get => B("bQuestLog"); set => B("bQuestLog", value); }
    public bool BattlePets { get => B("bBattlepet"); set => B("bBattlepet", value); }
    public bool StaticPlayerArt { get => B("bCachePlayers"); set => B("bCachePlayers", value); }
    public bool ChatFilter { get => B("bChatFilter"); set => B("bChatFilter", value); }
    public bool ChatUI { get => B("bChatUI"); set => B("bChatUI", value); }
    public bool AurasUI { get => B("bAuras"); set => B("bAuras", value); }
    public bool ColorSets { get => B("bColorSets"); set => B("bColorSets", value); }
    public bool DraggableDrops { get => B("bDraggable"); set => B("bDraggable", value); }
    public bool DisableChatScrolling { get => B("bDisChatScroll"); set => B("bDisChatScroll", value); }
    public bool DisableDamageNumbers { get => B("bDisDmgDisplay"); set => B("bDisDmgDisplay", value); }
    public bool DisableSoundFx { get => B("bDisSoundFX"); set => B("bDisSoundFX", value); }
    public bool DisableQuestPopup { get => B("bDisQPopup"); set => B("bDisQPopup", value); }
    public bool DisableQuestTracker { get => B("bDisQTracker"); set => B("bDisQTracker", value); }
    public bool QuestPinner { get => B("bQuestPin"); set => B("bQuestPin", value); }
    public bool QuestProgressNotifications { get => B("bQuestNotif"); set => B("bQuestNotif", value); }
    public bool VisualSkillCooldowns { get => B("bSkillCD"); set => B("bSkillCD", value); }
    public bool HideGroundItems { get => B("bDisGround"); set => B("bDisGround", value); }
    public bool HideHealingBubbles { get => B("bDisHealBubble"); set => B("bDisHealBubble", value); }
    public bool DisableAuraAnimations { get => B("bDisAuraAnim"); set => B("bDisAuraAnim", value); }
    public bool HidePlayerNames { get => B("bHideNames"); set => B("bHideNames", value); }
    public bool Debugger { get => B("bDebugger"); set => B("bDebugger", value); }
    public bool DebugPacket { get => D("debugPacket"); set => D("debugPacket", value); }
    public bool DisableDamageStrobe { get => B("bDisDmgStrobe"); set => B("bDisDmgStrobe", value); }
    public bool DisableMonsterAnimation { get => B("bDisMonAnim"); set => B("bDisMonAnim", value); }
    public bool DisableRedWarning { get => D("disRed"); set => D("disRed", value); }
    public bool DisableSelfAnimation { get => B("bDisSelfMAnim"); set => B("bDisSelfMAnim", value); }
    public bool DisableSkillAnimation { get => B("bDisSkillAnim"); set => B("bDisSkillAnim", value); }
    public bool DisableWeaponAnimation { get => B("bDisWepAnim"); set => B("bDisWepAnim", value); }
    public bool QuantityWarnings { get => D("termsAgree"); set => D("termsAgree", value); }
    public bool FreezeMonsterPosition { get => B("bFreezeMons"); set => B("bFreezeMons", value); }
    public bool HidePlayers { get => B("bHidePlayers"); set => B("bHidePlayers", value); }
    public bool HideUI { get => B("bHideUI"); set => B("bHideUI", value); }
    public bool InvisibleMonsters { get => B("bHideMons"); set => B("bHideMons", value); }
    public bool ReacceptQuest { get => B("bReaccept"); set => B("bReaccept", value); }
    public bool ShowNameTags { get => D("showNames"); set => D("showNames", value); }
    public bool ShowShadows { get => D("showShadows"); set => D("showShadows", value); }
    public bool HideGuildNamesOnly { get => D("hideGuild"); set => D("hideGuild", value); }
    public bool HideYourNameOnly { get => D("hideSelf"); set => D("hideSelf", value); }
    public bool ShowYourGroundItemOnly { get => D("groundSelf"); set => D("groundSelf", value); }
    public bool ShowYourAuraAnimationOnly { get => D("auraAnimSelf"); set => D("auraAnimSelf", value); }
    public bool ShowMonsterType { get => B("bMonsType"); set => B("bMonsType", value); }
    public bool SmoothBackground { get => B("bSmoothBG"); set => B("bSmoothBG", value); }
    public bool UntargetDead { get => B("bUntargetDead"); set => B("bUntargetDead", value); }
    public bool UntargetSelf { get => B("bUntargetSelf"); set => B("bUntargetSelf", value); }
}

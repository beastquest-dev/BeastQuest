using System.Text.Json.Nodes;
using Skua.Core.Interfaces;
using Skua.Core.Models;
using SkuaRunner.Protocol;
using SkuaRunner.Runtime.Parts;

namespace SkuaRunner.Runtime;

/// <summary>
/// The IScriptInterface a script's ScriptMain receives. Every game read or action goes through
/// <see cref="GameHost"/> to BeastQuest (state reads, typed commands, allowlisted game calls); game events
/// come back through <see cref="PacketRouter"/>.
/// Members typed as interfaces are what scripts see; the *Impl members give the runtime the concrete parts.
/// </summary>
[CoverMembersOf(typeof(IScriptInterface))]
[MissingNote("SellJunk", "the junk list is not built")]
internal sealed partial class SkuaBot : IScriptInterface
{
    private Thread? _timer;
    private readonly CancellationTokenSource _timerCts = new();

    public SkuaBot(ScriptRuntime runtime, string compiledSource)
    {
        Runtime = runtime;
        Host = new GameHost(runtime);
        RemoteFlash = new RemoteFlash(this);
        StatusImpl = new StatusPart(runtime, compiledSource);
        ConfigImpl = new ConfigPart(runtime, () => ShowMessageBox(
            "This script has options you have not set. Run it with the defaults?", "Script options", true) == true);
        StatusImpl.Config = ConfigImpl;

        PlayerImpl = new PlayerPart(this);
        MapImpl = new MapPart(this);
        MonstersImpl = new MonsterPart(this);
        InventoryImpl = new InventoryPart(this);
        BankImpl = new BankPart(this);
        TempInvImpl = new TempInventoryPart(this);
        HouseImpl = new HouseInventoryPart(this);
        InvHelperImpl = new InventoryHelperPart(this);
        CombatImpl = new CombatPart(this);
        KillImpl = new KillPart(this);
        HuntImpl = new HuntPart(this);
        DropsImpl = new DropPart(this);
        EventsImpl = new EventsPart(this);
        FactionImpl = new FactionPart(this);
        LiteImpl = new LitePart(this);
        OptionsImpl = new OptionsPart(this);
        QuestsImpl = new QuestsPart(this);
        SendImpl = new SendPart(this);
        ShopsImpl = new ShopsPart(this);
        SkillsImpl = new SkillsPart(this);
        WaitImpl = new WaitPart(this);
        ServersImpl = new ServersPart(this);
        HandlersImpl = new HandlersPart();
        BoostsImpl = new BoostsPart(this);
        SelfImpl = new SelfAurasPart(this);
        TargetImpl = new TargetAurasPart(this);
        UltraBossHelperImpl = new UltraBossHelperPart(this);
        AccountsImpl = new AccountsPart(() => PlayerImpl.Username, Path.Combine(Skua.Core.Models.ClientFileSources.SkuaDIR, "account-tags.json"), Log);
        CounterAttacks = new CounterAttackTracker();
        Router = new PacketRouter(this);

        // Some scripts read IScriptInterface.Instance.
        IScriptInterface.Instance = this;
    }

    public ScriptRuntime Runtime { get; }
    public GameHost Host { get; }
    public RemoteFlash RemoteFlash { get; }
    public PacketRouter Router { get; }
    public CounterAttackTracker CounterAttacks { get; }

    public StatusPart StatusImpl { get; }
    public ConfigPart ConfigImpl { get; }
    public PlayerPart PlayerImpl { get; }
    public MapPart MapImpl { get; }
    public MonsterPart MonstersImpl { get; }
    public InventoryPart InventoryImpl { get; }
    public BankPart BankImpl { get; }
    public TempInventoryPart TempInvImpl { get; }
    public HouseInventoryPart HouseImpl { get; }
    public InventoryHelperPart InvHelperImpl { get; }
    public CombatPart CombatImpl { get; }
    public KillPart KillImpl { get; }
    public HuntPart HuntImpl { get; }
    public DropPart DropsImpl { get; }
    public EventsPart EventsImpl { get; }
    public FactionPart FactionImpl { get; }
    public LitePart LiteImpl { get; }
    public OptionsPart OptionsImpl { get; }
    public QuestsPart QuestsImpl { get; }
    public SendPart SendImpl { get; }
    public ShopsPart ShopsImpl { get; }
    public SkillsPart SkillsImpl { get; }
    public WaitPart WaitImpl { get; }
    public ServersPart ServersImpl { get; }
    public HandlersPart HandlersImpl { get; }
    public BoostsPart BoostsImpl { get; }
    public SelfAurasPart SelfImpl { get; }
    public TargetAurasPart TargetImpl { get; }
    public UltraBossHelperPart UltraBossHelperImpl { get; }
    public AccountsPart AccountsImpl { get; }

    public IFlashUtil Flash => RemoteFlash;
    public IScriptStatus Manager => StatusImpl;
    public IScriptBoost Boosts => BoostsImpl;
    public IScriptSelfAuras Self => SelfImpl;
    public IScriptTargetAuras Target => TargetImpl;
    public IUltraBossHelper UltraBossHelper => UltraBossHelperImpl;
    public IScriptCombat Combat => CombatImpl;
    public IScriptKill Kill => KillImpl;
    public IScriptHunt Hunt => HuntImpl;
    public IScriptDrop Drops => DropsImpl;
    public IScriptEvent Events => EventsImpl;
    public IScriptFaction Reputation => FactionImpl;
    public IScriptHouseInv House => HouseImpl;
    public IScriptInventory Inventory => InventoryImpl;
    public IScriptTempInv TempInv => TempInvImpl;
    public IScriptBank Bank => BankImpl;
    public IScriptInventoryHelper InvHelper => InvHelperImpl;
    public IScriptLite Lite => LiteImpl;
    public IScriptOption Options => OptionsImpl;
    public IScriptMap Map => MapImpl;
    public IScriptMonster Monsters => MonstersImpl;
    public IScriptPlayer Player => PlayerImpl;
    public IScriptQuest Quests => QuestsImpl;
    public IScriptSend Send => SendImpl;
    public IScriptShop Shops => ShopsImpl;
    public IScriptSkill Skills => SkillsImpl;
    public IScriptWait Wait => WaitImpl;
    public IScriptServers Servers => ServersImpl;
    public IScriptHandlers Handlers => HandlersImpl;
    public IScriptAccounts Accounts => AccountsImpl;
    public IScriptOptionContainer? Config => StatusImpl.Config;

    public bool ShouldExit => Runtime.ShouldExit;

    public Version Version => Runtime.Settings.ReportedVersion;

    public Random Random { get; set; } = new();

    public void Sleep(int ms) => Runtime.Sleep(ms);

    public Task SleepAsync(int ms) => Task.Delay(Math.Max(0, ms), Runtime.CurrentToken);

    public void Log(string message)
    {
        Runtime.CheckScriptTermination();
        Runtime.Log("script", message);
    }

    public void Stop(bool runScriptStoppingEvent = true)
    {
        Runtime.RequestStop(ScriptRuntime.StoppedByScript, runScriptStoppingEvent);
        Runtime.CheckScriptTermination();
    }

    public Task StopAsync(bool runScriptStoppingEvent = true)
    {
        Stop(runScriptStoppingEvent);
        return Task.CompletedTask;
    }

    public Task Schedule(int delay, Action<IScriptInterface> action) => Schedule(delay, bot => { action(bot); return Task.CompletedTask; });

    public Task Schedule(int delay, Func<IScriptInterface, Task> function) => Task.Run(async () =>
    {
        await Task.Delay(Math.Max(0, delay));
        await function(this);
    });

    public bool? ShowMessageBox(string message, string caption, bool yesAndNo = false)
        => AskHost(message, caption, yesAndNo ? "yes_no" : "ok")?["button"]?.GetValue<string>() switch
        {
            "yes" or "ok" => true,
            "no" => false,
            _ => null,
        };

    public DialogResult ShowMessageBox(string message, string caption, params string[] buttons)
    {
        if (buttons.Length > 4 || buttons.Any(string.IsNullOrWhiteSpace))
        {
            Runtime.LogWarning("A message box needs at most four non-empty buttons. Answered Cancel.");
            return DialogResult.Cancelled;
        }
        string[] names = buttons.Select(b => b.Trim().ToLowerInvariant()).ToArray();
        string? set = names switch
        {
            [] or ["ok"] => "ok",
            ["ok", "cancel"] => "ok_cancel",
            ["yes", "no"] => "yes_no",
            ["yes", "no", "cancel"] => "yes_no_cancel",
            _ => null,
        };
        JsonObject? reply = AskHost(message, caption, set, buttons);
        if (reply?["button"] is not JsonValue label || !label.TryGetValue(out string? answer))
            return DialogResult.Cancelled;
        // The host cleans and shortens custom names. Only the position identifies the original.
        if (set is null)
        {
            return reply["index"] is JsonValue pos && pos.TryGetValue(out int i) && i >= 0 && i < buttons.Length
                ? new DialogResult(buttons[i], i) : DialogResult.Cancelled;
        }
        int index = Array.IndexOf(names, answer);
        return index >= 0 ? new DialogResult(buttons[index], index) : DialogResult.Cancelled;
    }

    private JsonObject? AskHost(string message, string caption, string? buttons, params string[] labels)
    {
        Runtime.CheckScriptTermination();
        Runtime.LogInfo($"[message box] {caption}: {message}");
        JsonObject request = new() { ["text"] = string.IsNullOrWhiteSpace(caption) ? message : $"{caption}\n\n{message}" };
        if (buttons is null)
            request["labels"] = new JsonArray(labels.Select(s => (JsonNode)s).ToArray());
        else
            request["buttons"] = buttons;
        return AskPanel("ui.message_box", request);
    }

    // BeastQuest shows one question per tab and refuses a second. CoreBots asks from several threads at
    // start, so a later question waits its turn here instead of being answered Cancel unseen.
    private readonly SemaphoreSlim _oneQuestion = new(1, 1);

    // Never log the request or reply. Even a default may be an answer from an earlier question.
    internal JsonObject? AskPanel(string op, JsonObject request)
    {
        if (Runtime.Settings.AutoCancelDialogs || Runtime.ShouldExit)
            return null;
        try
        {
            _oneQuestion.Wait(Runtime.StopToken);
        }
        catch (OperationCanceledException)
        {
            return null;
        }
        try
        {
            if (!Host.Offers(op))
            {
                Runtime.LogWarning($"BeastQuest does not offer {op} on this connection. Answered Cancel.");
                return null;
            }
            request["timeout_ms"] = (long)Runtime.Settings.DialogTimeout.TotalMilliseconds;
            JsonObject? reply = Runtime.Host.Request(op, request,
                Runtime.Settings.DialogTimeout + TimeSpan.FromSeconds(5), Runtime.StopToken) as JsonObject;
            if (!Runtime.ShouldExit && reply?["timed_out"]?.GetValue<bool>() != true)
                return reply;
        }
        catch (HostErrorException e)
        {
            Runtime.LogWarning($"BeastQuest could not show the question ({e.Code}). Answered Cancel.");
        }
        catch (TimeoutException)
        {
            Runtime.LogWarning("The question timed out. Answered Cancel.");
        }
        catch (Exception e) when (e is OperationCanceledException or HostDisconnectedException)
        {
            // Stop and tab closure cancel an outstanding question.
        }
        finally
        {
            _oneQuestion.Release();
        }
        return null;
    }

    public void StartTimer()
    {
        CancellationToken token = _timerCts.Token;
        _timer = new Thread(() => TimerLoop(token)) { Name = "skua-timer", IsBackground = true };
        _timer.Start();
    }

    public void StopTimer()
    {
        _timerCts.Cancel();
        if (_timer is not null && Thread.CurrentThread != _timer)
            _timer.Join(TimeSpan.FromSeconds(2));
    }

    private void TimerLoop(CancellationToken token)
    {
        int period = Runtime.Settings.TimerPeriodMs;
        long nextRest = Environment.TickCount64 + 1200;
        while (!token.WaitHandle.WaitOne(period) && !ShouldExit)
        {
            try
            {
                if (CounterAttacks.Update() is bool faded)
                {
                    CombatImpl.OnCounterAttack(faded);
                    UltraBossHelperImpl.OnCounterAttack(faded);
                    EventsImpl.RaiseCounterAttack(faded);
                }
                HandlersImpl.Tick(this, period);
                if (Options.RestPackets && Environment.TickCount64 >= nextRest)
                {
                    nextRest = Environment.TickCount64 + 1200;
                    if (Player.Playing && !Player.InCombat)
                        Host.Flash("rest");
                }
            }
            catch (Exception e)
            {
                Runtime.LogDebug($"timer: {e.Message}");
            }
        }
    }

    /// <summary>Runs after ScriptMain returns or throws: stops the helpers and clears per-script state.</summary>
    public void AfterScript()
    {
        SafeRun(() => SkillsImpl.Stop(), "skills");
        SafeRun(() => DropsImpl.Stop(), "drops");
        SafeRun(() => BoostsImpl.Stop(), "boosts");
        SafeRun(() => QuestsImpl.UnregisterAllQuests(), "quests");
        SafeRun(() => OptionsImpl.OnScriptStopped(), "options");
        SafeRun(() => LiteImpl.Flush(), "lite options");
        SafeRun(() => HandlersImpl.Clear(), "handlers");
        SafeRun(() => EventsImpl.ClearHandlers(), "events");
    }

    private void SafeRun(Action action, string what)
    {
        try
        {
            action();
        }
        catch (Exception e)
        {
            Runtime.LogDebug($"cleanup of {what} failed: {e.Message}");
        }
    }
}

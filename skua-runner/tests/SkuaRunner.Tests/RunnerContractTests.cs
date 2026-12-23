using Skua.Core.Options;
using SkuaRunner.Runtime;

namespace SkuaRunner.Tests;

public sealed class RunnerContractTests
{
    private readonly SkuaBot _bot = new(new ScriptRuntime(new RuntimeSettings
    {
        ScriptPath = "Contract.cs", ScriptsRoot = ".", DataDir = ".", EchoLogs = false
    }, null), "");

    [Fact]
    public async Task Async_wait_runs_a_step_per_miss_and_stops_at_the_limit()
    {
        int calls = 0;
        Assert.False(await _bot.WaitImpl.ForTrueAsync(() => calls == 3, () => calls++, 3, 0));
        Assert.Equal(3, calls);
        Assert.True(await _bot.WaitImpl.ForTrueAsync(() => calls == 5, () => calls++, 0, 0));
        Assert.Equal(5, calls);
    }

    [Fact]
    public async Task Async_wait_reports_cancellation_and_callback_failures()
    {
        using CancellationTokenSource cancel = new();
        Assert.False(await _bot.WaitImpl.ForTrueAsync(() => false, cancel.Cancel, 0, 1000, cancel.Token));
        Assert.False(await _bot.WaitImpl.ForTrueAsync(() => throw new InvalidOperationException(), null, 1));
    }

    [Fact]
    public void Skill_timeouts_keep_unlimited_values_and_bound_large_turn_counts()
    {
        var skills = _bot.SkillsImpl;
        skills.SkillTimeout = -1;
        Assert.Equal(-1, skills.SkillTimeoutMs);
        skills.SkillTimeoutMs = 399;
        Assert.Equal(3, skills.SkillTimeout);
        skills.SkillTimeout = 4;
        Assert.Equal(400, skills.SkillTimeoutMs);
        skills.SkillTimeout = int.MaxValue;
        Assert.Equal(int.MaxValue, skills.SkillTimeoutMs);
    }

    [Fact]
    public void Clearing_events_removes_old_subscribers_and_accepts_new_ones()
    {
        int calls = 0;
        var events = _bot.EventsImpl;
        events.PlayerAFK += () => calls++;
        events.ItemBought += _ => calls++;
        events.CounterAttack += _ => calls++;
        events.CellChanged += (_, _, _) => calls++;
        events.ClearHandlers();
        events.PlayerAFK += () => calls += 10;
        events.RaiseItemBought(3);
        events.RaiseCellChanged("Mine", "Enter", "Left");
        events.RaiseCounterAttack(true);
        events.RaisePlayerAFK();
        Assert.Equal(10, calls);
    }

    [Fact]
    public void Failed_config_save_preserves_the_previous_option()
    {
        var config = _bot.ConfigImpl;
        var option = new Option<string>("location", "Location", "", "home");
        config.Options.Add(option);
        config.SetDefaults();
        config.Storage = "invalid/name";
        Assert.Throws<InvalidOperationException>(() => config.Set(option, "mine"));
        Assert.Equal("home", config.GetDirect(option));
    }
}

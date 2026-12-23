using SkuaRunner.FakeHost;
using Xunit.Abstractions;

namespace SkuaRunner.Tests;

/// <summary>
/// Popular scripts, run as written against the fake host: real quests (QuestData.json), the maps and monsters the
/// scripts themselves name, and a character that levels up.
/// </summary>
public abstract class PopularScripts
{
    protected ITestOutputHelper Output { get; }

    protected PopularScripts(ITestOutputHelper output) => Output = output;

    private static readonly Lazy<IReadOnlyDictionary<int, FakeQuest>> Quests =
        new(() => FakeQuest.FromQuestData(Path.Combine(Harness.ScriptsRoot, "QuestData.json")));

    protected static FakeWorld NewWorld(int level = 100)
    {
        Harness.RequireScripts();
        FakeWorld world = new() { Quests = Quests.Value, KillsServeQuests = true, DamagePerTick = 1000, Level = level };
        world.StartQuestProgress();
        world.AddMapsFrom(Harness.ScriptsRoot);
        return world;
    }

    protected RunResult Run(FakeWorld world, string script, TimeSpan timeout, Action<FakeHost.FakeHost>? check = null)
    {
        // As the app launches a script: raw packets allowed; shops, trades and the bank not. The owner says yes to its questions.
        using FakeHost.FakeHost host = new(world, caps: FakeHost.FakeHost.HelperCaps.Append("packet.send").ToArray())
        {
            MessageBoxAnswer = (_, buttons) => buttons == "yes_no" ? "yes" : "ok",
        };
        RunResult r = Harness.Run(Harness.RunArgs(Path.Combine(Harness.ScriptsRoot, script), Harness.ScriptsRoot, host, Harness.NewDataDir(), "--quiet"),
            timeout + TimeSpan.FromSeconds(10), process =>
            {
                // A stop request instead of a kill, so a run that hangs still shows its log.
                if (!process.WaitForExit(timeout))
                    host.SendStop("the test ran out of time");
            });
        Harness.Dump(Output, r, host);
        Output.WriteLine($"kills {world.Kills}, level {world.Level}, turned in {string.Join(' ', world.TurnedIn)}");
        Assert.Equal(0, r.ExitCode);
        Assert.Equal("finished", host.StatusMessages.Last());
        check?.Invoke(host);
        return r;
    }
}

public sealed class LevelingScriptTests : PopularScripts
{
    public LevelingScriptTests(ITestOutputHelper output) : base(output) { }

    [Fact]
    public void Leveling_takes_a_new_character_to_100()
    {
        FakeWorld world = NewWorld(level: 1);
        world.XpPerKill = 200;
        string[] cells = { "r4", "r5", "r6", "r7", "r10", "r11", "r14", "r16", "r17" };
        world.AddMap(new FakeMap("icestormarena", cells.Prepend("Enter").ToArray(),
            cells.SelectMany((c, i) => Enumerable.Range(0, 3).Select(n => new FakeMonster(100 + i, "Icy Monster", c))).ToArray()));
        Run(world, "Farm/Leveling.cs", TimeSpan.FromSeconds(240));
        Assert.Equal(100, world.Level);
    }
}

public sealed class StoryScriptTests : PopularScripts
{
    public StoryScriptTests(ITestOutputHelper output) : base(output) { }

    /// <summary>Also covers a monster the script names with an escape (Noble\u2019s Servant, quest 8712).</summary>
    [Fact]
    public void Dread_Forest_story_runs_to_its_last_quest()
    {
        FakeWorld world = NewWorld();
        Run(world, "Story/DreadForest.cs", TimeSpan.FromSeconds(180));
        Assert.Contains(8712, world.TurnedIn);
        Assert.Contains(8722, world.TurnedIn);
    }
}

/// <summary>Not a test of its own: SKUA_TRY_SCRIPT=path runs one more script the same way.</summary>
public sealed class TryScript : PopularScripts
{
    public TryScript(ITestOutputHelper output) : base(output) { }

    [Fact]
    public void Script_named_in_the_environment_finishes()
    {
        if (Environment.GetEnvironmentVariable("SKUA_TRY_SCRIPT") is not { Length: > 0 } script)
            return;
        FakeWorld world = NewWorld();
        world.Gold = 99_999_000;
        if (Environment.GetEnvironmentVariable("SKUA_TRY_FACTION") is { Length: > 0 } faction)
            world.AddFaction(faction);
        Run(world, script, TimeSpan.FromSeconds(int.TryParse(Environment.GetEnvironmentVariable("SKUA_TRY_SECONDS"), out int s) ? s : 90));
    }
}

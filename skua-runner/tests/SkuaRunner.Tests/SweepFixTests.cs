using SkuaRunner.FakeHost;
using Xunit;

namespace SkuaRunner.Tests;

/// <summary>Causes the run sweep found.</summary>
public sealed class SweepFixTests
{
    [Fact]
    public void EnsureRelogin_answers_without_throwing()
    {
        (string root, string path) = Harness.WriteScript("Relog.cs", """
            using Skua.Core.Interfaces;
            public class Relog
            {
                public void ScriptMain(IScriptInterface bot)
                {
                    bot.Log("relogin " + bot.Servers.EnsureRelogin("Twilly"));
                }
            }
            """);
        using FakeHost.FakeHost host = new(new FakeWorld());
        RunResult result = Harness.Run(Harness.RunArgs(path, root, host, Harness.NewDataDir()), TimeSpan.FromSeconds(120));
        Assert.True(result.ExitCode == 0, result.Stderr);
        Assert.Contains(host.LogLines(), l => l.Contains("relogin True", StringComparison.Ordinal));
    }

    [Fact]
    public void A_quest_newer_than_the_data_loads_in_the_fake_game()
    {
        (string root, string path) = Harness.WriteScript("NewQuest.cs", """
            using Skua.Core.Interfaces;
            public class NewQuest
            {
                public void ScriptMain(IScriptInterface bot)
                {
                    bot.Log("quest " + (bot.Quests.EnsureLoad(999999)?.Name ?? "missing"));
                }
            }
            """);
        FakeWorld world = new() { Quests = new Dictionary<int, FakeQuest>(), ServeUnknownQuests = true };
        using FakeHost.FakeHost host = new(world);
        RunResult result = Harness.Run(Harness.RunArgs(path, root, host, Harness.NewDataDir()), TimeSpan.FromSeconds(120));
        Assert.True(result.ExitCode == 0, result.Stderr);
        Assert.Contains(host.LogLines(), l => l.Contains("quest Quest 999999", StringComparison.Ordinal));
    }
}

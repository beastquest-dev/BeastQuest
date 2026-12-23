using Newtonsoft.Json.Linq;
using SkuaRunner.Runtime;

namespace SkuaRunner.Tests;

public sealed class CounterRemovalTests
{
    private static JObject Combat(string command, string target, bool nested = true)
    {
        const string name = "Counter Attack";
        JObject change = new() { ["cmd"] = command, ["tInf"] = target };
        if (command == "aura+")
            change["auras"] = new JArray(new JObject { ["nam"] = name, ["dur"] = 12 });
        else
            change["aura"] = nested ? new JObject { ["nam"] = name } : new JValue(name);
        return new JObject { ["cmd"] = "ct", ["a"] = new JArray(change) };
    }

    [Theory]
    [InlineData("aura-", true)]
    [InlineData("aura--", true)]
    [InlineData("aura-", false)]
    [InlineData("aura--", false)]
    public void Removing_an_aura_resumes_attacks_on_the_next_tick(string command, bool nested)
    {
        CounterAttackTracker counters = new();
        counters.OnCombatPacket(Combat("aura+", "m:4"));
        Assert.False(counters.Update());
        counters.OnCombatPacket(Combat(command, "m:4", nested));
        Assert.True(counters.Update());
        Assert.False(counters.IsActive);
        counters.OnCombatPacket(Combat(command, "m:4", nested));
        Assert.Null(counters.Update());
    }

    [Fact]
    public void An_unscoped_warning_ends_with_the_confirmed_aura()
    {
        CounterAttackTracker counters = new();
        counters.OnCombatPacket(new JObject { ["warning"] = "Counter attack" });
        Assert.False(counters.Update());
        counters.OnCombatPacket(Combat("aura+", "m:4"));
        Assert.Null(counters.Update());
        counters.OnCombatPacket(Combat("aura--", "m:4"));
        Assert.True(counters.Update());
    }

    [Fact]
    public void Each_monster_keeps_its_own_counter()
    {
        CounterAttackTracker counters = new();
        counters.OnCombatPacket(Combat("aura+", "m:1"));
        counters.OnCombatPacket(Combat("aura+", "m:2"));
        Assert.False(counters.Update());
        counters.OnCombatPacket(Combat("aura-", "m:1"));
        Assert.Null(counters.Update());
        Assert.True(counters.IsActive);
        counters.OnCombatPacket(Combat("aura--", "m:2"));
        Assert.True(counters.Update());
    }
}

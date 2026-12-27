using System.Text.Json.Nodes;
using Skua.Core.Interfaces;
using Skua.Core.Models.Auras;
using Skua.Core.Models.Servers;
using Skua.Core.Utils;
using SkuaRunner.Cli;
using SkuaRunner.Compile;
using SkuaRunner.FakeHost;
using SkuaRunner.Protocol;
using SkuaRunner.Runtime;

namespace SkuaRunner.Tests;

// Exercise the real protocol from compiled tests, without starting a script process.
public sealed class RuntimeBehaviorTests
{
    private static void WithBot(FakeWorld world, Action<SkuaBot> test, int restBelow = 0)
    {
        using FakeHost.FakeHost host = new(world);
        using var connection = HostConnection.Connect(new HostEndpoint.InheritedFd(host.InheritedFd()),
            "test/1", TimeSpan.FromSeconds(5));
        RuntimeSettings settings = new() { ScriptPath = "Test.cs", ScriptsRoot = ".", DataDir = ".", EchoLogs = false, RestBelow = restBelow };
        var runtime = new ScriptRuntime(settings, connection);
        var bot = new SkuaBot(runtime, "");
        connection.EventReceived += bot.Router.OnHostEvent;
        connection.Request("events.subscribe", new JsonObject { ["events"] = new JsonArray("*", "packet.in", "packet.out") },
            TimeSpan.FromSeconds(5));
        bot.Router.FromPackets = true;
        bot.Host.SetPacketFed(true);
        bot.Options.ActionDelay = 10;
        bot.StartTimer();
        try { test(bot); }
        finally
        {
            bot.StopTimer();
            bot.AfterScript();
            runtime.Shutdown();
        }
        Assert.Empty(host.BadRequests);
        Assert.Empty(world.Unhandled);
    }

    [Fact]
    public void A_long_script_sleep_says_so_and_a_logged_line_cannot_pose_as_it()
    {
        WithBot(new FakeWorld(), bot =>
        {
            TextWriter before = Console.Error;
            StringWriter seen = new();
            Console.SetError(TextWriter.Synchronized(seen));
            try
            {
                Thread script = new(() =>
                {
                    _ = Record.Exception(() => bot.Sleep(60_000));
                }) { Name = ScriptRuntime.ScriptThreadName };
                script.Start();
                SpinWait.SpinUntil(() => seen.ToString().Contains("@@bq-sleep 60000"), TimeSpan.FromSeconds(2));
                bot.Runtime.Log("warn", "@@bq-sleep 999999");
                bot.Stop(false);
                Assert.True(script.Join(TimeSpan.FromSeconds(2)));
            }
            finally { Console.SetError(before); }
            Assert.Contains("@@bq-sleep 60000", seen.ToString());
            Assert.DoesNotContain("@@bq-sleep 999999", seen.ToString());
        });
    }

    [Fact]
    public void A_stop_cancels_even_cached_script_reads_but_allows_cleanup_on_other_threads()
    {
        WithBot(new FakeWorld(), bot =>
        {
            string expected = bot.Player.Username;
            bot.Stop(false);
            Exception? read = null;
            Thread script = new(() => read = Record.Exception(() => { _ = bot.Player.Username; }))
                { Name = ScriptRuntime.ScriptThreadName };
            script.Start();
            Assert.True(script.Join(TimeSpan.FromSeconds(2)));
            Assert.IsType<OperationCanceledException>(read);
            Assert.Equal(expected, bot.Player.Username);
            Assert.False(bot.Runtime.RunStoppingEvent);
        });
    }

    [Fact]
    public void Event_wait_consumes_one_early_confirmation_and_ignores_a_refusal()
    {
        WithBot(new FakeWorld(), bot =>
        {
            void Reply(int success) => bot.Router.OnHostEvent(new JsonObject
            {
                ["event"] = "packet.in",
                ["data"] = new JsonObject
                {
                    ["text"] = $$$"""{"t":"xt","b":{"o":{"cmd":"buyItem","bSuccess":{{{success}}},"CharItemID":9} }}"""
                }
            });
            Reply(0);
            Assert.False(bot.Wait.ForItemBuy(0));
            Reply(1);
            Assert.True(bot.Wait.ForItemBuy(0));
            Assert.False(bot.Wait.ForItemBuy(0));
        });
    }

    [Fact]
    public void Combat_routes_map_kill_and_drop_events_and_collects_a_wanted_item()
    {
        FakeWorld world = new() { DamagePerTick = 1000 };
        world.AddMap(new FakeMap("mine", ["Enter", "r1"],
            [new FakeMonster(81, "Ore Guardian", "r1", Drops: [new FakeDrop(107, "Ore", 2, false)])]));
        WithBot(world, bot =>
        {
            using ManualResetEventSlim killed = new(), dropped = new();
            bot.Events.MonsterKilled += id => { if (id == 1) killed.Set(); };
            bot.Events.ItemDropped += (item, added, _) => { if (!added && item.ID == 107) dropped.Set(); };
            bot.Drops.Add("ore");
            bot.Drops.Start();
            bot.Map.Join("mine", "r1", "Left");
            Assert.Equal("r1", bot.Player.Cell);
            Assert.True(bot.Monsters.Exists(81));
            Assert.True(bot.Combat.Attack("GUARD"));
            Assert.True(killed.Wait(3000));
            Assert.True(dropped.Wait(3000));
            Assert.True(bot.Wait.ForTrue(() => bot.Inventory.Contains(107, 2), 40));
            Assert.Equal("town-mine.swf", bot.Map.FileName);
            Assert.Equal(2, world.Quantity("Ore"));
        });
    }

    /// <summary>Spellings from the 2023 to 2025 libraries that today's scripts no longer use.</summary>
    [Fact]
    public void Older_scripts_still_compile()
    {
        (string root, string path) = Harness.WriteScript("Older.cs", """
            using Skua.Core.Interfaces;
            using Skua.Core.Interfaces.Auras;
            using Skua.Core.Models.Auras;
            using Skua.Core.Models.Servers;
            public class Older
            {
                public void ScriptMain(IScriptInterface bot)
                {
                    DialogResult answer = bot.ShowMessageBox("Go on?", "Older", "Yes", "No");
                    MethodInvoker close = () => { };
                    if (answer.Text == "No") bot.Stop(false);
                    string back = bot.Map.LastMap;
                    bot.Lite.DisableSkillAnimations = true;
                    bot.Shops.SellItem("Ore");
                    bool loaded = bot.Quests.Tree.Contains(q => q.ID == 11);
                    int left = bot.Target.Auras.FirstOrDefault(a => a.Name == "Focus")?.SecondsRemaining() ?? 0;
                    if (bot.Monsters.TryGetMonster(2, out var monster)) bot.Log(monster.Name);
                    Server free = bot.Servers.ServerList.Find(s => !s.Upgrade);
                    bot.Servers.Login("name", "word");
                    bot.Servers.Connect(free);
                }
            }
            """);
        CompileResult result = new ScriptCompiler().Compile(new IncludeResolver(root).Resolve(path), emit: false);
        Assert.True(result.Success, string.Join("\n", result.Errors));
    }

    [Fact]
    public void Older_spellings_do_the_same_as_todays()
    {
        WithBot(Mine(new FakeMonster(81, "Ore Guardian", "Enter"), new FakeMonster(2, "Bat", "r1")), bot =>
        {
            IScriptInterface script = bot;
            script.Map.Join("mine");
            Assert.True(script.Wait.ForTrue(() => script.Map.LastMap == "mine", 20));

            script.Lite.DisableSkillAnimations = true;
            Assert.True(script.Lite.DisableSkillAnimation);

            // The place on the map wins over a kind with the same number; both are the Bat here, 81 only a kind.
            Assert.True(script.Monsters.TryGetMonster(2, out var bat));
            Assert.Equal("Bat", bat!.Name);
            Assert.True(script.Monsters.TryGetMonster(81, out var guardian));
            Assert.Equal("Ore Guardian", guardian!.Name);
            Assert.False(script.Monsters.TryGetMonster(9999, out _));
            Assert.Equal(new[] { "r1" }, script.Monsters.GetMonsterCells("bat"));
            Assert.Empty(script.Monsters.GetMonsterCells("Dragon"));

            Aura aura = new() { Duration = 30 };
            Assert.Equal(aura.RemainingTime, aura.SecondsRemaining());
            Assert.True(new List<int> { 1, 2 }.Contains(n => n == 2));
            Assert.False(new List<int> { 1, 2 }.Contains(n => n == 3));

            // Logging in stays the app's job, whatever the script calls it.
            Assert.Empty(script.Servers.ServerList);
            Assert.ThrowsAny<Exception>(() => script.Servers.Login("name", "word"));
            Assert.ThrowsAny<Exception>(() => script.Servers.Connect(new Server()));
        });
    }

    [Fact]
    public void Stop_ends_the_script_where_it_is_called()
    {
        (string root, string path) = Harness.WriteScript("Stops.cs", """
            using Skua.Core.Interfaces;
            public class Stops
            {
                public void ScriptMain(IScriptInterface bot)
                {
                    bot.Log("before");
                    bot.Stop(true);
                    bot.Log("after");
                }
            }
            """);
        using FakeHost.FakeHost host = new(new FakeWorld());
        RunResult r = Harness.Run(Harness.RunArgs(path, root, host, Harness.NewDataDir()), TimeSpan.FromSeconds(60));
        Assert.True(r.ExitCode == 0, r.ToString());
        Assert.Contains("before", r.Stdout);
        Assert.DoesNotContain("after", r.Stdout);
        Assert.Equal("stopped", host.States.Last());
    }

    private static FakeWorld Mine(params FakeMonster[] monsters)
    {
        FakeWorld world = new() { DamagePerTick = 1000 };
        world.AddMap(new FakeMap("mine", ["Enter", "r1"], monsters));
        return world;
    }

    private static FakeWorld Frogs() => Mine(new FakeMonster(1, "Frogzard", "r1"));

    [Theory]
    [InlineData("hunt")]
    [InlineData("hunt id")]
    [InlineData("kill")]
    [InlineData("kill id")]
    public void A_low_character_rests_until_full_before_the_next_fight(string how)
    {
        FakeWorld world = Frogs();
        int hpAtRest = 0, killsAtRest = -1, kills = 0;
        WithBot(world, bot =>
        {
            bot.Events.MonsterKilled += _ => kills++;
            bot.Map.Join("mine", "r1", "Left");
            world.SetHp(1000);
            world.OnRest = () => { hpAtRest = bot.Player.Health; killsAtRest = kills; world.SetHp(2500); };
            Assert.True(SpinWait.SpinUntil(() => bot.Player.Health == 1000, 3000));
            if (how == "hunt") bot.Hunt.Monster("Frogzard");
            else if (how == "hunt id") bot.Hunt.Monster(1);
            else if (how == "kill") bot.Kill.Monster("Frogzard");
            else bot.Kill.Monster(1);
            Assert.True(SpinWait.SpinUntil(() => kills == 1, 3000));
        }, restBelow: 50);
        Assert.Equal(1, world.Rests);
        Assert.Equal((1000, 0), (hpAtRest, killsAtRest));
    }

    [Theory]
    [InlineData(1000, 0, false)] // a script the player runs
    [InlineData(1250, 50, false)] // half is not below half
    [InlineData(1000, 50, true)] // something attacks
    public void No_rest_when_it_was_not_asked_for_or_not_the_moment(int hp, int restBelow, bool fighting)
    {
        FakeWorld world = Frogs();
        WithBot(world, bot =>
        {
            bot.Map.Join("mine", "r1", "Left");
            world.SetHp(hp);
            world.SetCombat(fighting);
            Assert.True(SpinWait.SpinUntil(() => bot.Player.Health == hp && bot.Player.InCombat == fighting, 3000));
            bot.Kill.Monster("Frogzard");
        }, restBelow);
        Assert.Equal(0, world.Rests);
    }

    [Fact]
    public void An_attack_ends_the_rest_and_a_rest_that_gave_nothing_is_not_tried_again_at_once()
    {
        FakeWorld world = Frogs();
        WithBot(world, bot =>
        {
            bot.Map.Join("mine", "r1", "Left");
            world.SetHp(1000);
            world.OnRest = () => world.SetCombat(true);
            Assert.True(SpinWait.SpinUntil(() => bot.Player.Health == 1000, 3000));
            var clock = System.Diagnostics.Stopwatch.StartNew();
            bot.Kill.Monster("Frogzard");
            Assert.True(clock.Elapsed < TimeSpan.FromSeconds(8), clock.Elapsed.ToString());
            world.SetCombat(false);
            Assert.True(SpinWait.SpinUntil(() => !bot.Player.InCombat, 3000));
            bot.Kill.Monster("Frogzard");
        }, restBelow: 50);
        Assert.Equal(1, world.Rests);
    }

    [Fact]
    public void A_stop_ends_a_rest_at_once()
    {
        FakeWorld world = Frogs();
        WithBot(world, bot =>
        {
            bot.Map.Join("mine", "r1", "Left");
            world.SetHp(1000);
            Assert.True(SpinWait.SpinUntil(() => bot.Player.Health == 1000, 3000));
            Thread script = new(() => { _ = Record.Exception(() => bot.Hunt.Monster("Frogzard")); }) { Name = ScriptRuntime.ScriptThreadName };
            script.Start();
            Assert.True(SpinWait.SpinUntil(() => world.Rests == 1, 3000));
            Assert.False(script.Join(300)); // still resting
            bot.Stop(false);
            Assert.True(script.Join(TimeSpan.FromSeconds(1)));
        }, restBelow: 50);
    }

    [Theory]
    [InlineData("50", 50)]
    [InlineData("1", 1)]
    [InlineData("99", 99)]
    [InlineData("0", 0)]
    [InlineData("100", 0)]
    [InlineData("-5", 0)]
    [InlineData("half", 0)]
    public void Rest_below_takes_1_to_99_and_ignores_the_rest(string value, int expected)
    {
        Assert.Equal(expected, CommandLine.Parse(["Test.cs", "--scripts-root", ".", "--fd", "3", "--rest-below", value]).RestBelow);
        Assert.Equal(0, CommandLine.Parse(["Test.cs", "--scripts-root", ".", "--fd", "3"]).RestBelow);
    }

    private static List<string> ScriptLog(SkuaBot bot) => bot.Runtime.History("script");

    [Fact]
    public void A_map_name_in_capitals_is_the_same_map()
    {
        FakeWorld world = Mine();
        WithBot(world, bot =>
        {
            bot.Map.Join("MINE", "r1", "Left");
            Assert.Equal("r1", bot.Player.Cell);
            Assert.Equal(1, world.JoinRequests);
            bot.Map.Join("Mine");
            Assert.Equal(1, world.JoinRequests);
            Assert.DoesNotContain(ScriptLog(bot), l => l.Contains("Could not join"));
        });
    }

    [Theory]
    [InlineData(3, "after 3 tries")]
    [InlineData(1, "after 1 try")]
    public void A_join_that_fails_uses_every_try_and_says_why(int tries, string expected)
    {
        FakeWorld world = Mine();
        WithBot(world, bot =>
        {
            bot.Options.JoinMapTries = tries;
            string before = bot.Map.Name;
            bot.Map.Join("nowhere");
            string line = Assert.Single(ScriptLog(bot), l => l.Contains("Could not join nowhere"));
            Assert.Contains(expected, line);
            Assert.Contains("not a recognized map name", line);
            Assert.Contains($"still in {before}", line);
            Assert.Equal(tries, world.JoinRequests);
        });
    }

    /// <summary>Runs a hunt that must end by itself; a hunt that spins is cancelled and fails the test.</summary>
    private static void HuntEnds(Action<CancellationToken> hunt)
    {
        using CancellationTokenSource limit = new(TimeSpan.FromSeconds(10));
        hunt(limit.Token);
        Assert.False(limit.IsCancellationRequested, "the hunt did not end");
    }

    [Fact]
    public void A_hunt_finds_a_monster_written_in_other_capitals()
    {
        WithBot(Mine(new FakeMonster(81, "Ore Guardian", "r1")), bot =>
        {
            bot.Map.Join("mine");
            HuntEnds(token => bot.HuntImpl.Monster("ore guardian", token));
            Assert.Equal("r1", bot.Player.Cell);
        });
    }

    [Fact]
    public void A_hunt_takes_a_place_on_the_map_when_no_kind_has_that_number()
    {
        WithBot(Mine(new FakeMonster(81, "Ore Guardian", "Enter"), new FakeMonster(82, "Bat", "r1")), bot =>
        {
            bot.Map.Join("mine");
            HuntEnds(token => bot.HuntImpl.Monster(2, token));
            Assert.Equal("r1", bot.Player.Cell);
        });
    }

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public void A_hunt_for_a_monster_the_map_does_not_have_says_so_once(bool byId)
    {
        WithBot(Mine(new FakeMonster(81, "Ore Guardian", "r1")), bot =>
        {
            bot.Map.Join("mine");
            bot.HuntImpl.AbsentNoteMs = 200;
            using CancellationTokenSource limit = new(TimeSpan.FromSeconds(1.5));
            if (byId) bot.HuntImpl.Monster(9999, limit.Token);
            else bot.HuntImpl.Monster("Dragon", limit.Token);
            string line = Assert.Single(ScriptLog(bot), l => l.Contains("no such monster on mine"));
            Assert.Contains(byId ? "monster 9999" : "Dragon", line);
        });
    }

    [Fact]
    public void Quest_consumes_requirements_and_delivers_the_chosen_reward()
    {
        FakeWorld world = new()
        {
            Quests = new Dictionary<int, FakeQuest>
            {
                [11] = new(11, "Choose", -1, 0, 0, 0, false, null, [], [new(101, "Ore", 3, false)],
                    [new(102, "Ring", 1, false), new(103, "Gem", 1, false)], 2)
            }
        };
        world.AddItem(new FakeItem(101, "Ore", 3));
        WithBot(world, bot =>
        {
            using ManualResetEventSlim received = new();
            bot.Events.ItemDropped += (item, direct, count) =>
            {
                if (direct && item.Name == "Gem" && count == 1) received.Set();
            };
            Assert.Equal("Choose", bot.Quests.EnsureLoad(11)?.Name);
            Assert.True(bot.Quests.Accept(11));
            Assert.True(bot.Quests.CanCompleteFullCheck(11));
            Assert.True(bot.Quests.Complete(11, 103, true));
            Assert.False(bot.Quests.IsInProgress(11));
            Assert.Equal(0, world.Quantity("Ore"));
            Assert.Equal(0, world.Quantity("Ring"));
            Assert.Equal(1, world.Quantity("Gem"));
            Assert.True(received.Wait(2000));
            Assert.Contains(world.SentCommands, cmd => cmd.Contains("\"special\":true"));
        });
    }

    [Fact]
    public void Rotation_uses_only_allowed_steps_and_stops()
    {
        FakeWorld world = new() { DamagePerTick = 0 };
        world.AddMap(new FakeMap("arena", ["Enter"], [new FakeMonster(81, "Target", "Enter")]));
        world.RuleAuras["focus"] = 3;
        world.TargetRuleAuras["mark"] = 2;
        WithBot(world, bot =>
        {
            bot.Map.Join("arena");
            Assert.True(bot.Combat.Attack("*"));
            bot.Skills.StartAdvanced("1 A>\"Focus\" 3 | 2 H<1% | 3 H<1%S | 4 A>\"Mark\" 1 TARGET");
            Assert.True(bot.Wait.ForTrue(() => world.SkillsUsed.Count >= 4, 30));
            bot.Skills.Stop();
            Assert.False(bot.Skills.TimerRunning);
            Assert.Equal(new[] { 1, 4, 1, 4 }, world.SkillsUsed.Take(4));
        });
    }

    [Fact]
    public void Packets()
    {
        FakeWorld world = new();
        world.Game["world"]!["areaUsers"] = new JsonArray(null, "Player");
        WithBot(world, bot =>
        {
            Assert.True(bot.Map.PlayerExists("player"));
            string many = "%xt%warning%" + new string('%', 5000);
            Assert.Equal("warning", PacketRouter.PacketCommand(many));
            Assert.Null(PacketRouter.ToPext(many));
            void Packet(string text) => bot.Router.OnHostEvent(new JsonObject
                { ["event"] = "packet.in", ["data"] = new JsonObject { ["text"] = text } });
            Packet("%xt%warning%0%first\nsecond\u001b%");
            Assert.Contains(@"Server warning: first\u000asecond\u001b", bot.Runtime.History("warn"));
            long reads = bot.Host.MirrorReads.Items;
            Packet("""{"t":"xt","b":{"o":{"cmd":"addItems","items":{"41":{"ItemID":41},"42":{"ItemID":42},"43":{"ItemID":43}}}}}""");
            Assert.InRange(bot.Host.MirrorReads.Items - reads, 1, 2);
            bot.Host.Live["auras"] = JsonNode.Parse("""{"self":[{"name":"Aura","stacks":50000}]}""");
            Assert.Empty(bot.Self.Auras);
            bot.Host.Items["inventory"] = JsonNode.Parse("""[{"id":7,"name":"Ore","qty":2,"raw":{"sDesc":{}}}]""");
            Assert.Equal("Ore", Assert.Single(bot.Inventory.Items).Name);
        });
    }
}

using System.Diagnostics;
using SkuaRunner.FakeHost;
using Xunit.Abstractions;

namespace SkuaRunner.Tests;

/// <summary>
/// End to end: the real runner process against the fake host, over a Unix socket in a temporary control
/// directory. Nothing here touches a game server or any network.
/// </summary>
public sealed class E2ETests
{
    private readonly ITestOutputHelper _output;

    public E2ETests(ITestOutputHelper output)
    {
        _output = output;
    }

    private static readonly TimeSpan Generous = TimeSpan.FromSeconds(120);

    [Fact]
    public void BurningBlade_with_CoreBots_runs_to_completion()
    {
        Harness.RequireScripts();
        FakeWorld world = new();
        world.AddMap(new FakeMap("lostruinswar", new[] { "Enter", "r7" }, new[]
        {
            new FakeMonster(4255, "Diabolical Warlord", "r7", Drops: new[] { new FakeDrop(31058, "Burning Blade", 1, Temp: false, MaxStack: 1) }),
        }));
        using FakeHost.FakeHost host = new(world);
        string script = Path.Combine(Harness.ScriptsRoot, "Other", "Weapons", "BurningBlade.cs");

        RunResult r = Harness.Run(Harness.RunArgs(script, Harness.ScriptsRoot, host, Harness.NewDataDir(), "--quiet"), Generous);

        Harness.Dump(_output, r, host);
        Assert.Equal(0, r.ExitCode);
        Assert.Equal(1, world.Quantity("Burning Blade"));
        Assert.Equal("stopped", host.States.Last());
        Assert.Equal("finished", host.StatusMessages.Last());
        Assert.Contains("drops.pickup", host.Ops);
        Assert.DoesNotContain("packet.send", host.Ops);
        Harness.AssertRequestRate(_output, host);
    }

    /// <summary>
    /// The item-farm template as shipped, with its placeholder names. The fake world gives "mob" in map "map"
    /// a temp drop called "item" (so the first HuntMonster finishes) and adds one "insert itemID/ Name" per kill
    /// (the template's loop condition), so the farm ends after one kill.
    /// </summary>
    [Fact]
    public void Item_farm_template_with_CoreBots_runs_to_completion()
    {
        Harness.RequireScripts();
        FakeWorld world = new();
        world.AddItem(new FakeItem(900, "insert itemID/ Name", 9998));
        world.AddMap(new FakeMap("map", new[] { "Enter", "r2" }, new[]
        {
            new FakeMonster(10, "mob", "r2", Drops: new[]
            {
                new FakeDrop(901, "item", 9999, Temp: true),
                new FakeDrop(900, "insert itemID/ Name", 1, Temp: false, AddDirectly: true),
            }),
        }));
        using FakeHost.FakeHost host = new(world);
        string script = Path.Combine(Harness.ScriptsRoot, "Templates", "Examples", "ItemGathering", "SimpleItemFarming[with]instructions.cs");

        RunResult r = Harness.Run(Harness.RunArgs(script, Harness.ScriptsRoot, host, Harness.NewDataDir(), "--quiet"), Generous);

        Harness.Dump(_output, r, host);
        Assert.Equal(0, r.ExitCode);
        Assert.True(world.Kills >= 1, "the template never killed anything");
        Assert.Equal(9999, world.Quantity("insert itemID/ Name"));
        Harness.AssertRequestRate(_output, host);
    }

    /// <summary>A farm that can never finish; the host stops it mid-fight.</summary>
    [Fact]
    public void Host_stop_ends_a_running_CoreBots_farm_within_two_seconds()
    {
        Harness.RequireScripts();
        FakeWorld world = new();
        world.AddMap(new FakeMap("map", new[] { "Enter", "r2" }, new[] { new FakeMonster(10, "mob", "r2") }));
        using FakeHost.FakeHost host = new(world);
        string script = Path.Combine(Harness.ScriptsRoot, "Templates", "Examples", "ItemGathering", "SimpleItemFarming[with]instructions.cs");
        TimeSpan stopToExit = TimeSpan.Zero;

        RunResult r = Harness.Run(Harness.RunArgs(script, Harness.ScriptsRoot, host, Harness.NewDataDir(), "--quiet"), Generous, process =>
        {
            Stopwatch wait = Stopwatch.StartNew();
            while (world.Kills < 2 && !process.HasExited && wait.Elapsed < TimeSpan.FromSeconds(90))
                Thread.Sleep(50);
            Assert.False(process.HasExited, "the farm ended by itself; it should run until stopped");
            Stopwatch sw = Stopwatch.StartNew();
            host.SendStop("test asked to stop");
            process.WaitForExit(TimeSpan.FromSeconds(10));
            stopToExit = sw.Elapsed;
        });

        Harness.Dump(_output, r, host);
        _output.WriteLine($"stop to exit: {stopToExit.TotalMilliseconds:0} ms");
        Assert.Equal(5, r.ExitCode);
        Assert.True(stopToExit < TimeSpan.FromSeconds(2), $"stop took {stopToExit.TotalMilliseconds:0} ms");
        Assert.Equal("stopped", host.States.Last());
        Assert.Equal("test asked to stop", host.StatusMessages.Last());
    }

    /// <summary>
    /// A script that never checks ShouldExit and never calls into the bot: interrupted at 1 s, abandoned at
    /// 1.5 s, and the process ends as forced (exit 6) well inside the 3 s the runner promises.
    /// </summary>
    [Fact]
    public void Stop_ends_a_script_that_ignores_it_with_forced_exit()
    {
        (string root, string path) = Harness.WriteScript("Spin.cs", """
            using Skua.Core.Interfaces;
            public class Spin
            {
                public void ScriptMain(IScriptInterface bot)
                {
                    bot.Log("spinning");
                    long n = 0;
                    while (true) { n++; }
                }
            }
            """);
        using FakeHost.FakeHost host = new(new FakeWorld());
        TimeSpan stopToExit = TimeSpan.Zero;

        RunResult r = Harness.Run(Harness.RunArgs(path, root, host, Harness.NewDataDir()), Generous, process =>
        {
            Stopwatch wait = Stopwatch.StartNew();
            while (!host.LogLines().Contains("spinning") && wait.Elapsed < TimeSpan.FromSeconds(30))
                Thread.Sleep(20);
            Stopwatch sw = Stopwatch.StartNew();
            host.SendStop();
            process.WaitForExit(TimeSpan.FromSeconds(10));
            stopToExit = sw.Elapsed;
        });

        Harness.Dump(_output, r, host);
        _output.WriteLine($"stop to exit: {stopToExit.TotalMilliseconds:0} ms");
        Assert.Equal(6, r.ExitCode);
        Assert.True(stopToExit < TimeSpan.FromSeconds(3.2), $"forced exit took {stopToExit.TotalMilliseconds:0} ms");
        Assert.Contains("forced: the script did not end within 1.5 s of the stop, even after its thread was interrupted", host.StatusMessages.Last());
    }

    [Fact]
    public void Compile_error_is_reported_with_file_and_line()
    {
        (string root, string path) = Harness.WriteScript("Broken.cs", """
            using Skua.Core.Interfaces;
            public class Broken
            {
                public void ScriptMain(IScriptInterface bot)
                {
                    bot.Log("fine");
                    int x = "not a number";
                }
            }
            """);
        using FakeHost.FakeHost host = new(new FakeWorld());

        RunResult r = Harness.Run(Harness.RunArgs(path, root, host, Harness.NewDataDir()), Generous);

        Harness.Dump(_output, r, host);
        Assert.Equal(2, r.ExitCode);
        string expected = $"{path}(7,17): error CS0029";
        Assert.Contains(expected, r.Stderr);
        Assert.Contains(host.LogLines("error"), l => l.StartsWith(expected, StringComparison.Ordinal));
        Assert.Equal("failed", host.States.Last());
        Assert.Contains(expected, host.StatusMessages.Last());
    }

    [Fact]
    public void Compile_error_in_an_include_names_the_include()
    {
        (string root, string path) = Harness.WriteScript("Main.cs", """
            //cs_include Helper.cs
            using Skua.Core.Interfaces;
            public class Main
            {
                public void ScriptMain(IScriptInterface bot) => Helper.Go(bot);
            }
            """);
        string helper = Path.Combine(root, "Helper.cs");
        File.WriteAllText(helper, """
            using Skua.Core.Interfaces;
            public static class Helper
            {
                public static void Go(IScriptInterface bot)
                {
                    bot.NoSuchMember();
                }
            }
            """);

        RunResult r = Harness.Run(new[] { path, "--scripts-root", root, "--check" }, Generous);

        _output.WriteLine(r.ToString());
        Assert.Equal(2, r.ExitCode);
        Assert.Contains($"{helper}(6,13): error CS1061", r.Stderr);
    }

    [Fact]
    public void A_script_asking_for_the_saved_accounts_gets_an_empty_list()
    {
        (string root, string path) = Harness.WriteScript("Accounts.cs", """
            using Skua.Core.Interfaces;
            public class Accounts
            {
                public void ScriptMain(IScriptInterface bot) => bot.Log("accounts: " + bot.Accounts.GetAllAccounts().Count);
            }
            """);
        using FakeHost.FakeHost host = new(new FakeWorld());

        RunResult r = Harness.Run(Harness.RunArgs(path, root, host, Harness.NewDataDir()), Generous);

        Harness.Dump(_output, r, host);
        Assert.Equal(0, r.ExitCode);
        Assert.Contains(host.LogLines("info"), l => l.Contains("accounts: 0", StringComparison.Ordinal));
    }

    [Fact]
    public void Unsupported_member_fails_loudly_with_its_name()
    {
        (string root, string path) = Harness.WriteScript("Unsupported.cs", """
            using Skua.Core.Interfaces;
            public class Unsupported
            {
                public void ScriptMain(IScriptInterface bot)
                {
                    bot.Log("before");
                    bot.Manager.RestartScriptAsync();
                    bot.Log("after");
                }
            }
            """);
        using FakeHost.FakeHost host = new(new FakeWorld());

        RunResult r = Harness.Run(Harness.RunArgs(path, root, host, Harness.NewDataDir()), Generous);

        Harness.Dump(_output, r, host);
        Assert.Equal(1, r.ExitCode);
        Assert.Contains("not supported yet: IScriptStatus.RestartScriptAsync", r.Stderr);
        Assert.Contains(host.LogLines("error"), l => l.StartsWith("not supported yet: IScriptStatus.RestartScriptAsync", StringComparison.Ordinal));
        Assert.Equal("failed", host.States.Last());
        Assert.DoesNotContain("after", host.LogLines("info"));
    }

    [Fact]
    public void Flash_function_the_host_lacks_fails_loudly_with_its_name()
    {
        (string root, string path) = Harness.WriteScript("NoHostFn.cs", """
            using Skua.Core.Interfaces;
            public class NoHostFn
            {
                public void ScriptMain(IScriptInterface bot)
                {
                    bot.Flash.Call("someCallbackTheHostLacks", 1, "two");
                    bot.Log("after");
                }
            }
            """);
        using FakeHost.FakeHost host = new(new FakeWorld());

        RunResult r = Harness.Run(Harness.RunArgs(path, root, host, Harness.NewDataDir()), Generous);

        Harness.Dump(_output, r, host);
        Assert.Equal(1, r.ExitCode);
        Assert.Contains("BeastQuest does not offer \"someCallbackTheHostLacks\" to scripts", r.Stderr);
        Assert.DoesNotContain("after", host.LogLines("info"));
    }

    [Fact]
    public void Script_errors_run_ScriptStopping_handlers_and_exit_1()
    {
        (string root, string path) = Harness.WriteScript("Throws.cs", """
            using System;
            using Skua.Core.Interfaces;
            public class Throws
            {
                public void ScriptMain(IScriptInterface bot)
                {
                    bot.Events.ScriptStopping += e => { bot.Log("stopping handler saw: " + e?.Message); return true; };
                    throw new InvalidOperationException("boom");
                }
            }
            """);
        using FakeHost.FakeHost host = new(new FakeWorld());

        RunResult r = Harness.Run(Harness.RunArgs(path, root, host, Harness.NewDataDir()), Generous);

        Harness.Dump(_output, r, host);
        Assert.Equal(1, r.ExitCode);
        Assert.Contains("stopping handler saw: boom", host.LogLines("info"));
        Assert.Contains(host.LogLines("error"), l => l.Contains("InvalidOperationException: boom", StringComparison.Ordinal));
    }

    /// <summary>A BeastQuest without ui.message_box (or a connection it does not offer it to): every box is answered Cancel and logged.</summary>
    [Fact]
    public void Message_boxes_are_answered_cancel_when_BeastQuest_offers_none()
    {
        (string root, string path) = Harness.WriteScript("AskNone.cs", """
            using Skua.Core.Interfaces;
            public class AskNone
            {
                public void ScriptMain(IScriptInterface bot)
                {
                    var answer = bot.ShowMessageBox("Pick one", "Question", "Full", "Partial", "None");
                    bot.Log("answer=" + answer.Text + "/" + answer.Value);
                }
            }
            """);
        using FakeHost.FakeHost host = new(new FakeWorld());

        RunResult r = Harness.Run(Harness.RunArgs(path, root, host, Harness.NewDataDir()), Generous);

        Harness.Dump(_output, r, host);
        Assert.Equal(0, r.ExitCode);
        Assert.Empty(host.MessageBoxes);
        Assert.Contains("[message box] Question: Pick one", host.LogLines("info"));
        Assert.Contains(host.LogLines("info"), l => l.StartsWith("answer=Cancel", StringComparison.Ordinal));
    }

    /// <summary>
    /// ui.message_box (CONTROL-PROTOCOL section 10): Skua's yes/no and OK/Cancel boxes go to BeastQuest's
    /// question panel alongside the script's custom buttons. A click returns the name and zero-based index.
    /// </summary>
    [Fact]
    public void Message_boxes_go_to_the_host_and_return_the_clicked_custom_button()
    {
        (string root, string path) = Harness.WriteScript("Ask.cs", """
            using Skua.Core.Interfaces;
            public class Ask
            {
                public void ScriptMain(IScriptInterface bot)
                {
                    bot.Log("yesno=" + bot.ShowMessageBox("Farm it?", "Question", true));
                    var ok = bot.ShowMessageBox("Go on?", "Question", "OK", "Cancel");
                    bot.Log("okcancel=" + ok.Text + "/" + ok.Value);
                    var custom = bot.ShowMessageBox("Pick one", "Question", "Full", "Partial", "None");
                    bot.Log("custom=" + custom.Text + "/" + custom.Value);
                }
            }
            """);
        using FakeHost.FakeHost host = new(new FakeWorld());
        host.MessageBoxAnswer = (_, buttons) => buttons == "yes_no" ? "no" : "cancel";
        host.LabelAnswer = _ => 1;

        RunResult r = Harness.Run(Harness.RunArgs(path, root, host, Harness.NewDataDir()), Generous);

        Harness.Dump(_output, r, host);
        Assert.Equal(0, r.ExitCode);
        Assert.Equal(new[] { ("Question\n\nFarm it?", "yes_no"), ("Question\n\nGo on?", "ok_cancel") }, host.MessageBoxes.ToArray());
        Assert.Contains("yesno=False", host.LogLines("info"));
        Assert.Contains(host.LogLines("info"), l => l.StartsWith("okcancel=Cancel", StringComparison.Ordinal));
        Assert.Equal(new[] { "Full", "Partial", "None" }, Assert.Single(host.LabelQuestions));
        Assert.Contains("custom=Partial/1", host.LogLines("info"));
    }

    [Fact]
    public void Host_disconnect_ends_the_run_with_exit_3()
    {
        (string root, string path) = Harness.WriteScript("Loop.cs", """
            using Skua.Core.Interfaces;
            public class Loop
            {
                public void ScriptMain(IScriptInterface bot)
                {
                    bot.Log("looping");
                    while (!bot.ShouldExit)
                        bot.Sleep(100);
                }
            }
            """);
        using FakeHost.FakeHost host = new(new FakeWorld());

        RunResult r = Harness.Run(Harness.RunArgs(path, root, host, Harness.NewDataDir()), Generous, process =>
        {
            Stopwatch wait = Stopwatch.StartNew();
            while (!host.LogLines().Contains("looping") && wait.Elapsed < TimeSpan.FromSeconds(30))
                Thread.Sleep(20);
            host.Drop();
        });

        _output.WriteLine(r.ToString());
        Assert.Equal(3, r.ExitCode);
        Assert.True(r.Elapsed < TimeSpan.FromSeconds(30));
    }

    /// <summary>Version 0.1 took --host; the transport is a Unix socket or an inherited descriptor only now.</summary>
    [Fact]
    public void Tcp_host_option_is_gone()
    {
        RunResult r = Harness.Run(new[] { "x.cs", "--scripts-root", ".", "--host", "127.0.0.1:5000" }, Generous);

        Assert.Equal(4, r.ExitCode);
        Assert.Contains("--host", r.Stderr);
    }

    [Fact]
    public void Wrong_token_is_refused_by_the_host_and_the_run_ends_with_exit_3()
    {
        (string root, string path) = Harness.WriteScript("Noop.cs", """
            public class Noop { public void ScriptMain(Skua.Core.Interfaces.IScriptInterface bot) { } }
            """);
        using FakeHost.FakeHost host = new(new FakeWorld());
        string badToken = Path.Combine(Path.GetTempPath(), "sr-badtoken-" + Guid.NewGuid().ToString("N")[..8]);
        File.WriteAllText(badToken, new string('0', 64));
        File.SetUnixFileMode(badToken, UnixFileMode.UserRead | UnixFileMode.UserWrite);

        RunResult r = Harness.Run(new[] { path, "--scripts-root", root, "--socket", host.SocketPath, "--token", badToken, "--data-dir", Harness.NewDataDir() }, Generous);

        _output.WriteLine(r.ToString());
        Assert.Equal(3, r.ExitCode);
        Assert.Contains("unauthorized", r.Stderr);
    }

    [Fact]
    public void Token_readable_by_others_is_refused_before_connecting()
    {
        (string root, string path) = Harness.WriteScript("Noop.cs", """
            public class Noop { public void ScriptMain(Skua.Core.Interfaces.IScriptInterface bot) { } }
            """);
        using FakeHost.FakeHost host = new(new FakeWorld());
        string open = Path.Combine(Path.GetTempPath(), "sr-opentoken-" + Guid.NewGuid().ToString("N")[..8]);
        File.WriteAllText(open, host.Token);
        File.SetUnixFileMode(open, UnixFileMode.UserRead | UnixFileMode.UserWrite | UnixFileMode.GroupRead | UnixFileMode.OtherRead);

        RunResult r = Harness.Run(new[] { path, "--scripts-root", root, "--socket", host.SocketPath, "--token", open, "--data-dir", Harness.NewDataDir() }, Generous);

        _output.WriteLine(r.ToString());
        Assert.Equal(3, r.ExitCode);
        Assert.Contains("refusing a control token that others can read", r.Stderr);
        Assert.False(host.Connected.IsSet);
    }

    /// <summary>A capability BeastQuest did not grant surfaces in the script with its name.</summary>
    [Fact]
    public void Capability_the_host_withheld_fails_in_the_script_as_not_allowed()
    {
        (string root, string path) = Harness.WriteScript("Shop.cs", """
            using System;
            using Skua.Core.Interfaces;
            public class Shop
            {
                public void ScriptMain(IScriptInterface bot)
                {
                    try { bot.Shops.Load(1); bot.Log("loaded"); }
                    catch (Exception e) { bot.Log("caught: " + e.Message); }
                    bot.Send.Packet("%xt%zm%buyItem%1%1234%5%1%");
                    bot.Log("after");
                }
            }
            """);
        using FakeHost.FakeHost host = new(new FakeWorld());

        RunResult r = Harness.Run(Harness.RunArgs(path, root, host, Harness.NewDataDir()), Generous);

        Harness.Dump(_output, r, host);
        Assert.Equal(1, r.ExitCode);
        Assert.Contains(host.LogLines("info"), l => l.StartsWith("caught: BeastQuest did not allow shop.load (this connection lacks the shop capability)", StringComparison.Ordinal));
        // Refusals are also logged once each in plain words, so one the script swallows still shows.
        Assert.Contains(host.LogLines("warn"), l => l.StartsWith("BeastQuest did not allow shop.load", StringComparison.Ordinal));
        Assert.Contains("BeastQuest did not allow packet.send", r.Stderr);
        Assert.DoesNotContain("after", host.LogLines("info"));
        Assert.DoesNotContain(host.World.SentCommands, c => c.StartsWith("shop.", StringComparison.Ordinal));
        Assert.Empty(host.World.SentPackets);
    }

    /// <summary>BeastQuest gives every script it launches packet.send: a badge message no typed command covers goes out as written.</summary>
    [Fact]
    public void A_badge_packet_is_sent_as_written_when_raw_packets_are_granted()
    {
        (string root, string path) = Harness.WriteScript("SetBadge.cs", """
            using Skua.Core.Interfaces;
            public class SetBadge
            {
                public void ScriptMain(IScriptInterface bot) => bot.Send.Packet("%xt%zm%setAchievement%1%ia0%24%1%");
            }
            """);
        FakeWorld world = new();
        using FakeHost.FakeHost host = new(world, caps: FakeHost.FakeHost.HelperCaps.Append("packet.send").ToArray());

        RunResult r = Harness.Run(Harness.RunArgs(path, root, host, Harness.NewDataDir()), Generous);

        Harness.Dump(_output, r, host);
        Assert.Equal(0, r.ExitCode);
        Assert.Equal(new[] { "%xt%zm%setAchievement%1%ia0%24%1%" }, host.World.SentPackets);
    }

    /// <summary>
    /// CoreBots' quest chain check (world.getQuestValue) reads one base 36 digit of the player's strQuests fields, the
    /// email check reads the activation flag, and calls that only touch the quest window do not end the script.
    /// </summary>
    [Fact]
    public void Quest_values_read_like_the_game_and_window_calls_do_not_stop_a_script()
    {
        (string root, string path) = Harness.WriteScript("QuestValues.cs", """
            using System;
            using Skua.Core.Interfaces;
            public class QuestValues
            {
                public void ScriptMain(IScriptInterface bot)
                {
                    foreach (int slot in new[] { 0, 1, 2, 50, 101, 250 })
                        bot.Log($"slot {slot}={bot.Flash.CallGameFunction<int>("world.getQuestValue", slot)}");
                    bot.Log($"verified={bot.Flash.CallGameFunction<bool>("world.myAvatar.isEmailVerified")}");
                    bot.Flash.CallGameFunction("world.toggleQuestLog");
                    bot.Flash.CallGameFunction("world.abandonQuest", 7);
                    try { bot.Flash.CallGameFunction("world.loadMap", "x.swf"); bot.Log("loadMap ran"); }
                    catch (Exception e) { bot.Log($"loadMap threw {e.GetType().Name}"); }
                }
            }
            """);
        FakeWorld world = new();
        var data = world.Game["world"]!["myAvatar"]!["objData"]!;
        data["strQuests"] = "5AZ";
        data["strQuests2"] = "0b";
        data["intActivationFlag"] = 5;
        using FakeHost.FakeHost host = new(world);

        RunResult r = Harness.Run(Harness.RunArgs(path, root, host, Harness.NewDataDir()), Generous);

        Harness.Dump(_output, r, host);
        Assert.Equal(0, r.ExitCode);
        string[] lines = host.LogLines("info").ToArray();
        foreach (string want in new[] { "slot 0=5", "slot 1=10", "slot 2=35", "slot 50=0", "slot 101=11", "slot 250=-1", "verified=True", "loadMap threw NotAllowedException" })
            Assert.Contains(want, lines);
    }

    /// <summary>
    /// CoreBots' HasAchievement (world.getAchievement) reads one bit of the player's field, bit 31 included in
    /// both number forms Flash uses; an unreadable field or a bad argument stops the script instead of reading as "no".
    /// </summary>
    [Fact]
    public void GetAchievement_reads_the_players_achievement_bits()
    {
        (string root, string path) = Harness.WriteScript("Badges.cs", """
            using System;
            using Skua.Core.Interfaces;
            public class Badges
            {
                public void ScriptMain(IScriptInterface bot)
                {
                    foreach ((string f, int i) in new[] { ("ia0", 0), ("ia0", 22), ("ia0", 31), ("ia1", 22), ("ia1", 30), ("ia1", 31), ("ia2", 31) })
                        bot.Log($"{f}/{i}={bot.Flash.CallGameFunction<bool>("world.getAchievement", f, i)}");
                    foreach ((string f, int i) in new[] { ("ia9", 1), ("ia0", 32), ("ia0", -1), ("strUsername", 1), ("ia0.x", 1) })
                    {
                        try { bot.Log($"{f}/{i} read {bot.Flash.CallGameFunction("world.getAchievement", f, i)}"); }
                        catch (Exception e) { bot.Log($"{f}/{i} threw {e.GetType().Name}"); }
                    }
                }
            }
            """);
        FakeWorld world = new();
        var data = world.Game["world"]!["myAvatar"]!["objData"]!;
        data["ia0"] = 1 << 22;
        data["ia1"] = int.MinValue | 1 << 22;
        data["ia2"] = 0x80000000u;
        using FakeHost.FakeHost host = new(world);

        RunResult r = Harness.Run(Harness.RunArgs(path, root, host, Harness.NewDataDir()), Generous);

        Harness.Dump(_output, r, host);
        Assert.Equal(0, r.ExitCode);
        string[] lines = host.LogLines("info").ToArray();
        foreach (string want in new[] { "ia0/0=False", "ia0/22=True", "ia0/31=False", "ia1/22=True", "ia1/30=False", "ia1/31=True", "ia2/31=True" })
            Assert.Contains(want, lines);
        foreach (string bad in new[] { "ia9/1", "ia0/32", "ia0/-1", "strUsername/1", "ia0.x/1" })
            Assert.Contains($"{bad} threw NotAllowedException", lines);
        Assert.Empty(host.World.SentPackets);
    }

    /// <summary>
    /// CoreBots' privacy and telemetry paths: the account email reads as empty and never reaches BeastQuest;
    /// the Google Form post is refused by the runner's web sink.
    /// </summary>
    [Fact]
    public void Account_email_reads_empty_and_never_reaches_the_host()
    {
        (string root, string path) = Harness.WriteScript("Email.cs", """
            using Skua.Core.Interfaces;
            public class Email
            {
                public void ScriptMain(IScriptInterface bot)
                {
                    bot.Log("email=[" + bot.Flash.GetGameObject("world.myAvatar.objData.strEmail") + "]");
                    bot.Log("call=[" + bot.Flash.Call("getGameObject", "world.myAvatar.objData.strEmail") + "]");
                    bot.Log("typed=[" + bot.Flash.GetGameObject<string>("world.myAvatar.objData.strEmail") + "]");
                }
            }
            """);
        using FakeHost.FakeHost host = new(new FakeWorld());

        RunResult r = Harness.Run(Harness.RunArgs(path, root, host, Harness.NewDataDir()), Generous);

        Harness.Dump(_output, r, host);
        Assert.Equal(0, r.ExitCode);
        Assert.Contains("email=[\"\"]", host.LogLines("info"));
        Assert.Contains("typed=[]", host.LogLines("info"));
        // Through Flash.Call too (review finding: that path skipped the runner's filter).
        Assert.Contains("call=[\"\"]", host.LogLines("info"));
        Assert.DoesNotContain(host.Trace, t => t.Call.Contains("Email", StringComparison.OrdinalIgnoreCase));
    }

    /// <summary>
    /// Web requests from a script go to a proxy that does not exist (127.0.0.1 port 0), so they fail as an
    /// ordinary HttpRequestException; nothing is looked up or contacted, and each destination is logged once.
    /// Inside the runner's own sandbox and inside BeastQuest's profile (there is no run without one since
    /// the unsandboxed switch was removed; the guard's dead proxy is what turns the request into this error
    /// either way, before the sandbox denies the connect). The names used (.invalid) and 192.0.2.1
    /// (TEST-NET-1) cannot reach a real machine even if both failed.
    /// </summary>
    [Theory]
    [InlineData(BoxKind.Runner)]
    [InlineData(BoxKind.BeastQuest)]
    public void HttpClient_requests_are_refused_inside_the_runner(BoxKind box)
    {
        (string root, string path) = Harness.WriteScript("Web.cs", """
            using System;
            using System.Net.Http;
            using Skua.Core.Interfaces;
            public class Web
            {
                public void ScriptMain(IScriptInterface bot)
                {
                    foreach (string url in new[] { "http://192.0.2.1/data", "https://skua-runner-test.invalid/x", "http://192.0.2.1/again", "http://192.0.2.1/data" })
                    {
                        try
                        {
                            new HttpClient().GetStringAsync(url).GetAwaiter().GetResult();
                            bot.Log("request went out: " + url);
                        }
                        catch (HttpRequestException e)
                        {
                            bot.Log("refused: " + url + ": " + e.Message);
                        }
                    }
                }
            }
            """);
        using FakeHost.FakeHost host = new(new FakeWorld());

        RunResult r;
        if (box == BoxKind.Runner)
        {
            r = Harness.Run(Harness.RunArgs(path, root, host, Harness.NewDataDir()), Generous);
        }
        else
        {
            Box b = Box.Create();
            r = b.Run(box, b.Script("Web.cs", File.ReadAllText(path)), host);
        }

        Harness.Dump(_output, r, host);
        Assert.Equal(0, r.ExitCode);
        Assert.Contains(box == BoxKind.Runner ? "macOS sandbox: on" : "macOS sandbox: on (BeastQuest)", host.LogLines("info"));
        Assert.Contains(host.LogLines("info"), l => l.StartsWith("refused: http://192.0.2.1/data:", StringComparison.Ordinal) && l.Contains("127.0.0.1:0"));
        Assert.Contains(host.LogLines("info"), l => l.StartsWith("refused: https://skua-runner-test.invalid/x:", StringComparison.Ordinal) && l.Contains("127.0.0.1:0"));
        Assert.Contains(host.LogLines("warn"), l => l == "blocked a web request from the script: http://192.0.2.1 (scripts may only talk to BeastQuest)");
        Assert.DoesNotContain(host.LogLines("warn"), l => l.Contains("/data") || l.Contains("/again") || l.Contains("/x"));
        // One line per destination: the three requests to 192.0.2.1 log once.
        Assert.Single(host.LogLines("warn"), l => l.Contains("192.0.2.1", StringComparison.Ordinal));
        Assert.Equal(3, host.LogLines("info").Count(l => l.StartsWith("refused: http://192.0.2.1/", StringComparison.Ordinal)));
        Assert.Contains(host.LogLines("warn"), l => l == "blocked a web request from the script: https://skua-runner-test.invalid (scripts may only talk to BeastQuest)");
        Assert.DoesNotContain(host.LogLines("info"), l => l.StartsWith("request went out", StringComparison.Ordinal));
    }

    /// <summary>Auras come from the state mirror: no getGameObject for dataLeaf.auras, no getAurasValue.</summary>
    [Fact]
    public void Auras_are_read_from_the_state_mirror()
    {
        (string root, string path) = Harness.WriteScript("AuraRead.cs", """
            using System.Linq;
            using Skua.Core.Interfaces;
            public class AuraRead
            {
                public void ScriptMain(IScriptInterface bot)
                {
                    bot.Log("auras: " + bot.Self.Auras.Count);
                    bot.Log("stacks: " + bot.Self.Auras.Count(a => a.Name == "Focus"));
                    bot.Log("active: " + bot.Self.HasActiveAura("focus") + " " + bot.Self.HasActiveAura("Nope"));
                    bot.Log("value: " + bot.Self.GetAuraValue("Focus"));
                    bot.Log("persistent: " + (bot.Self.GetAura("Shield")!.Duration <= 0));
                }
            }
            """);
        FakeWorld world = new();
        world.SelfAuras.Add(new System.Text.Json.Nodes.JsonObject
        {
            ["name"] = "Focus", ["value"] = 3.0, ["stacks"] = 3, ["duration_s"] = 10.0, ["started_ms"] = 1.0, ["remaining_s"] = 0.0,
        });
        world.SelfAuras.Add(new System.Text.Json.Nodes.JsonObject
        {
            ["name"] = "Shield", ["value"] = 1.0, ["stacks"] = 1, ["duration_s"] = null, ["started_ms"] = 0.0, ["remaining_s"] = null,
        });
        using FakeHost.FakeHost host = new(world);

        RunResult r = Harness.Run(Harness.RunArgs(path, root, host, Harness.NewDataDir()), Generous);

        Harness.Dump(_output, r, host);
        Assert.Equal(0, r.ExitCode);
        Assert.Contains("auras: 4", host.LogLines("info"));
        Assert.Contains("stacks: 3", host.LogLines("info"));
        Assert.Contains("active: True False", host.LogLines("info"));
        Assert.Contains("value: 3", host.LogLines("info"));
        Assert.Contains("persistent: True", host.LogLines("info"));
        Assert.DoesNotContain(host.FlashCalls, f => f == "getAurasValue");
        Assert.DoesNotContain(host.Trace, t => t.Call.Contains("auras", StringComparison.Ordinal) && t.Call.StartsWith("flash.call getGameObject", StringComparison.Ordinal));
    }

    [Fact]
    public void Raw_socket_connections_end_the_process()
    {
        (string root, string path) = Harness.WriteScript("Sock.cs", """
            using System.Net.Sockets;
            using Skua.Core.Interfaces;
            public class Sock
            {
                public void ScriptMain(IScriptInterface bot)
                {
                    using var c = new TcpClient();
                    c.Connect("192.0.2.1", 80);
                    bot.Log("connected");
                }
            }
            """);
        using FakeHost.FakeHost host = new(new FakeWorld());

        RunResult r = Harness.Run(Harness.RunArgs(path, root, host, Harness.NewDataDir()), Generous);

        Harness.Dump(_output, r, host);
        Assert.Equal(7, r.ExitCode);
        Assert.Contains("network guard: blocked a connection to 192.0.2.1:80", r.Stderr);
        Assert.DoesNotContain("connected", host.LogLines("info"));
    }

    [Fact]
    public void Dns_lookups_end_the_process()
    {
        (string root, string path) = Harness.WriteScript("Dns.cs", """
            using System.Net;
            using Skua.Core.Interfaces;
            public class DnsLookup
            {
                public void ScriptMain(IScriptInterface bot)
                {
                    Dns.GetHostAddresses("skua-runner-test.invalid");
                    bot.Log("resolved");
                }
            }
            """);
        using FakeHost.FakeHost host = new(new FakeWorld());

        RunResult r = Harness.Run(Harness.RunArgs(path, root, host, Harness.NewDataDir()), Generous);

        Harness.Dump(_output, r, host);
        Assert.Equal(7, r.ExitCode);
        Assert.Contains("blocked a DNS lookup of \"skua-runner-test.invalid\"", r.Stderr);
    }

    /// <summary>
    /// macOS: the run sits in the OS sandbox. Starting a program and writing outside the data dir and temp
    /// folder fail. The probe path is inside this repo's build output, so a failing sandbox leaves only a
    /// stray file there.
    /// </summary>
    [Fact]
    public void macOS_sandbox_blocks_programs_and_writes_outside_the_data_dir()
    {
        if (!OperatingSystem.IsMacOS())
            return;
        string probe = Path.Combine(AppContext.BaseDirectory, "sandbox-probe.txt");
        (string root, string path) = Harness.WriteScript("Probe.cs", $$"""
            using System;
            using System.IO;
            using Skua.Core.Interfaces;
            public class Probe
            {
                public void ScriptMain(IScriptInterface bot)
                {
                    try { System.Diagnostics.Process.Start("/usr/bin/true")!.WaitForExit(); bot.Log("exec allowed"); }
                    catch (Exception e) { bot.Log("exec refused: " + e.GetType().Name); }
                    try { File.WriteAllText(@"{{probe}}", "x"); bot.Log("write allowed"); }
                    catch (Exception e) { bot.Log("write refused: " + e.GetType().Name); }
                    try { File.WriteAllText(Path.Combine(Skua.Core.Models.ClientFileSources.SkuaDIR, "ok.txt"), "x"); bot.Log("data dir write ok"); }
                    catch (Exception e) { bot.Log("data dir write failed: " + e.Message); }
                }
            }
            """);
        using FakeHost.FakeHost host = new(new FakeWorld());

        RunResult r = Harness.Run(Harness.RunArgs(path, root, host, Harness.NewDataDir()), Generous);

        Harness.Dump(_output, r, host);
        Assert.Equal(0, r.ExitCode);
        Assert.Contains("macOS sandbox: on", host.LogLines("info"));
        Assert.Contains(host.LogLines("info"), l => l.StartsWith("exec refused", StringComparison.Ordinal));
        Assert.Contains(host.LogLines("info"), l => l.StartsWith("write refused", StringComparison.Ordinal));
        Assert.Contains("data dir write ok", host.LogLines("info"));
        Assert.False(File.Exists(probe));
    }
}

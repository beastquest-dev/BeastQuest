using System.Diagnostics;
using System.Net.Sockets;
using System.Text;
using System.Text.Json.Nodes;
using SkuaRunner.Compile;
using SkuaRunner.FakeHost;
using SkuaRunner.Protocol;
using Xunit.Abstractions;

namespace SkuaRunner.Tests;

/// <summary>
/// One test per finding of the 20261220 branch review (runner unit), each written to fail on the code the
/// review read. The sandbox findings are in <see cref="LaunchTests"/>, which runs the runner the way the app
/// does.
/// </summary>
public sealed class HardeningTests
{
    private static readonly TimeSpan Generous = TimeSpan.FromSeconds(120);
    private readonly ITestOutputHelper _output;

    public HardeningTests(ITestOutputHelper output)
    {
        _output = output;
    }

    private static void WaitFor(Func<bool> condition, string what)
    {
        Stopwatch wait = Stopwatch.StartNew();
        while (!condition())
        {
            Assert.True(wait.Elapsed < TimeSpan.FromSeconds(60), $"timed out waiting for {what}");
            Thread.Sleep(20);
        }
    }

    /// <summary>
    /// Review: stop and ping were queued behind script event handlers on one thread, so a handler that blocks
    /// kept BeastQuest's stop from ever reaching the run. Now the reader handles stop itself.
    /// </summary>
    [Fact]
    public void Stop_reaches_the_run_while_an_event_handler_is_blocked()
    {
        (string root, string path) = Harness.WriteScript("Blocked.cs", """
            using System.Threading;
            using Skua.Core.Interfaces;
            public class Blocked
            {
                public void ScriptMain(IScriptInterface bot)
                {
                    bot.Events.MapChanged += map => { bot.Log("handler blocking"); Thread.Sleep(Timeout.Infinite); };
                    bot.Map.Join("yulgar");
                    while (!bot.ShouldExit)
                        bot.Sleep(100);
                }
            }
            """);
        FakeWorld world = new();
        world.AddMap(new FakeMap("yulgar", new[] { "Enter" }, Array.Empty<FakeMonster>()));
        using FakeHost.FakeHost host = new(world);
        TimeSpan stopToExit = TimeSpan.Zero;

        RunResult r = Harness.Run(Harness.RunArgs(path, root, host, Harness.NewDataDir()), Generous, process =>
        {
            WaitFor(() => host.LogLines().Contains("handler blocking"), "the blocking handler");
            Stopwatch sw = Stopwatch.StartNew();
            host.SendStop("owner pressed stop");
            process.WaitForExit(TimeSpan.FromSeconds(10));
            stopToExit = sw.Elapsed;
        });

        Harness.Dump(_output, r, host);
        _output.WriteLine($"stop to exit: {stopToExit.TotalMilliseconds:0} ms");
        Assert.Equal(5, r.ExitCode);
        Assert.True(stopToExit < TimeSpan.FromSeconds(3.2), $"stop took {stopToExit.TotalMilliseconds:0} ms");
        Assert.Equal("owner pressed stop", host.StatusMessages.Last());
    }

    /// <summary>Review: a stop sent right after the hello, before the runner attached its handler, was lost.</summary>
    [Fact]
    public void Stop_sent_right_after_the_hello_is_not_lost()
    {
        (string root, string path) = Harness.WriteScript("Forever.cs", """
            using Skua.Core.Interfaces;
            public class Forever
            {
                public void ScriptMain(IScriptInterface bot)
                {
                    while (!bot.ShouldExit)
                        bot.Sleep(100);
                }
            }
            """);
        using FakeHost.FakeHost host = new(new FakeWorld()) { StopAfterHello = true };

        RunResult r = Harness.Run(Harness.RunArgs(path, root, host, Harness.NewDataDir()), TimeSpan.FromSeconds(30));

        Harness.Dump(_output, r, host);
        Assert.Equal(5, r.ExitCode);
        Assert.Equal("stopped right after hello", host.StatusMessages.Last());
    }

    /// <summary>
    /// Review: Environment.Exit runs ProcessExit handlers, and a script can register one that never returns,
    /// holding the process open after a forced stop. A forced stop now ends with _exit, by 3 s.
    /// </summary>
    [Fact]
    public void Forced_stop_ends_the_process_even_with_an_exit_handler_that_never_returns()
    {
        (string root, string path) = Harness.WriteScript("Clingy.cs", """
            using System;
            using System.Threading;
            using Skua.Core.Interfaces;
            public class Clingy
            {
                public void ScriptMain(IScriptInterface bot)
                {
                    AppDomain.CurrentDomain.ProcessExit += (_, _) => Thread.Sleep(Timeout.Infinite);
                    bot.Log("clinging");
                    while (true)
                    {
                        try { Thread.Sleep(50); }
                        catch (Exception) { }
                    }
                }
            }
            """);
        using FakeHost.FakeHost host = new(new FakeWorld());
        TimeSpan stopToExit = TimeSpan.Zero;

        RunResult r = Harness.Run(Harness.RunArgs(path, root, host, Harness.NewDataDir()), Generous, process =>
        {
            WaitFor(() => host.LogLines().Contains("clinging"), "the script to start");
            Stopwatch sw = Stopwatch.StartNew();
            host.SendStop();
            process.WaitForExit(TimeSpan.FromSeconds(15));
            stopToExit = sw.Elapsed;
        });

        Harness.Dump(_output, r, host);
        _output.WriteLine($"stop to exit: {stopToExit.TotalMilliseconds:0} ms");
        Assert.Equal(6, r.ExitCode);
        Assert.True(stopToExit < TimeSpan.FromSeconds(3.2), $"forced exit took {stopToExit.TotalMilliseconds:0} ms");
    }

    /// <summary>The same handler on a run that simply finished: the one-second exit watchdog ends it with the run's own code.</summary>
    [Fact]
    public void Finished_run_exits_even_with_an_exit_handler_that_never_returns()
    {
        (string root, string path) = Harness.WriteScript("Clingy2.cs", """
            using System;
            using System.Threading;
            using Skua.Core.Interfaces;
            public class Clingy2
            {
                public void ScriptMain(IScriptInterface bot)
                {
                    AppDomain.CurrentDomain.ProcessExit += (_, _) => Thread.Sleep(Timeout.Infinite);
                    bot.Log("done");
                }
            }
            """);
        using FakeHost.FakeHost host = new(new FakeWorld());
        TimeSpan statusToExit = TimeSpan.Zero;

        RunResult r = Harness.Run(Harness.RunArgs(path, root, host, Harness.NewDataDir()), Generous, process =>
        {
            WaitFor(() => host.States.Contains("stopped"), "the final status");
            Stopwatch sw = Stopwatch.StartNew();
            process.WaitForExit(TimeSpan.FromSeconds(15));
            statusToExit = sw.Elapsed;
        });

        Harness.Dump(_output, r, host);
        _output.WriteLine($"final status to exit: {statusToExit.TotalMilliseconds:0} ms");
        Assert.Equal(0, r.ExitCode);
        Assert.True(statusToExit < TimeSpan.FromSeconds(2.5), $"exit took {statusToExit.TotalMilliseconds:0} ms after the final status");
    }

    /// <summary>Review: losing the connection during events.subscribe was an unhandled exception (a crash), not exit 3.</summary>
    [Fact]
    public void Connection_lost_while_subscribing_ends_with_exit_3()
    {
        (string root, string path) = Harness.WriteScript("Noop.cs", """
            public class Noop { public void ScriptMain(Skua.Core.Interfaces.IScriptInterface bot) { } }
            """);
        using FakeHost.FakeHost host = new(new FakeWorld()) { DropOnSubscribe = true };

        RunResult r = Harness.Run(Harness.RunArgs(path, root, host, Harness.NewDataDir()), Generous);

        _output.WriteLine(r.ToString());
        Assert.Equal(3, r.ExitCode);
        Assert.Contains("connection to BeastQuest lost", r.Stderr);
        Assert.DoesNotContain("Unhandled exception", r.Stderr);
    }

    /// <summary>
    /// Review: the compile cache was loaded without a check, so a damaged (or planted) entry was run as is.
    /// A cached dll that does not match its recorded hash is dropped and the script compiled again; one
    /// that matches but will not load is compiled again too.
    /// </summary>
    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public void Damaged_cache_entry_is_compiled_again(bool hashMatches)
    {
        (string root, string path) = Harness.WriteScript("Cached.cs", """
            using Skua.Core.Interfaces;
            public class Cached { public void ScriptMain(IScriptInterface bot) { bot.Log("compiled fresh"); } }
            """);
        string cacheDir = Path.Combine(Path.GetTempPath(), "skua-runner-tests", "cache-" + Guid.NewGuid().ToString("N"));
        string key = CompileCache.Key(new IncludeResolver(root).Resolve(path));
        string dir = cacheDir;
        Directory.CreateDirectory(dir);
        byte[] garbage = Encoding.ASCII.GetBytes("not an assembly");
        File.WriteAllBytes(Path.Combine(dir, key + ".dll"), garbage);
        string sha = hashMatches ? Convert.ToHexString(System.Security.Cryptography.SHA256.HashData(garbage)) : new string('0', 64);
        File.WriteAllText(Path.Combine(dir, key + ".json"), $$"""{"mainType":"Cached","sha256":"{{sha}}","warnings":[]}""");
        using FakeHost.FakeHost host = new(new FakeWorld());

        RunResult r = Harness.Run(Harness.RunArgs(path, root, host, Harness.NewDataDir(), "--cache-dir", cacheDir), Generous);

        Harness.Dump(_output, r, host);
        Assert.Equal(0, r.ExitCode);
        Assert.Contains("compiled fresh", host.LogLines("info"));
        Assert.NotEqual(garbage, File.ReadAllBytes(Path.Combine(dir, key + ".dll")));
    }

    /// <summary>
    /// BeastQuest's cache contract: --compile-only fills the folder (no host connection, no data dir, no
    /// script code run; exit 0), a run with it only reads it, and a run without --cache-dir keeps nothing.
    /// </summary>
    [Fact]
    public void Compile_only_fills_the_cache_and_a_run_only_reads_it()
    {
        (string root, string path) = Harness.WriteScript("Two.cs", """
            using Skua.Core.Interfaces;
            public class Two { public void ScriptMain(IScriptInterface bot) { bot.Log("ran"); } }
            """);
        string cacheDir = Path.Combine(Path.GetTempPath(), "skua-runner-tests", "cache-" + Guid.NewGuid().ToString("N"));

        RunResult compiled = Harness.Run(new[] { path, "--scripts-root", root, "--cache-dir", cacheDir, "--compile-only" }, Generous);
        _output.WriteLine(compiled.ToString());
        Assert.Equal(0, compiled.ExitCode);
        string[] entries = Directory.GetFiles(cacheDir).Select(Path.GetFileName).Order().ToArray()!;
        Assert.Equal(2, entries.Length);
        Assert.EndsWith(".dll", entries[0]);
        Assert.EndsWith(".json", entries[1]);
        DateTime stored = File.GetLastWriteTimeUtc(Path.Combine(cacheDir, entries[0]));

        using FakeHost.FakeHost host = new(new FakeWorld());
        RunnerArgs withCache = Harness.RunArgs(path, root, host, Harness.NewDataDir(), "--cache-dir", cacheDir);
        RunResult r = Harness.Run(withCache with { Environment = Harness.InheritedEnvironment().Append("SKUA_RUNNER_DEBUG=1").ToArray() }, Generous);
        Harness.Dump(_output, r, host);
        Assert.Equal(0, r.ExitCode);
        Assert.Contains("ran", host.LogLines("info"));
        Assert.Contains(host.LogLines(), l => l.StartsWith("compiled script taken from the cache", StringComparison.Ordinal));
        Assert.Equal(entries, Directory.GetFiles(cacheDir).Select(Path.GetFileName).Order().ToArray());
        Assert.Equal(stored, File.GetLastWriteTimeUtc(Path.Combine(cacheDir, entries[0])));

        string data = Harness.NewDataDir();
        using FakeHost.FakeHost host2 = new(new FakeWorld());
        RunResult none = Harness.Run(Harness.RunArgs(path, root, host2, data), Generous);
        Assert.Equal(0, none.ExitCode);
        Assert.False(Directory.Exists(Path.Combine(data, "cache")));
    }

    /// <summary>
    /// BeastQuest stages the approved bytes in a fresh folder for every run, so the same bytes under another
    /// scripts root must hit the same cache entry (keyed by paths relative to the root), with the cache
    /// read-only and nothing written.
    /// </summary>
    [Fact]
    public void Same_bytes_staged_in_another_folder_hit_the_cache()
    {
        string cacheDir = Path.Combine(Path.GetTempPath(), "skua-runner-tests", "cache-" + Guid.NewGuid().ToString("N"));
        string[] roots = new string[2];
        for (int i = 0; i < 2; i++)
        {
            roots[i] = Path.Combine(Path.GetTempPath(), "skua-runner-tests", $"stage{i}-" + Guid.NewGuid().ToString("N"), "src");
            Directory.CreateDirectory(Path.Combine(roots[i], "Lib"));
            File.WriteAllText(Path.Combine(roots[i], "Main.cs"), "//cs_include Scripts/Lib/Helper.cs\npublic class Main { public void ScriptMain(Skua.Core.Interfaces.IScriptInterface bot) { Helper.Go(bot); } }\n");
            File.WriteAllText(Path.Combine(roots[i], "Lib", "Helper.cs"), "public static class Helper { public static void Go(Skua.Core.Interfaces.IScriptInterface bot) { bot.Log(\"go\"); } }\n");
        }

        RunResult first = Harness.Run(new[] { Path.Combine(roots[0], "Main.cs"), "--scripts-root", roots[0], "--cache-dir", cacheDir, "--compile-only" }, Generous);
        _output.WriteLine(first.ToString());
        Assert.Equal(0, first.ExitCode);
        Assert.Contains("compiled into the cache", first.Stdout);
        File.SetUnixFileMode(cacheDir, UnixFileMode.UserRead | UnixFileMode.UserExecute);
        try
        {
            RunResult second = Harness.Run(new[] { Path.Combine(roots[1], "Main.cs"), "--scripts-root", roots[1], "--cache-dir", cacheDir, "--compile-only" }, Generous);
            _output.WriteLine(second.ToString());
            Assert.Equal(0, second.ExitCode);
            Assert.Contains("is in the compile cache", second.Stdout);
        }
        finally
        {
            File.SetUnixFileMode(cacheDir, UnixFileMode.UserRead | UnixFileMode.UserWrite | UnixFileMode.UserExecute);
        }

        // A different relative path or different text is a different entry.
        File.AppendAllText(Path.Combine(roots[1], "Lib", "Helper.cs"), "// changed\n");
        Assert.NotEqual(
            CompileCache.Key(new IncludeResolver(roots[0]).Resolve(Path.Combine(roots[0], "Main.cs"))),
            CompileCache.Key(new IncludeResolver(roots[1]).Resolve(Path.Combine(roots[1], "Main.cs"))));
    }

    /// <summary>
    /// The developer mode over the control socket path is an agent connection (BeastQuest decides the role
    /// from how a client connects): the hello says agent, the runner lists what will be refused, and it sends
    /// no notes (BeastQuest ignores them from agents). Log lines stay on the runner's own output.
    /// </summary>
    [Fact]
    public void Socket_developer_mode_connects_as_an_agent_and_says_what_is_refused()
    {
        (string root, string path) = Harness.WriteScript("Dev.cs", """
            using Skua.Core.Interfaces;
            public class Dev
            {
                public void ScriptMain(IScriptInterface bot)
                {
                    bot.Log("dev line");
                    bot.Log("cell=" + bot.Flash.GetGameObject("world.strFrame"));
                }
            }
            """);
        using FakeHost.FakeHost host = new(new FakeWorld());

        RunResult r = Harness.Run(new[] { path, "--scripts-root", root, "--socket", host.SocketPath, "--data-dir", Harness.NewDataDir() }, Generous);

        Harness.Dump(_output, r, host);
        Assert.Equal(0, r.ExitCode);
        Assert.Equal("agent", host.RunnerHello?["role"]?.GetValue<string>());
        Assert.Equal("agent", host.Role);
        Assert.Contains("developer mode (--socket): connected as an agent", r.Stderr);
        Assert.Contains("game calls (Bot.Flash.Call", r.Stderr);
        Assert.Contains("dev line", r.Stdout);
        Assert.Empty(host.Notes);
        Assert.Empty(host.IgnoredNotes);
    }

    /// <summary>The fake enforces the server's rule: a path connection asking for the script role gets bye bad_hello.</summary>
    [Fact]
    public void Path_connection_asking_for_the_script_role_gets_bad_hello()
    {
        using FakeHost.FakeHost host = new(new FakeWorld());
        using Socket socket = new(AddressFamily.Unix, SocketType.Stream, ProtocolType.Unspecified);
        socket.Connect(new UnixDomainSocketEndPoint(host.SocketPath));
        using NetworkStream stream = new(socket);
        byte[] hello = Encoding.UTF8.GetBytes($$"""{"t":"hello","protocol":1,"client":"test/1","role":"script","token":"{{host.Token}}"}""" + "\n");
        stream.Write(hello);
        using StreamReader reader = new(stream);
        JsonObject? bye = JsonNode.Parse(reader.ReadLine() ?? "{}") as JsonObject;

        Assert.Equal("bye", bye?["t"]?.GetValue<string>());
        Assert.Equal("bad_hello", bye?["code"]?.GetValue<string>());
    }

    /// <summary>
    /// BeastQuest takes 20 notes and then 10 a second, and drops the rest. The runner keeps under that
    /// (16, then 8 a second, for log lines) and says how many it held back; every line still reaches the
    /// runner's own output, and the run's status notes always go through.
    /// </summary>
    [Fact]
    public void Log_notes_are_rate_limited_with_a_count_and_status_always_goes_through()
    {
        (string root, string path) = Harness.WriteScript("Chatty.cs", """
            using Skua.Core.Interfaces;
            public class Chatty
            {
                public void ScriptMain(IScriptInterface bot)
                {
                    for (int i = 0; i < 200; i++)
                        bot.Log("line " + i);
                    bot.Sleep(1500);
                    bot.Log("after the pause");
                }
            }
            """);
        using FakeHost.FakeHost host = new(new FakeWorld());

        RunResult r = Harness.Run(Harness.RunArgs(path, root, host, Harness.NewDataDir()), Generous);

        Harness.Dump(_output, r, host);
        Assert.Equal(0, r.ExitCode);
        Assert.Contains("line 199", r.Stdout);
        int sent = host.LogLines().Count(l => l.StartsWith("line ", StringComparison.Ordinal));
        _output.WriteLine($"log notes the host kept: {sent} of 200");
        Assert.InRange(sent, 10, 40);
        Assert.Contains(host.LogLines("warn"), l => l.Contains("log lines not sent: the script logged more than 8 lines a second", StringComparison.Ordinal));
        Assert.DoesNotContain(host.LogLines(), l => l.StartsWith("[BeastQuest]", StringComparison.Ordinal));
        Assert.Contains("after the pause", host.LogLines("info"));
        Assert.Equal(new[] { "starting", "running", "stopped" }, host.States.ToArray());
    }

    /// <summary>
    /// BeastQuest refuses names with characters it does not let reach the game (bad_request). The runner
    /// says so in plain words in the log, once, even when the script swallows the exception.
    /// </summary>
    [Fact]
    public void Refused_text_is_reported_in_plain_words()
    {
        (string root, string path) = Harness.WriteScript("Odd.cs", """
            using System;
            using Skua.Core.Interfaces;
            public class Odd
            {
                public void ScriptMain(IScriptInterface bot)
                {
                    try { bot.Map.Join("battle%on"); } catch (Exception) { }
                    bot.Log("call=" + (bot.Flash.Call("callGameFunction", "a<b") ?? "null"));
                }
            }
            """);
        using FakeHost.FakeHost host = new(new FakeWorld());

        RunResult r = Harness.Run(Harness.RunArgs(path, root, host, Harness.NewDataDir()), Generous);

        Harness.Dump(_output, r, host);
        Assert.Equal(0, r.ExitCode);
        Assert.Contains(host.BadRequests, b => b.StartsWith("map.join:", StringComparison.Ordinal));
        Assert.Contains(host.LogLines("warn"), l => l.StartsWith("BeastQuest refused map.join: `map` may only hold letters, digits, - and _", StringComparison.Ordinal));
        Assert.Contains(host.LogLines("warn"), l => l.StartsWith("BeastQuest refused flash.call: flash.call text arguments may not hold", StringComparison.Ordinal));
        Assert.Contains("call=null", host.LogLines("info"));
    }

    /// <summary>
    /// No switch runs a script without the macOS sandbox: the old --no-sandbox and the later development-only
    /// --unsafe-no-sandbox are both refused as bad arguments (exit 4), before anything is compiled or connected.
    /// </summary>
    [Theory]
    [InlineData("--no-sandbox")]
    [InlineData("--unsafe-no-sandbox")]
    public void Old_no_sandbox_switch_is_refused(string option)
    {
        RunResult r = Harness.Run(new[] { "x.cs", "--scripts-root", ".", option }, Generous);

        Assert.Equal(4, r.ExitCode);
        Assert.Contains($"{option} is gone: a script runs only inside the macOS sandbox, and no switch turns it off", r.Stderr);
        Assert.DoesNotContain("macOS sandbox: off", r.Stdout + r.Stderr);
    }

    /// <summary>Without --fd, BEASTQUEST_CONTROL_FD or --socket there is no silent fallback to the control socket.</summary>
    [Fact]
    public void Run_without_a_connection_is_a_usage_error()
    {
        RunResult r = Harness.Run(new[] { "x.cs", "--scripts-root", "." }, Generous);

        Assert.Equal(4, r.ExitCode);
        Assert.Contains("no connection to BeastQuest", r.Stderr);
    }

    /// <summary>
    /// Review: a request registered right after the connection failed waited out its whole timeout, because
    /// the failure had already swept the pending table. Many requests racing a closing peer must all end fast.
    /// The race window is narrow, so this repeats it; it guards the fix rather than reproducing every time.
    /// </summary>
    [Fact]
    public void Requests_racing_a_lost_connection_end_at_once()
    {
        for (int round = 0; round < 40; round++)
        {
            int[] pair = new int[2];
            Assert.Equal(0, UnitTests.socketpair(1, 1, 0, pair));
            Thread server = new(() => UnitTests.ServeHelloThenClose(pair[1])) { IsBackground = true };
            server.Start();
            using HostConnection connection = HostConnection.Connect(new HostEndpoint.InheritedFd(pair[0]), "test/1", TimeSpan.FromSeconds(5));
            Stopwatch sw = Stopwatch.StartNew();
            Parallel.For(0, 8, _ =>
            {
                try
                {
                    connection.Request("state", null, TimeSpan.FromSeconds(30));
                }
                catch (HostDisconnectedException)
                {
                    // Expected: the peer closed.
                }
                catch (HostErrorException)
                {
                    // Answered before the close: fine.
                }
            });
            Assert.True(sw.Elapsed < TimeSpan.FromSeconds(5), $"round {round}: requests took {sw.Elapsed.TotalSeconds:0.0} s after the peer closed");
        }
    }
}

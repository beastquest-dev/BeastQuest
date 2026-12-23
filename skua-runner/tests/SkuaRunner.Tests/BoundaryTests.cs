using System.Net.Sockets;
using System.Text;
using SkuaRunner.Cli;
using SkuaRunner.Compile;
using SkuaRunner.Protocol;
using SkuaRunner.Runtime;

namespace SkuaRunner.Tests;

public sealed class BoundaryTests : IDisposable
{
    private readonly string root = Directory.CreateTempSubdirectory().FullName;
    private static readonly string Key = new('b', 64);
    public void Dispose() => Directory.Delete(root, true);

    [Theory]
    [InlineData(true)]
    [InlineData(false)]
    public void SeedFiles(bool parent)
    {
        string data = Directory.CreateDirectory(Path.Combine(root, "data")).FullName;
        string skua = Path.Combine(data, "Skua");
        string outside = Path.Combine(root, "OneTimeMessages.txt");
        if (parent) Directory.CreateSymbolicLink(skua, root);
        else
        {
            Directory.CreateDirectory(skua);
            File.CreateSymbolicLink(Path.Combine(skua, "OneTimeMessages.txt"), outside);
        }
        string? previous = Environment.GetEnvironmentVariable(Skua.Core.Models.ClientFileSources.DataDirVariable);
        try { Assert.ThrowsAny<IOException>(() => DataDir.Prepare(data)); }
        finally { Environment.SetEnvironmentVariable(Skua.Core.Models.ClientFileSources.DataDirVariable, previous); }
        Assert.False(File.Exists(outside));
        Assert.False(Directory.Exists(Path.Combine(root, "options")));
    }

    [Fact]
    public void PrivateHome()
    {
        if (!OperatingSystem.IsMacOS()) return;
        string other = Directory.CreateDirectory(Path.Combine(root, "other")).FullName;
        File.SetUnixFileMode(other, (UnixFileMode)493);
        Directory.CreateSymbolicLink(Path.Combine(root, "home"), other);
        Assert.ThrowsAny<IOException>(() => Sandbox.BoxHome(root));
        Assert.Equal((UnixFileMode)493, File.GetUnixFileMode(other));
    }

    [Fact]
    public void Report()
    {
        if (!OperatingSystem.IsMacOS()) return;
        string report = Path.Combine(root, "report.json"), other = Path.Combine(root, "other");
        File.WriteAllText(other, "original");
        File.CreateSymbolicLink(report, other);
        var cl = CommandLine.Parse(["--sweep", root, "--json", report]);
        Assert.NotEqual(0, Sweep.Execute(cl));
        Assert.Equal("original", File.ReadAllText(other));
        Assert.NotNull(new FileInfo(report).LinkTarget);
        File.Delete(report);
        Assert.Equal(0, Sweep.Execute(cl));
        File.WriteAllText(report, "previous");
        Assert.Equal(0, Sweep.Execute(cl));
        Assert.Contains("\"results\"", File.ReadAllText(report));
        Assert.Equal((UnixFileMode)384, File.GetUnixFileMode(report));
    }

    [Fact]
    public void CacheTrust()
    {
        if (!OperatingSystem.IsMacOS()) return;
        string dir = Path.Combine(root, "cache");
        CompileCache cache = new(dir);
        byte[] assembly = File.ReadAllBytes(typeof(BoundaryTests).Assembly.Location);
        cache.Put(Key, assembly, "C", [], e => Assert.Fail(e));
        Assert.NotNull(cache.TryGet(Key));
        string link = Path.Combine(root, "link");
        Directory.CreateSymbolicLink(link, dir);
        Assert.Null(new CompileCache(link).TryGet(Key));
        string nested = Path.Combine(link, "child");
        string? refused = null;
        new CompileCache(nested).Put(Key, assembly, "C", [], e => refused = e);
        Assert.NotNull(refused);
        Assert.False(Directory.Exists(nested));
        Assert.Equal((UnixFileMode)448, File.GetUnixFileMode(dir));
        Assert.Equal((UnixFileMode)384, File.GetUnixFileMode(Path.Combine(dir, Key + ".dll")));
        File.SetUnixFileMode(dir, (UnixFileMode)511);
        Assert.Null(cache.TryGet(Key));
        string? error = null;
        cache.Put(Key, assembly, "C", [], e => error = e);
        Assert.NotNull(error);
        cache.Remove(Key);
        Assert.True(File.Exists(Path.Combine(dir, Key + ".dll")));
    }

    [Fact]
    public void PruneNames()
    {
        string[] names = ["other.json", "other.dll", "unrelated.tmp", Key + ".other.tmp", new string('z', 64) + ".dll"];
        foreach (string name in names)
        {
            string path = Path.Combine(root, name);
            File.WriteAllText(path, "keep");
            File.SetLastWriteTimeUtc(path, DateTime.UtcNow.AddDays(-40));
        }
        string temp = Path.Combine(root, $"{Key}.{Guid.NewGuid():N}.tmp");
        File.WriteAllText(temp, "temporary");
        File.SetLastWriteTimeUtc(temp, DateTime.UtcNow.AddHours(-2));
        new CompileCache(root).Prune();
        Assert.False(File.Exists(temp));
        Assert.All(names, name => Assert.True(File.Exists(Path.Combine(root, name))));
    }

    [System.Runtime.InteropServices.DllImport("libc")]
    private static extern int waitpid(int pid, out int status, int options);

    [Fact]
    public void Descriptors()
    {
        int[] pair = new int[2];
        Assert.Equal(0, UnitTests.socketpair(1, 1, 0, pair));
        try
        {
            const string test = "/bin/test";
            int pid = SandboxLaunch.Spawn(test, [test, "-e", $"/dev/fd/{pair[0]}", "-a", "!", "-e", $"/dev/fd/{pair[1]}"],
                [], pair[0], replace: false);
            Assert.Equal(pid, waitpid(pid, out int status, 0));
            Assert.Equal(0, status);
        }
        finally { foreach (int socket in pair) RunnerProcess.close(socket); }
        if (Sandbox.IsConfined()) return;

        var (dir, script) = Harness.WriteScript("Inputs.cs", """
            using System.Runtime.InteropServices;
            public class Inputs {
                [DllImport("libc")] static extern int fcntl(int fd, int cmd);
                public void ScriptMain(Skua.Core.Interfaces.IScriptInterface bot) {
                    bot.Log("inputs " + fcntl(203, 1) + " " + System.Console.OpenStandardInput().ReadByte());
                }
            }
            """);
        using FakeHost.FakeHost host = new(new FakeHost.FakeWorld());
        int fd = host.InheritedFd();
        using var process = RunnerProcess.Start([Harness.Dotnet, Harness.RunnerDll, script, "--scripts-root", dir,
            "--data-dir", root, "--fd", "3"], Harness.InheritedEnvironment(), null, fd, extraInput: true);
        RunnerProcess.close(fd);
        Assert.True(process.WaitForExit(TimeSpan.FromSeconds(60)));
        Assert.True(process.ExitCode == 0, process.Stderr);
        Assert.Contains("inputs -1 -1", host.LogLines("info"));
    }

    [Fact]
    public void Backlog()
    {
        int[] pair = new int[2];
        Assert.Equal(0, UnitTests.socketpair(1, 1, 0, pair));
        using Socket peer = new(new SafeSocketHandle((IntPtr)pair[1], true));
        using NetworkStream stream = new(peer);
        stream.Write("{\"t\":\"hello\",\"protocol\":1,\"server\":\"test\",\"role\":\"script\",\"caps\":[\"read\"],\"tab\":1}\n"u8);
        using var host = HostConnection.Connect(new HostEndpoint.InheritedFd(pair[0]), "test/1", TimeSpan.FromSeconds(5));
        using ManualResetEventSlim blocked = new(), stop = new(), release = new();
        host.EventReceived += _ => { blocked.Set(); release.Wait(TimeSpan.FromSeconds(20)); };
        host.OnStop(_ => stop.Set());
        try
        {
            stream.Write("{\"t\":\"event\"}\n"u8);
            Assert.True(blocked.Wait(5000));
            byte[] frame = Encoding.UTF8.GetBytes("{\"t\":\"event\",\"data\":\"" + new string('x', 1024 * 1024) + "\"}\n");
            for (int i = 0; i < 36; i++) stream.Write(frame);
            stream.Write("{\"t\":\"stop\"}\n"u8);
            Assert.True(stop.Wait(5000));
            Assert.InRange(host.DroppedEvents, 1, 35);
        }
        finally { release.Set(); }
    }

    [Fact]
    public void Storage()
    {
        string Data(string file) => CommandLine.Parse([file, "--scripts-root", root, "--fd", "3"]).DataDir;
        Assert.NotEqual(Data("one.cs"), Data("two.cs"));
        Assert.Equal(Data("one.cs"), Data("./one.cs"));
        ScriptRuntime runtime = new(new RuntimeSettings { ScriptPath = "one.cs", ScriptsRoot = root, DataDir = root, OptionsDir = root }, null);
        Runtime.Parts.ConfigPart config = new(runtime, () => false);
        File.WriteAllText(config.OptionsFile, new string('a', 65537));
        config.Load();
        File.WriteAllText(config.OptionsFile, new string('\n', 1024 * 1024 + 1));
        config.Load();
        Assert.Equal(2, runtime.History("warn").Count);
        runtime.RequestStop("finished");
        Assert.False(runtime.TryStart(new Thread(() => { })));
    }

    [Fact]
    public void Diagnostics()
    {
        string script = Path.Combine(root, "check.cs");
        File.WriteAllText(script, string.Concat(Enumerable.Repeat("//cs_include Missing\u001b.cs\n", 55)) +
            "public class C { public string Text = \"%xt%line\\nsecond\\u001b\"; }");
        foreach (string mode in new[] { "--check", "--compile-only", "--inspect" })
        {
            var result = Harness.Run([script, "--scripts-root", root, mode, "--cache-dir", Path.Combine(root, "cache")], TimeSpan.FromSeconds(30));
            Assert.True(result.ExitCode == 0, result.Stderr);
            Assert.DoesNotContain('\u001b', result.Stderr + result.Stdout);
            if (mode == "--inspect") Assert.Contains(@"%xt%line\u000asecond\u001b", result.Stdout);
            else Assert.Contains("5 diagnostics omitted", result.Stderr);
        }
        Assert.Equal("\"a;'=x\"", IndexCommand.Cell("a;=x"));
    }

    [Fact]
    public void Binding()
    {
        string file = Path.Combine(root, "script.cs");
        CompileResult Compile(string code)
        {
            File.WriteAllText(file, code);
            return new ScriptCompiler().Compile(new IncludeResolver(root).Resolve(file), emit: false);
        }
        var method = Compile("class C { void nameof(object o) {} void M() => nameof(System.AppDomain.CurrentDomain); }");
        Assert.True(method.Success);
        Assert.Contains(Inspector.Inspect(method), f => f.Risk && f.What.Contains("CurrentDomain"));
        var mapped = Compile($"class C {{ void M() {{\n#line 900000 \"{file}\"\nM(1); }} }}");
        Assert.Equal(900000, Assert.Single(mapped.Errors).Line);
        Assert.NotNull(CompileReason.Find(mapped));
    }

    [Fact]
    public void Inputs()
    {
        string file = Path.Combine(root, "script.cs");
        File.WriteAllText(file, string.Concat(Enumerable.Repeat("//cs_include script.cs\n", 8193)));
        Assert.Throws<InputLimitException>(() => new IncludeResolver(root).Resolve(file));
        using (var f = File.OpenWrite(file)) f.SetLength(IncludeResolver.MaxSource + 1);
        Assert.Throws<InputLimitException>(() => new IncludeResolver(root).Resolve(file));
        Assert.Throws<IOException>(() => IndexCommand.Build(root, Index.RefTables.Empty, null));
        File.WriteAllText(file, "public class C { public void ScriptMain(Skua.Core.Interfaces.IScriptInterface bot) {" +
            "const string name = \"" + new string('r', 8192) + "\"; bot.Drops.Add(" +
            string.Join(",", Enumerable.Repeat("name", 600)) + "); } }");
        var facts = IndexCommand.Build(root, Index.RefTables.Empty, null);
        Assert.True(Assert.Single(facts.Scripts).Unknown > 0);
    }

    [Fact]
    public void Rewards()
    {
        var quest = Newtonsoft.Json.JsonConvert.DeserializeObject<Skua.Core.Models.Quests.Quest>("""
            {"reward":[null,{"ItemID":1}],"oRewards":[{"ItemID":1,"sName":"First"},{"ItemID":1,"sName":"Other"}],
             "oItems":[{"ItemID":2},{"ItemID":2}],"turnin":[{"ItemID":2,"iQty":7}]}
            """)!;
        Assert.Equal("First", Assert.Single(quest.SimpleRewards).Name);
        Assert.Equal(7, quest.Requirements[0].Quantity);
        Assert.Equal(0, quest.Requirements[1].Quantity);
    }

    [Fact]
    public void Retention()
    {
        ScriptRuntime runtime = new(new RuntimeSettings { ScriptPath = "test.cs", ScriptsRoot = root, DataDir = root, EchoLogs = false }, null);
        for (int i = 0; i < 160; i++) runtime.Log(i % 2 == 0 ? "info" : "script", new string('x', 20000));
        var lines = runtime.History("info").Concat(runtime.History("script")).ToList();
        Assert.NotEmpty(lines);
        Assert.True(lines.Sum(l => l.Length) <= 2 * 1024 * 1024);
        Assert.All(lines, line => Assert.True(line.Length <= 16384));
        var bot = new SkuaBot(runtime, "");
        for (int i = 0; i < 200; i++) bot.ShopsImpl.Remember(new(i, "shop", []), 65536);
        Assert.Equal(64, bot.Shops.LoadedCache.Count);
        Assert.Equal(199, bot.Shops.LoadedCache.Last().ID);
        var counters = new CounterAttackTracker();
        for (int i = 0; i < 300; i++)
            counters.OnCombatPacket(new Newtonsoft.Json.Linq.JObject { ["id"] = i, ["nam"] = "counter" });
        for (int i = 0; i < 256; i++)
            counters.OnCombatPacket(new Newtonsoft.Json.Linq.JObject { ["id"] = i, ["cmd"] = "remove", ["nam"] = "counter" });
        Assert.False(counters.IsActive);
    }

    [Fact]
    public void FrameLimit()
    {
        int[] pair = new int[2];
        Assert.Equal(0, UnitTests.socketpair(1, 1, 0, pair));
        using Socket peer = new(new SafeSocketHandle((IntPtr)pair[1], true));
        using NetworkStream stream = new(peer);
        stream.Write("{\"t\":\"hello\",\"protocol\":1,\"server\":\"test\",\"role\":\"script\",\"caps\":[\"read\"],\"tab\":1}\n"u8);
        using var host = HostConnection.Connect(new HostEndpoint.InheritedFd(pair[0]), "test/1", TimeSpan.FromSeconds(5));
        using ManualResetEventSlim disconnected = new();
        host.OnDisconnected(_ => disconnected.Set());
        byte[] frame = new byte[HostConnection.MaxInboundFrameBytes];
        Array.Fill(frame, (byte)' ');
        "{\"t\":\"event\"}"u8.CopyTo(frame);
        stream.Write(frame);
        stream.Write(" \n"u8);
        Assert.True(disconnected.Wait(5000));
    }
}

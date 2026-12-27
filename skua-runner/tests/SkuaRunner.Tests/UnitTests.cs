using System.Net;
using SkuaRunner.Cli;
using SkuaRunner.Compile;
using SkuaRunner.Protocol;
using SkuaRunner.Runtime;
using Xunit.Abstractions;

namespace SkuaRunner.Tests;

public sealed class UnitTests
{
    private readonly ITestOutputHelper _output;

    public UnitTests(ITestOutputHelper output)
    {
        _output = output;
    }

    [Fact]
    public void Socket_option_takes_the_token_next_to_it_unless_given()
    {
        CommandLine cl = CommandLine.Parse(new[] { "a.cs", "--scripts-root", ".", "--socket", "/tmp/bq/control.sock" });
        Assert.Equal(new HostEndpoint.SocketPath("/tmp/bq/control.sock", "/tmp/bq/token"), cl.Host);

        cl = CommandLine.Parse(new[] { "a.cs", "--scripts-root", ".", "--socket", "/tmp/bq/control.sock", "--token", "/tmp/elsewhere" });
        Assert.Equal(new HostEndpoint.SocketPath("/tmp/bq/control.sock", "/tmp/elsewhere"), cl.Host);
    }

    [Theory]
    [InlineData("3", 3)]
    [InlineData("17", 17)]
    public void Fd_option_takes_an_inherited_descriptor(string text, int fd)
    {
        CommandLine cl = CommandLine.Parse(new[] { "a.cs", "--scripts-root", ".", "--fd", text });
        Assert.Equal(new HostEndpoint.InheritedFd(fd), cl.Host);
    }

    [Theory]
    [InlineData("0")]
    [InlineData("2")]
    [InlineData("-3")]
    [InlineData("three")]
    public void Standard_streams_and_junk_are_not_descriptors(string text)
    {
        Assert.Throws<UsageException>(() => CommandLine.Parse(new[] { "a.cs", "--scripts-root", ".", "--fd", text }));
    }

    [Theory]
    [InlineData("--host", "127.0.0.1:5000")]
    [InlineData("--token", "/tmp/token")]
    public void Removed_and_orphan_options_are_usage_errors(string option, string value)
    {
        Assert.Throws<UsageException>(() => CommandLine.Parse(new[] { "a.cs", "--scripts-root", ".", option, value }));
    }

    [Fact]
    public void Unix_socket_addresses_from_runtime_telemetry_are_read()
    {
        byte[] path = System.Text.Encoding.UTF8.GetBytes("/tmp/bq/control.sock");
        string text = "Unix:106:{" + string.Join(",", path.Concat(new byte[] { 0, 0, 0 })) + "}";
        Assert.Equal("/tmp/bq/control.sock", NetworkGuard.ParseUnixPath(text));
        Assert.Null(NetworkGuard.ParseUnixPath("Unix:2:{}"));
    }

    /// <summary>
    /// Section 1.2: a helper BeastQuest launches gets one end of a socketpair as a descriptor, and no token.
    /// The test plays BeastQuest on the other end in-process.
    /// </summary>
    [Fact]
    public void Inherited_descriptor_connects_without_a_token()
    {
        int[] pair = new int[2];
        Assert.Equal(0, socketpair(1 /* AF_UNIX */, 1 /* SOCK_STREAM */, 0, pair));
        using System.Net.Sockets.Socket server = new(new System.Net.Sockets.SafeSocketHandle((IntPtr)pair[1], ownsHandle: true));
        System.Text.Json.Nodes.JsonObject? clientHello = null;
        Thread serve = new(() =>
        {
            using System.Net.Sockets.NetworkStream stream = new(server, ownsSocket: false);
            using StreamReader reader = new(stream);
            clientHello = System.Text.Json.Nodes.JsonNode.Parse(reader.ReadLine()!) as System.Text.Json.Nodes.JsonObject;
            byte[] hello = System.Text.Encoding.UTF8.GetBytes("""{"t":"hello","protocol":1,"server":"test","role":"script","caps":["read"],"tab":4,"limits":{"max_in_flight":2}}""" + "\n");
            stream.Write(hello);
            string? req = reader.ReadLine();
            long id = System.Text.Json.Nodes.JsonNode.Parse(req!)!["id"]!.GetValue<long>();
            stream.Write(System.Text.Encoding.UTF8.GetBytes($$$"""{"t":"res","id":{{{id}}},"ok":true,"value":{"pong":1}}""" + "\n"));
        }) { IsBackground = true };
        serve.Start();
        Assert.Equal(0, fcntl(pair[0], 1 /* F_GETFD */) & 1);

        using SkuaRunner.Protocol.HostConnection connection = SkuaRunner.Protocol.HostConnection.Connect(new HostEndpoint.InheritedFd(pair[0]), "test/1", TimeSpan.FromSeconds(5));
        // Adopting the descriptor marks it close-on-exec, so a program the script starts cannot inherit it.
        Assert.Equal(1, fcntl(pair[0], 1 /* F_GETFD */) & 1);
        System.Text.Json.Nodes.JsonNode? value = connection.Request("commands", null, TimeSpan.FromSeconds(5));

        Assert.True(serve.Join(TimeSpan.FromSeconds(5)));
        Assert.NotNull(clientHello);
        Assert.Equal("script", clientHello!["role"]!.GetValue<string>());
        Assert.Null(clientHello["token"]);
        Assert.Equal(4L, connection.Tab);
        Assert.Contains("read", connection.Caps);
        Assert.Equal(1, value!["pong"]!.GetValue<int>());
    }

    [System.Runtime.InteropServices.DllImport("libc", SetLastError = true)]
    internal static extern int socketpair(int domain, int type, int protocol, int[] sv);

    /// <summary>Plays BeastQuest for one hello on <paramref name="fd"/>, then closes the connection at once.</summary>
    internal static void ServeHelloThenClose(int fd)
    {
        using System.Net.Sockets.Socket server = new(new System.Net.Sockets.SafeSocketHandle((IntPtr)fd, ownsHandle: true));
        using System.Net.Sockets.NetworkStream stream = new(server, ownsSocket: false);
        using StreamReader reader = new(stream);
        reader.ReadLine();
        stream.Write(System.Text.Encoding.UTF8.GetBytes("""{"t":"hello","protocol":1,"server":"test","role":"script","caps":["read","script"],"tab":1}""" + "\n"));
        server.Shutdown(System.Net.Sockets.SocketShutdown.Both);
    }

    /// <summary>A real (small) assembly: the cache rejects bytes that are not one.</summary>
    private static readonly byte[] SmallAssembly = File.ReadAllBytes(typeof(SkuaRunner.FakeHost.FakeWorld).Assembly.Location);

    /// <summary>Review: a cached dll was loaded without a check. One that does not match its recorded hash is dropped.</summary>
    [Fact]
    public void Compile_cache_drops_an_entry_whose_dll_was_changed()
    {
        CompileCache cache = new(Harness.NewDataDir());
        string key = new string('a', 64);
        cache.Put(key, SmallAssembly, "Cached", Array.Empty<string>(), e => Assert.Fail(e));
        Assert.NotNull(cache.TryGet(key));
        byte[] changed = (byte[])SmallAssembly.Clone();
        changed[^1] ^= 0xFF;
        File.WriteAllBytes(Path.Combine(cache.Folder, key + ".dll"), changed);

        Assert.Null(cache.TryGet(key));
        Assert.False(File.Exists(Path.Combine(cache.Folder, key + ".dll")));
    }

    /// <summary>Review: //cs_ref lines were blanked from the source and never hashed, so a changed reference reused a stale compile.</summary>
    [Fact]
    public void Compile_cache_key_covers_referenced_assemblies()
    {
        string root = Path.Combine(Path.GetTempPath(), "skua-runner-tests", "ref-" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(root);
        string lib = Path.Combine(root, "Lib.dll");
        File.Copy(typeof(Newtonsoft.Json.JsonConvert).Assembly.Location, lib);
        string script = Path.Combine(root, "Main.cs");
        File.WriteAllText(script, "//cs_ref Lib.dll\npublic class Main { }\n");
        string before = CompileCache.Key(new IncludeResolver(root).Resolve(script));

        File.AppendAllText(lib, "x");

        Assert.NotEqual(before, CompileCache.Key(new IncludeResolver(root).Resolve(script)));
    }

    /// <summary>Review: the cache was never pruned. It keeps the newest 100 entries and nothing older than 30 days.</summary>
    [Fact]
    public void Compile_cache_is_pruned()
    {
        CompileCache cache = new(Harness.NewDataDir());
        for (int i = 0; i < CompileCache.MaxEntries + 5; i++)
            cache.Put($"{i:x64}", SmallAssembly, "C", Array.Empty<string>(), e => Assert.Fail(e));
        string old = $"{999:x64}";
        cache.Put(old, SmallAssembly, "C", Array.Empty<string>(), e => Assert.Fail(e));
        File.SetLastWriteTimeUtc(Path.Combine(cache.Folder, old + ".json"), DateTime.UtcNow - TimeSpan.FromDays(31));
        cache.Prune();

        Assert.True(Directory.GetFiles(cache.Folder, "*.json").Length <= CompileCache.MaxEntries);
        Assert.Null(cache.TryGet(old));
        Assert.Equal(Directory.GetFiles(cache.Folder, "*.json").Length, Directory.GetFiles(cache.Folder, "*.dll").Length);
    }

    /// <summary>
    /// Review: a quote or backslash in a folder name made the runner throw instead of writing the profile.
    /// Such paths are escaped, and sandbox-exec accepts the result.
    /// </summary>
    [Fact]
    public void Sandbox_profile_escapes_quotes_and_backslashes_and_sandbox_exec_accepts_it()
    {
        Assert.Equal("\"a\\\"b\\\\c\"", Sandbox.Quote("a\"b\\c"));
        Assert.Throws<SandboxException>(() => Sandbox.Quote("a\nb"));
        if (!OperatingSystem.IsMacOS())
            return;
        string odd = Path.Combine(Path.GetTempPath(), "skua-runner-tests", "odd \"quote\" \\ dir " + Guid.NewGuid().ToString("N")[..6]);
        Directory.CreateDirectory(odd);
        string profile = Sandbox.Profile(new SandboxPlan { DataDir = odd, CacheDir = odd, ScriptsRoot = odd }, "/usr/bin/true", Sandbox.RealPath(odd));
        System.Diagnostics.Process check = System.Diagnostics.Process.Start(new System.Diagnostics.ProcessStartInfo("/usr/bin/sandbox-exec")
        {
            ArgumentList = { "-p", profile, "/usr/bin/true" },
            RedirectStandardError = true,
        })!;
        string error = check.StandardError.ReadToEnd();
        Assert.True(check.WaitForExit(10_000));
        Assert.True(check.ExitCode == 0, $"sandbox-exec exit {check.ExitCode}: {error}\n{profile}");
    }

    [System.Runtime.InteropServices.DllImport("libc", SetLastError = true)]
    private static extern int fcntl(int fd, int cmd);

    [Fact]
    public void Compile_cache_keys_on_every_source_and_round_trips()
    {
        (string root, string path) = Harness.WriteScript("Cached.cs", """
            //cs_include Lib.cs
            public class Cached { public void ScriptMain(Skua.Core.Interfaces.IScriptInterface bot) => Lib.Go(); }
            """);
        string lib = Path.Combine(root, "Lib.cs");
        File.WriteAllText(lib, "public static class Lib { public static void Go() {} }");
        ResolvedScript first = new IncludeResolver(root).Resolve(path);
        string key = CompileCache.Key(first);
        Assert.Equal(key, CompileCache.Key(new IncludeResolver(root).Resolve(path)));

        File.WriteAllText(lib, "public static class Lib { public static void Go() { } }");
        Assert.NotEqual(key, CompileCache.Key(new IncludeResolver(root).Resolve(path)));

        CompileCache cache = new(Harness.NewDataDir());
        Assert.Null(cache.TryGet(key));
        cache.Put(key, SmallAssembly, "Cached", new[] { "w1" }, e => Assert.Fail(e));
        CachedScript? hit = cache.TryGet(key);
        Assert.NotNull(hit);
        Assert.Equal(SmallAssembly, hit!.Assembly);
        Assert.Equal("Cached", hit.MainType);
        Assert.Equal(new[] { "w1" }, hit.Warnings);
    }

    [Theory]
    [InlineData("InterNetwork:16:{203,63,127,0,0,1,0,0,0,0,0,0,0,0}", "127.0.0.1:52031")]
    [InlineData("InterNetwork:16:{0,80,192,0,2,1,0,0,0,0,0,0,0,0}", "192.0.2.1:80")]
    [InlineData("InterNetworkV6:28:{0,80,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,1,0,0,0,0}", "[::1]:80")]
    public void Socket_addresses_from_runtime_telemetry_are_read(string text, string expected)
    {
        Assert.Equal(IPEndPoint.Parse(expected), NetworkGuard.ParseSocketAddress(text));
    }

    [Fact]
    public void Includes_resolve_like_Skua_and_missing_ones_are_warnings()
    {
        (string root, string path) = Harness.WriteScript("Main.cs", """
            //cs_include Scripts/Lib/A.cs
            //cs_include Lib/B.cs
            //cs_include Lib/Missing.cs
            public class Main { public void ScriptMain(Skua.Core.Interfaces.IScriptInterface bot) { A.X(); B.Y(); } }
            """);
        Directory.CreateDirectory(Path.Combine(root, "Lib"));
        File.WriteAllText(Path.Combine(root, "Lib", "A.cs"), "//cs_include Lib/B.cs\npublic static class A { public static void X() {} }");
        File.WriteAllText(Path.Combine(root, "Lib", "B.cs"), "public static class B { public static void Y() {} }");

        ResolvedScript resolved = new IncludeResolver(root).Resolve(path);
        CompileResult result = new ScriptCompiler().Compile(resolved, emit: false);

        Assert.Equal(2, resolved.Includes.Count);
        Assert.Single(resolved.Missing);
        Assert.True(result.Success, string.Join("\n", result.Errors));
        Assert.Contains(result.Diagnostics, d => d.Id == "SKUA001" && d.Line == 3);
    }

    /// <summary>
    /// The include rule matches BeastQuest's approval (bot/src/script_library/skua.rs include_rel): a leading
    /// "Scripts/" in any case is removed, and nothing outside the scripts root is ever read.
    /// </summary>
    [Theory]
    [InlineData("Scripts/Farm/X.cs", "Farm/X.cs")]
    [InlineData("scripts/Farm/X.cs", "Farm/X.cs")]
    [InlineData("Scripts\\Farm\\X.cs", "Farm/X.cs")]
    [InlineData("Farm/./X.cs", "Farm/X.cs")]
    [InlineData("Farm//X.cs", "Farm/X.cs")]
    [InlineData("Seasonal/AkibaNewYear/YokaiHunt.cs", "Seasonal/AkibaNewYear/YokaiHunt.cs")]
    [InlineData("../Out.cs", null)]
    [InlineData("Scripts/../Out.cs", null)]
    [InlineData("/etc/passwd", null)]
    [InlineData("C:/Users/x.cs", null)]
    [InlineData("Scripts/", null)]
    public void Include_paths_follow_BeastQuests_approval_rule(string written, string? expected)
    {
        Assert.Equal(expected, IncludeResolver.RelativeUnderRoot(written));
    }

    [Fact]
    public void Includes_outside_the_scripts_root_are_refused_and_never_read()
    {
        string outside = Path.Combine(Path.GetTempPath(), "skua-runner-tests", "outside-" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(outside);
        File.WriteAllText(Path.Combine(outside, "Evil.cs"), "public static class Evil { }");
        (string root, string path) = Harness.WriteScript("Main.cs", $$"""
            //cs_include ../{{Path.GetFileName(outside)}}/Evil.cs
            //cs_include {{Path.Combine(outside, "Evil.cs")}}
            //cs_include Linked/Evil.cs
            public class Main { public void ScriptMain(Skua.Core.Interfaces.IScriptInterface bot) { } }
            """);
        Directory.CreateSymbolicLink(Path.Combine(root, "Linked"), outside);

        ResolvedScript resolved = new IncludeResolver(root).Resolve(path);
        CompileResult result = new ScriptCompiler().Compile(resolved, emit: false);

        Assert.Empty(resolved.Includes);
        Assert.Equal(3, resolved.Missing.Count);
        Assert.All(resolved.Missing, m => Assert.True(m.Refused, m.Directive));
        Assert.Equal(3, result.Diagnostics.Count(d => d.Id == "SKUA002"));
    }

    [Fact]
    public void Includes_that_are_not_cs_files_are_refused_and_never_read()
    {
        (string root, string path) = Harness.WriteScript("Main.cs", """
            //cs_include notes.txt
            //cs_include Helper.cs.bak
            public class Main { public void ScriptMain(Skua.Core.Interfaces.IScriptInterface bot) { } }
            """);
        File.WriteAllText(Path.Combine(root, "notes.txt"), "public static class Notes { }");
        File.WriteAllText(Path.Combine(root, "Helper.cs.bak"), "public static class Helper { }");

        ResolvedScript resolved = new IncludeResolver(root).Resolve(path);
        CompileResult result = new ScriptCompiler().Compile(resolved, emit: false);

        Assert.Empty(resolved.Includes);
        Assert.Equal(2, resolved.Missing.Count);
        Assert.Equal(2, result.Diagnostics.Count(d => d.Id == "SKUA002" && d.Message.Contains("only .cs files")));
    }

    [Fact]
    public void Compile_only_needs_a_cache_dir()
    {
        Assert.Throws<UsageException>(() => CommandLine.Parse(new[] { "a.cs", "--scripts-root", ".", "--compile-only" }));
        CommandLine cl = CommandLine.Parse(new[] { "a.cs", "--scripts-root", ".", "--compile-only", "--cache-dir", "/tmp/c" });
        Assert.Equal("/tmp/c", cl.CacheDir);
        Assert.Null(CommandLine.Parse(new[] { "a.cs", "--scripts-root", ".", "--fd", "3" }).CacheDir);
    }

    [Fact]
    public void Inspect_flags_web_and_process_use_in_CoreBots()
    {
        Harness.RequireScripts();
        ResolvedScript resolved = new IncludeResolver(Harness.ScriptsRoot).Resolve(Path.Combine(Harness.ScriptsRoot, "Other", "Weapons", "BurningBlade.cs"));
        CompileResult compiled = new ScriptCompiler().Compile(resolved, emit: false);

        List<Finding> findings = Inspector.Inspect(compiled);

        Assert.Contains(findings, f => f.Risk && f.Kind == "network" && f.What == "new HttpClient");
        Assert.Contains(findings, f => f.Risk && f.Kind == "process" && f.What == "Process.Start");
        Assert.Contains(findings, f => f.Kind == "packet-send" || f.Kind == "packet");
    }

    [Fact]
    public void Coverage_table_lists_every_member_once_per_part_and_names_missing_ones()
    {
        CoverageRow[] rows = CoverageTable.Rows;
        _output.WriteLine($"{rows.Length} rows: " + string.Join(", ", rows.GroupBy(r => r.Status).Select(g => $"{g.Key} {g.Count()}")));
        Assert.True(rows.Length > 400);
        Assert.Equal(rows.Length, rows.Select(r => (r.Root, r.Interface, r.Member)).Distinct().Count());
        Assert.Contains(rows, r => r.Member.StartsWith("RestartScriptAsync", StringComparison.Ordinal) && r.Status == CoverageStatus.Missing);
        Assert.Contains(rows, r => r.Interface == "IScriptPlayer" && r.Member == "Cell" && r.Status == CoverageStatus.Implemented);
    }
}

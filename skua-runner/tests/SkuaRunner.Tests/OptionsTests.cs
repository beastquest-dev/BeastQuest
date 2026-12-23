using System.Text.Json;
using Skua.Core.Interfaces;
using Skua.Core.Options;
using SkuaRunner.Cli;
using SkuaRunner.FakeHost;
using SkuaRunner.Protocol;
using SkuaRunner.Runtime;
using SkuaRunner.Runtime.Parts;

namespace SkuaRunner.Tests;

public sealed class OptionsTests
{
    private enum Choice { All, Gold_only }

    private sealed class Fixture
    {
        public string OptionsStorage = "Farm";
        public bool DontPreconfigure = true;
        public string[] MultiOptions = ["Route"];
        public List<IOption> Route = [new Option<Choice>("mode", "Mode", "", Choice.All)];
        public List<IOption> Options = [
            new Option<bool>("flag", "Buy", "", false),
            new Option<int>("qty", "Count", "Target quantity", 1),
            new Option<string>("map", "Map", "", "home"),
            new Option<string>(" ", "Explanation A", "", "a"),
            new Option<string>(" ", "Explanation B", "", "b"),
        ];
    }

    private static RuntimeSettings Settings() => new()
    {
        ScriptPath = "Farm.cs", ScriptsRoot = Harness.NewDataDir(), DataDir = Harness.NewDataDir(),
        OptionsDir = Harness.NewDataDir(), EchoLogs = false,
    };

    [Fact]
    public void Options_without_control_round_trip_through_the_run_config()
    {
        RuntimeSettings settings = Settings();
        string[] args = ["--options", "Farm.cs", "--scripts-root", settings.ScriptsRoot, "--data-dir", settings.DataDir,
            "--options-dir", settings.OptionsDir!];
        CommandLine cl = CommandLine.Parse(args);
        Assert.Null(cl.Host);
        Assert.Equal(Mode.Options, cl.Mode);
        Assert.Throws<UsageException>(() => CommandLine.Parse([.. args, "--fd", "3"]));
        ScriptRuntime runtime = new(settings, null);
        ConfigPart config = new(runtime, () => throw new Exception("Unexpected prompt"));
        Fixture script = new();
        using JsonDocument form = JsonDocument.Parse(OptionsCommand.Describe(config, script, null));
        Assert.Equal("Farm", form.RootElement.GetProperty("storage").GetString());
        Assert.False(form.RootElement.GetProperty("preconfigure").GetBoolean());
        Assert.False(form.RootElement.GetProperty("saved").GetBoolean());
        Assert.Equal(4, form.RootElement.GetProperty("options").GetArrayLength());
        Assert.False(File.Exists(config.OptionsFile));
        const string edits = """{"Options:flag":true,"Options:qty":25,"Options:map":"a=b:c","Route:mode":"Gold_only"}""";
        using JsonDocument savedForm = JsonDocument.Parse(
            OptionsCommand.Describe(new ConfigPart(runtime, () => false), script, edits));
        Assert.True(savedForm.RootElement.GetProperty("saved").GetBoolean());
        ConfigPart run = new(runtime, () => throw new Exception("Unexpected prompt"));
        run.LoadFromScript(script);
        run.Configure();
        Assert.True(run.Get<bool>("flag"));
        Assert.Equal(25, run.Get<int>("qty"));
        Assert.Equal("a=b:c", run.Get<string>("map"));
        Assert.Equal(Choice.Gold_only, run.Get<Choice>("Route", "mode"));
        string original = File.ReadAllText(run.OptionsFile);
        foreach (string bad in new[] { """{"Options:qty":"2.5"}""", """{"Options:flag":"maybe"}""",
            """{"Options:map":"bad\nline"}""", """{"Route:mode":"123"}""", """{"unknown":true}""" })
        {
            Assert.Throws<ArgumentException>(() => OptionsCommand.Describe(new ConfigPart(runtime, () => false), script, bad));
            Assert.Equal(original, File.ReadAllText(run.OptionsFile));
        }
    }

    [Fact]
    public void Options_profile_denies_writes_except_on_save_and_rejects_overlap()
    {
        var box = Box.Create();
        SandboxPlan plan = new()
        {
            DataDir = box.Data, ScriptsRoot = box.Root, CacheDir = box.Cache,
            OptionsDir = box.Outside,
        };
        string Mount(bool save) => Sandbox.Profile(plan with { WriteOptions = save }, LaunchTests.RealDotnet(), box.Tmp);
        Assert.Contains($"(deny file-write* (subpath \"{box.Outside}\"))", Mount(false));
        Assert.Contains($"(allow file-write* (subpath \"{box.Outside}\"))", Mount(true));
        Assert.Throws<SandboxException>(() => Sandbox.CheckFolders(plan with { OptionsDir = box.Cache }, []));
        Assert.Throws<SandboxException>(() => Sandbox.CheckFolders(plan with { OptionsDir = box.Root }, []));
    }

    [Theory]
    [InlineData("yes")]
    [InlineData("no")]
    public void Configure_asks_once_and_No_stops_cleanly(string answer)
    {
        using FakeHost.FakeHost host = new(new FakeWorld()) { MessageBoxAnswer = (_, _) => answer };
        using HostConnection connection = HostConnection.Connect(new HostEndpoint.InheritedFd(host.InheritedFd()),
            "test/1", TimeSpan.FromSeconds(5));
        ScriptRuntime runtime = new(Settings(), connection);
        SkuaBot bot = new(runtime, "");
        bot.ConfigImpl.LoadFromScript(new Fixture());
        if (answer == "yes")
        {
            bot.ConfigImpl.Configure();
            bot.ConfigImpl.Configure();
            Assert.True(File.Exists(bot.ConfigImpl.OptionsFile));
            Assert.False(runtime.StopRequested);
        }
        else
        {
            Assert.Throws<OperationCanceledException>(() => bot.ConfigImpl.Configure());
            Assert.True(runtime.StopRequested);
            Assert.Contains("default options", runtime.StopReason);
            Assert.False(File.Exists(bot.ConfigImpl.OptionsFile));
        }
        var question = Assert.Single(host.MessageBoxes);
        Assert.Equal("yes_no", question.Item2);
        Assert.Contains("Run it with the defaults?", question.Item1);
    }

    [Fact]
    public void Yes_uses_defaults_and_keeps_options_saved_while_the_question_was_open()
    {
        RuntimeSettings settings = Settings();
        Fixture script = new();
        using FakeHost.FakeHost host = new(new FakeWorld())
        {
            MessageBoxAnswer = (_, _) =>
            {
                OptionsCommand.Describe(new ConfigPart(new(settings, null), () => false), script, """{"Options:qty":25}""");
                return "yes";
            },
        };
        using HostConnection connection = HostConnection.Connect(new HostEndpoint.InheritedFd(host.InheritedFd()),
            "test/1", TimeSpan.FromSeconds(5));
        ScriptRuntime runtime = new(settings, connection);
        SkuaBot bot = new(runtime, "");
        bot.ConfigImpl.LoadFromScript(script);
        bot.ConfigImpl.Configure();
        Assert.Equal(1, bot.ConfigImpl.Get<int>("qty"));
        Assert.Contains("Options:qty=25", File.ReadAllText(bot.ConfigImpl.OptionsFile));
        // A second Configure in the same run keeps the defaults it was told Yes to.
        bot.ConfigImpl.Configure();
        Assert.Equal(1, bot.ConfigImpl.Get<int>("qty"));
    }

    [Fact]
    public void Saving_defaults_never_overwrites_a_file_that_is_already_there()
    {
        RuntimeSettings settings = Settings();
        ScriptRuntime runtime = new(settings, null);
        Fixture script = new();
        ConfigPart mine = new(runtime, () => true);
        mine.LoadFromScript(script);
        // Another tab's file lands after this run looked for one and before it writes.
        OptionsCommand.Describe(new ConfigPart(runtime, () => false), script, """{"Options:qty":25}""");
        mine.SaveIfAbsent();
        Assert.Contains("Options:qty=25", File.ReadAllText(mine.OptionsFile));
        Assert.Empty(Directory.GetFiles(Path.GetDirectoryName(mine.OptionsFile)!, "*.tmp"));
    }

    [Fact]
    public void Options_process_never_calls_ScriptMain_or_connects_and_reads_without_writing()
    {
        var (root, path) = Harness.WriteScript("Options.cs", """
            using System;
            using System.Collections.Generic;
            using Skua.Core.Interfaces;
            using Skua.Core.Options;
            using Skua.Core.Models;
            public class Farm {
                public List<IOption> Options = new() { new Option<int>("qty", "Count", "", 1) };
                public Farm() {
                    try { System.IO.File.WriteAllText(System.IO.Path.Combine(ClientFileSources.SkuaOptionsDIR,"forbidden"),"x"); }
                    catch (UnauthorizedAccessException) { }
                    catch (System.IO.IOException) { }
                }
                public void ScriptMain(IScriptInterface bot) { throw new Exception("must not run"); }
            }
            """);
        string options = Harness.NewDataDir();
        RunResult result = Harness.Run(["--options", path, "--scripts-root", root, "--data-dir", Harness.NewDataDir(),
            "--options-dir", options], TimeSpan.FromSeconds(60));
        Assert.True(result.ExitCode == 0, result.ToString());
        Assert.False(File.Exists(Path.Combine(options, "forbidden")));
        using JsonDocument form = JsonDocument.Parse(result.Stdout);
        Assert.Equal("qty", form.RootElement.GetProperty("options")[0].GetProperty("name").GetString());
    }
}

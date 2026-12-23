using System.Text.Json.Nodes;
using CommunityToolkit.Mvvm.DependencyInjection;
using Skua.Core.Interfaces;
using Skua.Core.ViewModels;
using SkuaRunner.FakeHost;
using SkuaRunner.Protocol;
using SkuaRunner.Runtime;

namespace SkuaRunner.Tests;

public sealed class DialogTests
{
    private static readonly TimeSpan Generous = TimeSpan.FromSeconds(120);
    private const string Sentinel = "SENTINEL-4917-typed";

    [Theory]
    [InlineData("ForDevelopers/UpdateTags.cs")]
    [InlineData("GenerateQueuedScript.cs")]
    [InlineData("TreasureChestSpam.cs")]
    [InlineData("WheelOfDoomSpam.cs")]
    public void Input_tools_compile_with_their_includes(string file)
    {
        Harness.RequireScripts();
        string path = Path.Combine(Harness.ScriptsRoot, "Tools", file);
        RunResult result = Harness.Run(new[] { path, "--scripts-root", Harness.ScriptsRoot, "--check" }, Generous);
        Assert.True(result.ExitCode == 0, result.ToString());
    }

    [Fact]
    public void Script_receives_the_input_but_no_output_or_note_contains_it()
    {
        (string root, string path) = Harness.WriteScript("Question.cs", """
            using CommunityToolkit.Mvvm.DependencyInjection;
            using Skua.Core.Interfaces;
            using Skua.Core.ViewModels;
            public class Question
            {
                public void ScriptMain(IScriptInterface bot)
                {
                    var dialogs = Ioc.Default.GetRequiredService<IDialogService>();
                    var input = new InputDialogViewModel("Name", "Which bot?", "Case sensitive", false)
                        { DialogTextInput = "Initial" };
                    bool accepted = dialogs.ShowDialog(input) == true && input.DialogTextInput == "SENTINEL-4917-typed";
                    bool cancelled = dialogs.ShowDialog(input) == false;
                    var count = new InputDialogViewModel("Keys", "How many?", true);
                    bool timedOut = dialogs.ShowDialog(count) == false;
                    bot.Log(accepted && cancelled && timedOut ? "answers checked" : "wrong result");
                }
            }
            """);
        using FakeHost.FakeHost host = new(new FakeWorld());
        int calls = 0;
        host.InputAnswer = (p, _) =>
        {
            calls++;
            bool valid = p["timeout_ms"]?.GetValue<int>() == 300000 && p["numeric"]?.GetValue<bool>() == (calls == 3);
            if (calls == 1 && valid && p["text"]?.GetValue<string>() == "Name\n\nWhich bot?\n\nCase sensitive"
                && p["default"]?.GetValue<string>() == "Initial")
                return new JsonObject { ["text"] = Sentinel, ["timed_out"] = false };
            if (valid && (calls == 2 && p["default"]?.GetValue<string>() == Sentinel || calls == 3))
                return new JsonObject { ["text"] = null, ["timed_out"] = calls == 3 };
            throw new FakeHostError("bad_request", "wrong input parameters");
        };
        RunResult result = Harness.Run(Harness.RunArgs(path, root, host, Harness.NewDataDir()), Generous);
        Assert.True(result.ExitCode == 0, result.Stderr);
        Assert.Equal(3, calls);
        Assert.Empty(host.BadRequests);
        Assert.Contains("answers checked", host.LogLines());
        Assert.DoesNotContain(Sentinel, result.Stdout + result.Stderr);
        Assert.DoesNotContain(host.Notes, n => n.ToJsonString().Contains(Sentinel, StringComparison.Ordinal));
        Assert.DoesNotContain(host.Trace, t => t.Call.Contains(Sentinel, StringComparison.Ordinal));
    }

    [Fact]
    public void Every_file_dialog_cancels_and_logs_the_script_and_call_once()
    {
        (string root, string path) = Harness.WriteScript("Files.cs", """
            using CommunityToolkit.Mvvm.DependencyInjection;
            using Skua.Core.Interfaces;
            public class Files
            {
                public void ScriptMain(IScriptInterface bot)
                {
                    var f = Ioc.Default.GetRequiredService<IFileDialogService>();
                    const string arg = "private-argument";
                    if (f.OpenFile(arg, arg) != null || f.OpenFolder(arg) != null)
                        throw new System.Exception("File dialog returned data");
                }
            }
            """);
        using FakeHost.FakeHost host = new(new FakeWorld());
        RunResult result = Harness.Run(Harness.RunArgs(path, root, host, Harness.NewDataDir()), Generous);
        Assert.True(result.ExitCode == 0, result.Stderr);
        string[] calls = { "OpenFile", "OpenFolder" };
        Assert.Equal(calls.Select(call => $"Files.cs: {call} cancelled. Scripts cannot open file dialogs."),
            host.LogLines("info").Where(s => s.StartsWith("Files.cs:", StringComparison.Ordinal)));
        Assert.DoesNotContain("private-argument", result.Stdout + result.Stderr);
        Assert.DoesNotContain(host.Ops, op => op.StartsWith("ui.", StringComparison.Ordinal));
    }

    [Fact]
    public void Dialog_services_preserve_answers_only_on_acceptance_and_never_log_input()
    {
        using FakeHost.FakeHost host = new(new FakeWorld());
        host.LabelAnswer = _ => 2;
        host.InputAnswer = (p, _) => p["text"]!.GetValue<string>() switch
        {
            "Name\n\nWhich?\n\nHint" => new JsonObject { ["text"] = Sentinel, ["timed_out"] = false },
            "Count\n\nKeys?" => new JsonObject { ["text"] = "22", ["timed_out"] = false },
            "Invalid\n\nKeys?" => new JsonObject { ["text"] = "2x", ["timed_out"] = false },
            "Expired\n\nWhich?" => new JsonObject { ["text"] = "late", ["timed_out"] = true },
            _ => new JsonObject { ["text"] = null, ["timed_out"] = false },
        };
        using HostConnection connection = HostConnection.Connect(new HostEndpoint.InheritedFd(host.InheritedFd()),
            "dialog-tests/1", TimeSpan.FromSeconds(5));
        ScriptRuntime runtime = NewRuntime(connection);
        SkuaBot bot = new(runtime, "");
        ScriptServices.Install(bot);
        var dialogs = Ioc.Default.GetRequiredService<IDialogService>();
        var name = new InputDialogViewModel("Name", "Which?", "Hint", false);
        Assert.True(dialogs.ShowDialog(name));
        Assert.Equal(Sentinel, name.DialogTextInput);
        Assert.False(dialogs.ShowDialog(new InputDialogViewModel("Expired", "Which?", false)));
        var count = new InputDialogViewModel("Count", "Keys?", true);
        Assert.True(dialogs.ShowDialog(count));
        Assert.Equal("22", count.DialogTextInput);
        var invalid = new InputDialogViewModel("Invalid", "Keys?", true) { DialogTextInput = "7" };
        Assert.False(dialogs.ShowDialog(invalid));
        Assert.Equal("7", invalid.DialogTextInput);
        Assert.False(dialogs.ShowDialog(new object()));
        Assert.Contains("Question.cs: ShowDialog cancelled", Assert.Single(runtime.History("script")));
        var choice = bot.ShowMessageBox("Pick", "Title", "A", "B", "B");
        Assert.Equal(("B", 2), (choice.Text, choice.Value));
        Assert.Single(host.LabelQuestions);
        Assert.Empty(host.BadRequests);
        Assert.DoesNotContain(host.Notes, n => n.ToJsonString().Contains(Sentinel, StringComparison.Ordinal));
        Assert.DoesNotContain(host.Trace, t => t.Call.Contains(Sentinel, StringComparison.Ordinal));
    }

    [Fact]
    public void File_service_covers_every_member_without_reading_arguments()
    {
        using FakeHost.FakeHost host = new(new FakeWorld());
        using HostConnection connection = HostConnection.Connect(new HostEndpoint.InheritedFd(host.InheritedFd()),
            "dialog-tests/1", TimeSpan.FromSeconds(5));
        ScriptRuntime runtime = NewRuntime(connection);
        IFileDialogService files = new FileDialogService(runtime);
        foreach (var method in typeof(IFileDialogService).GetMethods())
        {
            runtime.ClearHistory("script");
            object[] args = method.GetParameters().Select(p => p.ParameterType == typeof(string)
                ? (object)"private-argument" : Enumerable.Repeat("private-argument", 1)).ToArray();
            Assert.Null(method.Invoke(files, args));
            Assert.Equal($"Question.cs: {method.Name} cancelled. Scripts cannot open file dialogs.",
                Assert.Single(runtime.History("script")));
        }
        Assert.Empty(host.Ops);
    }

    [Theory]
    [InlineData("Stop")]
    [InlineData("the tab was closed")]
    public void ShowDialog_returns_false_when_the_host_stops_the_question(string reason)
    {
        using FakeHost.FakeHost host = new(new FakeWorld());
        host.InputAnswer = (_, stop) =>
        {
            host.SendStop(reason);
            stop.ThrowIfCancellationRequested();
            throw new FakeHostError("internal", "Stop did not cancel the request");
        };
        using HostConnection connection = HostConnection.Connect(new HostEndpoint.InheritedFd(host.InheritedFd()),
            "dialog-tests/1", TimeSpan.FromSeconds(5));
        ScriptRuntime runtime = NewRuntime(connection);
        connection.OnStop(message => runtime.RequestStop(message));
        IDialogService dialogs = new DialogService(new SkuaBot(runtime, ""));
        Assert.False(dialogs.ShowDialog(new InputDialogViewModel("Name", "Which bot?", false)));
        Assert.True(SpinWait.SpinUntil(() => runtime.StopReason == reason, TimeSpan.FromSeconds(3)));
        Assert.Contains("ui.input", host.Ops);
    }

    private static ScriptRuntime NewRuntime(HostConnection connection) => new(new RuntimeSettings
    {
        ScriptPath = "Question.cs", ScriptsRoot = Harness.ScriptsRoot, DataDir = Harness.NewDataDir(),
        DialogTimeout = TimeSpan.FromSeconds(5),
    }, connection);
}

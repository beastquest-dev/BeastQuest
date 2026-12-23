using SkuaRunner.Cli;
using SkuaRunner.Compile;

namespace SkuaRunner.Tests;

/// <summary>A script that does not compile says why in plain words, with the likely cause first.</summary>
public sealed class CompileReasonTests
{
    private const string Library = """
        public class CoreThings
        {
            public void Farm(string item, int count) { }
        }
        """;

    private static (CompileReason Reason, IReadOnlyList<ScriptDiagnostic> Report) Fail(string body, string includes = "", string members = "")
    {
        (string root, string path) = Harness.WriteScript("Main.cs", $$"""
            {{includes}}
            using Skua.Core.Interfaces;
            public class Main
            {
                {{members}}
                public void ScriptMain(IScriptInterface bot)
                {
                    {{body}}
                }
            }
            """);
        File.WriteAllText(Path.Combine(root, "CoreThings.cs"), Library);
        CompileResult result = new ScriptCompiler().Compile(new IncludeResolver(root).Resolve(path), emit: false);
        Assert.False(result.Success);
        return (CompileReason.Find(result)!, CompileReason.Report(result));
    }

    [Fact]
    public void A_missing_include_is_named_before_the_names_it_leaves_unknown()
    {
        var (reason, report) = Fail("new CoreGone().Go(); int x = \"no\";", "//cs_include Scripts/Army/CoreGone.cs");
        Assert.Equal(CompileCause.MissingInclude, reason.Cause);
        Assert.Contains("Scripts/Army/CoreGone.cs, which is not in the script library", reason.Text);
        Assert.Equal(1, report[0].Line);
        Assert.Contains("Main.cs(1,1): error ", report[0].ToString());
        Assert.Contains(report, d => d.Id == "CS0246");
        Assert.Contains(report, d => d.Id == "CS0029");
    }

    [Fact]
    public void An_include_outside_the_library_is_called_that()
    {
        var (reason, _) = Fail("new CoreGone().Go();", "//cs_include ../CoreGone.cs");
        Assert.Equal(CompileCause.MissingInclude, reason.Cause);
        Assert.Contains("outside the script library", reason.Text);
    }

    [Fact]
    public void A_library_file_that_is_used_but_not_included_is_named()
    {
        var (reason, _) = Fail("new CoreThings().Farm(\"Ore\", 1);");
        Assert.Equal(CompileCause.FileNotIncluded, reason.Cause);
        Assert.Contains("does not include Scripts/CoreThings.cs", reason.Text);
    }

    [Theory]
    [InlineData("new CoreThings().WaitForParty();", "CoreThings.WaitForParty, which Scripts/CoreThings.cs does not have")]
    [InlineData("new CoreThings().Farm(1, 1);", "calls CoreThings.Farm from Scripts/CoreThings.cs")]
    [InlineData("new CoreThings().Farm(\"Ore\", 1, 2);", "calls CoreThings.Farm from Scripts/CoreThings.cs")]
    public void A_call_the_library_file_does_not_take_blames_the_version(string call, string expected)
    {
        var (reason, _) = Fail(call, "//cs_include Scripts/CoreThings.cs");
        Assert.Equal(CompileCause.LibraryMismatch, reason.Cause);
        Assert.Contains(expected, reason.Text);
        Assert.Contains("different versions", reason.Text);
    }

    [Theory]
    [InlineData("bot.Teleport();", "IScriptInterface.Teleport, which BeastQuest does not have")]
    [InlineData("bot.Map.Join();", "calls IScriptMap.Join in a form BeastQuest does not have")]
    [InlineData("Skua.Core.Interfaces.Nothing x = null;", "Skua.Core.Interfaces.Nothing, which BeastQuest does not have")]
    public void A_gap_in_our_own_api_is_not_blamed_on_the_script(string call, string expected)
    {
        var (reason, _) = Fail(call);
        Assert.Equal(CompileCause.NotSupported, reason.Cause);
        Assert.Contains(expected, reason.Text);
    }

    [Theory]
    [InlineData("bot.log(\"x\");", "", "IScriptInterface.log, but it is spelled Log")]
    [InlineData("bot.Shops.Items[0].name.Trim();", "", "ShopItem.name, but it is spelled Name")]
    [InlineData("new CoreThings().farm(\"Ore\", 1);", "//cs_include Scripts/CoreThings.cs", "CoreThings.farm, but it is spelled Farm")]
    public void Wrong_capitals_give_the_right_spelling(string call, string include, string expected)
    {
        var (reason, _) = Fail(call, include);
        Assert.Equal(CompileCause.ScriptMistake, reason.Cause);
        Assert.Contains(expected, reason.Text);
    }

    [Fact]
    public void Broken_text_is_reported_at_the_first_broken_line()
    {
        var (reason, report) = Fail("/ bot.Log(\"x\");");
        Assert.Equal(CompileCause.Syntax, reason.Cause);
        Assert.Contains("not valid C#", report[0].Message);
    }

    [Theory]
    [InlineData("int x = \"no\";", "mistake on this line")]
    [InlineData("int x = quant;", "uses quant, but none of its files define it")]
    [InlineData("new Main().Gone();", "mistake on this line")]
    public void Anything_else_is_the_scripts_own_mistake(string body, string expected)
    {
        var (reason, report) = Fail(body);
        Assert.Equal(CompileCause.ScriptMistake, reason.Cause);
        Assert.Contains(expected, reason.Text);
        // The compiler's own words stay for whoever fixes the script.
        Assert.EndsWith($"[{reason.Error.Message}]", report[0].Message);
        Assert.Single(report);
    }

    [Fact]
    public void A_script_that_compiles_has_no_reason()
    {
        (string root, string path) = Harness.WriteScript("Fine.cs", "public class Fine { public void ScriptMain(Skua.Core.Interfaces.IScriptInterface bot) { } }");
        CompileResult result = new ScriptCompiler().Compile(new IncludeResolver(root).Resolve(path), emit: false);
        Assert.Null(CompileReason.Find(result));
        Assert.Empty(CompileReason.Report(result));
    }

    [Fact]
    public void The_sweep_groups_failures_by_cause_and_names_each_script()
    {
        (string root, _) = Harness.WriteScript("A.cs", "//cs_include Scripts/Gone.cs\npublic class A { Gone g; public void ScriptMain(Skua.Core.Interfaces.IScriptInterface bot) { } }");
        File.WriteAllText(Path.Combine(root, "B.cs"), "public class B { public void ScriptMain(Skua.Core.Interfaces.IScriptInterface bot) { bot.Teleport(); } }");
        RunResult r = Harness.Run(new[] { "--sweep", root }, TimeSpan.FromSeconds(120));
        Assert.Equal(ExitCodes.Finished, r.ExitCode);
        Assert.Contains("1  an included file is not in the library", r.Stdout);
        Assert.Contains("A.cs: This file includes Scripts/Gone.cs", r.Stdout);
        Assert.Contains("1  BeastQuest does not support something it uses", r.Stdout);
        Assert.Contains("B.cs: The script uses IScriptInterface.Teleport", r.Stdout);
    }
}

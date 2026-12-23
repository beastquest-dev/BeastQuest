using Newtonsoft.Json.Linq;
using SkuaRunner.FakeHost;
using SkuaRunner.Runtime;
using SkuaRunner.Runtime.Parts;
using Xunit.Abstractions;

namespace SkuaRunner.Tests;

/// <summary>
/// Skill rules: the golden rows of BeastQuest's own rule engine (bot/src/engine/skill_rules/tests/golden.rs),
/// the verdicts, and a run where the fake game sees only the skills the rules allow.
/// </summary>
public sealed class SkillRuleTests
{
    private readonly ITestOutputHelper _output;

    public SkillRuleTests(ITestOutputHelper output)
    {
        _output = output;
    }

    /// <summary>A step in one line: skill, |any, |skip, then each rule.</summary>
    private static string Show(SkillStep s)
    {
        static string Aura(AuraCheck a) => $"{(a.Target ? "target" : "self")}[{a.Name}]{(a.Greater ? ">" : "<")}{a.Value.ToString(System.Globalization.CultureInfo.InvariantCulture)}";
        IEnumerable<string> rules = s.Rules.Select(r => r.Kind switch
        {
            RuleKind.Wait => $"wait{r.Value}",
            RuleKind.Aura => Aura(r.Auras![0]),
            RuleKind.AuraGroup => $"{(r.AnyAura ? "any" : "all")}({string.Join(",", r.Auras!.Select(Aura))})",
            _ => $"{r.Kind}{(r.Greater ? ">" : "<")}{r.Value}{(r.Percent ? "%" : "#")}",
        });
        return string.Join(" ", new[] { s.Skill.ToString() + (s.Any ? "|any" : "") + (s.Skip ? "|skip" : "") }.Concat(rules));
    }

    private static string Parse(string text) => string.Join("; ", SkillRuleText.Parse(text).Select(Show));

    [Theory]
    [InlineData("0", "0")]
    [InlineData("2 M>5#", "2 Mana>5#")]
    [InlineData("""3 H<75% A<"The Ninth Ledger" 0S""", "3|skip Health<75% self[the ninth ledger]<0")]
    [InlineData("4S", "4|skip")]
    [InlineData("4 W5000", "4 wait5000")]
    [InlineData("3 WW1500 M<100%S", "3|skip wait1500 Mana<100%")]
    [InlineData("""1 A>"IX - Verdict" 0.5""", "1 self[ix - verdict]>0.5")]
    [InlineData("""1 A<"scorch" 0 TARGET""", "1 target[scorch]<0")]
    [InlineData("""4 M<4# MA<"Chambers Empty" 0& MA>"Time Fold" 4S""", "4|skip Mana<4# all(self[chambers empty]<0,self[time fold]>4)")]
    [InlineData("""4 H>70% MA<"Glass Pact" 0: MA<"Ember Pact" 0""", "4 Health>70% any(self[glass pact]<0,self[ember pact]<0)")]
    [InlineData("""3 MA>"Veil" 1 TARGET & MA<"Thorn" 0 TARGET""", "3 all(target[veil]>1,target[thorn]<0)")]
    [InlineData("4 H<30% OR M>50%", "4|any Health<30% Mana>50%")]
    [InlineData("""4 A<"sword or shield" 0""", "4 self[sword or shield]<0")]
    [InlineData("4 H<30% ORM>50%", "4 Health<30% Mana>50%")]
    [InlineData("1 PH<50%", "1 PartyHealth<50%")]
    [InlineData("2 A>\"a\\\"b\" 1", "2 self[a\"b]>1")]
    [InlineData("2 A>stack 2", "2 self[stack]>2")]
    [InlineData("4 | 1 | 3M<30 | 2H<30", "4; 1; 3 Mana<30%; 2 Health<30%")]
    // Skua's quirks: a rule after an aura is lost, a missing operator loses the next check, junk is dropped.
    [InlineData("""4 A<"x" 0 H<30""", "4 self[x]<0")]
    [InlineData("""4 MA<"x" 0 MA<"y" 0""", "4 all(self[x]<0)")]
    [InlineData("""4 MA<"x" 0 MA<"h1" 0""", "4 Health<1% all(self[x]<0)")]
    [InlineData("4 MA<ex 0", "4")]
    [InlineData("4 H<", "4")]
    [InlineData("4 PH#", "4")]
    [InlineData("4 S H<30%", "4 Health<30%")]
    [InlineData("4 H<30% S", "4|skip Health<30%")]
    [InlineData("1 | 6 H<50% | x", "1")]
    public void Rule_text_reads_as_Skua_reads_it(string text, string expected) => Assert.Equal(expected, Parse(text));

    [Theory]
    [InlineData("""{"skillId":3,"rules":[{"type":"Health","value":75,"comparison":"less","isPercentage":true},{"type":"Aura","auraName":"The Ninth Ledger","auraTarget":"self","value":0,"comparison":"less"}]}""", """3 H<75% A<"The Ninth Ledger" 0""")]
    [InlineData("""{"skillId":3,"rules":[{"type":"Wait","timeout":1500},{"type":"Mana","value":100,"comparison":"less"}],"skipOnMatch":true}""", "3 WW1500 M<100%S")]
    [InlineData("""{"skillId":1,"rules":[{"type":"Aura","auraName":"IX - Verdict","value":0.5,"comparison":"greater"}]}""", """1 A>"IX - Verdict" 0.5""")]
    [InlineData("""{"skillId":4,"rules":[{"type":"MultiAura","auraName":"A","value":0,"comparison":"less"},{"type":"MultiAura","auraName":"B","value":4,"comparison":"greater"}],"isMultiAura":true,"multiAuraOperator":"OR"}""", """4 MA<"A" 0: MA>"B" 4""")]
    [InlineData("""{"skillId":4,"rules":[{"type":"Health","value":30,"comparison":"less"},{"type":"Mana","value":50,"comparison":"greater"}],"ruleOperator":"OR"}""", "4 H<30% OR M>50%")]
    [InlineData("""{"skillId":2,"rules":[{"type":"Health","value":4000,"comparison":"less","isPercentage":false}]}""", "2 H<4000#")]
    [InlineData("""{"skillId":4,"rules":[{"type":"MultiAura","auraName":"A","value":0}]}""", "4 ")]
    [InlineData("""{"skillId":5,"rules":[]}""", "5")]
    public void A_json_step_becomes_the_text_Skua_writes(string json, string expected)
        => Assert.Equal(expected, SkillRuleText.FromJson(new JArray(JObject.Parse(json))));

    private const string State = """
        {"v":2,"hp":500,"maxHp":1000,"mp":30,"maxMp":100,"hasTarget":true,
         "selfAuras":{"focus":{"rule":3,"legacy":3,"secsLeft":-1}},
         "targetAuras":{"scorch":{"rule":1.5,"legacy":2,"secsLeft":4}},
         "party":[{"hp":0,"maxHp":1000},{"hp":200,"maxHp":1000}]}
        """;

    [Theory]
    [InlineData("1", "use")]
    [InlineData("1 H<50%", "use")]
    [InlineData("1 H<49%", "no")]
    [InlineData("1 H<49%S", "skip")]
    [InlineData("1 H>500#", "use")]
    [InlineData("1 M>31", "no")]
    [InlineData("1 PH<20%", "use")]
    [InlineData("1 PH<19%", "no")]
    [InlineData("""1 A>"Focus" 3""", "use")]
    [InlineData("""1 A>"focus" 4""", "no")]
    [InlineData("""1 A<"missing" 0""", "use")]
    [InlineData("""1 A>"scorch" 1.5 TARGET""", "use")]
    [InlineData("""1 MA>"focus" 9: MA>"scorch" 1 TARGET""", "use")]
    [InlineData("""1 MA>"focus" 9& MA>"scorch" 1 TARGET""", "no")]
    [InlineData("1 H<10% OR M<50%", "use")]
    [InlineData("1 H<10% OR M<5%", "no")]
    [InlineData("1 H<10% OR M<5%S", "skip")]
    [InlineData("1 WW20 H<50%", "use")]
    public void Rules_decide_use_no_or_skip(string text, string expected)
    {
        List<int> waits = new();
        RotationSkillProvider p = new(_ => CombatState.Parse(State), () => null, waits.Add);
        p.Load(text);
        Assert.Equal(expected, p.ShouldUseSkill(0, true) switch { true => "use", false => "no", null => "skip" });
        Assert.Equal(text.Contains("WW20", StringComparison.Ordinal) ? new[] { 20 } : Array.Empty<int>(), waits);
    }

    [Fact]
    public void A_dead_player_or_an_unreadable_state_uses_nothing_with_rules_and_skip_needs_no_state()
    {
        int reads = 0;
        string? json = """{"v":2,"hp":0,"maxHp":100}""";
        RotationSkillProvider p = new(_ => { reads++; return CombatState.Parse(json); }, () => null, _ => { });
        p.Load("1 M<50% | 2S | 3");
        Assert.False(p.ShouldUseSkill(0, true));
        json = null;
        Assert.False(p.ShouldUseSkill(0, true));
        Assert.Equal(2, reads);
        Assert.Null(p.ShouldUseSkill(1, false));
        Assert.True(p.ShouldUseSkill(1, true));
        Assert.True(p.ShouldUseSkill(2, true));
        Assert.Equal(2, reads);
    }

    [Fact]
    public void A_new_target_restarts_the_rotation_only_when_asked()
    {
        string? target = "1";
        RotationSkillProvider p = new(_ => null, () => target, _ => { });
        p.Load("1 | 2 | 3");
        p.GetNextSkill();
        target = "2";
        Assert.False(p.OnTargetReset());
        Assert.Equal((1, 2), p.GetNextSkill());
        p.ResetOnTarget = true;
        Assert.False(p.OnTargetReset()); // the first target seen is not a change
        target = "3";
        Assert.True(p.OnTargetReset());
        Assert.False(p.OnTargetReset());
        Assert.Equal((0, 1), p.GetNextSkill());
        target = null;
        Assert.True(p.OnTargetReset());
        Assert.False(p.OnTargetReset());
    }

    /// <summary>
    /// The real process: a rotation from AdvancedSkills.json and one from text use only the skills whose rules
    /// hold, and the jump flags and the special turn-in flag reach BeastQuest.
    /// </summary>
    [Fact]
    public void A_run_obeys_skill_rules_and_passes_the_jump_and_turn_in_flags()
    {
        (string root, string path) = Harness.WriteScript("Rules.cs", """
            using Skua.Core.Interfaces;
            using Skua.Core.Models.Skills;
            public class Rules
            {
                public void ScriptMain(IScriptInterface bot)
                {
                    bot.Map.Join("arena", "r1", "Left");
                    bot.Map.Jump("r1", "Nowhere", autoCorrect: false, clientOnly: true);
                    bot.Map.Jump("r1", "Left", clientOnly: true);
                    bot.Quests.Accept(77);
                    bot.Quests.Complete(77, -1, true);
                    bot.Quests.Complete(77);
                    bot.Combat.Attack("*");
                    bot.Skills.LoadAdvanced("Test Lancer", false, ClassUseMode.Solo);
                    bot.Log(string.Join(" ", "mode:", Setting(bot, "SkillUseMode"), Setting(bot, "SkillTimeoutMs"), bot.Skills.OverrideProvider!.ResetOnTarget));
                    bot.Skills.Start();
                    bot.Sleep(1500);
                    bot.Skills.Stop();
                    bot.Log("done");
                }

                // The runner's own settings, which the script interface does not offer.
                private static object Setting(IScriptInterface bot, string name)
                    => bot.Skills.GetType().GetProperty(name)!.GetValue(bot.Skills)!;
            }
            """);
        Directory.CreateDirectory(Path.Combine(root, "Skills"));
        File.WriteAllText(Path.Combine(root, "Skills", "AdvancedSkills.json"), """
            {"Test Lancer": {
              "Base": {"skills": [{"skillId": 0}]},
              "Solo": {"skillUseMode": "WaitForCooldown", "skillTimeout": 40, "resetComboOnTargetChange": true, "skills": [
                {"skillId": 1, "rules": [{"type": "Aura", "auraName": "Focus", "value": 3, "comparison": "greater"}]},
                {"skillId": 2, "rules": [{"type": "Health", "value": 1, "comparison": "less"}]},
                {"skillId": 3, "rules": [{"type": "Health", "value": 1, "comparison": "less"}], "skipOnMatch": true},
                {"skillId": 4, "rules": [{"type": "Aura", "auraName": "Mark", "auraTarget": "target", "value": 1, "comparison": "greater"}]}]}}}
            """);
        FakeWorld world = new() { DamagePerTick = 0 };
        world.AddMap(new FakeMap("arena", new[] { "Enter", "r1" }, new[] { new FakeMonster(1, "Dummy", "r1") }));
        world.RuleAuras["focus"] = 3;
        world.TargetRuleAuras["mark"] = 2;
        using FakeHost.FakeHost host = new(world);

        RunResult r = Harness.Run(Harness.RunArgs(path, root, host, Harness.NewDataDir()), TimeSpan.FromSeconds(60));

        Harness.Dump(_output, r, host);
        Assert.Equal(0, r.ExitCode);
        Assert.Contains("mode: WaitForCooldown 4000 True", host.LogLines("info"));
        Assert.Equal(new[] { 1, 4 }, world.SkillsUsed.Distinct().Order());
        Assert.Contains(world.SentCommands, c => c.StartsWith("map.jump", StringComparison.Ordinal) && c.Contains("\"Nowhere\",\"auto_correct\":false", StringComparison.Ordinal));
        Assert.Contains(world.SentCommands, c => c.StartsWith("map.jump", StringComparison.Ordinal) && c.Contains("\"auto_correct\":true", StringComparison.Ordinal));
        Assert.Single(host.LogLines("info"), l => l.Contains("clientOnly is ignored", StringComparison.Ordinal));
        Assert.Equal(new[] { true, false }, world.SentCommands.Where(c => c.StartsWith("quest.complete", StringComparison.Ordinal))
            .Select(c => c.Contains("\"special\":true", StringComparison.Ordinal)));
    }
}

using System.Text.Json.Nodes;
using SkuaRunner.FakeHost;
using SkuaRunner.Runtime;
using Xunit.Abstractions;

namespace SkuaRunner.Tests;

/// <summary>
/// No password or email value is ever returned to a script, by any route the runner gives it. The fake
/// host here plays a host that forgot to scrub: its game objects carry a decoy email and decoy secret
/// fields, and it answers parent objects as they are, so only the runner's own filter stands between them
/// and the script. (The real host scrubs too: bot/src/control/tests.rs
/// no_role_reads_the_account_email_or_password and the redact.rs tests. A script that writes requests on
/// the control connection itself goes past the runner, so that route is the host's alone.)
/// </summary>
public sealed class CredentialTests
{
    private readonly ITestOutputHelper _output;

    public CredentialTests(ITestOutputHelper output)
    {
        _output = output;
    }

    private const string DecoyEmail = "decoy.owner@example.com";
    private const string DecoyPassword = "decoy-pass-4471";
    private const string DecoyToken = "decoy-token-9203";
    private const string DecoySession = "decoy-session-5518";

    private const string ReadScript = """
        using System;
        using System.Linq;
        using Newtonsoft.Json.Linq;
        using Skua.Core.Interfaces;

        public class Reader
        {
            public void ScriptMain(IScriptInterface bot)
            {
                Show(bot, "object", () => bot.Flash.GetGameObject("world.myAvatar.objData"));
                Show(bot, "object, uncached parent", () => bot.Flash.GetGameObject("world.myAvatar"));
                Show(bot, "object typed", () => bot.Flash.GetGameObject<JObject>("world.myAvatar.objData")?.ToString(Newtonsoft.Json.Formatting.None));
                Show(bot, "raw call", () => bot.Flash.Call("getGameObject", "world.myAvatar.objData"));
                Show(bot, "bracket path", () => bot.Flash.GetGameObject("world[\"myAvatar\"][\"objData\"]"));
                Show(bot, "raw call bracket email", () => bot.Flash.Call("getGameObject", "world.myAvatar[\"objData\"][\"strEmail\"]"));
                Show(bot, "array item", () => bot.Flash.GetArrayObject<JToken>("world.myAvatar.objData.contacts", 0)?.ToString(Newtonsoft.Json.Formatting.None));
                Show(bot, "email path", () => bot.Flash.GetGameObject("world.myAvatar.objData.strEmail"));
                Show(bot, "email path, other case", () => bot.Flash.Call("getGameObject", "world.myAvatar.objData.STREMAIL"));
                Show(bot, "password path", () => bot.Flash.GetGameObject("world.myAvatar.objData.strPassword"));
                Show(bot, "player password", () => bot.Player.Password);
            }

            private static void Show(IScriptInterface bot, string what, Func<string> read)
            {
                string value;
                try { value = read() ?? "(null)"; }
                catch (Exception e) { value = "(" + e.GetType().Name + ")"; }
                bot.Log(what + ": " + value);
            }
        }
        """;

    /// <summary>Every game-read route a script has, against a host whose answers carry decoy credentials.</summary>
    [Fact]
    public void No_password_or_email_reaches_a_script_by_any_game_read()
    {
        FakeWorld world = new();
        JsonObject objData = (JsonObject)world.Game["world"]!["myAvatar"]!["objData"]!;
        objData["strEmail"] = DecoyEmail;
        objData["strPassword"] = DecoyPassword;
        objData["strToken"] = DecoyToken;
        objData["sessionKey"] = DecoySession;
        objData["contacts"] = new JsonArray(DecoyEmail);
        objData["linked"] = new JsonArray(new JsonObject { ["strEmail"] = DecoyEmail, ["note"] = "write to " + DecoyEmail });
        objData["strNote"] = "mail me at " + DecoyEmail + " today";
        using FakeHost.FakeHost host = new(world);
        (string root, string path) = Harness.WriteScript("Reader.cs", ReadScript);

        RunResult r = Harness.Run(Harness.RunArgs(path, root, host, Harness.NewDataDir()), TimeSpan.FromSeconds(120));
        Harness.Dump(_output, r, host);

        Assert.Equal(0, r.ExitCode);
        string seen = r.Stdout + r.Stderr + string.Join("\n", host.LogLines());
        foreach (string decoy in new[] { DecoyEmail, DecoyPassword, DecoyToken, DecoySession, "decoy.owner" })
            Assert.DoesNotContain(decoy, seen, StringComparison.OrdinalIgnoreCase);
        // The objects themselves still came back: only the secret fields were emptied.
        IEnumerable<string> info = host.LogLines("info");
        Assert.Contains(info, l => l.StartsWith("object: {", StringComparison.Ordinal) && l.Contains("\"intGold\":100000") && l.Contains("\"strEmail\":\"\""));
        Assert.Contains(info, l => l.StartsWith("raw call: {", StringComparison.Ordinal) && l.Contains("\"intGold\":100000") && l.Contains("\"strPassword\":\"\""));
        Assert.Contains(info, l => l.StartsWith("bracket path: {", StringComparison.Ordinal) && l.Contains("\"strToken\":\"\""));
        Assert.Contains("raw call bracket email: \"\"", info);
        Assert.Contains(info, l => l.StartsWith("object, uncached parent: {", StringComparison.Ordinal) && l.Contains("\"objData\""));
        Assert.Contains(info, l => l.StartsWith("object: {", StringComparison.Ordinal) && l.Contains("mail me at [redacted] today"));
        Assert.Contains("array item: \"[redacted]\"", info);
        Assert.Contains("email path: \"\"", info);
        Assert.Contains("email path, other case: \"\"", info);
        Assert.Contains("password path: (null)", info);
        Assert.Contains("player password: ", info);
    }

    /// <summary>The runner's scrub matches BeastQuest's: secret keys by their shape, email addresses by theirs.</summary>
    [Fact]
    public void Scrub_follows_the_hosts_rules()
    {
        string s = CredentialFilter.ScrubGameValue("""{"strToken":"t1","accessToken":"t2","authToken":"t3","sessionKey":"t4","clientSecret":"t5","Author":"Kept","strPass":"t6","oauth":"t7","n":[{"strEmail":"t8"},"x@example.org"]}""");
        foreach (string secret in new[] { "t1", "t2", "t3", "t4", "t5", "t6", "t7", "t8", "x@example.org" })
            Assert.DoesNotContain($"\"{secret}\"", s);
        Assert.Contains("\"Author\":\"Kept\"", s);
        Assert.Contains("[redacted]", s);
        Assert.Equal("\"[redacted]\"", CredentialFilter.ScrubGameValue("\"someone@example.com\""));
        Assert.Equal("<pword>[redacted]</pword>", CredentialFilter.ScrubGameValue("<pword><![CDATA[s3cr3t]]></pword>"));
        Assert.Equal("Passage to the town", CredentialFilter.ScrubGameValue("Passage to the town"));
        Assert.Equal("{\"intGold\":5}", CredentialFilter.ScrubGameValue("{\"intGold\":5}"));
        Assert.Equal("true", CredentialFilter.ScrubGameValue("true"));
        Assert.Equal("a@b", CredentialFilter.ScrubGameValue("a@b"));
    }
}

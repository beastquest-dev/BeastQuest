using System.Text.Json.Nodes;
using System.Collections.Concurrent;
using System.Text.Json;
using System.Text.RegularExpressions;
using SkuaRunner.FakeHost;
using Xunit;
using Xunit.Abstractions;

namespace SkuaRunner.Tests;

/// <summary>
/// Opt-in: starts every script with a ScriptMain against the fake game and writes one JSON line each.
/// SKUA_SWEEP_OUT=file.jsonl turns it on; SKUA_SWEEP_SECONDS (30), SKUA_SWEEP_JOBS (half the cores),
/// SKUA_SWEEP_ONLY (file of relative paths), SKUA_SWEEP_GRANT=1 (shop, bank and trade rights granted).
/// </summary>
public sealed class RunSweep(ITestOutputHelper output)
{
    [Fact]
    public void Every_script()
    {
        string? outPath = Environment.GetEnvironmentVariable("SKUA_SWEEP_OUT");
        if (string.IsNullOrEmpty(outPath))
            return;
        string root = Harness.ScriptsRoot;
        TimeSpan limit = TimeSpan.FromSeconds(int.Parse(Environment.GetEnvironmentVariable("SKUA_SWEEP_SECONDS") ?? "30"));
        int jobs = int.Parse(Environment.GetEnvironmentVariable("SKUA_SWEEP_JOBS") ?? $"{Math.Max(1, Environment.ProcessorCount / 2)}");
        bool grant = Environment.GetEnvironmentVariable("SKUA_SWEEP_GRANT") == "1";
        string? only = Environment.GetEnvironmentVariable("SKUA_SWEEP_ONLY");
        Regex main = new(@"\bScriptMain\s*\(");
        string[] scripts = only is not null
            ? File.ReadAllLines(only).Where(l => l.Length > 0).ToArray()
            : Directory.EnumerateFiles(root, "*.cs", SearchOption.AllDirectories).Where(f => main.IsMatch(File.ReadAllText(f)))
                .Select(f => Path.GetRelativePath(root, f)).Order(StringComparer.Ordinal).ToArray();
        object gate = new();
        using StreamWriter writer = new(outPath) { AutoFlush = true };
        int done = 0;
        // Own threads: a run blocks its thread for the whole limit, which would starve the pool.
        ConcurrentQueue<string> queue = new(scripts);
        Thread[] workers = Enumerable.Range(0, jobs).Select(_ => new Thread(() =>
        {
            while (queue.TryDequeue(out string? script))
            {
                string line;
                try { line = JsonSerializer.Serialize(Run(root, script, limit, grant)); }
                catch (Exception e) { line = JsonSerializer.Serialize(new { script, harness = e.ToString() }); }
                lock (gate)
                {
                    writer.WriteLine(line);
                    done++;
                }
            }
        })).ToArray();
        foreach (Thread t in workers)
            t.Start();
        foreach (Thread t in workers)
            t.Join();
        output.WriteLine($"{done} of {scripts.Length} scripts");
    }

    private static object Run(string root, string script, TimeSpan limit, bool grant)
    {
        FakeWorld world = new()
        {
            Quests = FakeQuest.FromQuestData(Path.Combine(root, "QuestData.json")),
            KillsServeQuests = true,
            ServeUnknownQuests = true,
            DamagePerTick = 1000,
            Level = 100,
        };
        // Shop contents from a local file (not in the repository): { "<shop id>": shopinfo }.
        if (Environment.GetEnvironmentVariable("SKUA_SWEEP_SHOPS") is { } shops)
            world.Shops = ((JsonObject)JsonNode.Parse(File.ReadAllText(shops))!)
                .ToDictionary(s => int.Parse(s.Key), s => (JsonObject)s.Value!);
        world.StartQuestProgress();
        world.AddMapsFrom(root);
        world.Game["world"]!["myAvatar"]!["objData"]!["intGold"] = 99_000_000;
        string[] caps = FakeHost.FakeHost.HelperCaps.Append("packet.send").ToArray();
        if (grant)
            caps = caps.Concat(FakeHost.FakeHost.DefaultAgentCaps).Append("shop").Append("bank").Append("trade").Distinct().ToArray();
        using FakeHost.FakeHost host = new(world, caps: caps)
        {
            MessageBoxAnswer = (_, buttons) => buttons.StartsWith("yes_no") ? "yes" : "ok",
        };
        int atMark = -1;
        bool stopped = false;
        int Progress() => world.KillLog.Count + world.TurnedIn.Count + world.SentPackets.Count;
        RunResult r = Harness.Run(Harness.RunArgs(Path.Combine(root, script), root, host, Harness.NewDataDir(), "--quiet"), limit + TimeSpan.FromSeconds(30), p =>
        {
            if (p.WaitForExit(limit * 0.6))
                return;
            atMark = Progress();
            if (p.WaitForExit(limit * 0.4))
                return;
            stopped = true;
            host.SendStop("the sweep's time limit is up");
        });
        static string Cut(string s) => s.Length > 400 ? s[..400] : s;
        string[] log = host.LogLines().ToArray();
        return new
        {
            script,
            exit = r.ExitCode,
            seconds = Math.Round(r.Elapsed.TotalSeconds, 1),
            stopped,
            status = host.StatusMessages.LastOrDefault(),
            kills = world.KillLog.Count,
            turnins = world.TurnedIn.Count,
            late = atMark < 0 ? -1 : Progress() - atMark,
            calls = host.Trace.Count,
            topCalls = host.Trace.GroupBy(t => Cut(t.Call)).OrderByDescending(g => g.Count()).Take(4).Select(g => $"{g.Count()}x {g.Key}").ToArray(),
            tail = host.Trace.TakeLast(14).Select(t => Cut(t.Call)).ToArray(),
            unhandled = world.Unhandled.Distinct().Take(8).ToArray(),
            bad = host.BadRequests.Distinct().Take(5).ToArray(),
            log = log.TakeLast(12).Select(Cut).ToArray(),
            stderr = r.Stderr.Split('\n', StringSplitOptions.RemoveEmptyEntries).TakeLast(15).Select(Cut).ToArray(),
        };
    }
}

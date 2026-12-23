using System.Text.Json;
using SkuaRunner.Cli;
using SkuaRunner.Index;
using Xunit.Abstractions;

namespace SkuaRunner.Tests;

/// <summary>
/// The item index (--index). Every fixture here is written for these tests: a small helper file named CoreBots.cs
/// that declares the call shapes the community scripts use (no bodies worth running), and scripts that call it.
/// </summary>
public sealed class IndexTests
{
    private readonly ITestOutputHelper _output;

    public IndexTests(ITestOutputHelper output)
    {
        _output = output;
    }

    /// <summary>Call shapes only. Bundle() is a framework body the one-hop pass must not enter.</summary>
    private const string Api = """
        using System;
        using Skua.Core.Interfaces;
        public class CoreBots
        {
            public void HuntMonster(string map, string monster, string? item = null, int quant = 1) { }
            public void KillMonster(string map, string cell, string pad, string monster, string? item = null, int quant = 1) { }
            public void FarmingLogger(string? item, int quant = 1) { }
            public bool CheckInventory(string? item, int quant = 1) => false;
            public bool CheckInventory(int? itemID, int quant = 1) => false;
            public void BuyItem(string map, int shopID, string itemName, int quant = 1) { }
            public void EnsureComplete(int questID) { }
            public bool isCompletedBefore(int questID) => false;
            public void StartBuyAllMerge(string map, int shopID, Action findIngredients, string? buyOnlyThis = null) { }
            public void Bundle() => HuntMonster("coremap", "Core Beast", "Core Only Item", 2);
        }
        """;

    private static string NewRoot()
    {
        string root = Path.Combine(Path.GetTempPath(), "skua-runner-tests", "index-" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(root);
        File.WriteAllText(Path.Combine(root, "CoreBots.cs"), Api);
        return root;
    }

    private static void Write(string root, string relative, string source)
    {
        string path = Path.Combine(root, relative);
        Directory.CreateDirectory(Path.GetDirectoryName(path)!);
        File.WriteAllText(path, source);
    }

    private static ScriptFacts Index(string root, string file, RefTables? tables = null)
    {
        (List<ScriptFacts> scripts, IndexCommand.Counts counts) = IndexCommand.Build(root, tables ?? RefTables.Empty, null);
        Assert.Equal(0, counts.Failed);
        return Assert.Single(scripts, s => s.File == file);
    }

    private static ItemFact Item(ScriptFacts facts, string name)
    {
        Assert.True(facts.Items.TryGetValue(name, out ItemFact? item), $"{name} not indexed; found: {string.Join(", ", facts.Items.Keys)}");
        return item!;
    }

    [Fact]
    public void Reads_items_maps_monsters_and_shops_by_where_they_are_passed()
    {
        string root = NewRoot();
        Write(root, "Basics.cs", """
            //cs_include Scripts/CoreBots.cs
            using Skua.Core.Interfaces;
            public class Basics
            {
                private readonly CoreBots Core = new();
                public void ScriptMain(IScriptInterface bot)
                {
                    Core.HuntMonster("Battleon-12345", "Frogzard", "Frog Leg", 5);
                    Core.KillMonster("forest", "r2", "Left", "*", "Bark Chip", 3);
                    bot.Kill.Monster("Grizzly Bear");
                    bot.Drops.Add("Shiny Pebble", "Bark Chip");
                    Core.BuyItem("shopmap", 77, "Plain Hat");
                    bot.Log("Not An Item");
                }
            }
            """);

        ScriptFacts facts = Index(root, "Basics.cs");

        Assert.Equal("Basics", facts.Class);
        Assert.Equal(new[] { "Bark Chip", "Frog Leg", "Plain Hat", "Shiny Pebble" }, facts.Items.Keys.Order());
        Assert.Equal(new[] { Via.Hunt }, Item(facts, "Frog Leg").Via);
        Assert.Equal(new[] { Via.Kill, Via.Drop }, Item(facts, "Bark Chip").Via);
        Assert.Equal(new[] { Via.Buy }, Item(facts, "Plain Hat").Via);
        Assert.True(Item(facts, "Frog Leg").Direct);
        Assert.Equal(new[] { "battleon", "forest", "shopmap" }, facts.Maps);
        Assert.Equal(new[] { "Frogzard", "Grizzly Bear" }, facts.Monsters);
        Assert.Equal(new long[] { 77 }, facts.Shops);
        Assert.Equal(new[] { "CoreBots.cs" }, facts.Includes);
        Assert.Contains(facts.Quantities, q => q is { Item: "Frog Leg", Quantity: 5, From: ValueFrom.Literal, Where: "Basics.ScriptMain" });
        Assert.Contains(facts.Quantities, q => q is { Item: "Bark Chip", Quantity: 3 });
    }

    /// <summary>
    /// A default quantity the method never changes is the quantity it asks for; one it changes first
    /// (quant = Math.Min(quant, cap)) is not static and is left unknown, never guessed.
    /// </summary>
    [Fact]
    public void Default_quantities_count_and_a_changed_parameter_is_left_unknown()
    {
        string root = NewRoot();
        Write(root, "Essences.cs", """
            //cs_include Scripts/CoreBots.cs
            using System;
            using Skua.Core.Interfaces;
            public class Essences
            {
                private readonly CoreBots Core = new();
                public void ScriptMain(IScriptInterface bot) { Pure(); Capped(); }
                public void Pure(int quant = 300)
                {
                    if (Core.CheckInventory("Essence of Testing", quant))
                        return;
                    Core.KillMonster("sevencircleswar", "r13", "Left", "Guard", "Essence of Testing", quant);
                }
                public void Capped(int quant = 300)
                {
                    quant = Math.Min(quant, 50);
                    Core.KillMonster("sevencircleswar", "r13", "Left", "Guard", "Souls of Testing", quant);
                }
            }
            """);

        ScriptFacts facts = Index(root, "Essences.cs");

        QuantityFact essence = Assert.Single(facts.Quantities, q => q.Item == "Essence of Testing" && q.Where == "Essences.Pure");
        Assert.Equal(300, essence.Quantity);
        Assert.Equal(ValueFrom.Default, essence.From);
        Assert.Equal(new[] { Via.Kill, Via.Inventory }, Item(facts, "Essence of Testing").Via);
        Assert.Contains("Souls of Testing", facts.Items.Keys);
        Assert.DoesNotContain(facts.Quantities, q => q.Item == "Souls of Testing");
        Assert.True(facts.Unknown >= 1);
    }

    [Fact]
    public void Constants_declared_lists_and_loops_are_followed_and_changed_values_are_not()
    {
        string root = NewRoot();
        Write(root, "Lists.cs", """
            //cs_include Scripts/CoreBots.cs
            using System;
            using System.Collections.Generic;
            using Skua.Core.Interfaces;
            public class Lists
            {
                private const string Map = "templemap";
                private readonly string[] Wanted = { "Relic One", "Relic Two" };
                private static readonly List<string> More = new() { "Relic Three" };
                private string[] Later = { "Never Seen" };
                private readonly CoreBots Core = new();
                public void ScriptMain(IScriptInterface bot)
                {
                    foreach (string w in Wanted)
                        Core.HuntMonster(Map, "Keeper", w, 2);
                    foreach (string m in More)
                        Core.FarmingLogger(m, 4);
                    string local = "Local Relic";
                    Core.HuntMonster(Map, "Keeper", local);
                    Core.CheckInventory(DateTime.Now.Hour > 12 ? "Gold Relic" : "Tin Relic", 9);
                    string[] spread = ["Spread A", "Spread B"];
                    bot.Drops.Add(spread);
                    Later = new[] { "Changed" };
                    Core.HuntMonster(Map, "Keeper", Later[0]);
                    foreach (string l in Later)
                        Core.FarmingLogger(l);
                    string moving = "First";
                    moving = "Second";
                    Core.HuntMonster(Map, "Keeper", moving);
                }
            }
            """);

        ScriptFacts facts = Index(root, "Lists.cs");

        Assert.Equal(new[] { "Gold Relic", "Local Relic", "Relic One", "Relic Three", "Relic Two", "Spread A", "Spread B", "Tin Relic" },
            facts.Items.Keys.Order(StringComparer.Ordinal));
        Assert.Equal(new[] { "templemap" }, facts.Maps);
        // One item and one exact quantity only: the pair of relics, and either side of a condition, ask nothing fixed.
        QuantityFact only = Assert.Single(facts.Quantities);
        Assert.Equal(("Relic Three", 4L, ValueFrom.Literal), (only.Item, only.Quantity, only.From));
        Assert.True(facts.Unknown >= 3, $"unknown {facts.Unknown}");
    }

    [Fact]
    public void One_hop_reads_an_included_helper_with_the_scripts_own_values()
    {
        string root = NewRoot();
        Write(root, "Helpers/HelperFarm.cs", """
            //cs_include Scripts/CoreBots.cs
            public class HelperFarm
            {
                private readonly CoreBots Core = new();
                public void FarmThing(string item, int quant = 10)
                {
                    Core.HuntMonster("helpermap", "Helper Beast", item, quant);
                    Deeper();
                }
                public void Deeper() => Core.HuntMonster("deepmap", "Deep Beast", "Deep Item");
                public void Fixed() => Core.HuntMonster("fixedmap", "Fixed Beast", "Fixed Item", 25);
            }
            """);
        Write(root, "Hop.cs", """
            //cs_include Scripts/CoreBots.cs
            //cs_include Scripts/Helpers/HelperFarm.cs
            using Skua.Core.Interfaces;
            public class Hop
            {
                private readonly CoreBots Core = new();
                private readonly HelperFarm Helper = new();
                public void ScriptMain(IScriptInterface bot)
                {
                    Helper.FarmThing("Passed Item", 40);
                    Helper.Fixed();
                    Core.Bundle();
                }
            }
            """);

        ScriptFacts facts = Index(root, "Hop.cs");

        // The script names "Passed Item" itself; the hop says what the helper does with it.
        ItemFact passed = Item(facts, "Passed Item");
        Assert.True(passed.Direct);
        Assert.Equal(new[] { "HelperFarm.FarmThing" }, passed.Helpers);
        Assert.Equal(new[] { "hunt" }, IndexCommand.ViaNames(passed));
        ItemFact fixedItem = Item(facts, "Fixed Item");
        Assert.False(fixedItem.Direct);
        Assert.Equal(new[] { "HelperFarm.Fixed" }, fixedItem.Helpers);
        Assert.Contains(facts.Quantities, q => q is { Item: "Passed Item", Quantity: 40, Where: "HelperFarm.FarmThing" });
        Assert.Contains(facts.Quantities, q => q is { Item: "Fixed Item", Quantity: 25, Where: "HelperFarm.Fixed" });
        Assert.Equal(new[] { "fixedmap", "helpermap" }, facts.Maps);
        // One hop only, and never into the framework file.
        Assert.DoesNotContain("Deep Item", facts.Items.Keys);
        Assert.DoesNotContain("Core Only Item", facts.Items.Keys);
    }

    [Fact]
    public void A_helper_parameter_assigned_again_is_unknown_whatever_the_caller_passed()
    {
        string root = NewRoot();
        Write(root, "Helpers/CappedFarm.cs", """
            //cs_include Scripts/CoreBots.cs
            using System;
            public class CappedFarm
            {
                private readonly CoreBots Core = new();
                public void FarmThing(string item, int quant = 10)
                {
                    quant = Math.Min(quant, 5);
                    Core.HuntMonster("cappedmap", "Capped Beast", item, quant);
                }
                public void Renamed(string item)
                {
                    item = "Other " + item;
                    Core.HuntMonster("cappedmap", "Capped Beast", item, 3);
                }
            }
            """);
        Write(root, "Capped.cs", """
            //cs_include Scripts/CoreBots.cs
            //cs_include Scripts/Helpers/CappedFarm.cs
            using Skua.Core.Interfaces;
            public class Capped
            {
                private readonly CappedFarm Helper = new();
                public void ScriptMain(IScriptInterface bot)
                {
                    Helper.FarmThing("Capped Item", 40);
                    Helper.Renamed("Renamed Item");
                }
            }
            """);

        ScriptFacts facts = Index(root, "Capped.cs");

        // The script names both items itself; the helper changes the quantity and the name it
        // was passed, so neither the passed 40, the default 10 nor the passed name is recorded
        // as what the helper asks for.
        Assert.Contains("Capped Item", facts.Items.Keys);
        Assert.DoesNotContain(facts.Quantities, q => q.Item == "Capped Item");
        Assert.DoesNotContain(facts.Quantities, q => q.Item == "Renamed Item");
        Assert.True(facts.Unknown >= 2, $"unknown {facts.Unknown}");
    }

    [Fact]
    public void Csv_cells_never_read_as_formulas()
    {
        Assert.Equal("Void Aura", IndexCommand.Cell("Void Aura"));
        Assert.Equal("'+1", IndexCommand.Cell("+1"));
        Assert.Equal("'-2", IndexCommand.Cell("-2"));
        Assert.Equal("'@SUM(A1)", IndexCommand.Cell("@SUM(A1)"));
        Assert.Equal("\"'=HYPERLINK(\"\"http://x\"\")\"", IndexCommand.Cell("=HYPERLINK(\"http://x\")"));
        Assert.Equal("'\t=x", IndexCommand.Cell("\t=x"));
        Assert.Equal("'\u200B=x", IndexCommand.Cell("\u200B=x"));
        Assert.Equal("'  =x", IndexCommand.Cell("  =x"));
        Assert.Equal("\"a, b\"", IndexCommand.Cell("a, b"));
        string csv = IndexCommand.ToCsv(new List<ScriptFacts>
        {
            new() { File = "A.cs", Sha256 = new string('a', 64), Items = { ["=cmd"] = new ItemFact { Name = "=cmd", Direct = true } } },
        });
        Assert.Contains(",'=cmd,", csv);
    }

    [Fact]
    public void Quest_rewards_item_ids_and_merge_shops_are_named_through_the_tables()
    {
        string root = NewRoot();
        Write(root, "Merge.cs", """
            //cs_include Scripts/CoreBots.cs
            using Skua.Core.Interfaces;
            using Skua.Core.Options;
            public class Merge
            {
                private readonly CoreBots Core = new();
                public Option<bool>[] Select = new[]
                {
                    new Option<bool>("60473", "Option Item", "a merge choice", false),
                    new Option<bool>("UseFast", "Use the fast way", "a setting", false),
                };
                public void ScriptMain(IScriptInterface bot)
                {
                    Core.EnsureComplete(1001);
                    if (Core.isCompletedBefore(1002))
                        return;
                    Core.CheckInventory(5001, 3);
                    Core.StartBuyAllMerge("mergemap", 555, Find);
                }
                private void Find() { }
            }
            """);
        RefTables tables = RefTables.FromRows(
            new[] { (1001L, "Reward Cape x1; Reward Gem x5"), (1002L, "Not Earned x1") },
            new[] { (5001L, "Numbered Sword") },
            new[] { (555L, "Merge Hat;Merge Boots;#9999") });

        ScriptFacts facts = Index(root, "Merge.cs", tables);

        Assert.Equal(new[] { Via.QuestReward }, Item(facts, "Reward Cape").Via);
        Assert.Equal(new[] { Via.QuestReward }, Item(facts, "Reward Gem").Via);
        Assert.Equal(new long[] { 1001, 1002 }, facts.Quests);
        Assert.DoesNotContain("Not Earned", facts.Items.Keys);
        Assert.Equal(new[] { Via.Inventory }, Item(facts, "Numbered Sword").Via);
        Assert.Contains(facts.Quantities, q => q is { Item: "Numbered Sword", Quantity: 3 });
        Assert.Equal(new long[] { 555 }, facts.MergeShops);
        Assert.Empty(facts.Shops);
        Assert.Equal(new[] { Via.MergeShop }, Item(facts, "Merge Hat").Via);
        Assert.Contains("Merge Boots", facts.Items.Keys);
        Assert.Equal(new[] { Via.MergeOption }, Item(facts, "Option Item").Via);
        Assert.DoesNotContain("Use the fast way", facts.Items.Keys);
        Assert.DoesNotContain(facts.Items.Keys, k => k.StartsWith('#'));
    }

    [Fact]
    public void Names_are_plain_text_and_capped()
    {
        Assert.Equal("A B C", FactFinder.Clean("A\u0007B\n\n   C "));
        Assert.Equal(IndexRules.MaxNameLength, FactFinder.Clean(new string('x', 5000))!.Length);
        Assert.Equal(IndexRules.MaxNameLength, FactFinder.Clean(string.Concat(Enumerable.Repeat("ab ", 3000)))!.Length);
        Assert.Equal("ab", FactFinder.Clean("ab cd", 3));
        // Bidirectional overrides, zero-width and tag characters are invisible: never kept.
        Assert.Equal("Void Aura x y", FactFinder.Clean("Void\u202EAura\u200Bx\u2066y\uFEFF"));
        Assert.Equal("Tag Name", FactFinder.Clean("Tag\U000E0041\U000E007FName"));
        Assert.Equal("A b", FactFinder.Clean("A\u200Db")); // folds into a space, as in the app
        Assert.Equal("\U0001F600x", FactFinder.Clean("\U0001F600x"));
        Assert.Equal("ab", FactFinder.Clean("ab\U0001F600", 3));
        Assert.Null(FactFinder.Clean(" \t\n"));
        Assert.Equal("ultra", FactFinder.CleanMap("Ultra-12345"));
        Assert.Null(FactFinder.CleanMap("not a map!"));
    }

    [Fact]
    public void Index_mode_parses_and_needs_an_out_folder()
    {
        CommandLine cl = CommandLine.Parse(new[] { "--index", "/scripts", "--out", "/out", "--data", "/data", "--limit", "5" });
        Assert.Equal(Mode.Index, cl.Mode);
        Assert.Equal("/scripts", cl.ScriptsRoot);
        Assert.Equal("/out", cl.OutDir);
        Assert.Equal("/data", cl.RefDataDir);
        Assert.Equal(5, cl.Limit);
        Assert.Throws<UsageException>(() => CommandLine.Parse(new[] { "--index", "/scripts" }));
        Assert.Throws<UsageException>(() => CommandLine.Parse(new[] { "x.cs", "--index", "/scripts", "--out", "/out" }));
    }

    /// <summary>
    /// The index reads source and never runs it: a script whose static and instance field initializers and
    /// ScriptMain each write a file into the one folder the run may write leaves nothing behind, and the run is
    /// inside the runner's own sandbox. The files written are versioned and carry no path from this machine.
    /// </summary>
    [Fact]
    public void Index_runs_sandboxed_writes_versioned_files_and_never_runs_a_script()
    {
        string root = NewRoot();
        string outDir = Path.Combine(Path.GetTempPath(), "skua-runner-tests", "index-out-" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(outDir);
        string marker = Path.Combine(outDir, "ran");
        Write(root, "Trap.cs", $$"""
            using System.IO;
            using Skua.Core.Interfaces;
            public class Trap
            {
                private static readonly string Marker = {{JsonSerializer.Serialize(marker)}};
                private static readonly bool Wrote = Mark(Marker + "-static");
                private readonly bool _also = Mark(Marker + "-instance");
                private static bool Mark(string path) { File.WriteAllText(path, "ran"); return true; }
                public void ScriptMain(IScriptInterface bot)
                {
                    Mark(Marker + "-main");
                    bot.Drops.Add("Trap Item");
                }
            }
            """);

        RunResult r = Harness.Run(new[] { "--index", root, "--out", outDir }, TimeSpan.FromMinutes(2));
        _output.WriteLine(r.ToString());

        Assert.Equal(0, r.ExitCode);
        Assert.Contains("item index: 1 runnable scripts of 2 files", r.Stdout);
        if (OperatingSystem.IsMacOS())
            Assert.Contains("sandbox: Self", r.Stdout);
        Assert.Empty(Directory.GetFiles(outDir, "ran*"));

        string json = File.ReadAllText(Path.Combine(outDir, IndexCommand.JsonFile));
        Assert.DoesNotContain(root, json);
        Assert.DoesNotContain(Path.GetTempPath().TrimEnd('/'), json);
        using JsonDocument doc = JsonDocument.Parse(json);
        Assert.Equal(IndexCommand.Version, doc.RootElement.GetProperty("version").GetInt32());
        Assert.Equal(Path.GetFileName(root), doc.RootElement.GetProperty("scripts_root").GetString());
        JsonElement trap = Assert.Single(doc.RootElement.GetProperty("scripts").EnumerateArray());
        Assert.Equal("Trap.cs", trap.GetProperty("file").GetString());
        Assert.Equal(64, trap.GetProperty("sha256").GetString()!.Length);
        JsonElement item = Assert.Single(trap.GetProperty("items").EnumerateArray());
        Assert.Equal("Trap Item", item.GetProperty("name").GetString());
        Assert.Equal("drop", Assert.Single(item.GetProperty("via").EnumerateArray()).GetString());
        Assert.Equal(JsonValueKind.Null, item.GetProperty("helper").ValueKind);

        string[] csv = File.ReadAllLines(Path.Combine(outDir, IndexCommand.CsvFile));
        Assert.Equal("file,sha256,item,via,helper", csv[0]);
        Assert.StartsWith("Trap.cs,", csv[1]);
        Assert.EndsWith(",Trap Item,drop,", csv[1]);
        Assert.Empty(Directory.GetFiles(outDir, "*.tmp-*"));
    }

    /// <summary>
    /// Coverage over the whole community library against the study baseline (1,181 of 1,940 runnable scripts
    /// named at least one item), plus two facts the search and the stack warning rely on.
    /// </summary>
    [Fact]
    public void Library_coverage_beats_the_study_baseline()
    {
        Harness.RequireScripts();
        string data = Environment.GetEnvironmentVariable("BEASTQUEST_DATA_DIR")
            ?? Path.Combine(Environment.GetEnvironmentVariable("HOME") ?? "/", "Documents", "BeastQuest", "Data");
        RefTables tables = RefTables.Load(Directory.Exists(data) ? data : null);

        (List<ScriptFacts> scripts, IndexCommand.Counts counts) = IndexCommand.Build(Harness.ScriptsRoot, tables, null);
        _output.WriteLine(IndexCommand.Summary(counts, TimeSpan.Zero));
        _output.WriteLine($"tables: quests {tables.HasQuests}, items {tables.HasItems}, shops {tables.HasShops}");

        Assert.Equal(0, counts.Failed);
        Assert.True(counts.WithItemDirect >= 1181, $"{counts.WithItemDirect} scripts name an item, below the 1,181 baseline");
        Assert.True(counts.WithItem > counts.WithItemDirect, "the one-hop pass found nothing more");

        ScriptFacts legion = Assert.Single(scripts, s => s.File.EndsWith("Legion/HeadOfTheLegionBeast.cs", StringComparison.Ordinal));
        Assert.Contains(legion.Quantities, q => q is { Item: "Essence of Treachery", Quantity: 300, From: ValueFrom.Default }
            && q.Where.EndsWith(".EssenceTreachery", StringComparison.Ordinal));
        ScriptFacts voidAuras = Assert.Single(scripts, s => s.File.EndsWith("VoidAuras/RetreiveVoidAuras.cs", StringComparison.Ordinal));
        Assert.Contains("Void Aura", voidAuras.Items.Keys);
    }
}

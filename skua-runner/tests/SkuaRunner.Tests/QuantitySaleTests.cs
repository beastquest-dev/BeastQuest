using System.Net.Sockets;
using System.Text.Json.Nodes;
using SkuaRunner.FakeHost;
using SkuaRunner.Protocol;
using SkuaRunner.Runtime;

namespace SkuaRunner.Tests;

public sealed class QuantitySaleTests
{
    [Theory]
    [InlineData(false, true, 10)]
    [InlineData(true, true, 1)]
    [InlineData(false, false, 500)]
    public void Both_selectors_forward_the_exact_count(bool byName, bool protect, int quantity)
    {
        var (trades, _) = Sell(false, protect, quantity, byName);
        var sale = Assert.Single(trades);
        Assert.Equal("Ore", sale["item"]!.GetValue<string>());
        Assert.Equal(quantity, sale["qty"]!.GetValue<int>());
    }

    [Theory]
    [InlineData(null, "unknown")]
    [InlineData(true, "is a favorite")]
    public void Partial_sales_respect_protection(bool? favorite, string reason)
    {
        var (trades, log) = Sell(favorite, true, 10);
        Assert.Empty(trades);
        Assert.Contains(log, line => line.Contains("Ore") && line.Contains(reason));
    }

    [Fact]
    public void Explicit_null_allows_a_quantity_when_protection_is_disabled()
    {
        var (trades, _) = Sell(null, false, 30);
        Assert.Equal(30, Assert.Single(trades)["qty"]!.GetValue<int>());
    }

    [Fact]
    public void Host_refusal_does_not_retry_without_the_count()
    {
        var (trades, _) = Sell(false, true, 10, refuse: true);
        Assert.Equal(10, Assert.Single(trades)["qty"]!.GetValue<int>());
    }

    [Theory]
    [InlineData(0)]
    [InlineData(-2)]
    [InlineData(501)]
    public void Invalid_counts_never_default_to_a_whole_sale(int quantity)
        => Assert.Empty(Sell(false, true, quantity).Trades);

    private static (List<JsonObject> Trades, List<string> Log) Sell(bool? favorite, bool protect, int quantity, bool byName = false, bool refuse = false)
    {
        FakeWorld world = new();
        world.AddItem(new FakeItem(7, "Ore", 500));
        List<JsonObject> trades = new();
        int[] pair = new int[2];
        Assert.Equal(0, UnitTests.socketpair(1, 1, 0, pair));
        Task server = Task.Run(() =>
        {
            using Socket socket = new(new SafeSocketHandle((IntPtr)pair[1], ownsHandle: true));
            using NetworkStream stream = new(socket);
            using StreamReader reader = new(stream);
            using StreamWriter writer = new(stream) { AutoFlush = true };
            reader.ReadLine();
            writer.WriteLine("""{"t":"hello","protocol":1,"server":"test","role":"script","caps":["read","script","trade"],"tab":4}""");
            while (reader.ReadLine() is string frame)
            {
                var request = JsonNode.Parse(frame)!;
                if (request["t"]!.ToString() != "req") continue;
                string op = request["op"]!.ToString();
                JsonObject args = request["params"] as JsonObject ?? new();
                JsonNode? value = op switch
                {
                    "commands" => JsonNode.Parse("""[{"id":"player.cooldowns"}]"""),
                    "shop.sell" => new JsonObject(),
                    _ => world.Command(op, args, CancellationToken.None)
                };
                if (op == "shop.sell")
                {
                    trades.Add(args);
                    if (refuse)
                    {
                        writer.WriteLine(new JsonObject
                        {
                            ["t"] = "res", ["id"] = request["id"]!.DeepClone(), ["ok"] = false,
                            ["error"] = new JsonObject { ["code"] = "insufficient", ["message"] = "Stack changed" }
                        }.ToJsonString());
                        continue;
                    }
                }
                if (op == "state" && value?["inventory"] is JsonArray rows)
                    rows.Last()!["favorite"] = favorite;
                writer.WriteLine(new JsonObject
                {
                    ["t"] = "res", ["id"] = request["id"]!.DeepClone(), ["ok"] = true, ["value"] = value
                }.ToJsonString());
            }
        });

        RuntimeSettings settings = new() { ScriptPath = "Sale.cs", ScriptsRoot = ".", DataDir = ".", EchoLogs = false };
        List<string> log;
        using (var connection = HostConnection.Connect(new HostEndpoint.InheritedFd(pair[0]), "test/1", TimeSpan.FromSeconds(5)))
        {
            var bot = new SkuaBot(new ScriptRuntime(settings, connection), "");
            bot.Wait.WAIT_SLEEP = 1;
            bot.ShopsImpl.ProtectFavorites = protect;
            if (refuse) Assert.Throws<HostErrorException>(() => bot.Shops.SellItem(7, quantity));
            else if (byName) bot.ShopsImpl.SellItem("Ore", quantity);
            else bot.Shops.SellItem(7, quantity);
            log = bot.Runtime.History("script");
        }
        server.GetAwaiter().GetResult();
        return (trades, log);
    }
}

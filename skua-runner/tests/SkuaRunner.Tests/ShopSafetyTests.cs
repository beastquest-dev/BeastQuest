using System.Net.Sockets;
using System.Text.Json.Nodes;
using SkuaRunner.FakeHost;
using SkuaRunner.Protocol;
using SkuaRunner.Runtime;

namespace SkuaRunner.Tests;

public sealed class ShopSafetyTests
{
    [Fact]
    public void Partial_sale_never_sends_a_whole_stack_even_without_favorite_protection()
    {
        using var shop = new ShopSession();
        shop.Bot.ShopsImpl.ProtectFavorites = false;
        shop.Bot.Shops.SellItem(7, 10);
        shop.Bot.ShopsImpl.SellItem("Ore", 10);
        Assert.Empty(shop.Trades);
        Assert.Contains(shop.Log, s => s.Contains("10") && s.Contains("whole stack"));
    }

    [Theory]
    [InlineData(true, "is a favorite")]
    [InlineData(null, "favorite status is unknown")]
    public void Protection_requires_an_explicit_negative_flag(bool? favorite, string why)
    {
        using var shop = new ShopSession(favorite);
        shop.Bot.Shops.SellItem(7);
        Assert.Empty(shop.Trades);
        Assert.Contains(shop.Log, s => s.Contains("Ore") && s.Contains(why));
    }

    [Fact]
    public void A_known_nonfavorite_can_be_sold_as_a_whole_stack()
    {
        using var shop = new ShopSession(false);
        shop.Bot.Shops.SellItem(7);
        Assert.StartsWith("shop.sell ", Assert.Single(shop.Trades));
    }

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public void Listing_id_selects_the_second_price_for_the_same_item(bool ensure)
    {
        using var shop = new ShopSession();
        if (ensure) shop.Bot.ShopsImpl.EnsureLoadAndBuyItem(42, 7, 102, 3);
        else shop.Bot.Shops.BuyItem(7, 102, 3);

        string command = Assert.Single(shop.Trades);
        Assert.StartsWith("shop.buy ", command);
        var args = JsonNode.Parse(command["shop.buy ".Length..])!.AsObject();
        Assert.Equal(7, args["item_id"]!.GetValue<int>());
        Assert.Equal(102, args["shop_item_id"]!.GetValue<int>());
        Assert.Equal(3, args["qty"]!.GetValue<int>());
        Assert.Equal("Ore", args["item"]!.GetValue<string>());
    }

    [Fact]
    public void Missing_listing_never_falls_back_to_name()
    {
        using var shop = new ShopSession();
        shop.Bot.Shops.BuyItem(7, 999);
        Assert.Empty(shop.Trades);
    }

    [Fact]
    public void A_sale_by_name_through_the_script_api_is_protected_like_one_by_id()
    {
        using var favorite = new ShopSession(true);
        favorite.Bot.Shops.SellItem("Ore");
        Assert.Empty(favorite.Trades);
        using var plain = new ShopSession(false);
        plain.Bot.Shops.SellItem("Ore");
        Assert.StartsWith("shop.sell ", Assert.Single(plain.Trades));
    }

    [Fact]
    public void A_purchase_that_cannot_happen_says_why()
    {
        using var shop = new ShopSession();
        shop.Bot.Shops.BuyItem("Dragon Egg");
        shop.Bot.Shops.BuyItem(7, 999);
        shop.Bot.Shops.BuyItem("Ore", 0);
        Assert.Empty(shop.Trades);
        Assert.Contains("Did not buy Dragon Egg: Mines (shop 42) does not sell it.", shop.Log);
        Assert.Contains("Did not buy item 7 (listing 999): Mines (shop 42) does not sell it.", shop.Log);
        Assert.Contains("Did not buy Ore: 0 is not a quantity.", shop.Log);
    }

    // The supplied host catalogue predates ID purchases and the optional favorite flag.
    // Use its world and the runner's real wire protocol with these two extensions.
    [Fact]
    public void The_CoreBots_buy_call_goes_through_shop_buy()
    {
        using ShopSession shop = new();
        dynamic order = new System.Dynamic.ExpandoObject();
        order.iSel = new { ItemID = 7, ShopItemID = 102 };
        order.iQty = 3;
        shop.Bot.Flash.CallGameFunction("world.sendBuyItemRequestWithQuantity", (System.Dynamic.ExpandoObject)order);
        Assert.Contains("shop.buy", Assert.Single(shop.Trades));
    }

    private sealed class ShopSession : IDisposable
    {
        private readonly FakeWorld _world = new();
        private readonly HostConnection _connection;
        private readonly Task _server;
        public SkuaBot Bot { get; }
        public IEnumerable<string> Trades => _world.SentCommands;
        public List<string> Log => Bot.Runtime.History("script");

        public ShopSession(bool? favorite = null)
        {
            _world.AddItem(new FakeItem(7, "Ore", 500));
            _world.Game["world"]!["shopinfo"] = JsonNode.Parse("""
                {"ShopID":42,"sName":"Mines","items":[
                    {"ItemID":7,"sName":"Ore","ShopItemID":101,"bCoins":1},
                    {"ItemID":7,"sName":"Ore","ShopItemID":102,"bCoins":0}]}
                """);
            int[] pair = new int[2];
            Assert.Equal(0, UnitTests.socketpair(1, 1, 0, pair));
            _server = Task.Run(() => Serve(pair[1], favorite));
            _connection = HostConnection.Connect(new HostEndpoint.InheritedFd(pair[0]), "test/1", TimeSpan.FromSeconds(5));
            RuntimeSettings settings = new() { ScriptPath = "Shop.cs", ScriptsRoot = ".", DataDir = ".", EchoLogs = false };
            Bot = new SkuaBot(new ScriptRuntime(settings, _connection), "");
            Bot.Wait.WAIT_SLEEP = 1;
        }

        private void Serve(int fd, bool? favorite)
        {
            using Socket socket = new(new SafeSocketHandle((IntPtr)fd, ownsHandle: true));
            using NetworkStream stream = new(socket);
            using StreamReader reader = new(stream);
            using StreamWriter writer = new(stream) { AutoFlush = true };
            reader.ReadLine();
            writer.WriteLine("""{"t":"hello","protocol":1,"server":"test","role":"script","caps":["read","script","trade","shop"],"tab":4}""");
            while (reader.ReadLine() is string line)
            {
                var request = JsonNode.Parse(line)!;
                if (request["t"]!.ToString() != "req") continue;
                string op = request["op"]!.ToString();
                JsonObject p = request["params"] as JsonObject ?? new();
                JsonNode? result = op switch
                {
                    "commands" => JsonNode.Parse("""[{"id":"player.cooldowns"}]"""),
                    "flash.call" => _world.Flash(p["fn"]!.ToString(), p["args"]!.AsArray()),
                    _ => _world.Command(op, p, CancellationToken.None),
                };
                if (op == "state" && favorite.HasValue && result?["inventory"] is JsonArray items)
                    items.Last()!["favorite"] = favorite.Value;
                writer.WriteLine(new JsonObject
                {
                    ["t"] = "res", ["id"] = request["id"]!.DeepClone(), ["ok"] = true, ["value"] = result
                }.ToJsonString());
            }
        }

        public void Dispose()
        {
            _connection.Dispose();
            _server.GetAwaiter().GetResult();
        }
    }
}

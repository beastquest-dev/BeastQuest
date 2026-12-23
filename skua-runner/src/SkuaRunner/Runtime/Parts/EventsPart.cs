using Skua.Core.Interfaces;
using Skua.Core.Models.Items;

namespace SkuaRunner.Runtime.Parts;

/// <summary>
/// The script-facing events. They are raised by <see cref="PacketRouter"/> on the runner's event thread,
/// one subscriber at a time, so a throwing handler cannot stop the others.
/// </summary>
[CoverMembersOf(typeof(IScriptEvent))]
internal sealed partial class EventsPart : BotPart, IScriptEvent
{
    public EventsPart(SkuaBot bot) : base(bot) { }

    public event ScriptStoppingHandler? ScriptStopping;
    public event LogoutEventHandler? Logout;
    public event AFKEventHandler? PlayerAFK;

    public event CellChangedEventHandler? CellChanged;
    public event MapChangedEventHandler? MapChanged;
    public event RunToAreaHandler? RunToArea;

    public event CounterAttackHandler? CounterAttack;
    public event MonsterKilledEventHandler? MonsterKilled;

    public event ItemAddedToBankHandler? ItemAddedToBank;
    public event ItemBoughtHandler? ItemBought;
    public event ItemDroppedHandler? ItemDropped;
    public event ItemSoldHandler? ItemSold;
    public event TryBuyItemHandler? TryBuyItem;

    public event QuestAcceptedEventHandler? QuestAccepted;
    public event QuestTurnInEventHandler? QuestTurnedIn;

    public event ExtensionPacketEventHandler? ExtensionPacketReceived;

    public void ClearHandlers()
    {
        (ScriptStopping, Logout, PlayerAFK) = (null, null, null);
        (CellChanged, MapChanged, RunToArea) = (null, null, null);
        (CounterAttack, MonsterKilled) = (null, null);
        (ItemAddedToBank, ItemBought, ItemDropped, ItemSold, TryBuyItem) = (null, null, null, null, null);
        (QuestAccepted, QuestTurnedIn) = (null, null);
        ExtensionPacketReceived = null;
    }

    private void Each<T>(T? handlers, string name, Action<T> invoke) where T : Delegate
    {
        if (handlers is null)
            return;
        foreach (T h in handlers.GetInvocationList().Cast<T>())
        {
            try
            {
                invoke(h);
            }
            catch (Exception e)
            {
                Runtime.LogWarning($"{name} handler failed: {e.GetType().Name}: {e.Message}");
            }
        }
    }

    internal void RaiseLogout() => Each(Logout, nameof(Logout), h => h());
    internal void RaiseMonsterKilled(int mapId) => Each(MonsterKilled, nameof(MonsterKilled), h => h(mapId));
    internal void RaiseQuestAccepted(int questId) => Each(QuestAccepted, nameof(QuestAccepted), h => h(questId));
    internal void RaiseQuestTurnedIn(int questId) => Each(QuestTurnedIn, nameof(QuestTurnedIn), h => h(questId));
    internal void RaiseMapChanged(string map) => Each(MapChanged, nameof(MapChanged), h => h(map));
    internal void RaiseCellChanged(string map, string cell, string pad) => Each(CellChanged, nameof(CellChanged), h => h(map, cell, pad));
    internal void RaiseExtensionPacket(object packet) => Each(ExtensionPacketReceived, nameof(ExtensionPacketReceived), h => h(packet));
    internal void RaisePlayerAFK() => Each(PlayerAFK, nameof(PlayerAFK), h => h());
    internal void RaiseTryBuyItem(int shopId, int itemId, int shopItemId) => Each(TryBuyItem, nameof(TryBuyItem), h => h(shopId, itemId, shopItemId));
    internal void RaiseCounterAttack(bool faded) => Each(CounterAttack, nameof(CounterAttack), h => h(faded));
    internal void RaiseItemDropped(ItemBase item, bool addedToInv, int quantityNow) => Each(ItemDropped, nameof(ItemDropped), h => h(item, addedToInv, quantityNow));
    internal void RaiseItemSold(int charItemId, int quantitySold, int currentQuantity, int cost, bool isAC) => Each(ItemSold, nameof(ItemSold), h => h(charItemId, quantitySold, currentQuantity, cost, isAC));
    internal void RaiseItemBought(int charItemId) => Each(ItemBought, nameof(ItemBought), h => h(charItemId));
    internal void RaiseItemAddedToBank(ItemBase item, int quantityNow) => Each(ItemAddedToBank, nameof(ItemAddedToBank), h => h(item, quantityNow));
    internal void RaiseRunToArea(string zone) => Each(RunToArea, nameof(RunToArea), h => h(zone));

    /// <summary>Runs the ScriptStopping handlers off the script thread, with a time limit.</summary>
    internal void RaiseScriptStopping(Exception? exception, TimeSpan limit)
    {
        ScriptStoppingHandler? handlers = ScriptStopping;
        if (handlers is null)
            return;
        Task task = Task.Run(() => Each(handlers, nameof(ScriptStopping), h => h(exception)));
        if (!task.Wait(limit))
            Runtime.LogWarning($"ScriptStopping handlers still running after {limit.TotalSeconds:0.#} s; continuing shutdown");
    }
}

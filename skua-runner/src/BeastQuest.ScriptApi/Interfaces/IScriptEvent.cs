namespace Skua.Core.Interfaces;

/// <summary>Scripts add and remove handlers. A handler that throws must not stop the others.</summary>
public interface IScriptEvent
{
    /// <summary>Every packet from the server. Handlers take a dynamic: packet["params"].type is "json" or "str", packet["params"].dataObj is the payload.</summary>
    event ExtensionPacketEventHandler? ExtensionPacketReceived;

    /// <summary>Raised before the script ends, with the exception that ended it, or null. Every handler returns a bool.</summary>
    event ScriptStoppingHandler? ScriptStopping;

    /// <summary>A boss announces an attack on a zone; the argument is the zone name ("A", "B" or "").</summary>
    event RunToAreaHandler? RunToArea;

    /// <summary>(item, addedToInv, quantityNow): a drop appeared, or an item went straight to the inventory.</summary>
    event ItemDroppedHandler? ItemDropped;

    /// <summary>The server marked the player as away.</summary>
    event AFKEventHandler? PlayerAFK;

    /// <summary>The map changed; the argument is the map name.</summary>
    event MapChangedEventHandler? MapChanged;

    /// <summary>(map, cell, pad) after the player changed cell.</summary>
    event CellChangedEventHandler? CellChanged;

    /// <summary>A monster died; the argument is its map id.</summary>
    event MonsterKilledEventHandler? MonsterKilled;

    /// <summary>A quest was turned in; the argument is its id.</summary>
    event QuestTurnInEventHandler? QuestTurnedIn;

    /// <summary>The player logged out.</summary>
    event LogoutEventHandler? Logout;

    /// <summary>A quest was asked for; the argument is its id. The server may still refuse.</summary>
    event QuestAcceptedEventHandler? QuestAccepted;

    /// <summary>(shopId, itemId, shopItemId): a purchase was asked for. The server may still refuse.</summary>
    event TryBuyItemHandler? TryBuyItem;

    /// <summary>The server confirmed a purchase; the argument is the id of the new copy.</summary>
    event ItemBoughtHandler? ItemBought;

    /// <summary>(charItemId, sold, left, price, inAC): the server confirmed a sale.</summary>
    event ItemSoldHandler? ItemSold;

    /// <summary>(item, quantityNow): an item went straight to the bank.</summary>
    event ItemAddedToBankHandler? ItemAddedToBank;

    /// <summary>A boss started to reflect damage (false) or stopped (true).</summary>
    event CounterAttackHandler? CounterAttack;
}

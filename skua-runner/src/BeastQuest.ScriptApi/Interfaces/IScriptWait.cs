namespace Skua.Core.Interfaces;

/// <summary>A timeout counts turns of WAIT_SLEEP, so 20 is about 2 seconds. Waits return true when the condition came, false on timeout, and end early when the script stops.</summary>
public interface IScriptWait
{
    /// <summary>Milliseconds of one turn, 100.</summary>
    int WAIT_SLEEP { get; set; }

    /// <summary>Waits until the function returns true.</summary>
    bool ForTrue(Func<bool> predicate, int timeout, int sleepOverride = -1);

    /// <summary>Same, and runs loopFunction on every turn.</summary>
    bool ForTrue(Func<bool> predicate, Action? loopFunction, int timeout, int sleepOverride = -1);

    /// <summary>Until the drop left the drop list. Returns at once when it is not there.</summary>
    bool ForPickup(string name, int timeout = 10);

    /// <summary>Same, by item id.</summary>
    bool ForPickup(int id, int timeout = 10);

    /// <summary>Until the drop appears.</summary>
    bool ForDrop(string name, int timeout = 10);

    /// <summary>Same, by item id.</summary>
    bool ForDrop(int id, int timeout = 10);

    /// <summary>Until the player is in that cell.</summary>
    bool ForCellChange(string name);

    /// <summary>Until that map is loaded. A room number after a dash is ignored.</summary>
    bool ForMapLoad(string name, int timeout = 20);

    /// <summary>Until the quest is in progress.</summary>
    bool ForQuestAccept(int id, int timeout = 14);

    /// <summary>Until the quest is no longer in progress.</summary>
    bool ForQuestComplete(int id, int timeout = 10);

    /// <summary>Until the server allows that action again.</summary>
    bool ForActionCooldown(GameActions action, int timeout = 40);

    /// <summary>Until a purchase is confirmed. Some scripts pass an item id here, which then counts as the timeout.</summary>
    bool ForItemBuy(int timeout = 10);

    /// <summary>Until a sale is confirmed.</summary>
    bool ForItemSell(int timeout = 10);

    /// <summary>Until the item is worn.</summary>
    bool ForItemEquip(string name, int timeout = 10);

    /// <summary>Same, by item id.</summary>
    bool ForItemEquip(int id, int timeout = 10);

    /// <summary>Until the item is in the backpack.</summary>
    bool ForBankToInventory(string name, int timeout = 14);

    /// <summary>Same, by item id.</summary>
    bool ForBankToInventory(int id, int timeout = 14);

    /// <summary>Until the item left the backpack.</summary>
    bool ForInventoryToBank(string name, int timeout = 14);

    /// <summary>Same, by item id.</summary>
    bool ForInventoryToBank(int id, int timeout = 14);

    /// <summary>Until the player is out of combat.</summary>
    bool ForCombatExit(int timeout = 10);

    /// <summary>Until the target died.</summary>
    bool ForMonsterDeath(int timeout = -1);

    /// <summary>Until a living monster of that name is in the cell.</summary>
    bool ForMonsterSpawn(string name, int timeout = 10);

    /// <summary>Same, by map id or kind id.</summary>
    bool ForMonsterSpawn(int id, int timeout = 10);

    /// <summary>While true, the shared limits below replace the timeout each wait was given.</summary>
    bool OverrideTimeout { get; set; }

    /// <summary>Waits until the player stands exactly there.</summary>
    bool ForPlayerPosition(int x, int y, int timeout = 10);

    /// <summary>Waits for full health and mana.</summary>
    bool ForFullyRested(int timeout = -1);

    /// <summary>Waits for the bank list.</summary>
    bool ForBankLoad(int timeout = 20);

    /// <summary>Waits for the quest's data.</summary>
    bool ForQuestLoad(int id, int timeout = 20);

    /// <summary>Waits until the skill can be used.</summary>
    bool ForSkillCooldown(int index, int timeout = 50);

    /// <summary>ForTrue without holding the thread. False for an error in the condition or a cancelled token.</summary>
    ValueTask<bool> ForTrueAsync(Func<bool> predicate, int timeout, int sleepOverride = -1, CancellationToken token = default);
}

using Newtonsoft.Json.Linq;
using Skua.Core.Interfaces;
using Skua.Core.Models;

namespace SkuaRunner.Runtime.Parts;

[CoverMembersOf(typeof(IScriptWait))]
internal sealed partial class WaitPart : BotPart, IScriptWait
{
    internal readonly AutoResetEvent ItemBought = new(false);
    internal readonly AutoResetEvent ItemSold = new(false);

    public WaitPart(SkuaBot bot) : base(bot) { }

    public int WAIT_SLEEP { get; set; } = 100;
    public bool OverrideTimeout { get; set; }
    public int PlayerActionTimeout { get; set; } = 15;
    public int MonsterActionTimeout { get; set; } = 15;
    public int MapActionTimeout { get; set; } = 25;
    public int DropActionTimeout { get; set; } = 10;
    public int ItemActionTimeout { get; set; } = 14;
    public int QuestActionTimeout { get; set; } = 14;
    public int GameActionTimeout { get; set; } = 40;

    private static string ActionKey(GameActions action)
    {
        string name = action.ToString();
        return action == GameActions.Transfer ? "tfer" : char.ToLowerInvariant(name[0]) + name[1..];
    }

    private int EventTime(int turns)
    {
        int limit = OverrideTimeout ? ItemActionTimeout : turns;
        return limit < 0 ? Timeout.Infinite : (int)Math.Min(int.MaxValue, (long)limit * WAIT_SLEEP);
    }

    private bool GameWait(Func<bool> predicate, int timeout, int shared, int delay = -1)
        => ForTrue(() => !Player.Playing || predicate(), OverrideTimeout ? shared : timeout, delay);

    private bool Poll(Func<bool> predicate, Action? step, int timeout, int delay, CancellationToken token)
    {
        for (int turn = 0; timeout <= 0 || turn < timeout; turn++)
        {
            if (token.IsCancellationRequested) return false;
            if (NextPause(predicate, step, delay) is not int interval) return true;
            Pause(interval);
        }
        return false;
    }

    // Both polling modes run the action only after a failed check, including the last turn.
    private int? NextPause(Func<bool> ready, Action? onMiss, int delay)
    {
        if (Bot.ShouldExit || ready()) return null;
        onMiss?.Invoke();
        return delay < 0 ? WAIT_SLEEP : delay;
    }

    private IScriptPlayer Player => Bot.Player;

    public bool ForPlayerPosition(int x, int y, int timeout = 10) => GameWait(() => Player.X == x && Player.Y == y, timeout, PlayerActionTimeout);

    public bool ForCombatExit(int timeout = 10) => GameWait(() => !Player.InCombat, timeout, PlayerActionTimeout);

    public bool ForMonsterDeath(int timeout = -1) => GameWait(() => { Bot.CombatImpl.UntargetSelf(); return Player.Target is not { Alive: true }; }, timeout, MonsterActionTimeout, 20);

    public bool ForMonsterSpawn(string name, int timeout = 10) => GameWait(() => Bot.Monsters.Exists(name), timeout, MonsterActionTimeout);

    public bool ForMonsterSpawn(int id, int timeout = 10) => GameWait(() => Bot.Monsters.Exists(id), timeout, MonsterActionTimeout);

    public bool ForFullyRested(int timeout = -1) => GameWait(() => Player.Health >= Player.MaxHealth && Player.Mana >= Player.MaxMana, timeout, PlayerActionTimeout);

    public bool ForMapLoad(string name, int timeout = 20)
    {
        string map = name.Split('-')[0];
        return GameWait(() => Bot.Map.Name.Equals(map, StringComparison.OrdinalIgnoreCase), timeout, MapActionTimeout)
            && GameWait(() => !Bot.MapImpl.Loading, timeout, MapActionTimeout);
    }

    public bool ForCellChange(string name) => GameWait(() => Player.Cell == name, 25, MapActionTimeout);

    public bool ForPickup(string name, int timeout = 10) => GameWait(() => !Bot.Drops.Exists(name), timeout, DropActionTimeout);

    public bool ForPickup(int id, int timeout = 10) => GameWait(() => !Bot.Drops.Exists(id), timeout, DropActionTimeout);

    public bool ForDrop(string name, int timeout = 10) => GameWait(() => Bot.Drops.Exists(name), timeout, DropActionTimeout);

    public bool ForDrop(int id, int timeout = 10) => GameWait(() => Bot.Drops.Exists(id), timeout, DropActionTimeout);

    public bool ForItemBuy(int timeout = 10) => WaitEvent(ItemBought, EventTime(timeout));
    public bool ForItemSell(int timeout = 10) => WaitEvent(ItemSold, EventTime(timeout));
    public bool ForBankLoad(int timeout = 20) => Bot.Bank.Loaded || (EventTime(timeout) != 0 && GameWait(() => Bot.Bank.Loaded, timeout, ItemActionTimeout));

    /// <summary>Waits for a router signal; wakes on stop and throws on the script thread like any wait.</summary>
    private bool WaitEvent(AutoResetEvent ev, int ms)
    {
        int hit = WaitHandle.WaitAny(new[] { ev, Runtime.StopToken.WaitHandle }, ms);
        Runtime.CheckScriptTermination();
        return hit == 0;
    }

    public bool ForItemEquip(int id, int timeout = 10) => GameWait(() => Bot.Inventory.IsEquipped(id), timeout, ItemActionTimeout);

    public bool ForItemEquip(string name, int timeout = 10) => GameWait(() => Bot.Inventory.GetItem(name) is null or { Equipped: true }, timeout, ItemActionTimeout);

    public bool ForBankToInventory(string name, int timeout = 14) => GameWait(() => Bot.Inventory.Contains(name), timeout, ItemActionTimeout, 50);

    public bool ForBankToInventory(int id, int timeout = 14) => GameWait(() => Bot.Inventory.Contains(id), timeout, ItemActionTimeout, 50);

    public bool ForBankToHouseInventory(string name, int timeout = 14) => GameWait(() => Bot.House.Contains(name), timeout, ItemActionTimeout, 50);

    public bool ForBankToHouseInventory(int id, int timeout = 14) => GameWait(() => Bot.House.Contains(id), timeout, ItemActionTimeout, 50);

    public bool ForInventoryToBank(string name, int timeout = 14) => GameWait(() => !Bot.Inventory.Contains(name), timeout, ItemActionTimeout, 50);

    public bool ForInventoryToBank(int id, int timeout = 14) => GameWait(() => !Bot.Inventory.Contains(id), timeout, ItemActionTimeout, 50);

    public bool ForHouseInventoryToBank(string name, int timeout = 14) => GameWait(() => !Bot.House.Contains(name), timeout, ItemActionTimeout, 100);

    public bool ForHouseInventoryToBank(int id, int timeout = 14) => GameWait(() => !Bot.House.Contains(id), timeout, ItemActionTimeout, 100);

    public bool ForQuestAccept(int id, int timeout = 14) => GameWait(() => Bot.Quests.IsInProgress(id), timeout, QuestActionTimeout, 50);

    public bool ForQuestComplete(int id, int timeout = 10) => GameWait(() => !Bot.Quests.IsInProgress(id), timeout, QuestActionTimeout, 50);

    public bool ForQuestLoad(int id, int timeout = 20) => GameWait(() => Host.FlashBool("isQuestLoaded", id), timeout, QuestActionTimeout);

    public bool ForQuestLoad(int startId, int endId, int timeout = 20) => GameWait(() => Bot.Quests.Tree.Any(q => q.ID >= startId && q.ID <= endId), timeout, QuestActionTimeout);

    public bool ForSkillCooldown(int index, int timeout = 50) => GameWait(() => Bot.Skills.CanUseSkill(index), timeout, PlayerActionTimeout);

    public bool For(Func<object> function, object value, int timeout = 10) => ForTrue(() => ReferenceEquals(function(), value), timeout);

    public ValueTask<bool> ForAsync(Func<object> function, object value, int timeout = 10, CancellationToken token = default) => ForTrueAsync(() => ReferenceEquals(function(), value), timeout, token: token);

    public bool ForTrue(Func<bool> predicate, int timeout, int sleepOverride = -1) => ForTrue(predicate, null, timeout, sleepOverride);

    public bool ForTrue(Func<bool> predicate, Action? loopFunction, int timeout, int sleepOverride = -1) => Poll(predicate, loopFunction, timeout, sleepOverride, default);

    public bool ForTrue(Func<bool> predicate, Action? loopFunction, int sleepOverride, CancellationToken token) => Poll(predicate, loopFunction, -1, sleepOverride, token);

    public ValueTask<bool> ForTrueAsync(Func<bool> predicate, int timeout, int sleepOverride = -1, CancellationToken token = default) => ForTrueAsync(predicate, null, timeout, sleepOverride, token);

    public async ValueTask<bool> ForTrueAsync(Func<bool> predicate, Action? loopFunction, int timeout, int sleepOverride = -1, CancellationToken token = default)
    {
        int? remaining = timeout > 0 ? timeout : null;
        try
        {
            while (NextPause(predicate, loopFunction, sleepOverride) is int interval)
            {
                await Task.Delay(interval, token).ConfigureAwait(false);
                if (--remaining == 0) return false;
            }
            return true;
        }
        catch (Exception)
        {
            // Script callbacks and cancelled pauses both signal an unsuccessful wait.
            return false;
        }
    }

    public bool ForActionCooldown(GameActions action, int timeout = 40) => ForActionCooldown(ActionKey(action), timeout);

    public bool ForActionCooldown(string action, int timeout = 40) => ForTrue(() => IsActionAvailable(action), OverrideTimeout ? GameActionTimeout : timeout);

    public bool IsActionAvailable(GameActions action) => IsActionAvailable(ActionKey(action));

    public bool IsActionAvailable(string action)
    {
        if (!Player.Playing) return false;
        if (Host.Offers("player.cooldowns"))
            return Host.CooldownLeft(c => c["locks_ms"]?[action]) == 0;
        // Older hosts expose the start timestamp and delay through the game object.
        var state = Fresh<JObject?>($"world.lock.{action}", null);
        return long.TryParse(state?["ts"]?.ToString(), out long start) &&
            int.TryParse(state?["cd"]?.ToString(), out int duration) &&
            DateTimeOffset.UtcNow.ToUnixTimeMilliseconds() - start >= duration;
    }
}

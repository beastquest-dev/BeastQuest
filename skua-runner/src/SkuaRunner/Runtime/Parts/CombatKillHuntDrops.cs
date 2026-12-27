using System.Text.Json.Nodes;
using Skua.Core.Interfaces;
using Skua.Core.Models.Items;
using Skua.Core.Models.Monsters;

namespace SkuaRunner.Runtime.Parts;

[CoverMembersOf(typeof(IScriptCombat))]
internal sealed partial class CombatPart : BotPart, IScriptCombat
{
    public CombatPart(SkuaBot bot) : base(bot) { }

    public bool EnableCounterHandler { get; set; }
    public bool StopAttacking { get; set; }

    public void ApproachTarget() => throw new NotAllowedException("not allowed by BeastQuest: Combat.ApproachTarget (world.approachTarget is not offered to scripts)");

    [Partial("does nothing: BeastQuest offers no self-untarget call and does not leave the player targeting itself")]
    public void UntargetSelf()
    {
    }

    public void CancelTarget() => Host.Soft("combat.cancel_target");

    public void CancelAutoAttack() => Host.Flash("cancelAutoAttack");

    public void Exit()
    {
        var player = Bot.Player;
        if (!player.InCombat) return;

        var position = (player.Cell, player.Pad);
        CancelAutoAttack();
        CancelTarget();
        // These are two direct movement requests, without the normal Jump action delay.
        for (int jump = 0; jump < 2; ++jump)
        {
            if (jump != 0) Pause(300);
            Host.Soft("map.jump", new JsonObject { ["cell"] = position.Cell, ["pad"] = position.Pad });
        }
        Bot.Wait.ForCombatExit();
    }

    private bool AttackMatching(Func<Monster, bool> matches)
    {
        if (StopAttacking) { CancelTarget(); return false; }
        var target = Bot.Monsters.CurrentAvailableMonsters.Where(matches).MinBy(m => m.HP);
        return target is not null && Host.FlashBool("attackMonsterByMonMapId", target.MapID);
    }

    public bool Attack(string name) => AttackMatching(m => name == "*" || m.Name.Contains(name.Trim(), StringComparison.OrdinalIgnoreCase));

    public bool Attack(Monster monster) => AttackMatching(m => m.MapID == monster.MapID);

    public bool Attack(int id) => AttackMatching(m => m.ID == id || m.MapID == id);

    [Partial("targets through BeastQuest's combat.attack, which also starts auto attack")]
    public bool SelectMonster(string name)
    {
        if (!Bot.Monsters.CurrentAvailableMonsters.Exists(m => m.Name.Trim().Equals(name.Trim(), StringComparison.OrdinalIgnoreCase)) && name != "*")
            return false;
        return Host.Soft("combat.attack", new JsonObject { ["monster"] = name }) is not null;
    }

    [Partial("targets through BeastQuest's combat.attack, which also starts auto attack")]
    public bool SelectMonster(int id)
    {
        Monster? mon = Bot.Monsters.CurrentAvailableMonsters.Find(m => m.MapID == id);
        return mon is not null && Host.FlashBool("attackMonsterByMonMapId", id);
    }

    public bool AttackPlayer(string name) => throw new NotAllowedException("not allowed by BeastQuest: Combat.AttackPlayer (PvP targeting is not offered to scripts)");

    /// <summary>Called by the packet router when the player dies or the script stops.</summary>
    internal void ResetStopAttacking() => StopAttacking = false;

    internal void OnCounterAttack(bool faded)
    {
        if (!EnableCounterHandler) return;
        StopAttacking = !faded;
        if (!faded) CancelAutoAttack();
    }
}

internal sealed class DropGoal(SkuaBot bot, string name, int quantity, bool temporary)
{
    private volatile bool _observed;
    private int Held => temporary ? bot.TempInv.GetQuantity(name) : bot.Inventory.GetQuantity(name);
    public bool Done => _observed || Held >= quantity;

    public void Observe(ItemBase item, bool added, int now)
    {
        if (item.Name != name) return;
        if (added ? item.Temp == temporary && now >= quantity : !temporary && Held + item.Quantity >= quantity)
            _observed = true;
    }
}

[CoverMembersOf(typeof(IScriptKill))]
internal sealed partial class KillPart : BotPart, IScriptKill
{
    private DropGoal? _goal;
    private string _cell = "", _pad = "";
    private volatile bool _returnToCell;

    public KillPart(SkuaBot bot) : base(bot) { }

    public void Player(string name) => Bot.Combat.AttackPlayer(name);

    public void Monster(string name) => KillByName(name, null);
    public void Monster(string name, CancellationToken? token) => KillByName(name, token);
    public void Monster(Monster monster) => Monster(monster, null);
    public void Monster(Monster monster, CancellationToken? token)
    {
        RestIfLow(token);
        Bot.Wait.ForMonsterSpawn(monster.MapID);
        if (token?.IsCancellationRequested != true && Bot.Combat.Attack(monster)) WaitForDeath(token);
    }
    public void Monster(int id) => KillById(id, null);
    public void Monster(int id, CancellationToken? token) => KillById(id, token);

    // The same numbers as BeastQuest's own rest between fights (bot/src/commands/combat.rs).
    private const int RestMs = 15_000, FightEndsMs = 1_000, RestHelped = 10, RestAgainMs = 120_000;
    private long _noRestUntil;

    /// <summary>
    /// Between fights, rests below <see cref="RuntimeSettings.RestBelow"/> percent health until full,
    /// attacked, or 15 s have passed. Does nothing in a run started without that setting, so a script
    /// a player runs keeps its own timing. A stop ends the wait at once.
    /// </summary>
    internal void RestIfLow(CancellationToken? token)
    {
        int below = Bot.Runtime.Settings.RestBelow;
        if (below <= 0 || Environment.TickCount64 < _noRestUntil || !Bot.Player.Playing) return;
        int before = HealthPercent();
        if (before <= 0 || before >= below) return;
        if (!RestWait(() => !Bot.Player.InCombat, FightEndsMs, 100, token) || !Bot.Player.Playing) return;
        Host.Flash("rest", true);
        RestWait(() => !Bot.Player.Playing || Bot.Player.InCombat || HealthPercent() >= 100, RestMs, 250, token);
        // A rest that gives nothing back (attacked at once, a map that hurts) is not tried before every fight.
        if (HealthPercent() < before + RestHelped) _noRestUntil = Environment.TickCount64 + RestAgainMs;
    }

    private int HealthPercent()
    {
        int max = Bot.Player.MaxHealth;
        return max <= 0 ? 0 : (int)(Math.Max(0, Bot.Player.Health) * 100L / max);
    }

    /// <summary>Waits for a condition; false when the time, the script or its token ran out first.</summary>
    private bool RestWait(Func<bool> done, int ms, int every, CancellationToken? token)
    {
        long until = Environment.TickCount64 + ms;
        while (!Bot.ShouldExit && token?.IsCancellationRequested != true)
        {
            if (done()) return true;
            if (Environment.TickCount64 >= until) return false;
            Pause(every);
        }
        return false;
    }

    private void KillByName(string name, CancellationToken? token)
    {
        RestIfLow(token);
        string[] names = name.Split('|', StringSplitOptions.TrimEntries | StringSplitOptions.RemoveEmptyEntries);
        Bot.Wait.ForTrue(() => token?.IsCancellationRequested == true || names.Any(Bot.Monsters.Exists), 10);
        foreach (string target in names)
        {
            if (token?.IsCancellationRequested == true || Bot.ShouldExit) break;
            if (!Bot.Combat.Attack(target)) continue;
            WaitForDeath(token);
            break;
        }
    }

    private void KillById(int id, CancellationToken? token)
    {
        RestIfLow(token);
        Bot.Wait.ForMonsterSpawn(id);
        if (token?.IsCancellationRequested != true && Bot.Combat.Attack(id)) WaitForDeath(token);
    }

    private void WaitForDeath(CancellationToken? token)
    {
        Pause(Bot.Options.ActionDelay);
        if (token is null) Bot.Wait.ForMonsterDeath();
        else Bot.Wait.ForTrue(() => token.Value.IsCancellationRequested || !Bot.Player.Playing || !Bot.Player.HasTarget, -1, 20);
    }

    public void ForItem(string name, string item, int quantity, bool tempItem = false)
    {
        _returnToCell = false;
        _cell = Bot.Player.Cell;
        _pad = Bot.Player.Pad;
        Bot.Events.CellChanged += OnCellChanged;
        _goal = new DropGoal(Bot, item, quantity, tempItem);
        Bot.Events.ItemDropped += OnItemDropped;
        try
        {
            while (!_goal.Done && !Bot.ShouldExit)
            {
                if (_returnToCell || Bot.Player.Cell != _cell)
                {
                    _returnToCell = false;
                    Bot.Map.Jump(_cell, _pad);
                }
                KillByName(name, null);
                if (!_goal.Done) Pause(50);
            }
        }
        finally
        {
            Bot.Events.CellChanged -= OnCellChanged;
            Bot.Events.ItemDropped -= OnItemDropped;
            _goal = null;
        }
    }

    private void OnCellChanged(string map, string cell, string pad) => _returnToCell = cell != _cell;

    private void OnItemDropped(ItemBase drop, bool addedToInv, int quantityNow) => _goal?.Observe(drop, addedToInv, quantityNow);

    public void ForItem(IEnumerable<string> names, string item, int quantity, bool tempItem = false) => ForItem(string.Join('|', names), item, quantity, tempItem);

    public void ForItems(string name, IEnumerable<string> items, IEnumerable<int> quantities, bool tempItems = false)
    {
        foreach (var (item, quantity) in items.Zip(quantities))
            ForItem(name, item, quantity, tempItems);
    }

    public void ForItems(string name, IEnumerable<string> items, IEnumerable<int> quantities, IEnumerable<bool> tempItems)
    {
        foreach (var (item, quantity, temp) in items.Zip(quantities, tempItems))
            ForItem(name, item, quantity, temp);
    }

    public void ForItems(IEnumerable<string> names, IEnumerable<string> items, IEnumerable<int> quantities, bool tempItems = false) => ForItems(string.Join('|', names), items, quantities, tempItems);

    public void ForItems(IEnumerable<string> names, IEnumerable<string> items, IEnumerable<int> quantities, IEnumerable<bool> tempItems) => ForItems(string.Join('|', names), items, quantities, tempItems);
}

[CoverMembersOf(typeof(IScriptHunt))]
internal sealed partial class HuntPart : BotPart, IScriptHunt
{
    private DropGoal? _goal;
    private long _lastJump;
    private string _reported = "";

    public HuntPart(SkuaBot bot) : base(bot) { }

    public void Monster(string name) => HuntByName(name, null);
    public void Monster(string name, CancellationToken? token) => HuntByName(name, token);
    public void Monster(int id) => HuntById(id, null);
    public void Monster(int id, CancellationToken? token) => HuntById(id, token);
    public void Monster(Monster monster) => HuntById(monster.ID, null);
    public void Monster(Monster monster, CancellationToken? token) => HuntById(monster.ID, token);

    private static bool Cancelled(CancellationToken? token) => token?.IsCancellationRequested ?? false;

    /// <summary>
    /// Says once per search that the map has no such monster at all. The search goes on, since some monsters
    /// only appear later; one that is merely dead is on the map and says nothing.
    /// </summary>
    private void ReportAbsent(string wanted, long since, Func<Monster, bool> matches)
    {
        string map = Bot.Map.Name, key = $"{map}|{wanted}";
        if (_reported == key || Environment.TickCount64 - since < AbsentNoteMs || !Bot.Map.Loaded || Bot.Monsters.MapMonsters.Any(matches)) return;
        _reported = key;
        Bot.Log($"Still looking for {wanted}: there is no such monster on {map}. The script may be on the wrong map, or a quest may have to open it first.");
    }

    /// <summary>How long a hunt looks before it says the monster is not on the map.</summary>
    internal int AbsentNoteMs { get; set; } = 5000;

    private void SpacedJump(string cell)
    {
        if (cell == Bot.Player.Cell) return;
        long delay = _lastJump + Bot.Options.HuntDelay - Environment.TickCount64;
        if (delay > 0) Pause((int)delay);
        _lastJump = Environment.TickCount64;
        Bot.Map.Jump(cell, "Left");
    }

    private void HuntByName(string name, CancellationToken? token)
    {
        // Before choosing a monster: it may be gone after a rest.
        Bot.KillImpl.RestIfLow(token);
        string[] names = name.Split('|', StringSplitOptions.TrimEntries | StringSplitOptions.RemoveEmptyEntries);
        long since = Environment.TickCount64;
        while (!Cancelled(token) && !Bot.ShouldExit && _goal?.Done != true)
        {
            var cells = Bot.MonstersImpl.LivingCells(names);
            if (cells.Count != 0)
            {
                if (!cells.Contains(Bot.Player.Cell)) SpacedJump(cells[0]);
                Bot.KillImpl.Monster(name, token);
                return;
            }
            ReportAbsent(string.Join(" or ", names), since, m => names.Contains("*") || names.Contains(m.Name.Trim(), StringComparer.OrdinalIgnoreCase));
            Pause(100);
        }
    }

    private void HuntById(int id, CancellationToken? token)
    {
        Bot.KillImpl.RestIfLow(token);
        long since = Environment.TickCount64;
        while (!Cancelled(token) && !Bot.ShouldExit)
        {
            // A kind of monster first; when the map has no such kind, the number is one monster's place on the map.
            var all = Bot.Monsters.MapMonsters;
            var match = (all.Exists(m => m.ID == id) ? all.FindAll(m => m.ID == id) : all.FindAll(m => m.MapID == id)).Find(m => m.Alive);
            if (match is not null)
            {
                SpacedJump(match.Cell);
                Bot.KillImpl.Monster(match, token);
                return;
            }
            ReportAbsent($"monster {id}", since, m => m.ID == id || m.MapID == id);
            Pause(100);
        }
    }

    public void ForItem(string name, string item, int quantity, bool tempItem = false)
    {
        _goal = new DropGoal(Bot, item, quantity, tempItem);
        Bot.Events.ItemDropped += OnItemDropped;
        try
        {
            while (!_goal.Done && !Bot.ShouldExit)
            {
                HuntByName(name, null);
                if (!_goal.Done) Pause(50);
            }
        }
        finally
        {
            Bot.Events.ItemDropped -= OnItemDropped;
            _goal = null;
        }
    }

    private void OnItemDropped(ItemBase drop, bool addedToInv, int quantityNow) => _goal?.Observe(drop, addedToInv, quantityNow);

    public void ForItem(IEnumerable<string> names, string item, int quantity, bool tempItem = false) => ForItem(string.Join('|', names), item, quantity, tempItem);

    public void ForItems(string name, IEnumerable<string> items, IEnumerable<int> quantities, bool tempItems = false)
    {
        foreach (var (item, quantity) in items.Zip(quantities))
            ForItem(name, item, quantity, tempItems);
    }

    public void ForItems(string name, IEnumerable<string> items, IEnumerable<int> quantities, IEnumerable<bool> tempItems)
    {
        foreach (var (item, quantity, temp) in items.Zip(quantities, tempItems))
            ForItem(name, item, quantity, temp);
    }

    public void ForItems(IEnumerable<string> names, IEnumerable<string> items, IEnumerable<int> quantities, bool tempItems = false) => ForItems(string.Join('|', names), items, quantities, tempItems);

    public void ForItems(IEnumerable<string> names, IEnumerable<string> items, IEnumerable<int> quantities, IEnumerable<bool> tempItems) => ForItems(string.Join('|', names), items, quantities, tempItems);
}

[CoverMembersOf(typeof(IScriptDrop))]
internal sealed partial class DropPart : BotPart, IScriptDrop
{
    private readonly object _lock = new();
    private readonly List<string> _toPickup = new();
    private readonly List<int> _toPickupIds = new();
    private Thread? _thread;
    private CancellationTokenSource? _cts;

    public DropPart(SkuaBot bot) : base(bot) { }

    public int Interval { get; set; }
    public bool RejectElse { get; set; }
    public bool Enabled => _thread is { IsAlive: true } && _cts is { IsCancellationRequested: false };

    public IEnumerable<string> ToPickup
    {
        get { lock (_lock) return _toPickup.ToList(); }
    }

    public IEnumerable<int> ToPickupIDs
    {
        get { lock (_lock) return _toPickupIds.ToList(); }
    }

    /// <summary>The drops waiting in the drop list, from BeastQuest's packet-fed state (no game calls).</summary>
    public IEnumerable<ItemBase> CurrentDropInfos
    {
        get
        {
            List<ItemBase> drops = new();
            foreach (JsonNode? d in Host.Drops)
            {
                if (d is null)
                    continue;
                drops.Add(new ItemBase
                {
                    ID = GameHost.Int(d, "id"),
                    Name = GameHost.Str(d, "name"),
                    Quantity = GameHost.Int(d, "qty"),
                    Coins = GameHost.Bool(d, "ac"),
                    CategoryString = GameHost.Str(d, "category"),
                    Temp = GameHost.Bool(d, "temp"),
                });
            }
            return drops;
        }
    }

    public IEnumerable<string> CurrentDrops => CurrentDropInfos.Select(d => d.Name.Trim()).ToList();

    private void Take(ItemBase? drop)
    {
        if (drop is not null && Bot.Inventory.HasSpaceFor(drop, drop.Quantity))
            Host.Soft("drops.pickup", new JsonObject { ["id"] = drop.ID });
    }

    private void RejectWhere(Func<ItemBase, bool> reject, bool skipWait = false)
    {
        foreach (var drop in CurrentDropInfos.Where(reject))
        {
            Host.Soft("drops.reject", new JsonObject { ["id"] = drop.ID });
            if (!skipWait) Bot.Wait.ForPickup(drop.ID);
        }
    }

    public void Pickup(string name) => Take(CurrentDropInfos.FirstOrDefault(d => d.Name.Trim().Equals(name.Trim(), StringComparison.OrdinalIgnoreCase)));

    public void Pickup(int id) => Take(CurrentDropInfos.FirstOrDefault(d => d.ID == id));

    public void Pickup(params string[] names) => PickupNames(names, CancellationToken.None);
    public void Pickup(params int[] ids) => PickupIds(ids, CancellationToken.None);
    public void PickupAll(bool skipWait = false) => PickupAllCore(skipWait, CancellationToken.None);

    private void PickupNames(IEnumerable<string> names, CancellationToken token) =>
        Collect(names.Select(n => n.Trim()), item => item.Name.Trim(), StringComparer.OrdinalIgnoreCase, token);

    private void PickupIds(IEnumerable<int> ids, CancellationToken token) =>
        Collect(ids, item => item.ID, EqualityComparer<int>.Default, token);

    private void Collect<TKey>(IEnumerable<TKey> requests, Func<ItemBase, TKey> key,
        IEqualityComparer<TKey> comparer, CancellationToken token)
    {
        foreach (var request in requests)
        {
            if (Bot.ShouldExit || token.IsCancellationRequested) break;
            var found = CurrentDropInfos.FirstOrDefault(drop => comparer.Equals(key(drop), request));
            if (found is null) continue;
            Take(found);
            AwaitDropRemoval(found.ID, token);
        }
    }

    private void PickupAllCore(bool skipWait, CancellationToken token)
    {
        foreach (var drop in CurrentDropInfos)
        {
            if (token.IsCancellationRequested || Bot.ShouldExit) return;
            Take(drop);
            if (!skipWait) AwaitDropRemoval(drop.ID, token);
        }
    }

    private void AwaitDropRemoval(int id, CancellationToken token)
    {
        for (int i = 0; i < 10 && !Bot.ShouldExit && Bot.Drops.Exists(id); i++)
            if (token.WaitHandle.WaitOne(Bot.Wait.WAIT_SLEEP)) return;
    }

    private void CollectCoinDrops(CancellationToken token) => PickupIds(CurrentDropInfos.Where(i => i.Coins).Select(i => i.ID).ToArray(), token);

    public void RejectExcept(params string[] names) => KeepNamedDrops(names);

    public void RejectExcept(params int[] ids) => RejectWhere(d => !ids.Contains(d.ID));

    public void RejectAll(bool skipWait = false) => RejectWhere(_ => true, skipWait);

    private void KeepNamedDrops(IEnumerable<string> names) => RejectWhere(d => !names.Contains(d.Name.Trim(), StringComparer.OrdinalIgnoreCase));

    public void Add(params string[] names)
    {
        lock (_lock)
            foreach (string name in names.Select(n => n.Trim()))
                if (!_toPickup.Contains(name, StringComparer.OrdinalIgnoreCase)) _toPickup.Add(name);
    }

    public void Add(params int[] ids)
    {
        lock (_lock)
            foreach (int id in ids)
                if (!_toPickupIds.Contains(id)) _toPickupIds.Add(id);
    }

    public void Remove(params string[] names)
    {
        lock (_lock) _toPickup.RemoveAll(n => names.Any(s => n.Equals(s.Trim(), StringComparison.OrdinalIgnoreCase)));
    }

    public void Remove(params int[] ids)
    {
        lock (_lock) _toPickupIds.RemoveAll(ids.Contains);
    }

    public void Clear()
    {
        lock (_lock)
        {
            _toPickup.Clear();
            _toPickupIds.Clear();
        }
    }

    public void Start()
    {
        if (Enabled)
            return;
        Stop();
        CancellationTokenSource cts = new();
        _cts = cts;
        _thread = new Thread(() => Loop(cts.Token)) { Name = "skua-drops", IsBackground = true };
        _thread.Start();
    }

    private Thread? Cancel()
    {
        var thread = _thread;
        _cts?.Cancel();
        _cts = null;
        _thread = null;
        return thread == Thread.CurrentThread ? null : thread;
    }

    public void Stop() => Cancel()?.Join(200);

    public ValueTask StopAsync()
    {
        var thread = Cancel();
        return thread is null ? ValueTask.CompletedTask : new ValueTask(Task.Run(() => thread.Join(2000)));
    }

    private void Loop(CancellationToken token)
    {
        try
        {
            while (!token.IsCancellationRequested && !Bot.ShouldExit)
            {
                if (Bot.Player.Playing && Host.Drops.Count > 0)
                {
                    if (Bot.Options.AcceptAllDrops) PickupAllCore(false, token);
                    else
                    {
                        if (Bot.Options.AcceptACDrops) CollectCoinDrops(token);
                        if (!Bot.Options.RejectAllDrops)
                        {
                            PickupNames(ToPickup, token);
                            PickupIds(ToPickupIDs, token);
                        }
                        if (token.IsCancellationRequested || Bot.ShouldExit) return;
                        if (Bot.Options.RejectAllDrops || RejectElse)
                            RejectWhere(d => !(Bot.Options.AcceptACDrops && d.Coins) &&
                                (Bot.Options.RejectAllDrops || (!ToPickupIDs.Contains(d.ID) &&
                                !ToPickup.Contains(d.Name.Trim(), StringComparer.OrdinalIgnoreCase))), true);
                    }
                }
                if (token.WaitHandle.WaitOne(Math.Max(1, 1000 + Interval))) break;
            }
        }
        catch (OperationCanceledException) { }
        catch (Exception e) { Runtime.LogWarning($"Drop pickup stopped: {e.Message}"); }
    }
}

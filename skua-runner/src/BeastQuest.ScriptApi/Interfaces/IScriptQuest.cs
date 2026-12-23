namespace Skua.Core.Interfaces;

/// <summary>Quests.</summary>
public interface IScriptQuest
{
    /// <summary>Every quest loaded so far.</summary>
    List<Quest> Tree { get; }

    /// <summary>Accepted quests.</summary>
    List<Quest> Active { get; }

    /// <summary>Ids being repeated automatically.</summary>
    IEnumerable<int> Registered { get; }

    /// <summary>Loads quests from the server into Tree.</summary>
    void Load(params int[] ids);

    /// <summary>Loads one quest, waits for it, and returns it or null.</summary>
    Quest? EnsureLoad(int id);

    /// <summary>Looks in Tree only; does not load.</summary>
    bool TryGetQuest(int id, out Quest? quest);

    /// <summary>Accepts a quest once.</summary>
    bool Accept(int id);

    /// <summary>Accepts and retries until the quest is in progress.</summary>
    bool EnsureAccept(int id);

    /// <summary>Turns a quest in once. itemId picks a choice reward.</summary>
    bool Complete(int id, int itemId = -1, bool special = false);

    /// <summary>Turns in and retries. True on success.</summary>
    bool EnsureComplete(int id, int itemId = -1, bool special = false);

    /// <summary>Same, for several quests.</summary>
    void EnsureComplete(params int[] ids);

    /// <summary>Stops repeating these quests.</summary>
    void UnregisterQuests(params int[] ids);

    /// <summary>Makes this client treat the quest's story line as reached, so its map opens. Client side only.</summary>
    bool UpdateQuest(int id);

    /// <summary>Same, by story slot and value.</summary>
    void UpdateQuest(int value, int slot);

    /// <summary>Accepted and not turned in.</summary>
    bool IsInProgress(int id);

    /// <summary>Accepted and all turn-in items are held.</summary>
    bool CanComplete(int id);

    /// <summary>Same as CanComplete, counting the items itself instead of asking the game.</summary>
    bool CanCompleteFullCheck(int id);

    /// <summary>The player may accept it now (daily limit, story, member, level, class and faction).</summary>
    bool IsAvailable(int id);

    /// <summary>The story reached this quest.</summary>
    bool IsUnlocked(int id);

    /// <summary>Same, for a loaded quest.</summary>
    bool IsUnlocked(Quest quest);

    /// <summary>The story passed this quest.</summary>
    bool HasBeenCompleted(int id);

    /// <summary>A daily, weekly or monthly quest was already done in its period.</summary>
    bool IsDailyComplete(int id);

    /// <summary>Same, for a loaded quest.</summary>
    bool IsDailyComplete(Quest quest);
}

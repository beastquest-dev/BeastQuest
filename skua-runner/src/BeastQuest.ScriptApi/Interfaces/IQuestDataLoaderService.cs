namespace Skua.Core.Interfaces;

/// <summary>Resolved with Ioc.Default.GetRequiredService. Reads and refreshes the quest cache file.</summary>
public interface IQuestDataLoaderService
{
    /// <summary>Reads a quest file.</summary>
    Task<List<QuestData>> GetFromFileAsync(string fileName);

    /// <summary>Refreshes the quest file.</summary>
    Task<List<QuestData>> UpdateAsync(string fileName, bool all, IProgress<string>? progress, CancellationToken token);

    /// <summary>Refreshes the quests from start to end.</summary>
    Task<List<QuestData>> UpdateRangeAsync(string fileName, int start, int end, IProgress<string>? progress, CancellationToken token);
}

namespace Skua.Core.Interfaces;

/// <summary>Saved accounts and their tags.</summary>
public interface IScriptAccounts
{
    /// <summary>Every saved account with its password and tags.</summary>
    List<ManagedAccount> GetAllAccounts();

    /// <summary>Adds a tag to the current account.</summary>
    bool AddTag(string tag);

    /// <summary>Adds tags to the named account.</summary>
    bool AddTags(string username, params string[] tags);

    /// <summary>Removes a tag from the current account.</summary>
    bool RemoveTag(string tag);

    /// <summary>Removes tags from the current account.</summary>
    void RemoveTags(params string[] tags);

    /// <summary>Removes tags from the named account.</summary>
    bool RemoveTags(string username, params string[] tags);

    /// <summary>Removes every tag of the current account.</summary>
    void ClearTags();

    /// <summary>True when the current account has the tag, ignoring case.</summary>
    bool HasTag(string tag);

    /// <summary>The tags of the named account.</summary>
    List<string> GetTags(string username);
}

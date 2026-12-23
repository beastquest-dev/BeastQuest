namespace Skua.Core.Models;

/// <summary>The button pressed in a message box.</summary>
public sealed class DialogResult(string text, int value)
{
    /// <summary>The answer when the box was closed without a choice.</summary>
    public static DialogResult Cancelled { get; } = new("Cancel", -1);

    /// <summary>The button's label.</summary>
    public string Text { get; } = text;

    /// <summary>The button's position, from 0.</summary>
    public int Value { get; } = value;
}

/// <summary>Actions the server rate-limits.</summary>
public enum GameActions
{
    AcceptQuest,
    BuyItem,
    DoIA,
    EquipItem,
    GetMapItem,
    LoadEnhShop,
    LoadHairShop,
    LoadShop,
    Rest,
    SellItem,
    Transfer,
    TryQuestComplete,
    UnequipItem,
    Who,
}

/// <summary>The client's logs.</summary>
public enum LogType
{
    Debug,
    Flash,
    /// <summary>Lines written by Bot.Log.</summary>
    Script,
}

/// <summary>Folders and files of the client.</summary>
public static class ClientFileSources
{
    /// <summary>Environment variable naming the folder that stands in for the user's application data.</summary>
    public const string DataDirVariable = "SKUA_RUNNER_DATA_DIR";

    /// <summary>Base folder.</summary>
    public static string SkuaDIR => Path.Combine(
        Environment.GetEnvironmentVariable(DataDirVariable) is { Length: > 0 } dir
            ? dir
            : Environment.GetFolderPath(Environment.SpecialFolder.ApplicationData, Environment.SpecialFolderOption.DoNotVerify),
        "Skua");

    /// <summary>Folder of the community scripts.</summary>
    public static string SkuaScriptsDIR => Path.Combine(SkuaDIR, "Scripts");

    /// <summary>Folder of saved script options.</summary>
    public static string SkuaOptionsDIR => Path.Combine(SkuaDIR, "options");

    /// <summary>The quest data file.</summary>
    public static string SkuaQuestsFile => Path.Combine(SkuaDIR, "Quests.txt");

    /// <summary>The saved rotations by class.</summary>
    public static string SkuaAdvancedSkillsFile => Path.Combine(SkuaDIR, "AdvancedSkills.json");
}

/// <summary>A saved login.</summary>
public class ManagedAccount
{
    public string Username { get; init; } = string.Empty;
    public string Password { get; init; } = string.Empty;
    public List<string> Tags { get; init; } = new();
}

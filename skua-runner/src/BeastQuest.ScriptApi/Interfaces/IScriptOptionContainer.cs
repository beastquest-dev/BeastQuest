namespace Skua.Core.Interfaces;

/// <summary>Values of the options a script declares.</summary>
public interface IScriptOptionContainer
{
    /// <summary>The options of the script's "Options" field.</summary>
    List<IOption> Options { get; }

    /// <summary>Options of the fields named in the script's "MultiOptions" string array, by field name.</summary>
    Dictionary<string, List<IOption>> MultipleOptions { get; }

    /// <summary>Value of a plain option. T is bool, int, string or an enum. An unknown name gives the default of T.</summary>
    T? Get<T>(string name);

    /// <summary>Value of an option in a MultiOptions category.</summary>
    T? Get<T>(string category, string name);

    /// <summary>Value of that option object.</summary>
    T? Get<T>(IOption option);

    /// <summary>Stores a value for a plain option.</summary>
    void Set(string name, object value);

    /// <summary>Shows the options window and waits until the user closes it.</summary>
    void Configure();
}

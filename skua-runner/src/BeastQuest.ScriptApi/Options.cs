namespace Skua.Core.Options;

/// <summary>One option of any type.</summary>
public interface IOption
{
    /// <summary>Key.</summary>
    string Name { get; }

    /// <summary>Label shown to the user.</summary>
    string DisplayName { get; }

    /// <summary>Help text.</summary>
    string Description { get; }

    /// <summary>typeof(T) of the option.</summary>
    Type Type { get; }

    /// <summary>The value it starts with.</summary>
    object? DefaultValue { get; }

    /// <summary>True when the value is not saved.</summary>
    bool Transient { get; }

    /// <summary>"Options", or the name of the further option list it came from. The client sets it.</summary>
    string Category { get; set; }
}

/// <summary>One option of type T: bool, int, string or an enum. The name " " makes a line of text.</summary>
public class Option<T>(string name, string displayName, string description, T? defaultValue = default, bool transient = false) : IOption
{
    public string Name { get; } = name;
    public string DisplayName { get; } = displayName;
    public string Description { get; } = description;
    public T? DefaultValue { get; } = defaultValue;
    public bool Transient { get; } = transient;
    public Type Type => typeof(T);
    public string Category { get; set; } = "Options";
    object? IOption.DefaultValue => DefaultValue;

    public override string ToString() => DisplayName;
}

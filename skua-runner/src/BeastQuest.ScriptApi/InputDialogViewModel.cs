namespace Skua.Core.ViewModels;

/// <summary>A dialog that asks for one line of text.</summary>
public class InputDialogViewModel(string title, string dialogHint, string textBoxHint, bool numericInputOnly)
{
    public InputDialogViewModel(string title, string dialogHint, bool numericInputOnly = true)
        : this(title, dialogHint, string.Empty, numericInputOnly) { }

    public string Title { get; } = title;

    /// <summary>The question.</summary>
    public string Content { get; } = dialogHint;

    /// <summary>A hint for the text field.</summary>
    public string Hint { get; } = textBoxHint;

    /// <summary>Digits only.</summary>
    public bool Numeric { get; } = numericInputOnly;

    /// <summary>What the user typed.</summary>
    public string DialogTextInput { get; set; } = string.Empty;
}

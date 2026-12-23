using System.Text.Json.Nodes;
using Skua.Core.Interfaces;
using Skua.Core.ViewModels;
using SkuaRunner.Protocol;

namespace SkuaRunner.Runtime;

internal sealed class DialogService(SkuaBot bot) : IDialogService
{
    public bool? ShowDialog<T>(T viewModel) where T : class => Ask(viewModel);

    private bool Ask(object model)
    {
        ScriptRuntime runtime = bot.Runtime;
        if (model is not InputDialogViewModel input)
        {
            runtime.Log("script", $"{Path.GetFileName(runtime.Settings.ScriptPath)}: ShowDialog cancelled. Only text questions are supported.");
            return false;
        }
        string text = string.Join("\n\n", new[] { input.Title, input.Content, input.Hint }
            .Where(part => !string.IsNullOrWhiteSpace(part)));
        JsonObject request = new() { ["text"] = text, ["default"] = input.DialogTextInput, ["numeric"] = input.Numeric };
        JsonObject? reply = bot.AskPanel("ui.input", request);
        if (reply?["text"] is not JsonValue value || !value.TryGetValue(out string? answer) || answer is null)
            return false;
        if (input.Numeric && (answer.Length is < 1 or > 9 || !answer.All(char.IsAsciiDigit)))
            return false;
        input.DialogTextInput = answer;
        return true;
    }
}

/// <summary>Never open a picker, inspect a path, or enumerate script-supplied contents.</summary>
internal sealed class FileDialogService(ScriptRuntime runtime) : IFileDialogService
{
    private string? Cancel([System.Runtime.CompilerServices.CallerMemberName] string call = "")
    {
        runtime.Log("script", $"{Path.GetFileName(runtime.Settings.ScriptPath)}: {call} cancelled. Scripts cannot open file dialogs.");
        return null;
    }

    public string? OpenFile(string initialDirectory, string filters) => Cancel();
    public string? OpenFolder(string initialDirectory) => Cancel();
}

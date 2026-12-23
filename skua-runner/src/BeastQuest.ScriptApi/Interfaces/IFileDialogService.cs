namespace Skua.Core.Interfaces;

/// <summary>Resolved with Ioc.Default.GetRequiredService.</summary>
public interface IFileDialogService
{
    /// <summary>File picker; the chosen path or null. Filters look like "Skua Script (*.cs)|*.cs".</summary>
    string? OpenFile(string initialDirectory, string filters);

    /// <summary>Folder picker; the chosen path or null.</summary>
    string? OpenFolder(string initialDirectory);
}

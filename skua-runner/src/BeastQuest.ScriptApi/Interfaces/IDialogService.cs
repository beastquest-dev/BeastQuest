namespace Skua.Core.Interfaces;

/// <summary>Resolved with Ioc.Default.GetRequiredService.</summary>
public interface IDialogService
{
    /// <summary>Shows the dialog for that view model. True when confirmed.</summary>
    bool? ShowDialog<T>(T viewModel) where T : class;
}

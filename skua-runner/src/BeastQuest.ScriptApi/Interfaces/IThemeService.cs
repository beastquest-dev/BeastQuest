namespace Skua.Core.Interfaces;

/// <summary>Resolved with Ioc.Default.GetRequiredService.</summary>
public interface IThemeService
{
    /// <summary>Client window theme. CoreBots passes false in an April Fools joke, so doing nothing is fine.</summary>
    void ApplyBaseTheme(bool dark);
}

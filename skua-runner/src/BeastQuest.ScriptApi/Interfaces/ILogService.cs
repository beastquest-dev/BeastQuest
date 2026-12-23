namespace Skua.Core.Interfaces;

/// <summary>Resolved with Ioc.Default.GetRequiredService.</summary>
public interface ILogService
{
    /// <summary>The lines logged so far.</summary>
    List<string> GetLogs(LogType logType);
}

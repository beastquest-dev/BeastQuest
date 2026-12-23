namespace Skua.Core.Interfaces;

/// <summary>Server list, login and relogin.</summary>
public interface IScriptServers
{
    /// <summary>The last server list.</summary>
    List<Server> CachedServers { get; }

    /// <summary>The server list, under the name older scripts use.</summary>
    List<Server> ServerList { get; }

    /// <summary>Name of the last server used.</summary>
    string LastName { get; set; }

    /// <summary>A socket to the server is open.</summary>
    bool IsConnected { get; }

    /// <summary>Downloads the server list. ValueTask: a script calls AsTask() on it.</summary>
    ValueTask<List<Server>> GetServers(bool forceUpdate = false);

    /// <summary>Credentials for the next login.</summary>
    void SetLoginInfo(string username, string password);

    /// <summary>Logs in with a name and password.</summary>
    void Login(string username, string password);

    /// <summary>Connects to a server after the login.</summary>
    bool Connect(Server server);

    /// <summary>Logs out and in again. True when it worked.</summary>
    bool Relogin(string? serverName = null);

    /// <summary>Relogin with retries.</summary>
    bool EnsureRelogin(string serverName);

    /// <summary>Same, asynchronous. A script reads .Result.</summary>
    Task<bool> EnsureRelogin(CancellationToken token);

    /// <summary>Logs out to the login screen.</summary>
    void Logout();
}

using System.ComponentModel;
using Skua.Core.Options;
using Skua.Core.Interfaces;
using Skua.Core.Models;
using Skua.Core.Models.Servers;

namespace SkuaRunner.Runtime.Parts;

/// <summary>Bot.Manager: what the script can see about its own run.</summary>
[CoverMembersOf(typeof(IScriptStatus))]
[MissingNote("RestartScriptAsync", "the runner runs one script once; restart it from the host")]
[MissingNote("StartScript", "the runner runs one script once; start another from the host")]
[MissingNote("SetLoadedScript", "the runner runs one script once; start another from the host")]
internal sealed partial class StatusPart : IScriptStatus
{
    private readonly ScriptRuntime _runtime;

    public StatusPart(ScriptRuntime runtime, string compiledSource)
    {
        _runtime = runtime;
        CompiledScript = compiledSource;
    }

    public bool ShouldExit => _runtime.ShouldExit;
    public bool ScriptRunning { get; internal set; }

    /// <summary>Full path of the script file.</summary>
    public string LoadedScript => Path.GetFullPath(_runtime.Settings.ScriptPath);

    /// <summary>The merged source that was compiled (script plus includes).</summary>
    public string CompiledScript { get; }

    public IScriptOptionContainer? Config { get; set; }

    [Partial("stops the run; with false, ScriptStopping handlers are skipped")]
    public ValueTask StopScript(bool runScriptStoppingEvent = true)
    {
        _runtime.RequestStop(ScriptRuntime.StoppedByScript, runScriptStoppingEvent);
        return ValueTask.CompletedTask;
    }
}

/// <summary>Script options (Bot.Config).</summary>
[CoverMembersOf(typeof(IScriptOptionContainer))]
internal sealed partial class ConfigPart : IScriptOptionContainer
{
    private readonly ScriptRuntime _runtime;

    private readonly Func<bool> _confirmDefaults;
    private bool _confirmed;

    public ConfigPart(ScriptRuntime runtime, Func<bool> confirmDefaults)
    {
        _runtime = runtime;
        _confirmDefaults = confirmDefaults;
    }

    public List<IOption> Options { get; } = new();
    public Dictionary<string, List<IOption>> MultipleOptions { get; } = new();
    public Dictionary<IOption, string> OptionValues { get; } = new();
    public List<string> ResetOptions { get; } = new();
    public string Storage { get; set; } = "default";

    public string OptionsFile
    {
        get => Storage.IndexOfAny(['/', '\\', '\0']) >= 0
            ? throw new InvalidOperationException("The options storage name must be a file name.")
            : Path.Combine(_runtime.Settings.OptionsDir ?? ClientFileSources.SkuaOptionsDIR, $"{Storage}.cfg");
        set => throw new InvalidOperationException("OptionsFile follows Storage; set Storage instead");
    }

    private IEnumerable<IOption> AllOptions => Options.Concat(MultipleOptions.SelectMany(kv => kv.Value));

    private static string Key(IOption option) => $"{option.Category}:{option.Name}";
    private IEnumerable<IOption> Persistent() => AllOptions
        .Where(o => !o.Transient && !string.IsNullOrWhiteSpace(o.Name)).DistinctBy(Key);
    private List<IOption> Group(string category) => category == "Options" ? Options
        : MultipleOptions.TryGetValue(category, out var list) ? list : MultipleOptions[category.Replace(' ', '_')];

    public void SetDefaults()
    {
        OptionValues.Clear();
        ResetOptions.Clear();
        foreach (IOption option in AllOptions)
            OptionValues[option] = option.DefaultValue?.ToString() ?? "";
    }

    public T? Get<T>(string name) => Get<T>(Options.Find(o => o.Name == name));

    public T? Get<T>(string category, string name) => Get<T>(Group(category).Find(o => o.Name == name));

    public T? Get<T>(IOption? option)
    {
        string value = GetDirect(option);
        if (value.Length == 0) return default;
        Type type = Nullable.GetUnderlyingType(typeof(T)) ?? typeof(T);
        object converted = type.IsEnum ? Enum.Parse(type, value.Replace(' ', '_'), true)
            : Convert.ChangeType(value, type, System.Globalization.CultureInfo.InvariantCulture);
        return (T)converted;
    }

    public string GetDirect(IOption? option) => option is null ? "" : option.Type.IsEnum ? Value(option).Replace('_', ' ') : Value(option);

    public void Set(string name, object value) => Set(Options.Find(o => o.Name == name), value);

    public void Set(string category, string name, object value) => Set(Group(category).Find(o => o.Name == name), value);

    public void Set<T>(IOption? option, T value)
    {
        if (option is null) return;

        string text = value?.ToString() ?? string.Empty;
        bool existed = OptionValues.TryGetValue(option, out string? previous);
        OptionValues[option] = text;
        if (option.Transient) return;

        try { Save(); }
        catch
        {
            // Keep the in-memory options consistent with the last successful save.
            if (existed) OptionValues[option] = previous!;
            else OptionValues.Remove(option);
            throw;
        }
    }

    public void Configure()
    {
        // This run already chose the defaults: they stay, whatever another tab saves later.
        if (_confirmed) return;
        SetDefaults();
        if (File.Exists(OptionsFile))
        {
            Load();
            return;
        }
        if (!_confirmDefaults())
        {
            _runtime.RequestStop("Stopped because you did not choose the default options.");
            throw new OperationCanceledException(_runtime.StopToken);
        }
        _confirmed = true;
        // Yes means the defaults, held in memory: a file another tab saved while the question was
        // open is neither read nor overwritten.
        SaveIfAbsent();
    }

    public void Load()
    {
        if (!File.Exists(OptionsFile)) return;
        var options = Persistent().ToDictionary(Key);
        string text;
        try
        {
            text = PrivateDirectory.ReadText(OptionsFile, MaxBytes);
            foreach (var line in text.AsSpan().EnumerateLines())
                if (line.Length > MaxLine) throw new IOException("Option line too long");
        }
        catch (IOException)
        {
            _runtime.LogWarning("Cannot read saved options. Using defaults.");
            return;
        }
        using StringReader reader = new(text);
        while (reader.ReadLine() is string line)
        {
            int split = line.IndexOf('=');
            if (split < 0 || !options.TryGetValue(line[..split], out var option)) continue;
            string value = line[(split + 1)..];
            if (option.Type.IsEnum && !Enum.IsDefined(option.Type, value.Replace(' ', '_')))
            {
                ResetOptions.Add(option.Name);
                value = option.DefaultValue?.ToString() ?? "";
                _runtime.LogWarning($"Option {option.Name} is no longer valid. Using its default.");
            }
            OptionValues[option] = value;
        }
    }

    public void Save() => Write(overwrite: true);

    /// <summary>Saves only when no options file exists, so one that appears meanwhile survives.</summary>
    internal void SaveIfAbsent() => Write(overwrite: false);

    private const int MaxBytes = 1024 * 1024, MaxLine = 64 * 1024;

    private void Write(bool overwrite)
    {
        string path = OptionsFile;
        string[] lines = Persistent().Select(o => $"{Key(o)}={GetDirect(o)}").ToArray();
        if (lines.Any(l => l.IndexOfAny(['\r', '\n', '\0']) >= 0))
            throw new ArgumentException("Options must fit on one line.");
        if (lines.Any(l => l.Length > MaxLine) || lines.Sum(l => (long)System.Text.Encoding.UTF8.GetByteCount(l) + 1) > MaxBytes)
            throw new ArgumentException("Saved options are too large.");
        PrivateDirectory.WriteText(path, lines.Length == 0 ? "" : string.Join('\n', lines) + "\n", overwrite);
    }

    private string Value(IOption o) => OptionValues.TryGetValue(o, out string? v) ? v : o.DefaultValue?.ToString() ?? string.Empty;

    internal void LoadFromScript(object script)
    {
        object? Field(string key) => script.GetType().GetField(key)?.GetValue(script);
        Storage = Field("OptionsStorage") as string ?? Path.GetFileNameWithoutExtension(_runtime.Settings.ScriptPath);
        Options.Clear();
        MultipleOptions.Clear();
        if (Field("Options") is IEnumerable<IOption> main)
            Options.AddRange(main);
        foreach (string group in Field("MultiOptions") as string[] ?? [])
        {
            if (Field(group) is not IEnumerable<IOption> options) continue;
            var list = options.ToList();
            foreach (var option in list) option.Category = group.Replace('_', ' ');
            MultipleOptions[group] = list;
        }
        SetDefaults();
        Load();
    }
}

[CoverMembersOf(typeof(IScriptServers))]
[MissingNote("SetLoginInfo", "logging in is the host's job; the runner never handles a password")]
[MissingNote("Login", "logging in is the host's job; the runner never handles a password")]
[MissingNote("ConnectIP", "logging in is the host's job; the runner never handles a password")]
[MissingNote("Reconnect", "logging in is the host's job; the runner never handles a password")]
[MissingNote("ReloginIP", "logging in is the host's job; the runner never handles a password")]
internal sealed partial class ServersPart : BotPart, IScriptServers
{
    public ServersPart(SkuaBot bot) : base(bot) { }

    public event PropertyChangedEventHandler? PropertyChanged;

    public string LastIP { get; set; } = string.Empty;
    public string LastName { get; set; } = string.Empty;

    [Partial("always empty: server choice and login stay in BeastQuest; the runner makes no web request")]
    public List<Server> ServerList => new();

    [Partial("always empty: see ServerList")]
    public List<Server> CachedServers => ServerList;

    [Partial("always empty: see ServerList")]
    public ValueTask<List<Server>> GetServers(bool forceUpdate = false) => ValueTask.FromResult(ServerList);

    [Partial("logged in, from BeastQuest's state")]
    public bool IsConnected => Bot.Player.LoggedIn;

    [Partial("BeastQuest's logout; logging back in is the owner's job in BeastQuest")]
    public void Logout() => Host.Flash("logout");

    [Partial("the runner never logs in: true while logged in; after a disconnect it waits for BeastQuest's auto relogin, only with auto relogin on")]
    public bool Relogin(string? serverName = null) => AwaitLogin(CancellationToken.None);

    [Partial("see Relogin")]
    public bool EnsureRelogin(string serverName) => AwaitLogin(CancellationToken.None);

    [Partial("see Relogin")]
    public Task<bool> EnsureRelogin(CancellationToken token) => Task.FromResult(AwaitLogin(token));

    private bool AwaitLogin(CancellationToken token)
    {
        if (Bot.Player.LoggedIn)
            return true;
        if (!Bot.Options.AutoRelogin)
        {
            Bot.Log("Logged out: BeastQuest logs back in only when the script has auto relogin on.");
            return false;
        }
        for (int i = 0; i < 120 && !token.IsCancellationRequested && !Bot.ShouldExit; i++)
        {
            Bot.Sleep(500);
            if (Bot.Player.LoggedIn)
                return true;
        }
        Bot.Log("Still logged out after 60 s: BeastQuest did not log back in.");
        return false;
    }

    internal void RaiseChanged(string name) => PropertyChanged?.Invoke(this, new PropertyChangedEventArgs(name));
}

/// <summary>
/// Account tags. The runner never holds passwords, so it keeps only the tags, in account-tags.json in the
/// data folder (username to tag list). Writing tags for a username that has none yet creates its entry, and
/// GetAllAccounts answers an empty list: a script is never given account names or logins.
/// </summary>
[CoverMembersOf(typeof(IScriptAccounts))]
internal sealed partial class AccountsPart : IScriptAccounts
{
    private readonly object _lock = new();
    private readonly Func<string> _username;
    private readonly string _file;
    private readonly Action<string> _log;

    public AccountsPart(Func<string> username, string file, Action<string> log)
    {
        _username = username;
        _file = file;
        _log = log;
    }

    public List<ManagedAccount> GetAllAccounts()
    {
        _log("BeastQuest never gives scripts your saved accounts or logins, so the account list is empty.");
        return new List<ManagedAccount>();
    }

    private Dictionary<string, List<string>> Load()
    {
        if (!File.Exists(_file))
            return new Dictionary<string, List<string>>(StringComparer.OrdinalIgnoreCase);
        Dictionary<string, List<string>>? stored = Newtonsoft.Json.JsonConvert.DeserializeObject<Dictionary<string, List<string>>>(PrivateDirectory.ReadText(_file, 4 * 1024 * 1024));
        return new Dictionary<string, List<string>>(stored ?? new Dictionary<string, List<string>>(), StringComparer.OrdinalIgnoreCase);
    }

    private void Save(Dictionary<string, List<string>> tags)
    {
        string json = Newtonsoft.Json.JsonConvert.SerializeObject(tags, Newtonsoft.Json.Formatting.Indented);
        if (System.Text.Encoding.UTF8.GetByteCount(json) > 4 * 1024 * 1024)
            throw new IOException("Account tags are too large.");
        PrivateDirectory.WriteText(_file, json);
    }

    /// <summary>Runs one change under the lock; saves only when the change reports it changed something.</summary>
    private bool Change(string username, Func<List<string>, bool> change)
    {
        if (string.IsNullOrEmpty(username))
            return false;
        lock (_lock)
        {
            Dictionary<string, List<string>> all = Load();
            if (!all.TryGetValue(username, out List<string>? tags))
                all[username] = tags = new List<string>();
            if (!change(tags))
                return false;
            Save(all);
            return true;
        }
    }

    public List<string> GetTags() => GetTags(_username());

    public List<string> GetTags(string username)
    {
        if (string.IsNullOrEmpty(username))
            return new List<string>();
        lock (_lock)
            return Load().TryGetValue(username, out List<string>? tags) ? tags.ToList() : new List<string>();
    }

    public bool HasTag(string tag) => HasTag(_username(), tag);

    public bool HasTag(string username, string tag) => GetTags(username).Contains(tag, StringComparer.OrdinalIgnoreCase);

    [Partial("creates the username's tag entry when it has none")]
    public bool AddTag(string tag) => AddTag(_username(), tag);

    [Partial("creates the username's tag entry when it has none")]
    public bool AddTag(string username, string tag) => Change(username, tags =>
    {
        if (tags.Contains(tag, StringComparer.OrdinalIgnoreCase))
            return false;
        tags.Add(tag);
        return true;
    });

    public bool RemoveTag(string tag) => RemoveTag(_username(), tag);

    public bool RemoveTag(string username, string tag) => RemoveTags(username, [tag]);

    [Partial("creates the username's tag entry when it has none")]
    public void AddTags(params string[] tags) => AddTags(_username(), tags);

    [Partial("creates the username's tag entry when it has none")]
    public bool AddTags(string username, params string[] tags) => Change(username, list =>
    {
        bool any = false;
        foreach (string tag in tags.Where(t => !list.Contains(t, StringComparer.OrdinalIgnoreCase)))
        {
            list.Add(tag);
            any = true;
        }
        return any;
    });

    public void RemoveTags(params string[] tags) => RemoveTags(_username(), tags);

    public bool RemoveTags(string username, params string[] tags) => Change(username, list => list.RemoveAll(t => tags.Contains(t, StringComparer.OrdinalIgnoreCase)) > 0);

    [Partial("creates the username's tag entry when it has none")]
    public void SetTags(params string[] tags) => SetTags(_username(), tags);

    [Partial("creates the username's tag entry when it has none")]
    public bool SetTags(string username, params string[] tags) => Change(username, list =>
    {
        list.Clear();
        list.AddRange(tags);
        return true;
    });

    public void ClearTags() => ClearTags(_username());

    public bool ClearTags(string username) => Change(username, list =>
    {
        list.Clear();
        return true;
    });
}

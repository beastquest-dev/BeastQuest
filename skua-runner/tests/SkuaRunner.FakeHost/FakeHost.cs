using System.Collections.Concurrent;
using System.Net.Sockets;
using System.Security.Cryptography;
using System.Text;
using System.Text.Json;
using System.Text.Json.Nodes;

namespace SkuaRunner.FakeHost;

/// <summary>An error the fake host answers a request with ({"ok":false,"error":{code,message}}).</summary>
public sealed class FakeHostError : Exception
{
    public FakeHostError(string code, string message) : base(message)
    {
        Code = code;
    }

    public string Code { get; }
}

/// <summary>
/// The server side of BeastQuest's control protocol (docs/CONTROL-PROTOCOL.md, version 1), for tests only.
/// Two ways in, as in the app (section 1):
/// <list type="bullet">
/// <item><see cref="InheritedFd"/>: a socket pair, one end for the runner as descriptor 3. Always role
/// "script", no token, with the capabilities in <see cref="Caps"/>.</item>
/// <item>The control socket path in a fresh 0700 directory with a 0600 token file: always role "agent" with
/// <see cref="AgentCaps"/>; a hello that asks for "script" gets bye bad_hello.</item>
/// </list>
/// Requests are answered from a <see cref="FakeWorld"/> (each on its own thread, so blocking commands do not
/// hold up the connection), with the server's text checks (section 6) and capability checks. Notes count only
/// from a connection with the script capability, rate limited like the app (20, then 10 a second).
/// Temporary directories are left in the system temp folder for the OS to clear.
/// </summary>
public sealed class FakeHost : IDisposable
{
    /// <summary>What a helper BeastQuest launched gets: section 5 of the protocol.</summary>
    public static readonly string[] HelperCaps = { "read", "act", "packets.read", "script" };

    /// <summary>What a path (agent) connection gets with the owner switch off.</summary>
    public static readonly string[] DefaultAgentCaps = { "read", "act", "packets.read" };

    /// <summary>The app's note limit (section 3.6): a burst of 20, then 10 a second.</summary>
    public const int NoteBurst = 20;
    public const int NotesPerSecond = 10;

    private static readonly JsonSerializerOptions Json = new() { WriteIndented = false };

    private readonly Socket _listener;
    private readonly object _writeLock = new();
    private readonly Thread _thread;
    private Thread? _inheritedThread;
    private readonly HashSet<string> _connectionCaps = new(StringComparer.Ordinal);
    private double _noteTokens = NoteBurst;
    private long _noteRefillAt = Environment.TickCount64;
    private int _notesLost;
    private readonly CancellationTokenSource _cts = new();
    private readonly ConcurrentDictionary<long, CancellationTokenSource> _inFlight = new();
    private readonly HashSet<string> _subscribed = new(StringComparer.Ordinal);
    private Socket? _client;
    private Stream? _stream;
    private long _seq;

    public FakeHost(FakeWorld world, IEnumerable<string>? caps = null)
    {
        World = world;
        Caps = new HashSet<string>(caps ?? HelperCaps, StringComparer.Ordinal);
        World.Emit = SendEvent;
        // Unix socket paths are limited to 104 bytes on macOS: keep the directory name short.
        ControlDir = Path.Combine(Path.GetTempPath(), "sr-" + Guid.NewGuid().ToString("N")[..10]);
        Directory.CreateDirectory(ControlDir);
        File.SetUnixFileMode(ControlDir, UnixFileMode.UserRead | UnixFileMode.UserWrite | UnixFileMode.UserExecute);
        Token = Convert.ToHexString(RandomNumberGenerator.GetBytes(32)).ToLowerInvariant();
        File.WriteAllText(TokenPath, Token);
        File.SetUnixFileMode(TokenPath, UnixFileMode.UserRead | UnixFileMode.UserWrite);
        _listener = new Socket(AddressFamily.Unix, SocketType.Stream, ProtocolType.Unspecified);
        _listener.Bind(new UnixDomainSocketEndPoint(SocketPath));
        _listener.Listen(1);
        _thread = new Thread(() => ServeGuarded(() => _listener.AcceptAsync(_cts.Token).AsTask().GetAwaiter().GetResult(), inherited: false))
        { Name = "fake-host", IsBackground = true };
        _thread.Start();
    }

    /// <summary>
    /// Makes the connection BeastQuest hands a helper it launches (section 1.2): a Unix socket pair whose
    /// server end this fake serves. Returns the runner's end; the caller passes it as descriptor 3 and closes
    /// its own copy once the runner has started.
    /// </summary>
    public int InheritedFd()
    {
        int[] pair = new int[2];
        if (socketpair(1 /* AF_UNIX */, 1 /* SOCK_STREAM */, 0, pair) != 0)
            throw new IOException($"socketpair failed: errno {System.Runtime.InteropServices.Marshal.GetLastPInvokeError()}");
        Socket server = new(new SafeSocketHandle((IntPtr)pair[0], ownsHandle: true));
        _inheritedThread = new Thread(() => ServeGuarded(() => server, inherited: true)) { Name = "fake-host-fd", IsBackground = true };
        _inheritedThread.Start();
        return pair[1];
    }

    [System.Runtime.InteropServices.DllImport("libc", SetLastError = true)]
    private static extern int socketpair(int domain, int type, int protocol, int[] sv);

    /// <summary>The capabilities an agent (path) connection gets. Change before the runner connects.</summary>
    public HashSet<string> AgentCaps { get; } = new(DefaultAgentCaps, StringComparer.Ordinal);

    /// <summary>The role the hello answer gave the connection: "script" (inherited) or "agent" (path).</summary>
    public string? Role { get; private set; }

    /// <summary>The bye frame the fake sent, if it refused the hello.</summary>
    public JsonObject? Bye { get; private set; }

    /// <summary>Notes the fake ignored because the connection had no script capability.</summary>
    public ConcurrentQueue<JsonObject> IgnoredNotes { get; } = new();

    /// <summary>Every bad_request the fake answered, with its message.</summary>
    public ConcurrentQueue<string> BadRequests { get; } = new();

    public FakeWorld World { get; }

    /// <summary>The capabilities the hello answer grants. Change before the runner connects.</summary>
    public HashSet<string> Caps { get; }

    public string ControlDir { get; }
    public string SocketPath => Path.Combine(ControlDir, "control.sock");
    public string TokenPath => Path.Combine(ControlDir, "token");
    public string Token { get; }

    /// <summary>The runner's hello frame, once it connected.</summary>
    public JsonObject? RunnerHello { get; private set; }

    public ManualResetEventSlim Connected { get; } = new();
    public ManualResetEventSlim Closed { get; } = new();

    /// <summary>Every frame the runner sent with t=note, in order.</summary>
    public ConcurrentQueue<JsonObject> Notes { get; } = new();

    /// <summary>Every flash.call function name requested, in order.</summary>
    public ConcurrentQueue<string> FlashCalls { get; } = new();

    /// <summary>Every request (op and params) with its time, for finding where a run spent its time.</summary>
    public ConcurrentQueue<(DateTime At, string Call)> Trace { get; } = new();

    /// <summary>Sends a stop frame right after the hello answer, before the runner can have attached anything.</summary>
    public bool StopAfterHello { get; set; }

    /// <summary>Closes the connection when the runner subscribes to events (BeastQuest quitting at that moment).</summary>
    public bool DropOnSubscribe { get; set; }

    /// <summary>When each script.status note arrived.</summary>
    public ConcurrentQueue<(DateTime At, string State)> StatusTimes { get; } = new();

    /// <summary>
    /// Requests per second while the script ran (from its "running" status to its last status): the average,
    /// and the busiest one-second window.
    /// </summary>
    public (double Average, int PeakPerSecond, int Requests, double Seconds) RequestRate() => RequestRate(_ => true);

    /// <summary>Requests while the script ran, counted by kind: state reads, flash.call, and typed commands.</summary>
    public (int State, int Flash, int Typed) RequestKinds()
    {
        (_, _, int state, _) = RequestRate(c => c.StartsWith("state ", StringComparison.Ordinal));
        (_, _, int flash, _) = RequestRate(c => c.StartsWith("flash.call ", StringComparison.Ordinal));
        (_, _, int all, _) = RequestRate(_ => true);
        return (state, flash, all - state - flash);
    }

    private (double Average, int PeakPerSecond, int Requests, double Seconds) RequestRate(Func<string, bool> kind)
    {
        (DateTime At, string State)[] statuses = StatusTimes.ToArray();
        DateTime start = statuses.FirstOrDefault(s => s.State == "running").At;
        DateTime end = statuses.Length > 0 ? statuses[^1].At : DateTime.UtcNow;
        if (start == default || end <= start)
            return (0, 0, 0, 0);
        DateTime[] times = Trace.Where(t => kind(t.Call)).Select(t => t.At).Where(t => t >= start && t <= end).OrderBy(t => t).ToArray();
        int peak = 0;
        for (int i = 0, j = 0; i < times.Length; i++)
        {
            while (times[i] - times[j] >= TimeSpan.FromSeconds(1))
                j++;
            peak = Math.Max(peak, i - j + 1);
        }
        double seconds = (end - start).TotalSeconds;
        return (times.Length / seconds, peak, times.Length, seconds);
    }

    /// <summary>Every request's op, in order.</summary>
    public ConcurrentQueue<string> Ops { get; } = new();

    /// <summary>Questions the runner asked with ui.message_box: (text, buttons). Only when offered.</summary>
    public ConcurrentQueue<(string Text, string Buttons)> MessageBoxes { get; } = new();

    /// <summary>
    /// When set, the fake lists ui.message_box in its catalogue (section 10, script role only) and answers
    /// it with this function of (text, buttons): "ok", "yes", "no" or "cancel".
    /// </summary>
    public Func<string, string, string>? MessageBoxAnswer { get; set; }

    public Func<string[], int?>? LabelAnswer { get; set; }
    public ConcurrentQueue<string[]> LabelQuestions { get; } = new();
    public Func<JsonObject, CancellationToken, JsonObject>? InputAnswer { get; set; }

    public IEnumerable<string> LogLines(string? level = null) => Notes
        .Where(n => n["op"]?.GetValue<string>() == "log" && (level is null || n["params"]?["level"]?.GetValue<string>() == level))
        .Select(n => n["params"]?["text"]?.GetValue<string>() ?? string.Empty);

    /// <summary>The state of every script.status note, in order.</summary>
    public IEnumerable<string> States => Notes
        .Where(n => n["op"]?.GetValue<string>() == "script.status")
        .Select(n => n["params"]?["state"]?.GetValue<string>() ?? string.Empty);

    /// <summary>The message of every script.status note, in order.</summary>
    public IEnumerable<string> StatusMessages => Notes
        .Where(n => n["op"]?.GetValue<string>() == "script.status")
        .Select(n => n["params"]?["message"]?.GetValue<string>() ?? string.Empty);

    /// <summary>Section 3.5: the stop frame, then every call in flight answers "stopped".</summary>
    public void SendStop(string reason = "stopped by test")
    {
        Write(new JsonObject { ["t"] = "stop", ["tab"] = 1, ["reason"] = reason });
        foreach (CancellationTokenSource cts in _inFlight.Values)
        {
            try
            {
                cts.Cancel();
            }
            catch (ObjectDisposedException)
            {
                // That call answered in the meantime.
            }
        }
    }

    /// <summary>Closes the connection as if BeastQuest had crashed.</summary>
    public void Drop()
    {
        Socket? client = _client;
        if (client is null)
            return;
        try
        {
            client.Shutdown(SocketShutdown.Both);
        }
        catch (Exception e) when (e is SocketException or ObjectDisposedException)
        {
            // Already closed: nothing to do.
        }
        client.Dispose();
    }

    private void SendEvent(string name, JsonObject data)
    {
        bool wanted;
        lock (_subscribed)
        {
            wanted = _subscribed.Contains(name)
                     || (_subscribed.Contains("*") && name is not "packet.in" and not "packet.out");
        }
        if (!wanted)
            return;
        if (name is "packet.in" or "packet.out" or "drop")
            data["untrusted"] = true;
        Write(new JsonObject
        {
            ["t"] = "event",
            ["event"] = name,
            ["tab"] = 1,
            ["seq"] = Interlocked.Increment(ref _seq),
            ["time"] = DateTimeOffset.Now.ToString("O"),
            ["data"] = data,
        });
    }

    /// <summary>A fake-host failure is recorded for the test's failure message; it never crashes the test run.</summary>
    private void ServeGuarded(Func<Socket> accept, bool inherited)
    {
        try
        {
            Serve(accept, inherited);
        }
        catch (Exception e) when (e is InvalidDataException or IOException or System.Net.Sockets.SocketException or ObjectDisposedException)
        {
            World.Unhandled.Enqueue($"fake host: {e.GetType().Name}: {e.Message}");
        }
    }

    private void Serve(Func<Socket> accept, bool inherited)
    {
        try
        {
            using Socket client = accept();
            _client = client;
            using NetworkStream stream = new(client, ownsSocket: false);
            _stream = stream;
            using StreamReader reader = new(stream, new UTF8Encoding(false), false, 64 * 1024, leaveOpen: true);

            JsonObject hello = Parse(reader.ReadLine()) ?? throw new InvalidDataException("runner closed before hello");
            RunnerHello = hello;
            if (hello["t"]?.GetValue<string>() != "hello" || hello["protocol"]?.GetValue<int>() != 1)
            {
                Write(new JsonObject { ["t"] = "bye", ["code"] = "protocol_mismatch", ["message"] = "server speaks protocol 1" });
                return;
            }
            // Section 1: the role comes from the connection. A path connection is an agent and must bring the
            // token; an inherited one is the script helper and uses none.
            string role = inherited ? "script" : "agent";
            if (!inherited && hello["token"]?.GetValue<string>() != Token)
            {
                SendBye("unauthorized", "wrong token");
                return;
            }
            if (hello["role"] is JsonNode asked && asked.GetValue<string>() != role)
            {
                SendBye("bad_hello", $"this connection is role {role}");
                return;
            }
            lock (_connectionCaps)
            {
                _connectionCaps.Clear();
                _connectionCaps.UnionWith(inherited ? Caps : AgentCaps);
            }
            Role = role;
            Write(new JsonObject
            {
                ["t"] = "hello",
                ["protocol"] = 1,
                ["server"] = "FakeHost",
                ["version"] = "0.0.0",
                ["session"] = 1,
                ["role"] = role,
                ["caps"] = new JsonArray(ConnectionCaps().Select(c => (JsonNode)c).ToArray()),
                ["tab"] = 1,
                ["limits"] = new JsonObject
                {
                    ["max_in_flight"] = 8,
                    ["max_frame_bytes"] = 1048576,
                    ["default_timeout_ms"] = 15000,
                    ["max_timeout_ms"] = 3600000,
                },
            });
            Connected.Set();
            if (StopAfterHello)
                Write(new JsonObject { ["t"] = "stop", ["tab"] = 1, ["reason"] = "stopped right after hello" });
            World.Start();

            while (!_cts.IsCancellationRequested)
            {
                string? line = reader.ReadLine();
                if (line is null)
                    break;
                if (line.Length == 0)
                    continue;
                JsonObject frame = Parse(line)!;
                switch (frame["t"]?.GetValue<string>())
                {
                    case "req":
                        long id = frame["id"]!.GetValue<long>();
                        CancellationTokenSource cts = new();
                        _inFlight[id] = cts;
                        ThreadPool.QueueUserWorkItem(_ => HandleRequest(frame, id, cts));
                        break;
                    case "cancel":
                        if (_inFlight.TryGetValue(frame["id"]!.GetValue<long>(), out CancellationTokenSource? c))
                            c.Cancel();
                        break;
                    case "note":
                        TakeNote(frame);
                        break;
                    case "ping":
                        Write(new JsonObject { ["t"] = "pong", ["id"] = frame["id"]?.DeepClone() });
                        break;
                    case "pong":
                    case "bye":
                        break;
                    default:
                        throw new InvalidDataException($"unexpected frame from runner: {line}");
                }
            }
        }
        catch (Exception e) when (e is IOException or ObjectDisposedException or SocketException or OperationCanceledException)
        {
            // The runner went away or the test ended.
        }
        finally
        {
            World.Stop();
            Closed.Set();
        }
    }

    private void SendBye(string code, string message)
    {
        JsonObject bye = new() { ["t"] = "bye", ["code"] = code, ["message"] = message };
        Bye = bye;
        Write(bye);
    }

    private string[] ConnectionCaps()
    {
        lock (_connectionCaps)
            return _connectionCaps.ToArray();
    }

    /// <summary>Section 3.6: script connections only, 20 then 10 a second, one line per note, fields cut at 2000.</summary>
    private void TakeNote(JsonObject frame)
    {
        if (!ConnectionCaps().Contains("script"))
        {
            IgnoredNotes.Enqueue(frame);
            return;
        }
        long now = Environment.TickCount64;
        _noteTokens = Math.Min(NoteBurst, _noteTokens + (now - _noteRefillAt) * NotesPerSecond / 1000.0);
        _noteRefillAt = now;
        if (_noteTokens < 1)
        {
            _notesLost++;
            return;
        }
        _noteTokens -= 1;
        if (_notesLost > 0)
        {
            Notes.Enqueue(new JsonObject
            {
                ["t"] = "note",
                ["op"] = "log",
                ["params"] = new JsonObject { ["level"] = "warn", ["text"] = $"[BeastQuest] {_notesLost} notes lost (over the rate limit)" },
            });
            _notesLost = 0;
        }
        if (frame["params"] is JsonObject p)
        {
            foreach (string field in new[] { "level", "text", "name", "state", "message" })
            {
                if (p[field] is JsonValue v && v.TryGetValue(out string? text))
                {
                    string clean = new(text.Select(c => char.IsControl(c) ? ' ' : c).ToArray());
                    p[field] = clean.Length > 2000 ? clean[..2000] : clean;
                }
            }
        }
        Notes.Enqueue(frame);
        if (frame["op"]?.GetValue<string>() == "script.status")
            StatusTimes.Enqueue((DateTime.UtcNow, frame["params"]?["state"]?.GetValue<string>() ?? string.Empty));
    }

    private void HandleRequest(JsonObject frame, long id, CancellationTokenSource cts)
    {
        string op = frame["op"]?.GetValue<string>() ?? string.Empty;
        JsonObject p = frame["params"] as JsonObject ?? new JsonObject();
        Ops.Enqueue(op);
        Trace.Enqueue((DateTime.UtcNow, op switch
        {
            "ui.input" => op, // A default can be the previous answer.
            "flash.call" => $"flash.call {p["fn"]}{p["args"]?.ToJsonString()}",
            _ => $"{op} {p.ToJsonString()}",
        }));
        JsonObject reply = new() { ["t"] = "res", ["id"] = id };
        try
        {
            if (frame["tab"] is JsonValue tab && tab.GetValue<long>() != 1)
                throw new FakeHostError("no_tab", $"no tab {tab}");
            reply["value"] = Execute(op, p, cts.Token);
            reply["ok"] = true;
        }
        catch (FakeHostError e)
        {
            if (e.Code == "bad_request")
                BadRequests.Enqueue($"{op}: {e.Message}");
            reply["ok"] = false;
            reply["error"] = new JsonObject { ["code"] = e.Code, ["message"] = e.Message };
        }
        catch (OperationCanceledException)
        {
            reply["ok"] = false;
            reply["error"] = new JsonObject { ["code"] = "stopped", ["message"] = "the script was stopped" };
        }
        catch (Exception e)
        {
            // A fault in the fake itself must not take the test process down with it.
            BadRequests.Enqueue($"{op}: fake host fault: {e}");
            reply["ok"] = false;
            reply["error"] = new JsonObject { ["code"] = "internal", ["message"] = e.Message };
        }
        finally
        {
            _inFlight.TryRemove(id, out _);
            cts.Dispose();
        }
        Write(reply);
    }

    private JsonNode? Execute(string op, JsonObject p, CancellationToken stop)
    {
        switch (op)
        {
            case "commands":
                FakeWorld.CheckParams(op, p);
                JsonArray list = new();
                foreach ((string id, (string catCap, _)) in FakeWorld.Catalogue)
                    list.Add(new JsonObject { ["id"] = id, ["capability"] = catCap });
                if (InputAnswer is not null)
                    list.Add(new JsonObject { ["id"] = "ui.input", ["capability"] = "script" });
                if (MessageBoxAnswer is not null || LabelAnswer is not null)
                    list.Add(new JsonObject { ["id"] = "ui.message_box", ["capability"] = "script" });
                return list;
            case "events.subscribe":
                FakeWorld.CheckParams(op, p);
                Need("read");
                if (DropOnSubscribe)
                {
                    Drop();
                    throw new OperationCanceledException();
                }
                lock (_subscribed)
                {
                    foreach (JsonNode? e in p["events"] as JsonArray ?? new JsonArray())
                    {
                        string name = e!.GetValue<string>();
                        if (name is "packet.in" or "packet.out")
                            Need("packets.read");
                        _subscribed.Add(name);
                    }
                    return new JsonObject { ["subscribed"] = new JsonArray(_subscribed.Select(s => (JsonNode)s).ToArray()) };
                }
            case "ui.input" when InputAnswer is not null:
                Need("script");
                if (p["text"] is null || p.Any(k => k.Key is not ("text" or "default" or "numeric" or "timeout_ms")))
                    throw new FakeHostError("bad_request", "invalid input question");
                return InputAnswer(p, stop);
            case "ui.message_box" when p["labels"] is JsonArray labels && LabelAnswer is not null:
                Need("script");
                if (labels.Count is < 1 or > 4 || p["buttons"] is not null || p["text"] is null)
                    throw new FakeHostError("bad_request", "invalid button list");
                string[] names = labels.Select(n => n!.GetValue<string>()).ToArray();
                LabelQuestions.Enqueue(names);
                int? index = LabelAnswer(names);
                return new JsonObject { ["button"] = index is int i ? names[i] : null, ["index"] = index, ["timed_out"] = false };
            case "ui.message_box" when MessageBoxAnswer is not null:
                Need("script");
                foreach ((string name, _) in p)
                {
                    if (name is not ("text" or "buttons" or "timeout_ms"))
                        throw new FakeHostError("bad_request", $"ui.message_box has no parameter `{name}`");
                }
                string text = p["text"]?.GetValue<string>() ?? throw new FakeHostError("bad_request", "missing `text`");
                string buttons = p["buttons"]?.GetValue<string>() ?? "ok";
                if (buttons is not ("ok" or "ok_cancel" or "yes_no" or "yes_no_cancel"))
                    throw new FakeHostError("bad_request", $"buttons must be ok, ok_cancel, yes_no or yes_no_cancel (got {buttons})");
                MessageBoxes.Enqueue((text, buttons));
                return new JsonObject { ["button"] = MessageBoxAnswer(text, buttons), ["timed_out"] = false };
            case "flash.call":
                FakeWorld.CheckParams(op, p);
                Need("script");
                string fn = p["fn"]?.GetValue<string>() ?? throw new FakeHostError("bad_request", "flash.call without fn");
                TextChecks.CheckFlashArgs(p["args"] as JsonArray);
                FlashCalls.Enqueue(fn);
                if (FakeWorld.FlashCap(fn) is not string cap)
                    throw new FakeHostError("unsupported", $"\"{fn}\" is not on the flash.call allowlist");
                Need(cap);
                return World.Flash(fn, p["args"] as JsonArray ?? new JsonArray());
            default:
                if (!FakeWorld.Catalogue.TryGetValue(op, out (string Cap, string[] Params) spec))
                    throw new FakeHostError("unknown_command", $"unknown command {op}");
                FakeWorld.CheckParams(op, p);
                Need(spec.Cap);
                TextChecks.Check(op, p);
                return World.Command(op, p, stop);
        }
    }

    private void Need(string cap)
    {
        if (!ConnectionCaps().Contains(cap))
            throw new FakeHostError("forbidden", $"this connection lacks the {cap} capability");
    }

    private void Write(JsonObject frame)
    {
        Stream? stream = _stream;
        if (stream is null)
            return;
        byte[] bytes = Encoding.UTF8.GetBytes(frame.ToJsonString(Json) + "\n");
        lock (_writeLock)
        {
            try
            {
                stream.Write(bytes);
            }
            catch (Exception e) when (e is IOException or ObjectDisposedException or SocketException)
            {
                // The runner is gone; the reader loop notices and ends.
            }
        }
    }

    private static JsonObject? Parse(string? line) => line is null ? null : JsonNode.Parse(line) as JsonObject;

    public void Dispose()
    {
        _cts.Cancel();
        _listener.Dispose();
        Drop();
        World.Stop();
        _thread.Join(TimeSpan.FromSeconds(2));
        _inheritedThread?.Join(TimeSpan.FromSeconds(2));
        _cts.Dispose();
    }
}

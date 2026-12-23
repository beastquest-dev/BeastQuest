using System.Collections.Concurrent;
using System.Net.Sockets;
using System.Text;
using System.Text.Json;
using System.Text.Json.Nodes;

namespace SkuaRunner.Protocol;

/// <summary>The host answered a request with ok=false.</summary>
public sealed class HostErrorException : Exception
{
    public HostErrorException(string op, string code, string message)
        : base($"{op}: {code}: {message}")
    {
        Op = op;
        Code = code;
        HostMessage = message;
    }

    public string Op { get; }
    public string Code { get; }
    public string HostMessage { get; }
}

/// <summary>The connection to the host is gone; nothing more can be sent or received.</summary>
public sealed class HostDisconnectedException : Exception
{
    public HostDisconnectedException(string message, Exception? inner = null) : base(message, inner) { }
}

/// <summary>Where the runner finds BeastQuest's control server (docs/CONTROL-PROTOCOL.md section 1).</summary>
public abstract record HostEndpoint
{
    /// <summary>An already-connected socket the app handed down (section 1.2). No token.</summary>
    public sealed record InheritedFd(int Fd) : HostEndpoint
    {
        public override string ToString() => $"fd {Fd}";
    }

    /// <summary>The control socket path plus the token file next to it (section 1.1).</summary>
    public sealed record SocketPath(string Path, string TokenPath) : HostEndpoint
    {
        public override string ToString() => Path;
    }
}

/// <summary>
/// The runner side of the BeastQuest control protocol (docs/CONTROL-PROTOCOL.md): newline-delimited JSON
/// over a Unix stream socket, either inherited (fd 3) or connected by path with a token. One reader thread
/// reads frames: replies complete the matching request, stop and ping are handled right there (so a busy
/// script event handler can never delay them), and events go to a dispatch thread so a slow handler (which
/// may itself make requests) can never block the reader.
/// <para>The role comes from how the runner reached BeastQuest, never from a choice: an inherited descriptor
/// is the launched helper (role "script", the only connection that may make game calls and send notes);
/// the control socket path is always an agent connection (section 1.1).</para>
/// </summary>
public sealed class HostConnection : IDisposable
{
    public const int ProtocolVersion = 1;
    /// <summary>What the server may send us (section 2).</summary>
    public const int MaxInboundFrameBytes = 16 * 1024 * 1024;
    private const int DefaultOutboundLimit = 1024 * 1024;
    private const int MaxQueuedEvents = 10_000;
    private const long MaxQueuedBytes = 32 * 1024 * 1024;
    private long _queuedBytes;

    /// <summary>Log notes allowed in a burst, then per second (BeastQuest allows 20, then 10; script.status keeps the rest).</summary>
    public const int NoteBurst = 16;
    public const int NotesPerSecond = 8;

    private readonly Socket _socket;
    private readonly NetworkStream _stream;
    private readonly object _writeLock = new();
    private readonly ConcurrentDictionary<long, TaskCompletionSource<JsonObject>> _pending = new();
    private readonly BlockingCollection<(JsonObject Frame, int Bytes)> _inbox = new(MaxQueuedEvents);
    private readonly Thread _reader;
    private readonly Thread _dispatcher;
    private SemaphoreSlim _inFlight = new(8, 8);
    private int _outboundLimit = DefaultOutboundLimit;
    private long _nextId;
    private long _droppedEvents;
    private volatile Exception? _failure;
    private int _disposed;

    private readonly object _latchLock = new();
    private string? _stopReason;
    private Action<string>? _stopHandlers;
    private Action<Exception>? _disconnectHandlers;
    private bool _disconnectRaised;

    private readonly object _noteLock = new();
    private double _noteTokens = NoteBurst;
    private long _noteRefillAt = Environment.TickCount64;
    private long _droppedNotes;

    private HostConnection(Socket socket, HostEndpoint endpoint)
    {
        _socket = socket;
        _stream = new NetworkStream(socket, ownsSocket: false);
        Endpoint = endpoint;
        _reader = new Thread(ReadLoop) { Name = "host-reader", IsBackground = true };
        _dispatcher = new Thread(DispatchLoop) { Name = "host-events", IsBackground = true };
    }

    public HostEndpoint Endpoint { get; }

    /// <summary>"script" on an inherited descriptor, "agent" on the control socket path.</summary>
    public string Role => Endpoint is HostEndpoint.InheritedFd ? "script" : "agent";

    /// <summary>True when BeastQuest lets this connection make game calls and send notes (the script capability).</summary>
    public bool IsScript => Caps.Contains("script");

    /// <summary>The server's hello frame, available after <see cref="Connect"/> returns.</summary>
    public JsonObject ServerHello { get; private set; } = new();

    /// <summary>Capabilities the server granted this connection (section 5).</summary>
    public IReadOnlySet<string> Caps { get; private set; } = new HashSet<string>();

    /// <summary>The tab requests go to when they name none; null means "the tab shown at the time".</summary>
    public long? Tab { get; private set; }

    /// <summary>The server's default request timeout and its cap.</summary>
    public TimeSpan DefaultTimeout { get; private set; } = TimeSpan.FromSeconds(15);
    public TimeSpan MaxTimeout { get; private set; } = TimeSpan.FromHours(1);

    /// <summary>Raised on the dispatch thread for every {"t":"event"} frame.</summary>
    public event Action<JsonObject>? EventReceived;

    /// <summary>The reason of the first {"t":"stop"} frame, or null while none came.</summary>
    public string? StopReason => Volatile.Read(ref _stopReason);

    /// <summary>
    /// Calls <paramref name="handler"/> once with the reason of BeastQuest's first stop frame, on a thread of
    /// its own (never the reader, the event thread or the script). A stop that came before the handler was
    /// added is delivered at once, so a stop sent right after the hello is never lost.
    /// </summary>
    public void OnStop(Action<string> handler)
    {
        string? reason;
        lock (_latchLock)
        {
            _stopHandlers += handler;
            reason = _stopReason;
        }
        if (reason is not null)
            RaiseOnOwnThread("host-stop", () => handler(reason));
    }

    /// <summary>
    /// Calls <paramref name="handler"/> once when the connection fails or closes; at once if it already did.
    /// </summary>
    public void OnDisconnected(Action<Exception> handler)
    {
        Exception? failure;
        lock (_latchLock)
        {
            _disconnectHandlers += handler;
            failure = _disconnectRaised ? _failure : null;
        }
        if (failure is not null)
            Invoke(handler, failure, "disconnect");
    }

    public bool IsConnected => _failure is null && Volatile.Read(ref _disposed) == 0;

    public long DroppedEvents => Interlocked.Read(ref _droppedEvents);

    /// <summary>Log notes not sent because the script logged faster than <see cref="NotesPerSecond"/> a second.</summary>
    public long DroppedNotes => Interlocked.Read(ref _droppedNotes);

    /// <summary>Requests sent on this connection so far (hello and notes not counted).</summary>
    public long RequestCount => Interlocked.Read(ref _nextId);

    private long _stateRequests;
    private long _flashRequests;

    /// <summary>Requests so far by kind: state reads, flash.call game calls, and every other (typed) command.</summary>
    public (long State, long Flash, long Typed) RequestCounts
    {
        get
        {
            long state = Interlocked.Read(ref _stateRequests);
            long flash = Interlocked.Read(ref _flashRequests);
            return (state, flash, RequestCount - state - flash);
        }
    }

    /// <summary>Connects and completes the hello exchange in the role the endpoint implies (see <see cref="Role"/>).</summary>
    public static HostConnection Connect(HostEndpoint endpoint, string clientName, TimeSpan timeout)
    {
        Socket socket;
        string? token = null;
        switch (endpoint)
        {
            case HostEndpoint.InheritedFd fd:
                // A program the script starts must not inherit the control socket (the sandbox already stops
                // exec on macOS; this covers --no-sandbox and other systems).
                if (!CloseOnExec.Set(fd.Fd))
                    Terminal.Error($"skua-runner: warning: could not mark descriptor {fd.Fd} close-on-exec");
                socket = new Socket(new SafeSocketHandle((IntPtr)fd.Fd, ownsHandle: true));
                break;
            case HostEndpoint.SocketPath path:
                token = ReadToken(path.TokenPath);
                socket = new Socket(AddressFamily.Unix, SocketType.Stream, ProtocolType.Unspecified);
                try
                {
                    using CancellationTokenSource cts = new(timeout);
                    socket.ConnectAsync(new UnixDomainSocketEndPoint(path.Path), cts.Token).AsTask().GetAwaiter().GetResult();
                }
                catch (OperationCanceledException)
                {
                    socket.Dispose();
                    throw new TimeoutException($"no BeastQuest control server answered at {path.Path} within {timeout.TotalSeconds:0.#} s");
                }
                catch
                {
                    socket.Dispose();
                    throw;
                }
                break;
            default:
                throw new ArgumentException($"unknown endpoint {endpoint}");
        }

        HostConnection connection = new(socket, endpoint);
        try
        {
            JsonObject hello = new()
            {
                ["t"] = "hello",
                ["protocol"] = ProtocolVersion,
                ["client"] = clientName,
                ["role"] = endpoint is HostEndpoint.InheritedFd ? "script" : "agent",
            };
            if (token is not null)
                hello["token"] = token;
            // Set before writing: macOS refuses socket options (EINVAL) once the peer has closed, and a server
            // that refuses the hello sends bye and closes at once.
            socket.ReceiveTimeout = (int)timeout.TotalMilliseconds;
            connection.Write(hello);

            JsonObject reply = connection.ReadFrame(out _) ?? throw new HostDisconnectedException("BeastQuest closed the connection during hello");
            string? type = reply["t"]?.GetValue<string>();
            if (type == "bye")
                throw new HostDisconnectedException($"BeastQuest refused the connection: {Str(reply, "code")}: {Str(reply, "message")}");
            try
            {
                socket.ReceiveTimeout = 0;
            }
            catch (SocketException)
            {
                // macOS refuses socket options (EINVAL) once the peer has closed; a peer that answered hello
                // and closed at once is found by the reader on its first read.
            }
            if (type != "hello")
                throw new InvalidDataException($"expected hello from BeastQuest, got {Truncate(reply.ToJsonString())}");
            int version = reply["protocol"]?.GetValue<int>() ?? -1;
            if (version != ProtocolVersion)
                throw new InvalidDataException($"BeastQuest speaks protocol {version}, the runner speaks {ProtocolVersion}");
            connection.ApplyHello(reply);
        }
        catch (IOException e) when (e.InnerException is SocketException { SocketErrorCode: SocketError.TimedOut })
        {
            connection.Dispose();
            throw new TimeoutException($"BeastQuest did not answer hello within {timeout.TotalSeconds:0.#} s");
        }
        catch
        {
            connection.Dispose();
            throw;
        }

        connection._reader.Start();
        connection._dispatcher.Start();
        return connection;
    }

    private static string ReadToken(string tokenPath)
    {
        if (!File.Exists(tokenPath))
            throw new FileNotFoundException($"no control token at {tokenPath}; is BeastQuest running with AI Control on?");
        if (!OperatingSystem.IsWindows())
        {
            UnixFileMode mode = File.GetUnixFileMode(tokenPath);
            const UnixFileMode open = UnixFileMode.GroupRead | UnixFileMode.GroupWrite | UnixFileMode.GroupExecute
                | UnixFileMode.OtherRead | UnixFileMode.OtherWrite | UnixFileMode.OtherExecute;
            if ((mode & open) != 0)
                throw new UnauthorizedAccessException($"refusing a control token that others can read ({tokenPath}, mode {Convert.ToString((int)mode, 8)})");
        }
        string token = File.ReadAllText(tokenPath).Trim();
        if (token.Length == 0)
            throw new InvalidDataException($"control token file {tokenPath} is empty");
        return token;
    }

    private void ApplyHello(JsonObject reply)
    {
        ServerHello = reply;
        Caps = (reply["caps"] as JsonArray)?.Select(c => c?.GetValue<string>() ?? "").Where(c => c.Length > 0).ToHashSet()
            ?? new HashSet<string>();
        Tab = reply["tab"] is JsonValue tab && tab.TryGetValue(out long t) ? t : null;
        if (reply["limits"] is JsonObject limits)
        {
            if (limits["max_in_flight"] is JsonValue mif && mif.TryGetValue(out int n) && n > 0)
                _inFlight = new SemaphoreSlim(n, n);
            if (limits["max_frame_bytes"] is JsonValue mfb && mfb.TryGetValue(out int max) && max > 0)
                _outboundLimit = max;
            if (limits["default_timeout_ms"] is JsonValue dt && dt.TryGetValue(out long d) && d > 0)
                DefaultTimeout = TimeSpan.FromMilliseconds(d);
            if (limits["max_timeout_ms"] is JsonValue mt && mt.TryGetValue(out long m) && m > 0)
                MaxTimeout = TimeSpan.FromMilliseconds(m);
        }
    }

    /// <summary>
    /// Sends a request and blocks until the answer. A local timeout or a cancelled token sends
    /// {"t":"cancel"} so the server stops the command too. Requests beyond the server's max_in_flight wait
    /// here instead of being refused with busy.
    /// </summary>
    /// <param name="serverTimeout">Sent as timeout_ms; the local wait is this plus a margin.</param>
    /// <returns>The answer's "value" (may be null).</returns>
    public JsonNode? Request(string op, JsonObject? parameters, TimeSpan serverTimeout, CancellationToken token = default)
    {
        ThrowIfFailed();
        if (serverTimeout > MaxTimeout)
            serverTimeout = MaxTimeout;
        _inFlight.Wait(token);
        long id = Interlocked.Increment(ref _nextId);
        if (op == "state")
            Interlocked.Increment(ref _stateRequests);
        else if (op == "flash.call")
            Interlocked.Increment(ref _flashRequests);
        TaskCompletionSource<JsonObject> tcs = new(TaskCreationOptions.RunContinuationsAsynchronously);
        _pending[id] = tcs;
        bool answered = false;
        try
        {
            // Fail may have swept _pending between ThrowIfFailed and the line above; then nobody would ever
            // complete tcs and this call would wait out its whole timeout.
            if (_failure is Exception failed)
            {
                answered = true;
                throw new HostDisconnectedException(failed.Message, failed);
            }
            JsonObject frame = new()
            {
                ["t"] = "req",
                ["id"] = id,
                ["op"] = op,
                ["timeout_ms"] = (long)serverTimeout.TotalMilliseconds,
            };
            if (parameters is { Count: > 0 })
                frame["params"] = parameters;
            if (Tab is long tab)
                frame["tab"] = tab;
            Write(frame);

            // The server answers timeout itself; the margin covers its scheduling.
            TimeSpan localWait = serverTimeout + TimeSpan.FromSeconds(2);
            Task<JsonObject> task = tcs.Task;
            try
            {
                if (!task.Wait(localWait, token))
                    throw new TimeoutException($"BeastQuest did not answer {op} within {localWait.TotalMilliseconds:0} ms");
            }
            catch (AggregateException ae) when (ae.InnerException is HostDisconnectedException hd)
            {
                answered = true;
                throw hd;
            }
            answered = true;
            JsonObject reply = task.Result;
            if (reply["ok"]?.GetValue<bool>() == true)
                return reply["value"]?.DeepClone();
            JsonObject? error = reply["error"] as JsonObject;
            throw new HostErrorException(op,
                error?["code"]?.GetValue<string>() ?? "internal",
                error?["message"]?.GetValue<string>() ?? "(no message)");
        }
        finally
        {
            _pending.TryRemove(id, out _);
            if (!answered)
                TrySend(new JsonObject { ["t"] = "cancel", ["id"] = id });
            _inFlight.Release();
        }
    }

    /// <summary>
    /// Sends a note frame (section 3.6): {"t":"note","op":op,"params":...}. Returns false when nothing was
    /// sent: the connection is not a script connection (BeastQuest refuses notes from agents), or a log note
    /// was over the rate limit. After a run of dropped log notes, the next one that goes out is preceded by
    /// one line saying how many were dropped. script.status is never rate limited here.
    /// </summary>
    public bool Notify(string op, JsonObject parameters)
    {
        ThrowIfFailed();
        if (!IsScript)
            return false;
        if (op == "log")
        {
            long dropped;
            lock (_noteLock)
            {
                long now = Environment.TickCount64;
                _noteTokens = Math.Min(NoteBurst, _noteTokens + (now - _noteRefillAt) * NotesPerSecond / 1000.0);
                _noteRefillAt = now;
                if (_noteTokens < 1)
                {
                    Interlocked.Increment(ref _droppedNotes);
                    return false;
                }
                _noteTokens -= 1;
                dropped = Interlocked.Exchange(ref _droppedNotes, 0);
            }
            if (dropped > 0)
                Write(new JsonObject
                {
                    ["t"] = "note",
                    ["op"] = "log",
                    ["params"] = new JsonObject
                    {
                        ["level"] = "warn",
                        ["text"] = $"{dropped} log line{(dropped == 1 ? "" : "s")} not sent: the script logged more than {NotesPerSecond} lines a second (all are in the runner's output)",
                    },
                });
        }
        Write(new JsonObject { ["t"] = "note", ["op"] = op, ["params"] = parameters });
        return true;
    }

    /// <summary>
    /// Best effort, never blocks for more than <paramref name="wait"/>: used on the way out when the process
    /// is about to end and a held write lock must not keep it alive.
    /// </summary>
    public bool TryNotifyQuickly(string op, JsonObject parameters, TimeSpan wait)
    {
        if (!IsConnected || !Monitor.TryEnter(_writeLock, wait))
            return false;
        try
        {
            WriteUnlocked(new JsonObject { ["t"] = "note", ["op"] = op, ["params"] = parameters });
            return true;
        }
        catch
        {
            return false;
        }
        finally
        {
            Monitor.Exit(_writeLock);
        }
    }

    private void TrySend(JsonObject frame)
    {
        if (!IsConnected)
            return;
        try
        {
            Write(frame);
        }
        catch (HostDisconnectedException)
        {
            // Nothing left to cancel on.
        }
    }

    private void Write(JsonObject frame)
    {
        lock (_writeLock)
        {
            WriteUnlocked(frame);
        }
    }

    private void WriteUnlocked(JsonObject frame)
    {
        byte[] bytes = Encoding.UTF8.GetBytes(frame.ToJsonString(WireJson.Options) + "\n");
        if (bytes.Length > _outboundLimit)
            throw new InvalidOperationException($"frame of {bytes.Length} bytes is over the server's {_outboundLimit} byte limit");
        try
        {
            _stream.Write(bytes);
            _stream.Flush();
        }
        catch (Exception e) when (e is IOException or ObjectDisposedException or SocketException)
        {
            Fail(new HostDisconnectedException("lost the connection to BeastQuest while writing", e));
            throw _failure!;
        }
    }

    private readonly List<byte> _lineBuffer = new(4096);
    private readonly byte[] _readBuffer = new byte[64 * 1024];
    private int _readStart;
    private int _readEnd;

    /// <summary>Reads one frame. Returns null at a clean end of stream.</summary>
    private JsonObject? ReadFrame(out int bytes)
    {
        bytes = 0;
        while (true)
        {
            int newline = Array.IndexOf(_readBuffer, (byte)'\n', _readStart, _readEnd - _readStart);
            int segment = (newline >= 0 ? newline : _readEnd) - _readStart;
            if (segment > MaxInboundFrameBytes - _lineBuffer.Count)
                throw new InvalidDataException($"BeastQuest frame exceeds {MaxInboundFrameBytes} bytes");
            if (newline >= 0)
            {
                for (int j = _readStart; j < newline; j++)
                    _lineBuffer.Add(_readBuffer[j]);
                _readStart = newline + 1;
                bytes = _lineBuffer.Count;
                string line = Encoding.UTF8.GetString(_lineBuffer.ToArray()).TrimEnd('\r');
                _lineBuffer.Clear();
                if (line.Length == 0)
                    continue; // blank lines are allowed and ignored
                return JsonNode.Parse(line) as JsonObject ?? throw new InvalidDataException($"frame is not a JSON object: {Truncate(line)}");
            }
            for (int j = _readStart; j < _readEnd; j++)
                _lineBuffer.Add(_readBuffer[j]);
            _readStart = 0;
            _readEnd = _stream.Read(_readBuffer, 0, _readBuffer.Length);
            if (_readEnd == 0)
                return null;
        }
    }

    private void ReadLoop()
    {
        try
        {
            while (true)
            {
                JsonObject? frame = ReadFrame(out int bytes);
                if (frame is null)
                {
                    Fail(new HostDisconnectedException("BeastQuest closed the connection"));
                    return;
                }
                string? type = frame["t"]?.GetValue<string>();
                switch (type)
                {
                    case "res":
                        if (frame["id"] is JsonValue idv && idv.TryGetValue(out long id) && _pending.TryGetValue(id, out TaskCompletionSource<JsonObject>? tcs))
                            tcs.TrySetResult(frame);
                        break;
                    case "event":
                        bool queued = false;
                        try
                        {
                            if (Interlocked.Add(ref _queuedBytes, bytes) <= MaxQueuedBytes)
                                queued = _inbox.TryAdd((frame, bytes));
                        }
                        finally
                        {
                            if (!queued)
                            {
                                Interlocked.Add(ref _queuedBytes, -bytes);
                                Interlocked.Increment(ref _droppedEvents);
                            }
                        }
                        break;
                    case "stop":
                        RaiseStop(frame["reason"] is JsonValue rv && rv.TryGetValue(out string? r) && r.Length > 0 ? r : "BeastQuest asked to stop");
                        break;
                    case "ping":
                        // Answered here, not behind queued events (v1 servers never ping; this is for later ones).
                        Write(new JsonObject { ["t"] = "pong", ["id"] = frame["id"]?.DeepClone() });
                        break;
                    case "bye":
                        Fail(new HostDisconnectedException($"BeastQuest closed the connection: {Str(frame, "code")}: {Str(frame, "message")}"));
                        return;
                    default:
                        // Section 2: unknown frame types are ignored (pong, and anything a later version adds).
                        break;
                }
            }
        }
        catch (Exception e) when (e is IOException or ObjectDisposedException or SocketException)
        {
            Fail(new HostDisconnectedException("lost the connection to BeastQuest", e));
        }
        catch (Exception e)
        {
            Fail(new HostDisconnectedException($"protocol error from BeastQuest: {e.Message}", e));
        }
    }

    private void DispatchLoop()
    {
        try
        {
            foreach (var (frame, bytes) in _inbox.GetConsumingEnumerable())
            {
                Interlocked.Add(ref _queuedBytes, -bytes);
                string? type = frame["t"]?.GetValue<string>();
                try
                {
                    switch (type)
                    {
                        case "event":
                            EventReceived?.Invoke(frame);
                            break;
                    }
                }
                catch (HostDisconnectedException)
                {
                    return;
                }
                catch (Exception e)
                {
                    // A broken event handler must not stop event delivery; say so on stderr.
                    Terminal.Error($"skua-runner: event handler failed on {type}: {e.GetType().Name}: {e.Message}");
                }
            }
        }
        catch (ObjectDisposedException)
        {
            // Disposed while waiting: normal shutdown.
        }
    }

    internal bool TryStart(Thread thread)
    {
        lock (_latchLock)
        {
            if (_stopReason is not null || !IsConnected) return false;
            thread.Start();
            return true;
        }
    }

    private void RaiseStop(string reason)
    {
        Action<string>? handlers;
        lock (_latchLock)
        {
            if (_stopReason is not null)
                return;
            _stopReason = reason;
            handlers = _stopHandlers;
        }
        if (handlers is not null)
            RaiseOnOwnThread("host-stop", () => handlers(reason));
    }

    private static void RaiseOnOwnThread(string name, Action action)
    {
        Thread thread = new(() => Invoke(_ => action(), 0, name)) { Name = name, IsBackground = true };
        thread.Start();
    }

    private static void Invoke<T>(Action<T> handler, T argument, string what)
    {
        try
        {
            handler(argument);
        }
        catch (Exception e)
        {
            Terminal.Error($"skua-runner: {what} handler failed: {e.GetType().Name}: {e.Message}");
        }
    }

    private void Fail(Exception error)
    {
        lock (_latchLock)
        {
            if (_failure is not null) return;
            _failure = error;
        }
        foreach (TaskCompletionSource<JsonObject> tcs in _pending.Values)
            tcs.TrySetException(error);
        _inbox.CompleteAdding();
        Action<Exception>? handlers;
        lock (_latchLock)
        {
            _disconnectRaised = true;
            handlers = _disconnectHandlers;
        }
        if (handlers is not null)
            Invoke(handlers, error, "disconnect");
    }

    private void ThrowIfFailed()
    {
        if (_failure is not null)
            throw new HostDisconnectedException(_failure.Message, _failure);
        if (Volatile.Read(ref _disposed) != 0)
            throw new HostDisconnectedException("connection is closed");
    }

    private static string Str(JsonObject o, string key) => o[key] is JsonValue v && v.TryGetValue(out string? s) ? s : "";

    private static string Truncate(string s) => s.Length <= 300 ? s : s[..300] + "...";

    public void Dispose()
    {
        if (Interlocked.Exchange(ref _disposed, 1) != 0)
            return;
        Fail(new HostDisconnectedException("connection closed by the runner"));
        try
        {
            _socket.Shutdown(SocketShutdown.Both);
        }
        catch (Exception e) when (e is SocketException or ObjectDisposedException)
        {
            // Already gone.
        }
        _stream.Dispose();
        _socket.Dispose();
    }
}

public static class WireJson
{
    public static readonly JsonSerializerOptions Options = new()
    {
        Encoder = System.Text.Encodings.Web.JavaScriptEncoder.UnsafeRelaxedJsonEscaping,
        WriteIndented = false,
    };
}
